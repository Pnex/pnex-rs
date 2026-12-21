//! Detection rules of an org (detection-rules.md D1455, D1460, D1461): YAML documents
//! saved version after version, the Sigma rule inside kept as written.

use pnex_core::detection::{
    with_enabled, wrap, DetectionLevel, DetectionRule, DetectionRuleVersion,
    DetectionSwitchProblem, DetectionTestResult, DetectionUpstream, DetectionViolation,
    SwitchedDetectionRules, EVENT_MAX_BYTES,
};
use pnex_core::provenance::Provenance;
use pnex_detect::Rule;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

use crate::services::{rule_turn, stream_detection};

/// Rules of one org: every one published, and as many of its own.
pub(super) const RULES_MAX: i64 = 10_000;
/// Rules read in one turn: the streams of the org wait for it.
pub(super) const TURN_RULES: usize = 100;
const PROBLEMS_MAX: usize = 20;

pub enum DetectionError {
    Invalid(Vec<DetectionViolation>),
    NotFound,
    KeyTaken,
    TooMany,
    /// The rules of the org take their processor: try again.
    Busy,
    VersionConflict {
        expected: i32,
        current: i32,
    },
    /// Other rules answer the filters than when the list was read.
    Changed {
        expected: i64,
        current: i64,
    },
    /// A machine's exception lacks rejected findings, people or a test case (D1466).
    Unproven {
        found: i64,
        people: i64,
        cases: usize,
    },
    Db(DbErr),
}

impl From<DbErr> for DetectionError {
    fn from(e: DbErr) -> Self {
        // Two creations of one key at the same time: the index decides.
        match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(m))
                if m.contains("detection_rules_key") =>
            {
                Self::KeyTaken
            }
            _ => Self::Db(e),
        }
    }
}

pub(super) fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const SELECT: &str = "SELECT r.id, r.key, r.name, r.enabled, r.level, r.author, r.source, r.tags, \
    r.current_version_number, v.doc, r.upstream_repo, r.upstream_ref, r.upstream_path, \
    r.upstream_newer, r.upstream_gone, r.text_sha <> r.upstream_sha AS modified, \
    to_char(r.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at \
    FROM detection_rules r JOIN detection_rule_versions v \
      ON v.rule_id = r.id AND v.version_number = r.current_version_number";

fn row_rule(r: &QueryResult) -> Result<DetectionRule, DbErr> {
    let level: String = r.try_get("", "level")?;
    let upstream = match r.try_get("", "upstream_repo")? {
        Some(repository) => Some(DetectionUpstream {
            repository,
            version: r.try_get("", "upstream_ref")?,
            path: r.try_get("", "upstream_path")?,
            modified: r.try_get("", "modified")?,
            newer: r.try_get("", "upstream_newer")?,
            gone: r.try_get("", "upstream_gone")?,
        }),
        None => None,
    };
    Ok(DetectionRule {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        key: r.try_get("", "key")?,
        name: r.try_get("", "name")?,
        enabled: r.try_get("", "enabled")?,
        level: DetectionLevel::parse(&level).unwrap_or_default(),
        author: r.try_get("", "author")?,
        source: r.try_get("", "source")?,
        tags: r.try_get("", "tags")?,
        current_version_number: r.try_get("", "current_version_number")?,
        document: r.try_get("", "doc")?,
        updated_at: r.try_get("", "updated_at")?,
        upstream,
    })
}

#[derive(Default)]
pub struct Filter {
    /// In the title, the key or the source.
    pub search: String,
    pub level: Option<DetectionLevel>,
    pub enabled: Option<bool>,
    /// A tag, or what starts it up to a dot: `attack.t1070` keeps `attack.t1070.001`.
    pub tag: String,
    /// Only these, when a label is asked.
    pub only: Option<Vec<Uuid>>,
}

const WHERE: &str = " WHERE r.org_id = $1 \
    AND ($2 = '' OR position(lower($2) IN lower(r.name || ' ' || r.key || ' ' || r.source)) > 0) \
    AND ($3::text IS NULL OR r.level = $3) AND ($4::boolean IS NULL OR r.enabled = $4) \
    AND ($5::uuid[] IS NULL OR r.id = ANY($5)) \
    AND ($6 = '' OR EXISTS (SELECT 1 FROM unnest(r.tags) t \
         WHERE lower(t) = lower($6) OR starts_with(lower(t), lower($6) || '.')))";

