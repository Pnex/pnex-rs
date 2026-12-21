//! What the detection rules of an org watch, technique by technique of ATT&CK
//! (detection-rules.md D1470): the techniques are objects of the pack `detection`, the rules
//! name them in their tags.

use std::collections::{BTreeSet, HashMap};

use pnex_core::detection::{
    attack_technique, CoverageState, CoverageTactic, CoverageTechnique, DetectionCoverage,
    DetectionSource,
};
use pnex_detect::atr::{PRODUCT, SERVICE};
use pnex_detect::Rule;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};
use uuid::Uuid;

use crate::services::detection_rules::DetectionError;
use crate::services::rule_turn;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// A stream the rules run on: what it carries, the fields it never sent, and whether it sent
/// a step in the last 24 hours.
struct Stream {
    source: DetectionSource,
    unseen: Vec<String>,
    live: bool,
}

struct Named {
    enabled: bool,
    techniques: Vec<String>,
    /// Its document, when it is on.
    document: Option<String>,
}

pub async fn coverage(
    db: &DatabaseConnection,
    org_id: i64,
    hide: &crate::services::ontology::redact::Redaction,
) -> Result<DetectionCoverage, DetectionError> {
    let mut tactic_values: Vec<sea_orm::Value> = vec![org_id.into()];
    let of_tactic = hide.readable("o", |v| {
        tactic_values.push(v);
        format!("${}", tactic_values.len())
    });
    let mut values: Vec<sea_orm::Value> = vec![org_id.into()];
    let mut bind = |v| {
        values.push(v);
        format!("${}", values.len())
    };
    let (of_o, of_t) = (hide.readable("o", &mut bind), hide.readable("t", &mut bind));
    let tactics = db
        .query_all_raw(stmt(
            &format!(
                "SELECT o.properties ->> 'attack_id' AS id, o.title FROM objects o \
                 WHERE o.org_id = $1 AND o.type_key = 'attack_tactic' AND o.valid_to IS NULL \
                   AND o.properties ? 'attack_id' {of_tactic} ORDER BY id"
            ),
            tactic_values,
        ))
        .await?
        .iter()
        .map(|r| {
            Ok(CoverageTactic {
                id: r.try_get("", "id")?,
                name: r.try_get("", "title")?,
            })
        })
        .collect::<Result<Vec<_>, DbErr>>()?;
    let mut techniques = Vec::new();
    // Former ids too: a rule may name a technique by the id ATT&CK withdrew.
    let mut index: HashMap<String, usize> = HashMap::new();
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT o.id, o.title, o.properties ->> 'attack_id' AS attack_id, \
               coalesce(o.properties ->> 'replaces', '') AS replaces, \
               coalesce((SELECT array_agg(DISTINCT t.properties ->> 'attack_id') \
                 FROM resource_edges e JOIN objects t ON t.id = e.target_object_id \
                   AND t.valid_to IS NULL AND t.properties ? 'attack_id' {of_t} \
                 WHERE e.org_id = $1 AND e.relation = 'in_tactic' AND e.valid_to IS NULL \
                   AND e.source_object_id = o.id), '{{}}') AS tactics \
             FROM objects o WHERE o.org_id = $1 AND o.type_key = 'attack_technique' \
               AND o.valid_to IS NULL AND o.properties ? 'attack_id' {of_o} \
             ORDER BY attack_id"
            ),
            values.clone(),
        ))
        .await?;
    for r in rows {
        let id: String = r.try_get("", "attack_id")?;
        let replaces: String = r.try_get("", "replaces")?;
        let former_ids: Vec<String> = replaces
            .split(',')
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        for former in &former_ids {
            index.entry(former.clone()).or_insert(techniques.len());
        }
        index.insert(id.to_uppercase(), techniques.len());
        techniques.push(CoverageTechnique {
            id,
            name: r.try_get("", "title")?,
            object_id: r.try_get::<Uuid>("", "id")?.to_string(),
            tactics: r.try_get("", "tactics")?,
            former_ids,
            state: CoverageState::None,
            rules_on: 0,
            rules_off: 0,
        });
    }
    let rules = db
        .query_all_raw(stmt(
            "SELECT r.enabled, r.tags, CASE WHEN r.enabled THEN v.doc END AS doc \
             FROM detection_rules r \
             JOIN detection_rule_versions v \
               ON v.rule_id = r.id AND v.version_number = r.current_version_number \
             WHERE r.org_id = $1 \
               AND EXISTS (SELECT 1 FROM unnest(r.tags) t WHERE starts_with(lower(t), 'attack.t'))",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .map(|r| {
            let tags: Vec<String> = r.try_get("", "tags")?;
            Ok(Named {
                enabled: r.try_get("", "enabled")?,
                techniques: tags
                    .iter()
                    .filter_map(|t| attack_technique(&t.to_lowercase()))
                    .collect(),
                document: r.try_get("", "doc")?,
            })
        })
        .collect::<Result<Vec<_>, DbErr>>()?;
    let streams = db
        .query_all_raw(stmt(
            "SELECT s.detection -> 'source' AS source, s.unseen, \
               coalesce(s.kept_until > now() - interval '24 hours', false) AS live \
             FROM series_subscriptions s \
             LEFT JOIN outposts o ON o.id = s.outpost_id \
             LEFT JOIN connectors c ON c.id = s.connector_id \
             WHERE coalesce(o.org_id, c.org_id) = $1 AND s.detection IS NOT NULL \
               AND (s.outpost_id IS NULL OR (s.announced \
                 AND coalesce((s.spec ->> 'detections')::boolean, false)))",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .map(|r| {
            let source: serde_json::Value = r.try_get("", "source")?;
            let unseen: serde_json::Value = r.try_get("", "unseen")?;
            Ok(Stream {
                source: serde_json::from_value(source).unwrap_or_default(),
                unseen: serde_json::from_value(unseen).unwrap_or_default(),
                live: r.try_get("", "live")?,
            })
        })
        .collect::<Result<Vec<_>, DbErr>>()?;
    // Reading the rules is work for the processors: it takes the org's turn.
    let work = move || {
        let mut unknown = BTreeSet::new();
        for rule in &rules {
            let covered = rule
                .document
                .as_deref()
                .is_some_and(|d| watched(d, &streams));
            for t in &rule.techniques {
                let Some(&i) = index.get(t) else {
                    unknown.insert(t.clone());
                    continue;
                };
                let one = &mut techniques[i];
                let state = match (rule.enabled, covered) {
                    (true, true) => CoverageState::Covered,
                    (true, false) => CoverageState::Blind,
                    (false, _) => CoverageState::Available,
                };
                one.state = one.state.max(state);
                match rule.enabled {
                    true => one.rules_on += 1,
                    false => one.rules_off += 1,
                }
            }
        }
        // Without the techniques, every tag is unknown: the page says to install the pack.
        let unknown = match techniques.is_empty() {
            true => Vec::new(),
            false => unknown.into_iter().collect(),
        };
        DetectionCoverage {
            tactics,
            techniques,
            unknown,
        }
    };
    rule_turn::run(org_id, work)
        .await
        .ok_or(DetectionError::Busy)
}

/// Whether a live stream gives the rule every field it reads.
fn watched(document: &str, streams: &[Stream]) -> bool {
    let Ok(rule) = Rule::read(document) else {
        return false;
    };
    // The agents of the server need no stream (D1477).
    if rule.source() == format!("{PRODUCT} / {SERVICE}") {
        return true;
    }
    streams.iter().any(|s| {
        s.live
            && pnex_detect::stream::may_carry(&s.source, &rule)
            && !rule.fields().iter().any(|f| s.unseen.contains(f))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: { name: r }\n\
        spec:\n  enabled: true\n  rule: |\n    title: r\n    logsource: { product: windows }\n\
        \x20   detection:\n      s: { EventID: 1102 }\n      condition: s\n";

    #[test]
    fn a_rule_is_watched_by_a_live_stream_that_sends_what_it_reads() {
        let agents = RULE.replace("product: windows", "product: pnex, service: agent");
        assert!(watched(&agents, &[]) && !watched(RULE, &[]));
        let stream = |product: &str, unseen: &[&str], live: bool| Stream {
            source: DetectionSource {
                product: Some(product.into()),
                ..Default::default()
            },
            unseen: unseen.iter().map(|s| s.to_string()).collect(),
            live,
        };
        assert!(watched(RULE, &[stream("windows", &[], true)]));
        assert!(!watched(RULE, &[stream("windows", &[], false)]), "silent");
        assert!(
            !watched(RULE, &[stream("windows", &["EventID"], true)]),
            "field missing"
        );
        assert!(
            !watched(RULE, &[stream("linux", &[], true)]),
            "another source"
        );
        assert!(!watched("not a rule", &[stream("windows", &[], true)]));
    }
}
