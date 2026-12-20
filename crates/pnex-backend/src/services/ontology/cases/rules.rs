//! What detection rules found, proposed as a case event (detection-rules.md D1458). One
//! question per entity of a stream: a rule that matches later joins the open question, and a
//! rule a person decided on stays quiet for a day on that entity.

use std::collections::{BTreeMap, HashSet};

use pnex_core::detection::{DetectionCases, DetectionLevel};
use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
use pnex_core::ontology::KIND_EVENT;
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::super::{proposals, schema, OntologyError, Result};
use super::series::{object_of, one_line, open_cases_of, stmt};

pub(super) const DETECTION_RULES: &str = "detection_rules@1";
/// Questions one step may ask: the entities past it share one.
const ENTITIES_MAX: usize = 20;
/// Rules one question names.
const RULES_MAX: usize = 50;
const TITLE_MAX: usize = 200;

/// A rule that matched, and how many events.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FiredRule {
    pub id: String,
    pub title: String,
    pub level: DetectionLevel,
    /// Named wherever the rule matches, as its licence asks.
    pub author: String,
    pub count: i64,
}

/// The rules that matched for one entity in one step.
pub struct FiredOn {
    pub entity: Vec<String>,
    pub rules: Vec<FiredRule>,
}

pub struct FiredStream<'a> {
    pub id: Uuid,
    pub name: &'a str,
    pub environment: &'a str,
    /// Names of the parts of an entity.
    pub by: &'a [String],
    /// Start of the step, in seconds.
    pub at: i64,
    pub cases: &'a DetectionCases,
}

/// The worst first.
fn rank(rules: &mut [FiredRule]) {
    rules.sort_by(|a, b| (b.level, b.count, &a.id).cmp(&(a.level, a.count, &b.id)));
}

/// What is asked, the worst first. What has no entity, and what is past the limit, is one
/// question about the stream.
fn questions(mut fired: Vec<FiredOn>) -> Vec<FiredOn> {
    for f in &mut fired {
        rank(&mut f.rules);
    }
    let worst = |f: &FiredOn| f.rules.first().map(|r| (r.level, r.count));
    fired.sort_by(|a, b| {
        worst(b)
            .cmp(&worst(a))
            .then_with(|| a.entity.cmp(&b.entity))
    });
    let (mut out, mut rest) = (Vec::new(), BTreeMap::<String, FiredRule>::new());
    for f in fired {
        if out.len() < ENTITIES_MAX && f.entity.iter().any(|e| !e.trim().is_empty()) {
            out.push(f);
            continue;
        }
        for r in f.rules {
            match rest.get_mut(&r.id) {
                Some(known) => known.count = known.count.saturating_add(r.count),
                None => drop(rest.insert(r.id.clone(), r)),
            }
        }
    }
    if !rest.is_empty() {
        let mut rules: Vec<FiredRule> = rest.into_values().collect();
        rank(&mut rules);
        out.push(FiredOn {
            entity: Vec::new(),
            rules,
        });
    }
    out
}

pub async fn propose_rules(
    db: &DatabaseConnection,
    org_id: i64,
    stream: &FiredStream<'_>,
    fired: Vec<FiredOn>,
) -> Result<()> {
    for f in questions(fired) {
        ask(db, org_id, stream, f).await?;
    }
    Ok(())
}