impl Filter {
    /// The parameters of [`WHERE`].
    fn values(&self, org_id: i64) -> Vec<sea_orm::Value> {
        vec![
            org_id.into(),
            self.search.trim().into(),
            self.level.map(|l| l.as_str().to_string()).into(),
            self.enabled.into(),
            self.only.clone().into(),
            self.tag.trim().into(),
        ]
    }
}

/// One page of the rules, by title, and how many there are.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    f: &Filter,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<DetectionRule>), DetectionError> {
    let mut values = f.values(org_id);
    let count = format!("SELECT count(*) AS n FROM detection_rules r{WHERE}");
    let count: i64 = db
        .query_one_raw(stmt(&count, values.clone()))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    values.extend([limit.into(), offset.into()]);
    let sql = format!("{SELECT}{WHERE} ORDER BY lower(r.name), r.id LIMIT $7 OFFSET $8");
    let rows = db.query_all_raw(stmt(&sql, values)).await?;
    Ok((count, rows.iter().map(row_rule).collect::<Result<_, _>>()?))
}

/// `id`: a UUID, or the key.
pub async fn get(
    db: &impl ConnectionTrait,
    org_id: i64,
    id: &str,
) -> Result<DetectionRule, DetectionError> {
    let sql = format!("{SELECT} WHERE r.org_id = $1 AND (r.key = $2 OR r.id::text = $2)");
    let row = db
        .query_one_raw(stmt(&sql, vec![org_id.into(), id.into()]))
        .await?
        .ok_or(DetectionError::NotFound)?;
    Ok(row_rule(&row)?)
}

/// The document read whole and its test cases played, away from the threads that answer
/// requests: a rule may hold thousands of patterns.
pub(crate) async fn read(org_id: i64, text: String) -> Result<Rule, DetectionError> {
    let work = move || {
        let rule = Rule::read(&text)?;
        let wrong = rule.prove();
        wrong.is_empty().then_some(rule).ok_or(wrong)
    };
    rule_turn::run(org_id, work)
        .await
        .ok_or(DetectionError::Busy)?
        .map_err(DetectionError::Invalid)
}

/// A rule on one event. Neither is kept.
pub async fn test(
    org_id: i64,
    text: String,
    event: Value,
) -> Result<DetectionTestResult, DetectionError> {
    if event.to_string().len() > EVENT_MAX_BYTES {
        let v = DetectionViolation::new("event", format!("max_bytes:{EVENT_MAX_BYTES}"));
        return Err(DetectionError::Invalid(vec![v]));
    }
    let today = super::stream_detection::today();
    let work = move || Rule::read_on(&wrap(&text).unwrap_or(text), &today)?.test(&event);
    rule_turn::run(org_id, work)
        .await
        .ok_or(DetectionError::Busy)?
        .map_err(DetectionError::Invalid)
}

/// The digest of a Sigma rule, whatever ends its lines.
pub(super) fn text_sha(rule: &str) -> String {
    use sha2::Digest;
    let lines: Vec<&str> = rule.trim_end().lines().map(str::trim_end).collect();
    hex::encode(sha2::Sha256::digest(lines.join("\n")))
}

/// What a list shows, out of the rule itself.
pub(super) fn columns(rule: &Rule) -> Vec<sea_orm::Value> {
    let s = &rule.head;
    let ends = rule.doc.spec.exceptions.iter();
    let ends: Vec<String> = ends.filter_map(|e| e.until.clone()).collect();
    vec![
        s.title.trim().into(),
        rule.doc.spec.enabled.into(),
        rule.level().as_str().into(),
        s.author.as_deref().unwrap_or_default().into(),
        rule.source().into(),
        s.tags.clone().into(),
        text_sha(&rule.doc.spec.rule).into(),
        ends.into(),
    ]
}

pub(super) async fn add_version<C: ConnectionTrait>(
    db: &C,
    id: Uuid,
    number: i32,
    text: &str,
    prov: &Provenance,
) -> Result<(), DbErr> {
    let mut values = vec![id.into(), number.into(), text.into()];
    values.extend(crate::services::provenance::values(prov));
    let sql = format!(
        "INSERT INTO detection_rule_versions (rule_id, version_number, doc, {}) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        crate::services::provenance::COLUMNS
    );
    db.execute_raw(stmt(&sql, values)).await?;
    Ok(())
}

/// Rules of the org.
pub(super) async fn count(db: &impl ConnectionTrait, org_id: i64) -> Result<i64, DbErr> {
    db.query_one_raw(stmt(
        "SELECT count(*) AS n FROM detection_rules WHERE org_id = $1",
        vec![org_id.into()],
    ))
    .await?
    .map_or(Ok(0), |r| r.try_get("", "n"))
}

