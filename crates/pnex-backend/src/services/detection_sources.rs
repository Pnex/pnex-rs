//! Detection rules that follow a repository (detection-rules.md D1456, D1471): a pipeline
//! gives its files, each becomes a rule that is off. A newer text never replaces, by
//! itself, one the org changed or one that runs: a person is asked.

use std::collections::{BTreeMap, HashSet};

use pnex_core::detection::{manifest, parse, with_enabled, with_rule, wrap};
use pnex_core::ontology::import::{ImportCounts, RowIssue};
use pnex_core::ontology::proposal::{
    ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, ProposalView, REASON_MAX,
};
use pnex_core::provenance::Provenance;
use pnex_core::text_diff;
use pnex_detect::atr::{to_sigma, HIDDEN};
use pnex_detect::Rule;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, TransactionTrait};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::services::detection_rules::{
    add_version, columns, count, get, save, stmt, text_sha, update, DetectionError, RULES_MAX,
    TURN_RULES,
};
use crate::services::ontology::{proposals, Actor, OntologyError};
use crate::services::rule_turn;

const ISSUES_MAX: usize = 50;
/// A longer comparison is read on the page of the rule.
pub(crate) const DIFF_MAX_BYTES: usize = 32 * 1024;

/// One file of a repository, as a pipeline read it.
struct File {
    row: usize,
    repo: String,
    /// The branch or the tag.
    at: String,
    path: String,
    text: String,
    /// The id the author gave it, which a move of the file keeps; its path without one.
    id: String,
}

/// A rule of the org that already follows one of these repositories.
struct Known {
    id: Uuid,
    name: String,
    enabled: bool,
    version: i32,
    text_sha: String,
    /// The text the org took.
    sha: String,
    by: String,
    gone: bool,
}

#[derive(Default)]
pub struct Written {
    pub counts: ImportCounts,
    pub warnings: Vec<RowIssue>,
}

impl Written {
    fn refuse(&mut self, row: usize, path: &str, token: &str) {
        self.counts.warnings += 1;
        if self.warnings.len() < ISSUES_MAX {
            self.warnings.push(RowIssue {
                row,
                column: path.to_string(),
                token: token.to_string(),
            });
        }
    }
}

