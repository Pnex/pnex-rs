//! Exceptions a machine proposes from findings people rejected (detection-rules.md D1466). The
//! server checks the evidence and plays the test cases of the rule; a person decides.

use pnex_core::detection::{
    parse, with_exception, DetectionViolation, ProposeDetectionException,
    ProposedDetectionException, REJECTERS_MIN, REJECTIONS_MAX, REJECTIONS_MIN,
};
use pnex_core::ontology::proposal::{
    ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, ProposalView, REASON_MAX,
};
use pnex_core::provenance::Provenance;
use pnex_core::text_diff;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::services::detection_rules::{get, read, stmt, update, DetectionError};
use crate::services::detection_sources::{AcceptError, DIFF_MAX_BYTES};
use crate::services::ontology::{proposals, Actor, OntologyError};

const DETECTOR: &str = "detection_rules@1";

/// A document whose `spec` is not written line by line takes no exception by a button.
fn by_hand() -> DetectionError {
    DetectionError::Invalid(vec![DetectionViolation::new("spec.exceptions", "by_hand")])
}

/// The findings of a rule people rejected, the newest first: what an exception may cite.
pub async fn rejected(
    db: &DatabaseConnection,
    org_id: i64,
    rule_id: &str,
) -> Result<Vec<Value>, DetectionError> {
    let rule = get(db, org_id, rule_id).await?;
    let rows = db
        .query_all_raw(stmt(
            "SELECT p.id::text AS id, p.title, p.reason, p.decided_by, p.decided_at::text AS at \
             FROM proposals p WHERE p.org_id = $1 AND p.kind = 'case_event' \
               AND p.status = 'rejected' AND p.vals ->> 'detector' = $2 \
               AND EXISTS (SELECT 1 FROM jsonb_array_elements(p.vals -> 'payload' -> 'rules') r \
                 WHERE split_part(r ->> 'id', '@', 1) = $3) \
             ORDER BY p.decided_at DESC NULLS LAST LIMIT $4",
            vec![
                org_id.into(),
                DETECTOR.into(),
                rule.id.into(),
                (REJECTIONS_MAX as i64).into(),
            ],
        ))
        .await?;
    let text =
        |r: &sea_orm::QueryResult, c: &str| r.try_get::<Option<String>>("", c).ok().flatten();
    Ok(rows
        .iter()
        .map(|r| {
            let by: Option<i64> = r.try_get("", "decided_by").ok().flatten();
            json!({ "id": text(r, "id"), "title": text(r, "title"), "reason": text(r, "reason"),
                "decided_by": by, "decided_at": text(r, "at") })
        })
        .collect())
}

/// Files the exception for a person, once its evidence holds and the test cases prove it.
pub async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    origin: &str,
    rule_id: &str,
    ask: ProposeDetectionException,
) -> Result<ProposedDetectionException, DetectionError> {
    let rule = get(db, org_id, rule_id).await?;
    let doc = parse(&rule.document).map_err(DetectionError::Invalid)?;
    let mut ids: Vec<String> = ask.rejected.iter().map(Uuid::to_string).collect();
    ids.sort();
    ids.dedup();
    if ids.len() > REJECTIONS_MAX {
        let code = format!("max_items:{REJECTIONS_MAX}");
        return Err(DetectionError::Invalid(vec![DetectionViolation::new(
            "rejected", code,
        )]));
    }
    // Only findings of this rule that a person rejected with a reason count.
    let row = db
        .query_one_raw(stmt(
            "SELECT count(*) AS found, count(DISTINCT decided_by) AS people FROM proposals p \
             WHERE p.org_id = $1 AND p.id::text = ANY($2) AND p.kind = 'case_event' \
               AND p.status = 'rejected' AND p.decided_by IS NOT NULL \
               AND btrim(coalesce(p.reason, '')) <> '' AND p.vals ->> 'detector' = $3 \
               AND EXISTS (SELECT 1 FROM jsonb_array_elements(p.vals -> 'payload' -> 'rules') r \
                 WHERE split_part(r ->> 'id', '@', 1) = $4)",
            vec![
                org_id.into(),
                ids.clone().into(),
                DETECTOR.into(),
                rule.id.clone().into(),
            ],
        ))
        .await?
        .ok_or(DetectionError::NotFound)?;
    let (found, people): (i64, i64) = (row.try_get("", "found")?, row.try_get("", "people")?);
    let cases = doc.spec.tests.iter().filter(|t| t.matches).count();
    if found < REJECTIONS_MIN as i64 || people < REJECTERS_MIN as i64 || cases == 0 {
        return Err(DetectionError::Unproven {
            found,
            people,
            cases,
        });
    }
    let text = with_exception(&rule.document, &ask.exception).ok_or_else(by_hand)?;
    read(org_id, text.clone()).await?;
    let mut values = Map::new();
    values.insert("rule_id".into(), rule.id.clone().into());
    values.insert("rule".into(), rule.name.clone().into());
    values.insert("exception".into(), json!(ask.exception));
    values.insert("rejected".into(), json!(ids));
    // The comparison is made by paragraph: a document changes line by line.
    let lines = |t: &str| t.replace('\n', "\n\n");
    let diff = json!(text_diff::diff(&lines(&rule.document), &lines(&text)));
    if diff.to_string().len() <= DIFF_MAX_BYTES {
        values.insert("diff".into(), diff);
    }
    let input = ProposalInput {
        kind: Some(ProposalKind::DetectionException),
        type_key: "detection_rule".into(),
        target_id: Some(rule.id.clone()),
        title: Some(rule.name.clone()),
        values,
        origin: origin.chars().take(255).collect(),
        ..Default::default()
    };
    let id = proposals::propose(db, org_id, &input)
        .await
        .map_err(|e| match e {
            OntologyError::Db(e) => DetectionError::Db(e),
            e => DetectionError::Db(sea_orm::DbErr::Custom(e.to_string())),
        })?;
    Ok(ProposedDetectionException {
        proposal_id: id.map(|i| i.to_string()),
    })
}

/// A person adds the exception to the rule as it is now: its test cases play again.
pub async fn accept(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    d: &ProposalDecision,
) -> Result<ProposalView, AcceptError> {
    let p = proposals::get(db, org_id, id).await?;
    match (p.kind, p.status) {
        (ProposalKind::DetectionException, ProposalStatus::Accepted) => return Ok(p),
        (ProposalKind::DetectionException, ProposalStatus::Proposed) => {}
        (ProposalKind::DetectionException, _) => return Err(OntologyError::ProposalDecided.into()),
        _ => return Err(OntologyError::NotFound.into()),
    }
    let user = actor.user_id.ok_or(OntologyError::WriteForbidden)?;
    let target = p
        .values
        .get("rule_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let exception = p.values.get("exception").cloned().unwrap_or_default();
    let exception = serde_json::from_value(exception).map_err(|_| OntologyError::NotFound)?;
    let rule = get(db, org_id, target).await?;
    let text = with_exception(&rule.document, &exception).ok_or_else(by_hand)?;
    let rule_id = Uuid::parse_str(&rule.id).map_err(|_| OntologyError::NotFound)?;
    let by = Provenance::manual(user);
    update(
        db,
        org_id,
        &by,
        rule_id,
        rule.current_version_number,
        &text,
        true,
    )
    .await?;
    let reason = d.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let reason = reason.map(|r| r.chars().take(REASON_MAX).collect());
    Ok(proposals::mark_accepted(db, org_id, actor, id, target, reason).await?)
}