/// Writes the next version. A text that is the newer one of the source is taken from it.
pub(super) async fn save(
    db: &impl ConnectionTrait,
    id: Uuid,
    number: i32,
    text: &str,
    columns: Vec<sea_orm::Value>,
    prov: &Provenance,
) -> Result<(), DbErr> {
    add_version(db, id, number, text, prov).await?;
    let mut values = vec![id.into(), number.into()];
    values.extend(columns);
    db.execute_raw(stmt(
        "UPDATE detection_rules SET current_version_number = $2, name = $3, enabled = $4, \
           level = $5, author = $6, source = $7, tags = $8, text_sha = $9, \
           exception_ends = $10::text[]::date[], updated_at = now(), \
           upstream_sha = CASE WHEN upstream_newer_sha = $9 THEN $9 ELSE upstream_sha END, \
           upstream_newer = CASE WHEN upstream_newer_sha = $9 THEN NULL ELSE upstream_newer END, \
           upstream_newer_sha = nullif(upstream_newer_sha, $9) \
         WHERE id = $1",
        values,
    ))
    .await?;
    Ok(())
}

/// `text`: a manifest, or a Sigma rule alone, then wrapped and off.
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &Provenance,
    text: &str,
    may_enable: bool,
) -> Result<DetectionRule, DetectionError> {
    let text = wrap(text).unwrap_or_else(|| text.to_string());
    let rule = read(org_id, text.clone()).await?;
    only_a_person(rule.doc.spec.enabled, may_enable)?;
    if count(db, org_id).await? >= RULES_MAX {
        return Err(DetectionError::TooMany);
    }
    let id = Uuid::new_v4();
    let mut values = vec![
        id.into(),
        org_id.into(),
        rule.doc.metadata.name.clone().into(),
    ];
    values.extend(columns(&rule));
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO detection_rules (id, org_id, key, name, enabled, level, author, source, \
           tags, text_sha, exception_ends) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::text[]::date[])",
        values,
    ))
    .await?;
    add_version(&txn, id, 1, &text, prov).await?;
    fits(&txn, org_id, &rule).await?;
    chained_on(&txn, org_id, &rule).await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

/// A chain that is on reads rules that are on (D1463): else it would never find anything.
async fn chained_on<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    rule: &Rule,
) -> Result<(), DetectionError> {
    let names = rule.chained();
    if !rule.doc.spec.enabled || names.is_empty() {
        return Ok(());
    }
    let rows = db
        .query_all_raw(stmt(
            "SELECT key FROM detection_rules WHERE org_id = $1 AND enabled AND key = ANY($2)",
            vec![org_id.into(), names.to_vec().into()],
        ))
        .await?;
    let on: Vec<String> = rows
        .iter()
        .filter_map(|r| r.try_get("", "key").ok())
        .collect();
    let absent: Vec<&str> = names
        .iter()
        .filter(|n| !on.contains(n))
        .map(String::as_str)
        .collect();
    if absent.is_empty() {
        return Ok(());
    }
    let code = format!("chain_rules:{}", absent.join(","));
    Err(DetectionError::Invalid(vec![DetectionViolation::new(
        "spec.rule",
        code,
    )]))
}

/// A machine writes a draft; a person turns the rule on (D563). It does not change a rule
/// that runs either.
fn only_a_person(enabled: bool, may_enable: bool) -> Result<(), DetectionError> {
    if enabled && !may_enable {
        let v = DetectionViolation::new("spec.enabled", "person_only");
        return Err(DetectionError::Invalid(vec![v]));
    }
    Ok(())
}