/// Brings the rules of the org to the files of `rows`: every file wanted of each repository
/// they name. `by`: the pipeline, the only one that tells its rules are gone.
pub async fn write(
    db: &DatabaseConnection,
    org_id: i64,
    by: &str,
    rows: &[Map<String, Value>],
) -> Result<Written, DetectionError> {
    let mut out = Written::default();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut files = Vec::new();
    let rewritten = from_atr(org_id, rows).await?;
    for ((i, r), atr) in rows.iter().enumerate().zip(rewritten) {
        let row = i + 1;
        let text = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default();
        let (repo, path, rule) = (text("repo"), text("path"), text("text"));
        if repo.is_empty() || path.is_empty() || rule.is_empty() {
            out.refuse(row, path, "required");
            continue;
        }
        let rule = match &atr {
            None => rule,
            Some(Ok(sigma)) => sigma,
            Some(Err(token)) => {
                out.refuse(row, path, token);
                continue;
            }
        };
        let id = sigma_id(rule).unwrap_or_else(|| path.to_string());
        if !seen.insert((repo.to_string(), id.clone())) {
            out.refuse(row, path, "duplicate");
            continue;
        }
        // A secret hidden in a rule leaves `***`, which matches any text.
        // The reader gives the count as text, a query may make it a number.
        let hidden = r
            .get("masked")
            .map(|m| m.as_str().map_or(m.to_string(), str::to_string));
        // An ATR file keeps its cases beside its patterns: only a pattern it hid matters.
        let whole = atr.is_some() && !rule.contains(HIDDEN);
        if hidden.as_deref() != Some("0") && !whole {
            out.refuse(row, path, "masked");
            continue;
        }
        files.push(File {
            row,
            repo: repo.to_string(),
            at: text("branch").to_string(),
            path: path.to_string(),
            text: rule.to_string(),
            id,
        });
    }
    let mut repos: Vec<String> = seen.iter().map(|(r, _)| r.clone()).collect();
    repos.sort_unstable();
    repos.dedup();

    let txn = db.begin().await?;
    // Two pipelines that read the same repository write one after the other.
    txn.execute_raw(stmt(
        "SELECT pg_advisory_xact_lock(hashtextextended('detection_rules:' || $1, 0))",
        vec![org_id.to_string().into()],
    ))
    .await?;
    let known = known(&txn, org_id, &repos).await?;
    let mut keys: HashSet<String> = txn
        .query_all_raw(stmt(
            "SELECT key FROM detection_rules WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .map(|r| r.try_get("", "key"))
        .collect::<Result<_, _>>()?;
    let mut total = count(&txn, org_id).await?;
    let source = Provenance::source(format!("pipeline:{by}"));

    let mut todo = files.into_iter().peekable();
    while todo.peek().is_some() {
        let part: Vec<File> = todo.by_ref().take(TURN_RULES).collect();
        for (file, read) in read_new(org_id, &known, part).await? {
            let at = known.get(&(file.repo.clone(), file.id.clone()));
            let Read { sha, columns } = match read {
                Ok(r) => r,
                Err(token) => {
                    out.refuse(file.row, &file.path, token);
                    continue;
                }
            };
            let Some(k) = at else {
                if total >= RULES_MAX {
                    return Err(DetectionError::TooMany);
                }
                total += 1;
                let columns = columns.unwrap_or_default();
                create(&txn, org_id, by, &source, &mut keys, &file, columns).await?;
                out.counts.created += 1;
                continue;
            };
            follow(&txn, k.id, by, &file, columns.as_ref().map(|_| &sha)).await?;
            let Some(columns) = columns else { continue };
            let rule = get(&txn, org_id, &k.id.to_string()).await?;
            // Its test cases must prove the new text: a person takes it (D1476).
            let tested = parse(&rule.document).is_ok_and(|d| !d.spec.tests.is_empty());
            if k.enabled || k.text_sha != k.sha || tested {
                ask(&txn, org_id, by, k, Some((&file, &sha))).await?;
                continue;
            }
            let text = with_rule(&rule.document, &file.text).ok_or(DetectionError::NotFound)?;
            save(&txn, k.id, k.version + 1, &text, columns, &source).await?;
            out.counts.updated += 1;
        }
    }
    for ((repo, id), k) in &known {
        if k.by != by || seen.contains(&(repo.clone(), id.clone())) {
            continue;
        }
        if !k.gone {
            out.counts.closed += 1;
            txn.execute_raw(stmt(
                "UPDATE detection_rules SET upstream_gone = true WHERE id = $1",
                vec![k.id.into()],
            ))
            .await?;
        }
        if k.enabled {
            ask(&txn, org_id, by, k, None).await?;
        }
    }
    txn.commit().await?;
    Ok(out)
}

/// The rules of ATR in the words of Sigma (D1477), each with its cases played; `None` for a
/// file that is not one of theirs.
async fn from_atr(
    org_id: i64,
    rows: &[Map<String, Value>],
) -> Result<Vec<Option<Result<String, &'static str>>>, DetectionError> {
    let mut out = Vec::with_capacity(rows.len());
    for part in rows.chunks(TURN_RULES) {
        let texts: Vec<String> = part
            .iter()
            .map(|r| r.get("text").and_then(Value::as_str).unwrap_or_default())
            .map(str::to_string)
            .collect();
        let work = move || texts.iter().map(|t| to_sigma(t)).collect::<Vec<_>>();
        let read = rule_turn::run(org_id, work).await;
        out.extend(read.ok_or(DetectionError::Busy)?);
    }
    Ok(out)
}

fn sigma_id(text: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Head {
        id: String,
    }
    let head: Head = serde_saphyr::from_str(text).ok()?;
    Some(head.id).filter(|i| Uuid::parse_str(i).is_ok())
}

async fn known(
    db: &impl ConnectionTrait,
    org_id: i64,
    repos: &[String],
) -> Result<BTreeMap<(String, String), Known>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT id, name, enabled, current_version_number, text_sha, upstream_repo, \
               upstream_id, upstream_sha, upstream_by, upstream_gone \
             FROM detection_rules WHERE org_id = $1 AND upstream_repo = ANY($2) \
             ORDER BY id FOR UPDATE",
            vec![org_id.into(), repos.to_vec().into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let key = (
                r.try_get("", "upstream_repo")?,
                r.try_get("", "upstream_id")?,
            );
            let known = Known {
                id: r.try_get("", "id")?,
                name: r.try_get("", "name")?,
                enabled: r.try_get("", "enabled")?,
                version: r.try_get("", "current_version_number")?,
                text_sha: r.try_get("", "text_sha")?,
                sha: r.try_get("", "upstream_sha")?,
                by: r.try_get("", "upstream_by")?,
                gone: r.try_get("", "upstream_gone")?,
            };
            Ok((key, known))
        })
        .collect()
}