async fn ask(
    db: &DatabaseConnection,
    org_id: i64,
    stream: &FiredStream<'_>,
    fired: FiredOn,
) -> Result<()> {
    let cases = stream.cases;
    let part = stream.by.iter().position(|b| *b == cases.by).unwrap_or(0);
    let named = fired.entity.get(part).map(|e| e.trim()).unwrap_or_default();
    let object = if cases.key.is_empty() || named.is_empty() {
        None
    } else {
        let s = schema(db, org_id).await?;
        match object_of(db, org_id, &s, &cases.object_type, &cases.key, named).await {
            Ok(o) => o.map(|o| o.id),
            Err(OntologyError::Db(e)) => return Err(e.into()),
            // Its type or its key left the schema: what was found is told all the same.
            Err(e) => {
                tracing::warn!(org_id, stream = %stream.id, error = ?e, "entity not looked up");
                None
            }
        }
    };
    let subject = digest(&json!([DETECTION_RULES, stream.id, fired.entity]));

    let txn = db.begin().await?;
    // Two steps of a stream may be written at the same moment.
    txn.execute_raw(stmt(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        vec![subject.clone().into()],
    ))
    .await?;
    let asked = txn
        .query_all_raw(stmt(
            "SELECT id, status, applied, vals -> 'payload' -> 'rules' AS rules FROM proposals \
             WHERE org_id = $1 AND kind = 'case_event' AND vals ->> 'subject' = $2 \
               AND (status = 'proposed' OR created_at > now() - interval '1 day')",
            vec![org_id.into(), subject.clone().into()],
        ))
        .await?;
    let mut known = HashSet::new();
    let (mut open, mut events) = (Vec::<Uuid>::new(), Vec::<Uuid>::new());
    for r in &asked {
        let rules: Value = r.try_get("", "rules")?;
        let ids = rules.as_array().into_iter().flatten();
        known.extend(ids.filter_map(|r| r["id"].as_str().map(str::to_string)));
        match r.try_get::<String>("", "status")?.as_str() {
            "proposed" => open.push(r.try_get("", "id")?),
            "accepted" => {
                let event: Option<String> = r.try_get("", "applied")?;
                events.extend(event.and_then(|e| Uuid::parse_str(&e).ok()));
            }
            _ => {}
        }
    }
    let mut rules = fired.rules;
    rules.retain(|r| !known.contains(&r.id));
    rules.truncate(RULES_MAX);
    let Some(first) = rules.first() else {
        return Ok(());
    };
    if !open.is_empty() {
        txn.execute_raw(stmt(
            "UPDATE proposals SET vals = jsonb_set(jsonb_set(vals, '{to_ms}', to_jsonb($2::bigint)), \
               '{payload,rules}', (vals -> 'payload' -> 'rules') || $3) \
             WHERE id = ANY($1) AND status = 'proposed' \
               AND jsonb_array_length(vals -> 'payload' -> 'rules') < $4",
            vec![
                open.into(),
                (stream.at * 1000).into(),
                json!(rules).into(),
                (RULES_MAX as i32).into(),
            ],
        ))
        .await?;
        txn.commit().await?;
        return Ok(());
    }
    let mut into: Vec<Uuid> = Vec::new();
    // The cases of the object, and the one an accepted question went to.
    for about in object.into_iter().chain(events) {
        into.extend(open_cases_of(&txn, org_id, about).await?);
    }
    into.sort();
    into.dedup();
    let targets: Vec<Option<Uuid>> = match into.is_empty() {
        true => vec![None],
        false => into.into_iter().map(Some).collect(),
    };
    // A known object is named by its reference alone (SEC-133).
    let entity: Vec<String> = stream
        .by
        .iter()
        .zip(&fired.entity)
        .filter(|(_, e)| !e.trim().is_empty())
        .map(|(b, e)| format!("{b} {}", one_line(e)))
        .collect();
    let entity = entity.join(", ");
    let mut title = one_line(&first.title);
    if object.is_none() && !entity.is_empty() {
        title = format!("{title}: {entity}");
    }
    let title: String = title.chars().take(TITLE_MAX).collect();
    let mut payload = json!({
        "stream": stream.name, "environment": stream.environment, "rules": rules,
    });
    match object {
        Some(id) => payload["object_id"] = id.to_string().into(),
        None => payload["entity"] = entity.into(),
    }
    let ids: Vec<&str> = rules.iter().map(|r| r.id.as_str()).collect();
    let key = digest(&json!([subject, stream.at, ids]));
    for case in targets {
        let input = ProposalInput {
            kind: Some(ProposalKind::CaseEvent),
            type_key: KIND_EVENT.into(),
            target_id: case.map(|c| c.to_string()),
            title: Some(title.clone()),
            values: json!({
                "key": key,
                "subject": subject,
                "detector": DETECTION_RULES,
                "params": {},
                "members": object.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                "from_ms": stream.at * 1000,
                "new_case": case.is_none(),
                "payload": payload,
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            origin: format!("detector:{DETECTION_RULES}:{}", stream.name),
            ..Default::default()
        };
        proposals::propose(&txn, org_id, &input).await?;
    }
    txn.commit().await?;
    Ok(())
}

fn digest(of: &Value) -> String {
    hex::encode(Sha256::digest(of.to_string()))
}

/// What the event of an accepted question says: the rules, with their authors.
pub(super) fn note(vals: &Map<String, Value>) -> String {
    let payload = vals.get("payload").cloned().unwrap_or_default();
    let rules: Vec<FiredRule> =
        serde_json::from_value(payload["rules"].clone()).unwrap_or_default();
    let mut lines = vec![format!(
        "Detection rules on the stream {} ({})",
        payload["stream"].as_str().unwrap_or_default(),
        payload["environment"].as_str().unwrap_or_default(),
    )];
    lines.extend(rules.iter().map(|r| {
        let by = match r.author.trim() {
            "" => String::new(),
            author => format!(", by {author}"),
        };
        let (title, level) = (&r.title, r.level.as_str());
        format!("{title} ({level}{by}): {} events", r.count)
    }));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str, level: DetectionLevel, count: i64) -> FiredRule {
        FiredRule {
            id: id.into(),
            title: id.into(),
            level,
            author: String::new(),
            count,
        }
    }

    #[test]
    fn a_flood_of_entities_asks_a_few_questions_and_loses_no_rule() {
        use DetectionLevel::{Critical, High};
        let mut fired: Vec<FiredOn> = (0..500)
            .map(|n| FiredOn {
                entity: vec![format!("h{n}")],
                rules: vec![rule("noise", High, 2)],
            })
            .collect();
        fired.push(FiredOn {
            entity: vec!["dc1".into()],
            rules: vec![rule("noise", High, 9), rule("dump", Critical, 1)],
        });
        fired.push(FiredOn {
            entity: vec![String::new()],
            rules: vec![rule("blank", High, 1)],
        });
        let asked = questions(fired);
        assert_eq!(asked.len(), ENTITIES_MAX + 1);
        assert_eq!(
            (asked[0].entity[0].as_str(), asked[0].rules[0].id.as_str()),
            ("dc1", "dump")
        );
        let rest = asked.last().unwrap();
        assert!(rest.entity.is_empty());
        let rest: Vec<_> = rest
            .rules
            .iter()
            .map(|r| (r.id.as_str(), r.count))
            .collect();
        assert_eq!(rest, [("noise", 2 * (500 - 19)), ("blank", 1)]);
    }
}