/// Saves the next version, on the one that was read.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &Provenance,
    id: Uuid,
    expected: i32,
    text: &str,
    may_enable: bool,
) -> Result<DetectionRule, DetectionError> {
    let rule = read(org_id, text.to_string()).await?;
    let txn = db.begin().await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT key, enabled, current_version_number FROM detection_rules \
             WHERE org_id = $1 AND id = $2 FOR UPDATE",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(DetectionError::NotFound)?;
    let current: i32 = row.try_get("", "current_version_number")?;
    if current != expected {
        return Err(DetectionError::VersionConflict { expected, current });
    }
    let enabled = rule.doc.spec.enabled || row.try_get::<bool>("", "enabled")?;
    only_a_person(enabled, may_enable)?;
    if row.try_get::<String>("", "key")? != rule.doc.metadata.name {
        let v = DetectionViolation::new("metadata.name", "immutable");
        return Err(DetectionError::Invalid(vec![v]));
    }
    save(&txn, id, current + 1, text, columns(&rule), prov).await?;
    fits(&txn, org_id, &rule).await?;
    chained_on(&txn, org_id, &rule).await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

/// Turns on, or off, every rule the filters keep: a new version of each. One that cannot be
/// on, such as a template without its values, stays off and is told.
pub async fn switch(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &Provenance,
    filter: Filter,
    on: bool,
    expected: i64,
) -> Result<SwitchedDetectionRules, DetectionError> {
    let filter = Filter {
        enabled: Some(!on),
        ..filter
    };
    let txn = db.begin().await?;
    let sql = format!("{SELECT}{WHERE} ORDER BY lower(r.name), r.id FOR UPDATE OF r");
    let rows = txn.query_all_raw(stmt(&sql, filter.values(org_id))).await?;
    let current = rows.len() as i64;
    if current != expected {
        return Err(DetectionError::Changed { expected, current });
    }
    let rules: Vec<_> = rows.iter().map(row_rule).collect::<Result<_, _>>()?;
    let mut out = SwitchedDetectionRules::default();
    for part in rules.chunks(TURN_RULES) {
        let texts: Vec<_> = part.iter().map(|r| with_enabled(&r.document, on)).collect();
        let work = move || {
            let read = |text: Option<String>| {
                let by_hand = || vec![DetectionViolation::new("spec.enabled", "by_hand")];
                let text = text.ok_or_else(by_hand)?;
                let columns = columns(&Rule::read(&text)?);
                Ok((text, columns))
            };
            texts.into_iter().map(read).collect::<Vec<_>>()
        };
        let read: Vec<Result<_, Vec<DetectionViolation>>> = rule_turn::run(org_id, work)
            .await
            .ok_or(DetectionError::Busy)?;
        for (rule, read) in part.iter().zip(read) {
            match read {
                Ok((text, columns)) => {
                    let id = Uuid::parse_str(&rule.id).map_err(|_| DetectionError::NotFound)?;
                    let next = rule.current_version_number + 1;
                    save(&txn, id, next, &text, columns, prov).await?;
                    out.changed += 1;
                }
                Err(violations) => {
                    out.refused += 1;
                    if out.problems.len() < PROBLEMS_MAX {
                        out.problems.push(DetectionSwitchProblem {
                            key: rule.key.clone(),
                            name: rule.name.clone(),
                            violations,
                        });
                    }
                }
            }
        }
    }
    if on && stream_detection::too_large(&txn, org_id).await? {
        return Err(DetectionError::TooMany);
    }
    txn.commit().await?;
    Ok(out)
}

/// Every server and outpost loads the rules that are on together.
async fn fits(db: &impl ConnectionTrait, org_id: i64, rule: &Rule) -> Result<(), DetectionError> {
    if rule.doc.spec.enabled && stream_detection::too_large(db, org_id).await? {
        return Err(DetectionError::TooMany);
    }
    Ok(())
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), DetectionError> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM detection_rules WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(DetectionError::NotFound),
        _ => Ok(()),
    }
}

fn version_select() -> String {
    format!(
        "SELECT version_number, doc, {}, \
         to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at \
         FROM detection_rule_versions WHERE rule_id = $1",
        crate::services::provenance::COLUMNS
    )
}

fn version_of(r: &QueryResult) -> Result<DetectionRuleVersion, DbErr> {
    Ok(DetectionRuleVersion {
        version_number: r.try_get("", "version_number")?,
        document: r.try_get("", "doc")?,
        provenance: crate::services::provenance::from_row(r)?,
        created_at: r.try_get("", "created_at")?,
    })
}

/// The versions of a rule, the latest first, and their count.
pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<DetectionRuleVersion>), DetectionError> {
    let latest = get(db, org_id, &id.to_string()).await?;
    let sql = format!(
        "{} ORDER BY version_number DESC LIMIT $2 OFFSET $3",
        version_select()
    );
    let rows = db
        .query_all_raw(stmt(&sql, vec![id.into(), limit.into(), offset.into()]))
        .await?;
    let rows = rows.iter().map(version_of).collect::<Result<_, _>>()?;
    // Versions are never deleted alone: the latest number is their count.
    Ok((latest.current_version_number.into(), rows))
}

pub async fn version(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    number: i32,
) -> Result<DetectionRuleVersion, DetectionError> {
    get(db, org_id, &id.to_string()).await?;
    let sql = format!("{} AND version_number = $2", version_select());
    let row = db
        .query_one_raw(stmt(&sql, vec![id.into(), number.into()]))
        .await?
        .ok_or(DetectionError::NotFound)?;
    Ok(version_of(&row)?)
}