/// The text of a file: its digest, and what a list shows of it when the org has not taken it.
struct Read {
    sha: String,
    columns: Option<Vec<sea_orm::Value>>,
}

/// Reads the files, each with why it is no rule. A text the org took is not read again: a
/// repository publishes thousands of rules, and changes a few.
async fn read_new(
    org_id: i64,
    known: &BTreeMap<(String, String), Known>,
    files: Vec<File>,
) -> Result<Vec<(File, Result<Read, &'static str>)>, DetectionError> {
    let taken: Vec<Option<String>> = files
        .iter()
        .map(|f| Some(known.get(&(f.repo.clone(), f.id.clone()))?.sha.clone()))
        .collect();
    let work = move || {
        let read = |text: &str, taken: Option<String>| {
            let sha = text_sha(text);
            if taken.as_ref() == Some(&sha) {
                return Ok(Read { sha, columns: None });
            }
            let rule = Rule::read(&wrap(text).ok_or("not_sigma")?).map_err(|_| "sigma")?;
            let columns = Some(columns(&rule));
            Ok(Read { sha, columns })
        };
        let all = files.into_iter().zip(taken);
        all.map(|(f, taken)| {
            let found = read(&f.text, taken);
            (f, found)
        })
        .collect()
    };
    rule_turn::run(org_id, work)
        .await
        .ok_or(DetectionError::Busy)
}

#[allow(clippy::too_many_arguments)]
async fn create(
    db: &impl ConnectionTrait,
    org_id: i64,
    by: &str,
    source: &Provenance,
    keys: &mut HashSet<String>,
    f: &File,
    columns: Vec<sea_orm::Value>,
) -> Result<(), DetectionError> {
    let mut text = wrap(&f.text).ok_or(DetectionError::NotFound)?;
    let doc = parse(&text).map_err(DetectionError::Invalid)?;
    let mut key = doc.metadata.name;
    if keys.contains(&key) {
        // Two rules of one title: the id of each tells them apart.
        key.truncate(55);
        key = format!("{key}_{}", &text_sha(&format!("{}:{}", f.repo, f.id))[..8]);
        text = manifest(&key, &doc.spec);
    }
    let id = Uuid::new_v4();
    let mut values = vec![id.into(), org_id.into(), key.clone().into()];
    values.extend(columns);
    values.extend([
        f.repo.clone().into(),
        f.id.clone().into(),
        f.at.clone().into(),
        f.path.clone().into(),
        by.into(),
    ]);
    db.execute_raw(stmt(
        "INSERT INTO detection_rules (id, org_id, key, name, enabled, level, author, source, \
           tags, text_sha, exception_ends, upstream_repo, upstream_id, upstream_ref, \
           upstream_path, upstream_by, upstream_sha) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::text[]::date[], $12, $13, $14, \
           $15, $16, $10)",
        values,
    ))
    .await?;
    add_version(db, id, 1, &text, source).await?;
    keys.insert(key);
    Ok(())
}

/// Where the source stands; `newer`: the digest of a text the org has yet to take.
async fn follow(
    db: &impl ConnectionTrait,
    id: Uuid,
    by: &str,
    f: &File,
    newer: Option<&String>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE detection_rules SET upstream_ref = $2, upstream_path = $3, upstream_by = $4, \
           upstream_newer = $5, upstream_newer_sha = $6, upstream_gone = false WHERE id = $1",
        vec![
            id.into(),
            f.at.clone().into(),
            f.path.clone().into(),
            by.into(),
            newer.map(|_| f.text.clone()).into(),
            newer.cloned().into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Asks a person to take the newer text, or to turn off a rule its source took away. The
/// same question is asked once.
async fn ask(
    db: &impl ConnectionTrait,
    org_id: i64,
    by: &str,
    k: &Known,
    newer: Option<(&File, &String)>,
) -> Result<(), DetectionError> {
    let rule = get(db, org_id, &k.id.to_string()).await?;
    let mut values = Map::new();
    values.insert("rule_id".into(), k.id.to_string().into());
    values.insert("rule".into(), k.name.clone().into());
    if let Some(u) = &rule.upstream {
        values.insert("repository".into(), u.repository.clone().into());
        values.insert("version".into(), u.version.clone().into());
        values.insert("path".into(), u.path.clone().into());
    }
    values.insert("from".into(), k.text_sha.clone().into());
    match newer {
        Some((f, sha)) => {
            values.insert("change".into(), "text".into());
            values.insert("to".into(), sha.clone().into());
            values.insert("modified".into(), (k.text_sha != k.sha).into());
            let doc = parse(&rule.document).map_err(DetectionError::Invalid)?;
            // The comparison is made by paragraph: a rule changes line by line.
            let lines = |t: &str| t.replace('\n', "\n\n");
            let diff = json!(text_diff::diff(&lines(&doc.spec.rule), &lines(&f.text)));
            if diff.to_string().len() <= DIFF_MAX_BYTES {
                values.insert("diff".into(), diff);
            }
        }
        None => {
            values.insert("change".into(), "gone".into());
        }
    }
    let input = ProposalInput {
        kind: Some(ProposalKind::DetectionRuleUpdate),
        type_key: "detection_rule".into(),
        target_id: Some(k.id.to_string()),
        title: Some(k.name.clone()),
        values,
        origin: format!("pipeline:{by}").chars().take(255).collect(),
        ..Default::default()
    };
    proposals::propose(db, org_id, &input)
        .await
        .map_err(|e| match e {
            OntologyError::Db(e) => DetectionError::Db(e),
            e => DetectionError::Db(DbErr::Custom(e.to_string())),
        })?;
    Ok(())
}

pub enum AcceptError {
    Rule(DetectionError),
    Proposal(OntologyError),
}

impl From<DetectionError> for AcceptError {
    fn from(e: DetectionError) -> Self {
        Self::Rule(e)
    }
}

impl From<OntologyError> for AcceptError {
    fn from(e: OntologyError) -> Self {
        Self::Proposal(e)
    }
}

/// A person takes what the source says now: its text, with the switch and the values of the
/// org kept, or the rule off when the source took it away.
pub async fn accept(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    d: &ProposalDecision,
) -> Result<ProposalView, AcceptError> {
    let p = proposals::get(db, org_id, id).await?;
    match (p.kind, p.status) {
        (ProposalKind::DetectionRuleUpdate, ProposalStatus::Accepted) => return Ok(p),
        (ProposalKind::DetectionRuleUpdate, ProposalStatus::Proposed) => {}
        (ProposalKind::DetectionRuleUpdate, _) => return Err(OntologyError::ProposalDecided.into()),
        _ => return Err(OntologyError::NotFound.into()),
    }
    let user = actor.user_id.ok_or(OntologyError::WriteForbidden)?;
    let text = |k: &str| p.values.get(k).and_then(Value::as_str);
    let target = text("rule_id").unwrap_or_default().to_string();
    let rule = get(db, org_id, &target).await?;
    let current = parse(&rule.document).map_err(DetectionError::Invalid)?;
    let now = text_sha(&current.spec.rule);
    let next = match text("change") {
        Some("gone") if !rule.enabled => None,
        Some("gone") => Some(with_enabled(&rule.document, false).unwrap_or_else(|| {
            let mut off = current.spec.clone();
            off.enabled = false;
            manifest(&rule.key, &off)
        })),
        // Taken on the page of the rule meanwhile.
        _ if text("to") == Some(&now) => None,
        _ => {
            // Another text than the one compared, on either side, is another question.
            let newer = rule.upstream.and_then(|u| u.newer);
            let newer = newer.filter(|n| text("to") == Some(&text_sha(n)));
            match newer.filter(|_| text("from") == Some(&now)) {
                Some(n) => with_rule(&rule.document, &n),
                None => {
                    let current = rule.current_version_number;
                    return Err(OntologyError::VersionConflict { current }.into());
                }
            }
        }
    };
    if let Some(text) = next {
        let rule_id = Uuid::parse_str(&rule.id).map_err(|_| OntologyError::NotFound)?;
        let by = Provenance::manual(user);
        let at = rule.current_version_number;
        update(db, org_id, &by, rule_id, at, &text, true).await?;
    }
    let reason = d.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let reason = reason.map(|r| r.chars().take(REASON_MAX).collect());
    Ok(proposals::mark_accepted(db, org_id, actor, id, &target, reason).await?)
}
