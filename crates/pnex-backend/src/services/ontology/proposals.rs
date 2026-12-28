//! Proposals (proposals.md D371–D377): what a machine proposes to write,
//! waiting for a human. Producers call [`propose`] (imports, flow nodes,
//! detectors); the inbox lists them; a decision accepts (the write goes
//! through the shared object and link services, provenance
//! `proposal:<id>`) or rejects (the fingerprint is never proposed again).

use pnex_core::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH, FIELD_REQUIRED};
use pnex_core::ontology::api::{LinkInput, ObjectInput};
use pnex_core::ontology::proposal::{
    fingerprint_text, slot, ApprovalStep, ApprovalStepView, ApprovalView, AssigneeKind,
    DecisionKind, ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, ProposalView,
    REASON_MAX,
};
use pnex_core::ontology::schema::Performer;
use pnex_core::ontology::write_back::ValueChange;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement, TransactionTrait,
};
use serde_json::{Map, Value};
use sha2::Digest;
use uuid::Uuid;

use super::{changes, invalid, links, objects, proposal_routing, Actor, OntologyError, Result};

const ORIGIN_MAX: usize = 255;
const VALUES_MAX_BYTES: usize = 64 * 1024;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const COLUMNS: &str = "p.id, p.kind, p.status, p.type_key, p.target_id, p.source_id, \
     p.link_target_id, p.title, p.vals, p.base_version, p.evidence, p.refs, p.origin, \
     p.confidence, p.reason, p.applied, p.decided_at, p.created_at, u.full_name AS decider, \
     CASE split_part(p.origin, ':', 1) \
       WHEN 'flow' THEN (SELECT f.name FROM flows f WHERE f.org_id = p.org_id \
         AND f.id::text = split_part(split_part(p.origin, ':', 2), '@', 1)) \
       WHEN 'agent' THEN (SELECT a.name FROM agents a WHERE a.org_id = p.org_id \
         AND a.id::text = split_part(p.origin, ':', 2)) \
       WHEN 'assistant' THEN (SELECT w.full_name FROM users w JOIN organization_members m ON m.user_id = w.id \
         AND m.org_id = p.org_id WHERE w.id::text = split_part(p.origin, ':', 2)) \
       WHEN 'service' THEN (SELECT s.name FROM iam_service_accounts s WHERE s.org_id = p.org_id \
         AND split_part(p.origin, ':', 2) IN (s.id::text, s.user_id::text)) \
       WHEN 'manual' THEN (SELECT w.full_name FROM users w JOIN organization_members m ON m.user_id = w.id \
         AND m.org_id = p.org_id WHERE w.id::text = split_part(p.origin, ':', 2)) \
     END AS origin_name, \
     p.assignee_kind, p.assignee_ref, p.due_at, p.expires_at, p.escalated_at, p.approval, \
     p.before";

/// Objects a proposal is about: the object or link ends it targets.
async fn refs_of<C: ConnectionTrait>(db: &C, org_id: i64, p: &ProposalInput) -> Result<Vec<Uuid>> {
    let uuid = |o: &Option<String>| o.as_deref().and_then(|s| Uuid::parse_str(s.trim()).ok());
    Ok(match p.kind {
        Some(
            ProposalKind::ObjectUpdate
            | ProposalKind::ObjectErase
            | ProposalKind::OutpostRead
            | ProposalKind::ActionRun,
        ) => uuid(&p.target_id).into_iter().collect(),
        // The case, then the members the detection is about.
        Some(ProposalKind::CaseEvent) => uuid(&p.target_id)
            .into_iter()
            .chain(
                p.values
                    .get("members")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|m| Uuid::parse_str(m.as_str()?).ok()),
            )
            .collect(),
        Some(ProposalKind::ObjectCreate) => uuid(&p.link_target_id).into_iter().collect(),
        Some(ProposalKind::LinkCreate) => [uuid(&p.source_id), uuid(&p.link_target_id)]
            .into_iter()
            .flatten()
            .collect(),
        Some(ProposalKind::LinkUpdate | ProposalKind::LinkClose) => {
            let Some(id) = p.target_id.as_deref().and_then(|s| s.parse::<i64>().ok()) else {
                return Ok(Vec::new());
            };
            db.query_one_raw(stmt(
                "SELECT source_object_id, target_object_id FROM resource_edges \
                 WHERE id = $1 AND org_id = $2",
                vec![id.into(), org_id.into()],
            ))
            .await?
            .map(|r| {
                [
                    r.try_get::<Option<Uuid>>("", "source_object_id")
                        .ok()
                        .flatten(),
                    r.try_get::<Option<Uuid>>("", "target_object_id")
                        .ok()
                        .flatten(),
                ]
                .into_iter()
                .flatten()
                .collect()
            })
            .unwrap_or_default()
        }
        _ => Vec::new(),
    })
}

/// Records a proposal; `None` when the same fingerprint was already
/// proposed (open, accepted or rejected: never proposed twice). A new
/// proposal supersedes the open ones of the same slot. The same values
/// proposed again with evidence, while still open, refresh its evidence
/// and confidence (a model's opinion arriving after the first proposal).
pub async fn propose<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    p: &ProposalInput,
) -> Result<Option<Uuid>> {
    propose_by(db, org_id, p, None, "", &[]).await
}

/// The proposal already filed with the content of `p`, unless it was accepted: what a run
/// that asks for it again waits for, or fails on.
pub(super) async fn filed_before(
    db: &impl ConnectionTrait,
    org_id: i64,
    p: &ProposalInput,
) -> Result<Option<Uuid>> {
    let Some(text) = fingerprint_text(p) else {
        return Ok(None);
    };
    let row = db
        .query_one_raw(stmt(
            // A scenario's draft is never the proposal of a real write (D1448).
            "SELECT id FROM proposals WHERE org_id = $1 AND fingerprint = $2 \
               AND status NOT IN ('accepted', 'draft')",
            vec![org_id.into(), digest(&text).into()],
        ))
        .await?;
    Ok(row.map(|r| r.try_get("", "id")).transpose()?)
}

/// One extra link an `object_create` makes on acceptance, from the new object.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExtraLink {
    pub link_type: String,
    pub target_id: String,
}

/// [`propose`], filed by a person (`author`, who never accepts it) and, for an
/// `object_create`, with extra links made on acceptance (parts-docs.md PD1d).
/// `scope` narrows the slot and the fingerprint (who filed it, about what).
pub async fn propose_by<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    p: &ProposalInput,
    author: Option<i64>,
    scope: &str,
    extra: &[ExtraLink],
) -> Result<Option<Uuid>> {
    let agents = matches!(
        p.kind,
        Some(
            ProposalKind::ToolCall
                | ProposalKind::OutpostRead
                | ProposalKind::ManifestApply
                | ProposalKind::ScenarioMerge
        )
    );
    propose_with(db, org_id, p, author, scope, extra, agents).await
}

/// `agents`: the steps come from a setting of the org, which may name a validator agent. A
/// producer never names its own.
pub(super) async fn propose_with<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    p: &ProposalInput,
    author: Option<i64>,
    scope: &str,
    extra: &[ExtraLink],
    agents: bool,
) -> Result<Option<Uuid>> {
    let Some(kind) = p.kind else {
        return Err(invalid("kind", FIELD_REQUIRED));
    };
    let needs = |f: &'static str, v: &Option<String>| match v.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => Ok(()),
        _ => Err(invalid(f, FIELD_REQUIRED)),
    };
    match kind {
        ProposalKind::ObjectCreate => {
            if p.link_type.is_some() {
                needs("link_target_id", &p.link_target_id)?;
            }
        }
        ProposalKind::ObjectUpdate
        | ProposalKind::LinkUpdate
        | ProposalKind::LinkClose
        | ProposalKind::ObjectErase
        | ProposalKind::DatasetMark
        | ProposalKind::InstructionVersion
        | ProposalKind::DetectionRuleUpdate
        | ProposalKind::DetectionException
        | ProposalKind::ActionRun
        | ProposalKind::ScenarioMerge
        | ProposalKind::MemberAdd
        | ProposalKind::OutpostRead => needs("target_id", &p.target_id)?,
        ProposalKind::VoiceSpan => return Err(invalid("kind", FIELD_INVALID)),
        // Filed by `manifest_launches::file`, with the documents beside.
        ProposalKind::ManifestApply => {}
        // Filed by `type_plan::propose`, once planned.
        ProposalKind::TypeChange => {}
        // Filed by `branches::change`, inside its branch; a flow write by its trial (D1449).
        ProposalKind::BranchChange | ProposalKind::FlowWrite => {
            return Err(invalid("kind", FIELD_INVALID))
        }
        ProposalKind::ToolCall => {
            if p.values
                .get("tool")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                return Err(invalid("values.tool", FIELD_REQUIRED));
            }
        }
        ProposalKind::CaseEvent => {
            // A detection about no open case opens one (live-monitoring.md D1399).
            if p.values.get("new_case") != Some(&Value::Bool(true)) {
                needs("target_id", &p.target_id)?;
            }
            if p.values
                .get("key")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                return Err(invalid("values.key", FIELD_REQUIRED));
            }
        }
        ProposalKind::LinkCreate => {
            needs("source_id", &p.source_id)?;
            needs("link_target_id", &p.link_target_id)?;
        }
    }
    if p.type_key.trim().is_empty() {
        return Err(invalid("type_key", FIELD_REQUIRED));
    }
    if p.origin.trim().is_empty() || p.origin.len() > ORIGIN_MAX {
        return Err(invalid("origin", FIELD_INVALID));
    }
    if p.confidence.is_some_and(|c| !(0.0..=100.0).contains(&c)) {
        return Err(invalid("confidence", FIELD_INVALID));
    }
    proposal_routing::check(db, org_id, &p.routing, agents).await?;
    if Value::Object(p.values.clone()).to_string().len() > VALUES_MAX_BYTES {
        return Err(invalid(
            "values",
            format!("{FIELD_MAX_LENGTH}:{VALUES_MAX_BYTES}"),
        ));
    }
    let Some((slot, fingerprint)) = keys(p, scope) else {
        return Err(invalid("kind", FIELD_INVALID));
    };
    let refs = refs_of(db, org_id, p).await?;
    // Without an assignee, the proposal waits for its first step's approvers.
    let first = p
        .routing
        .approval
        .first()
        .map(|s| &s.who)
        .filter(|w| w.kind != AssigneeKind::Agent);
    let (assignee, escalate) = (
        p.routing.assignee.as_ref().or(first),
        p.routing.escalate_to.as_ref(),
    );
    let id = Uuid::new_v4();
    let inserted = db
        .query_one_raw(stmt(
            "INSERT INTO proposals (id, org_id, kind, type_key, target_id, source_id, \
               link_target_id, title, vals, base_version, evidence, refs, origin, confidence, \
               slot, fingerprint, link_type, author_id, links, assignee_kind, assignee_ref, \
               due_at, expires_at, escalate_kind, escalate_ref, remind_at, approval) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
               $18, $19, $20, $21, now() + make_interval(secs => $22::float8), \
               now() + make_interval(secs => $23::float8), $24, $25, \
               now() + make_interval(secs => $26::float8), $27) \
             ON CONFLICT (org_id, fingerprint) DO NOTHING RETURNING id, due_at",
            vec![
                id.into(),
                org_id.into(),
                kind.as_str().into(),
                p.type_key.trim().into(),
                p.target_id.clone().into(),
                p.source_id.clone().into(),
                p.link_target_id.clone().into(),
                p.title.clone().into(),
                Value::Object(p.values.clone()).into(),
                p.base_version.into(),
                p.evidence.clone().into(),
                refs.into(),
                p.origin.trim().into(),
                p.confidence.into(),
                slot.clone().into(),
                fingerprint.clone().into(),
                p.link_type.clone().into(),
                author.into(),
                (!extra.is_empty())
                    .then(|| serde_json::to_value(extra).unwrap_or_default())
                    .into(),
                assignee.map(|a| a.kind.as_str()).into(),
                assignee.map(|a| a.reference.trim().to_string()).into(),
                p.routing.due_in_s.map(|s| s as f64).into(),
                p.routing.expires_in_s.map(|s| s as f64).into(),
                escalate.map(|a| a.kind.as_str()).into(),
                escalate.map(|a| a.reference.trim().to_string()).into(),
                p.routing.remind_in_s.map(|s| s as f64).into(),
                (!p.routing.approval.is_empty())
                    .then(|| serde_json::to_value(&p.routing.approval).unwrap_or_default())
                    .into(),
            ],
        ))
        .await?;
    let Some(inserted) = inserted else {
        if !p.evidence.is_null() {
            db.execute_raw(stmt(
                "UPDATE proposals SET evidence = $3, confidence = coalesce($4, confidence) \
                 WHERE org_id = $1 AND fingerprint = $2 AND status = 'proposed'",
                vec![
                    org_id.into(),
                    fingerprint.into(),
                    p.evidence.clone().into(),
                    p.confidence.into(),
                ],
            ))
            .await?;
        }
        return Ok(None);
    };
    db.execute_raw(stmt(
        "UPDATE proposals SET status = 'superseded' \
         WHERE org_id = $1 AND slot = $2 AND status = 'proposed' AND id <> $3",
        vec![org_id.into(), slot.into(), id.into()],
    ))
    .await?;
    // The values an update replaces, as the producer saw them: the inbox shows « before
    // → after » even once the object moves on (ontology.md D1069).
    if kind == ProposalKind::ObjectUpdate {
        db.execute_raw(stmt(
            "UPDATE proposals p SET before = ( \
               SELECT coalesce(jsonb_object_agg(k, o.properties -> k), '{}'::jsonb) \
               FROM objects o, jsonb_object_keys(p.vals) k \
               WHERE o.id::text = p.target_id AND o.org_id = p.org_id) \
             WHERE p.id = $1",
            vec![id.into()],
        ))
        .await?;
    }
    if let Some(a) = assignee {
        let due = inserted
            .try_get::<Option<sea_orm::prelude::DateTimeWithTimeZone>>("", "due_at")
            .ok()
            .flatten();
        let title = p.title.clone().unwrap_or_else(|| p.type_key.clone());
        proposal_routing::tell(
            db,
            org_id,
            id,
            "proposal_request",
            a.kind,
            &a.reference,
            &title,
            due,
        )
        .await;
    }
    Ok(Some(id))
}

/// Slot and fingerprint, narrowed by `scope`. A person's proposal competes only with
/// their own about the same object: two people's notes with the same title never
/// replace each other.
fn keys(p: &ProposalInput, scope: &str) -> Option<(String, String)> {
    let (mut slot, mut text) = (slot(p)?, fingerprint_text(p)?);
    slot.push_str(scope);
    text.push_str(scope);
    Some((slot, digest(&text)))
}

/// A person files a proposal (parts-docs.md PD1d). Filing it again (an offline queue
/// sending twice) answers the proposal already filed.
pub async fn file(
    db: &DatabaseConnection,
    org_id: i64,
    author: i64,
    p: &ProposalInput,
    extra: &[ExtraLink],
) -> Result<ProposalView> {
    let scope = format!(
        "|author:{author}|{}",
        p.link_target_id.as_deref().unwrap_or_default()
    );
    if let Some(id) = propose_by(db, org_id, p, Some(author), &scope, extra).await? {
        return get(db, org_id, id).await;
    }
    let (_, fingerprint) = keys(p, &scope).ok_or_else(|| invalid("kind", FIELD_INVALID))?;
    let id = db
        .query_one_raw(stmt(
            "SELECT id FROM proposals WHERE org_id = $1 AND fingerprint = $2",
            vec![org_id.into(), fingerprint.into()],
        ))
        .await?
        .and_then(|r| r.try_get::<Uuid>("", "id").ok())
        .ok_or(OntologyError::NotFound)?;
    get(db, org_id, id).await
}

fn digest(text: &str) -> String {
    hex::encode(sha2::Sha256::digest(text.as_bytes()))
}

/// The machine that filed a proposal, from its origin. Any other origin is no performer:
/// a transition that names one then waits for a person.
fn machine_of(origin: &str) -> Option<Performer> {
    match origin.split_once(':')?.0 {
        "flow" => Some(Performer::Flow),
        "agent" | "assistant" => Some(Performer::Agent),
        _ => None,
    }
}

/// Proposes, then accepts under the org's rule `rule` (D377): no user
/// decides, the rule is the reason. A proposal already open with the same
/// values is the one accepted; one decided before keeps its decision. A
/// refused write (cardinality, validation) leaves it open for a human.
pub async fn propose_accepted(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    p: &ProposalInput,
    rule: &str,
) -> Result<Option<Uuid>> {
    let id = match propose(db, org_id, p).await? {
        Some(id) => id,
        None => {
            let Some(text) = fingerprint_text(p) else {
                return Ok(None);
            };
            let open = db
                .query_one_raw(stmt(
                    "SELECT id FROM proposals \
                     WHERE org_id = $1 AND fingerprint = $2 AND status = 'proposed'",
                    vec![org_id.into(), digest(&text).into()],
                ))
                .await?
                .and_then(|r| r.try_get::<Uuid>("", "id").ok());
            match open {
                Some(id) => id,
                None => return Ok(None),
            }
        }
    };
    let system = Actor {
        user_id: None,
        ..actor.clone()
    };
    let accept = ProposalDecision {
        seen: None,
        decision: DecisionKind::Accept,
        reason: Some(rule.to_string()),
        values: None,
    };
    if let Err(e) = decide(db, org_id, &system, id, &accept).await {
        tracing::warn!(error = %e, %id, "proposal auto-accept refused, left for a human");
    }
    Ok(Some(id))
}

/// What the inbox reads: the proposals, and the voices recognized on media
/// (P3, read only: decided on the media review, where they are heard).
// The actions of a scenario are read on the scenario, never in the inbox (D1448). The
// changes of a branch reach it once the branch is submitted (D1449).
const INBOX: &str = "(SELECT id, org_id, kind, status, type_key, target_id, source_id, \
       link_target_id, title, vals, base_version, evidence, refs, origin, confidence, reason, \
       applied, decided_by, decided_at, created_at, assignee_kind, assignee_ref, due_at, \
       expires_at, escalated_at, approval, before FROM proposals \
       WHERE scenario_id IS NULL AND status <> 'draft' \
     UNION ALL \
     SELECT s.id, s.org_id, 'voice_span', \
       CASE s.status WHEN 'confirmed' THEN 'accepted' ELSE s.status END, 'person', \
       s.media_asset_id::text, NULL, NULL, m.name, \
       jsonb_build_object('media_asset_id', s.media_asset_id, 'start_ms', s.start_ms, \
         'end_ms', s.end_ms), NULL, 'null'::jsonb, \
       array_remove(ARRAY[s.object_id, m.object_id], NULL), 'voice', \
       (s.confidence * 100)::float8, NULL, NULL, NULL, NULL, s.created_at, NULL, NULL, \
       NULL::timestamptz, NULL::timestamptz, NULL::timestamptz, NULL::jsonb, NULL::jsonb \
     FROM speech_attributions s JOIN media_assets m ON m.id = s.media_asset_id \
     WHERE s.origin = 'voice')";

/// Inbox filter.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub status: Option<ProposalStatus>,
    /// Origin prefix (`import:`, `flow:12@`).
    pub origin: Option<String>,
    /// Proposals about this object.
    pub object: Option<Uuid>,
    /// Only these kinds; empty for all.
    pub kinds: Vec<ProposalKind>,
    /// Only those addressed to the caller (D1063).
    pub assigned: Option<Assigned>,
}

/// The caller, for the "mine" filters of the inbox.
#[derive(Debug, Clone)]
pub struct Assigned {
    pub user_id: i64,
    /// Keys of the roles the caller holds.
    pub roles: Vec<String>,
    /// With the caller's teams and roles, not only the caller.
    pub teams: bool,
}

async fn views<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    rows: Vec<QueryResult>,
) -> Result<Vec<ProposalView>> {
    let all_refs: Vec<Uuid> = rows
        .iter()
        .flat_map(|r| r.try_get::<Vec<Uuid>>("", "refs").unwrap_or_default())
        .collect();
    let objs = links::refs(db, org_id, all_refs).await?;
    let text = |r: &QueryResult, c: &str| r.try_get::<Option<String>>("", c).ok().flatten();
    let steps_of = |r: &QueryResult| -> Vec<ApprovalStep> {
        r.try_get::<Option<Value>>("", "approval")
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    };
    let mut assignees: Vec<_> = rows
        .iter()
        .filter_map(|r| {
            let kind = AssigneeKind::parse(&text(r, "assignee_kind")?)?;
            Some((kind, text(r, "assignee_ref")?))
        })
        .collect();
    assignees.extend(
        rows.iter()
            .flat_map(steps_of)
            .map(|s| (s.who.kind, s.who.reference)),
    );
    let names = proposal_routing::names(db, org_id, &assignees).await?;
    let ids: Vec<Uuid> = rows
        .iter()
        .filter(|r| !steps_of(r).is_empty())
        .filter_map(|r| r.try_get("", "id").ok())
        .collect();
    let given = approvals_of(db, &ids).await?;
    let all_ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| r.try_get("", "id").ok())
        .collect();
    let written = super::write_back::of(db, &all_ids).await?;
    // Where an open creation or update will be written once accepted (D1069).
    let maps = super::write_back::mappings(db, org_id).await?;
    let mut writes_to: std::collections::HashMap<Uuid, Vec<String>> = Default::default();
    for r in &rows {
        let kind = text(r, "kind").and_then(|k| ProposalKind::parse(&k));
        let open = text(r, "status").as_deref() == Some("proposed");
        let (Some(kind @ (ProposalKind::ObjectCreate | ProposalKind::ObjectUpdate)), true, false) =
            (kind, open, maps.is_empty())
        else {
            continue;
        };
        let (Ok(id), Some(type_key)) = (r.try_get::<Uuid>("", "id"), text(r, "type_key")) else {
            continue;
        };
        let target = text(r, "target_id")
            .filter(|_| kind == ProposalKind::ObjectUpdate)
            .and_then(|t| Uuid::parse_str(&t).ok());
        let known = super::write_back::systems_of(db, org_id, target).await?;
        let values = r
            .try_get::<Value>("", "vals")
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let to = super::write_back::targets(&maps, &type_key, &known, &values);
        writes_to.insert(id, to.into_iter().map(|(_, s)| s).collect());
    }
    Ok(rows
        .iter()
        .filter_map(|r| {
            let refs: Vec<Uuid> = r.try_get("", "refs").unwrap_or_default();
            let at = |c: &str| {
                r.try_get::<Option<sea_orm::prelude::DateTimeWithTimeZone>>("", c)
                    .ok()
                    .flatten()
                    .map(|t| t.to_rfc3339())
            };
            Some(ProposalView {
                id: r.try_get::<Uuid>("", "id").ok()?.to_string(),
                kind: ProposalKind::parse(&text(r, "kind")?)?,
                status: ProposalStatus::parse(&text(r, "status")?)?,
                type_key: text(r, "type_key")?,
                refs: refs
                    .iter()
                    .filter_map(|id| objs.get(id).map(links::object_ref))
                    .collect(),
                title: text(r, "title"),
                values: r
                    .try_get::<Value>("", "vals")
                    .ok()?
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                evidence: r.try_get("", "evidence").unwrap_or(Value::Null),
                origin: text(r, "origin")?,
                origin_name: text(r, "origin_name"),
                confidence: r.try_get::<Option<f64>>("", "confidence").ok().flatten(),
                decided_by: text(r, "decider"),
                decided_at: at("decided_at"),
                reason: text(r, "reason"),
                applied: text(r, "applied"),
                created_at: at("created_at")?,
                assignee: proposal_routing::view(
                    text(r, "assignee_kind"),
                    text(r, "assignee_ref"),
                    &names,
                ),
                due_at: at("due_at"),
                expires_at: at("expires_at"),
                escalated: at("escalated_at").is_some(),
                approval: steps_of(r)
                    .into_iter()
                    .filter_map(|s| {
                        Some(ApprovalStepView {
                            who: proposal_routing::view(
                                Some(s.who.kind.as_str().into()),
                                Some(s.who.reference),
                                &names,
                            )?,
                            count: s.count,
                        })
                    })
                    .collect(),
                approvals: r
                    .try_get::<Uuid>("", "id")
                    .ok()
                    .and_then(|id| given.get(&id).cloned())
                    .unwrap_or_default(),
                changes: changes_of(r),
                writes_to: r
                    .try_get::<Uuid>("", "id")
                    .ok()
                    .and_then(|id| writes_to.remove(&id))
                    .unwrap_or_default(),
                write_backs: r
                    .try_get::<Uuid>("", "id")
                    .ok()
                    .and_then(|id| written.get(&id).cloned())
                    .unwrap_or_default(),
            })
        })
        .collect())
}

/// Each value an object creation or update sets, with the value it replaces: `null` for a
/// creation, an unset value, or a proposal filed before its values were kept.
fn changes_of(r: &QueryResult) -> Vec<ValueChange> {
    let kind = r
        .try_get::<String>("", "kind")
        .ok()
        .and_then(|k| ProposalKind::parse(&k));
    if !matches!(
        kind,
        Some(ProposalKind::ObjectCreate | ProposalKind::ObjectUpdate)
    ) {
        return Vec::new();
    }
    let before = r
        .try_get::<Option<Value>>("", "before")
        .ok()
        .flatten()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    r.try_get::<Value>("", "vals")
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
        .into_iter()
        .map(|(key, after)| ValueChange {
            before: before.get(&key).cloned().unwrap_or(Value::Null),
            key,
            after,
        })
        .collect()
}

/// Approvals given on each proposal, oldest first, with the approver's name (D1064).
async fn approvals_of<C: ConnectionTrait>(
    db: &C,
    ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, Vec<ApprovalView>>> {
    let mut out: std::collections::HashMap<Uuid, Vec<ApprovalView>> = Default::default();
    if ids.is_empty() {
        return Ok(out);
    }
    let rows = db
        .query_all_raw(stmt(
            "SELECT a.proposal_id, a.step, a.reason, a.created_at, \
               coalesce(u.full_name, g.name, '') AS by \
             FROM proposal_approvals a LEFT JOIN users u ON u.id = a.user_id \
             LEFT JOIN agents g ON g.id = a.agent_id \
             WHERE a.proposal_id = ANY($1) ORDER BY a.created_at, a.id",
            vec![ids.to_vec().into()],
        ))
        .await?;
    for r in rows {
        let (Ok(id), Ok(step), Ok(at)) = (
            r.try_get::<Uuid>("", "proposal_id"),
            r.try_get::<i32>("", "step"),
            r.try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", "created_at"),
        ) else {
            continue;
        };
        out.entry(id).or_default().push(ApprovalView {
            step: step.max(0) as u32,
            by: r.try_get("", "by").unwrap_or_default(),
            reason: r.try_get::<Option<String>>("", "reason").ok().flatten(),
            at: at.to_rfc3339(),
        });
    }
    Ok(out)
}

/// One page of the inbox, newest first, and the count.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    f: &Filter,
    limit: u64,
    offset: u64,
) -> Result<(i64, Vec<ProposalView>)> {
    let status = f.status.unwrap_or_default().as_str();
    let origin = f
        .origin
        .as_deref()
        .map(|o| format!("{}%", pnex_core::fold::escape_like(o)));
    let filter = "p.org_id = $1 AND p.status = $2 \
         AND ($3::text IS NULL OR p.origin LIKE $3) \
         AND ($4::uuid IS NULL OR $4 = ANY(p.refs)) \
         AND (cardinality($5::text[]) = 0 OR p.kind = ANY($5)) \
         AND ($6::bigint IS NULL \
           OR (p.assignee_kind = 'user' AND p.assignee_ref = $6::text) \
           OR ($7 AND ((p.assignee_kind = 'team' AND p.assignee_ref IN \
                 (SELECT team_id::text FROM iam_team_members WHERE user_id = $6)) \
               OR (p.assignee_kind = 'role' AND p.assignee_ref = ANY($8::text[])))))";
    let args = |extra: Vec<sea_orm::Value>| {
        let mut v: Vec<sea_orm::Value> = vec![
            org_id.into(),
            status.into(),
            origin.clone().into(),
            f.object.into(),
            f.kinds
                .iter()
                .map(|k| k.as_str().to_string())
                .collect::<Vec<_>>()
                .into(),
            f.assigned.as_ref().map(|a| a.user_id).into(),
            f.assigned.as_ref().is_some_and(|a| a.teams).into(),
            f.assigned
                .as_ref()
                .map(|a| a.roles.clone())
                .unwrap_or_default()
                .into(),
        ];
        v.extend(extra);
        v
    };
    let count = db
        .query_one_raw(stmt(
            &format!("SELECT count(*)::bigint AS n FROM {INBOX} p WHERE {filter}"),
            args(vec![]),
        ))
        .await?
        .and_then(|r| r.try_get::<i64>("", "n").ok())
        .unwrap_or(0);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {COLUMNS} FROM {INBOX} p LEFT JOIN users u ON u.id = p.decided_by \
                 WHERE {filter} ORDER BY p.created_at DESC, p.id LIMIT $9 OFFSET $10"
            ),
            args(vec![(limit as i64).into(), (offset as i64).into()]),
        ))
        .await?;
    Ok((count, views(db, org_id, rows).await?))
}

pub async fn get<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<ProposalView> {
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {COLUMNS} FROM proposals p LEFT JOIN users u ON u.id = p.decided_by \
                 WHERE p.id = $1 AND p.org_id = $2"
            ),
            vec![id.into(), org_id.into()],
        ))
        .await?;
    views(db, org_id, rows)
        .await?
        .pop()
        .ok_or(OntologyError::NotFound)
}

/// Writes what an accepted proposal says, through the shared services.
async fn apply<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    p: &ProposalView,
    raw: &QueryResult,
    values: &Map<String, Value>,
) -> Result<String> {
    let text = |c: &str| raw.try_get::<Option<String>>("", c).ok().flatten();
    let link_id = || {
        text("target_id")
            .and_then(|t| t.parse::<i64>().ok())
            .ok_or_else(|| invalid("target_id", FIELD_INVALID))
    };
    Ok(match p.kind {
        ProposalKind::ObjectCreate => {
            let input = ObjectInput {
                type_key: p.type_key.clone(),
                title: p.title.clone().unwrap_or_default(),
                properties: values.clone(),
                expected_version: None,
            };
            let id = objects::create(db, org_id, actor, &input).await?.id;
            // The link the source asserts comes with the object (D843).
            if let (Some(link_type), Some(to)) = (text("link_type"), text("link_target_id")) {
                let link = LinkInput {
                    link_type,
                    source_id: id.clone(),
                    target_id: to,
                    ..Default::default()
                };
                links::create(db, org_id, actor, &link).await?;
            }
            let extra: Vec<ExtraLink> = raw
                .try_get::<Option<Value>>("", "links")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            for l in extra {
                let link = LinkInput {
                    link_type: l.link_type,
                    source_id: id.clone(),
                    target_id: l.target_id,
                    ..Default::default()
                };
                links::create(db, org_id, actor, &link).await?;
            }
            id
        }
        ProposalKind::ObjectUpdate => {
            let id = text("target_id")
                .and_then(|t| Uuid::parse_str(&t).ok())
                .ok_or_else(|| invalid("target_id", FIELD_INVALID))?;
            let row = objects::find(db, org_id, id).await?;
            let mut props = row.properties.as_object().cloned().unwrap_or_default();
            props.extend(values.clone());
            let input = ObjectInput {
                type_key: row.type_key.clone(),
                title: p.title.clone().unwrap_or(row.title.clone()),
                properties: props,
                // The object moved since it was read: refused (409).
                expected_version: raw
                    .try_get::<Option<i32>>("", "base_version")
                    .ok()
                    .flatten(),
            };
            objects::update_in(db, org_id, actor, id, &input)
                .await?
                .0
                .id
        }
        ProposalKind::LinkCreate => {
            let input = LinkInput {
                link_type: p.type_key.clone(),
                source_id: text("source_id").unwrap_or_default(),
                target_id: text("link_target_id").unwrap_or_default(),
                attributes: values.clone(),
                ..Default::default()
            };
            links::create(db, org_id, actor, &input)
                .await?
                .id
                .to_string()
        }
        ProposalKind::LinkUpdate => {
            let id = link_id()?;
            let current = db
                .query_one_raw(stmt(
                    "SELECT attributes FROM resource_edges WHERE id = $1 AND org_id = $2",
                    vec![id.into(), org_id.into()],
                ))
                .await?
                .and_then(|r| r.try_get::<Value>("", "attributes").ok())
                .ok_or(OntologyError::NotFound)?;
            let mut attrs = current.as_object().cloned().unwrap_or_default();
            attrs.extend(values.clone());
            links::update(db, org_id, actor, id, &attrs)
                .await?
                .id
                .to_string()
        }
        ProposalKind::LinkClose => links::close(db, org_id, actor, link_id()?, None)
            .await?
            .id
            .to_string(),
        // Decided by `erase::decide` with a human (D445): an org rule
        // accepting it lands here and leaves it to validate.
        // A tool call runs through `internal_agents::accept_tool_call`, with the rights of
        // the person deciding: an org rule accepting it lands here and leaves it to them.
        // A marking (governance.md D804) is set through `governance::accept_dataset_mark`,
        // by a person with `governance:write`.
        ProposalKind::VoiceSpan
        | ProposalKind::ObjectErase
        | ProposalKind::ToolCall
        | ProposalKind::DatasetMark
        // A draft of a skill is activated through `ai_instructions::decide_proposal` (D1138).
        | ProposalKind::InstructionVersion
        // A read is queued through `outposts::accept` (it-operations.md D1336).
        | ProposalKind::OutpostRead
        // A text of a detection rule is taken through `detection_sources::accept` (D1471).
        | ProposalKind::DetectionRuleUpdate
        // An exception of a machine is added through `detection_exceptions::accept` (D1466).
        | ProposalKind::DetectionException
        // An action runs through `actions::accept`, by a person (D1438).
        | ProposalKind::ActionRun
        // A scenario merges through `scenarios::accept`, by a person or its validator (D1448).
        | ProposalKind::ScenarioMerge
        // A type changes through `type_plan::accept`, by a person (D1510).
        | ProposalKind::TypeChange
        // A change of a branch is approved through `branches::approve` (D1449).
        | ProposalKind::BranchChange
        // A write of a flow trial is replayed by the merge of its scenario (D1449).
        | ProposalKind::FlowWrite
        // Manifests are applied through `manifest_launches::accept` (api.md D1355).
        | ProposalKind::ManifestApply
        // A person the directory adds joins through `directory::decide` (iam.md D1575).
        | ProposalKind::MemberAdd => return Err(invalid("kind", FIELD_INVALID)),
        ProposalKind::CaseEvent => {
            // The detection stays as proposed; only its title is chosen.
            let title = values
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .or_else(|| p.title.clone())
                .unwrap_or_else(|| p.type_key.clone());
            let (case_id, vals) = match text("target_id") {
                Some(t) => (
                    Uuid::parse_str(&t).map_err(|_| invalid("target_id", FIELD_INVALID))?,
                    p.values.clone(),
                ),
                None => super::cases::series::new_case(db, org_id, actor, &p.values, &title).await?,
            };
            super::cases::detect::event_of(db, org_id, actor, case_id, &vals, &title)
                .await?
                .to_string()
        }
    })
}

/// The first unknown key of a filed proposal: its object type (`type_key`) or one of
/// its link types (`link_type`); `None` when the org has them all.
pub async fn types_known<'a>(
    db: &DatabaseConnection,
    org_id: i64,
    type_key: &str,
    link_types: impl Iterator<Item = &'a String>,
) -> Result<Option<&'static str>> {
    let exists =
        |sql: &str, key: &str| db.query_one_raw(stmt(sql, vec![org_id.into(), key.into()]));
    if exists(
        "SELECT 1 FROM object_types WHERE org_id = $1 AND key = $2",
        type_key,
    )
    .await?
    .is_none()
    {
        return Ok(Some("type_key"));
    }
    for l in link_types {
        if exists(
            "SELECT 1 FROM link_types WHERE org_id = $1 AND key = $2 LIMIT 1",
            l,
        )
        .await?
        .is_none()
        {
            return Ok(Some("link_type"));
        }
    }
    Ok(None)
}

/// The `<pack>:validate` permission, when the registry declares one for the pack.
pub fn validate_permission(pack: &str) -> Option<&'static str> {
    pnex_api_contract::iam::PERMISSIONS
        .iter()
        .map(|(p, _)| *p)
        .find(|p| p.strip_suffix(":validate") == Some(pack))
}

/// Pack of the object type or link type a proposal is about, if a pack installed it.
pub async fn pack_of(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<Option<String>> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT coalesce( \
               (SELECT t.pack_key FROM object_types t WHERE t.org_id = p.org_id AND t.key = p.type_key), \
               (SELECT l.pack_key FROM link_types l WHERE l.org_id = p.org_id AND l.key = p.type_key \
                ORDER BY l.version DESC LIMIT 1)) AS pack_key \
             FROM proposals p WHERE p.id = $1 AND p.org_id = $2",
            vec![id.into(), org_id.into()],
        ))
        .await?
        .and_then(|r| r.try_get::<Option<String>>("", "pack_key").ok().flatten()))
}

/// Accepts an open proposal in the transaction of its write, `correction` kept beside what
/// was proposed; refused when decided or superseded meanwhile.
pub(super) async fn accept_open<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    applied: &str,
    reason: Option<String>,
    correction: Option<Value>,
) -> Result<()> {
    let done = db
        .execute_raw(stmt(
            "UPDATE proposals SET status = 'accepted', applied = $1, reason = $2, \
               decided_by = $3, decided_at = now(), correction = $6 \
             WHERE id = $4 AND org_id = $5 AND status = 'proposed'",
            vec![
                applied.into(),
                reason.into(),
                actor.user_id.into(),
                id.into(),
                org_id.into(),
                correction.into(),
            ],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(OntologyError::ProposalDecided),
        _ => Ok(()),
    }
}

/// Erases what the proposals keep of the object `id` (SEC-127): those about it, the one
/// that created it, and those whose values or evidence hold one of its `contacts`. An
/// update keeps the properties of `kept`; an open proposal without its values cannot be
/// accepted, so it closes. An erasure proposal holds only ids and stays open: accepting it
/// is what runs this. The fingerprint, a digest, stays: a machine never proposes it again.
// shortcut: an agent's tool call still open keeps its arguments, the run resumes on them;
// close it with its run if such calls come to wait for months.
pub(super) async fn forget(
    db: &impl ConnectionTrait,
    org_id: i64,
    id: Uuid,
    kept: &[String],
    title_personal: bool,
    contacts: Vec<String>,
) -> Result<()> {
    let clean = |column: &str| {
        format!(
            "CASE WHEN {column} IS NULL OR kind = 'object_erase' THEN {column} \
               WHEN (kind = 'object_update' AND target_id = $2::text) OR applied = $2::text \
                 THEN COALESCE((SELECT jsonb_object_agg(e.key, e.value) \
                   FROM jsonb_each({column}) e WHERE e.key = ANY($3::text[])), '{{}}'::jsonb) \
               WHEN kind = 'case_event' THEN jsonb_strip_nulls(jsonb_build_object( \
                 'detector', {column} -> 'detector', 'key', {column} -> 'key', \
                 'payload', jsonb_build_object('rules', {column} -> 'payload' -> 'rules'))) \
               WHEN kind = 'tool_call' THEN jsonb_strip_nulls(jsonb_build_object( \
                 'tool', {column} -> 'tool', 'run_id', {column} -> 'run_id')) \
               ELSE '{{}}'::jsonb END"
        )
    };
    let sql = format!(
        "UPDATE proposals SET vals = {}, correction = {}, before = {}, \
           evidence = 'null'::jsonb, title = CASE WHEN $4 THEN NULL ELSE title END, \
           slot = CASE WHEN kind = 'object_erase' THEN slot ELSE id::text END, \
           status = CASE WHEN status = 'proposed' AND kind <> 'object_erase' \
             THEN 'superseded' ELSE status END \
         WHERE org_id = $1 AND (refs @> ARRAY[$2::uuid] OR applied = $2::text \
           OR ((kind = 'object_create' OR (kind = 'tool_call' AND status <> 'proposed')) \
             AND EXISTS (SELECT 1 FROM unnest($5::text[]) v WHERE v <> '' AND strpos(lower(vals::text \
               || coalesce(correction::text, '') || evidence::text), lower(v)) > 0)))",
        clean("vals"),
        clean("correction"),
        clean("before"),
    );
    db.execute_raw(stmt(
        &sql,
        vec![
            org_id.into(),
            id.into(),
            kept.to_vec().into(),
            title_personal.into(),
            contacts.into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Marks an open proposal accepted once its write was made elsewhere
/// (`erase::decide`); refused when decided or superseded meanwhile.
pub async fn mark_accepted<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    applied: &str,
    reason: Option<String>,
) -> Result<ProposalView> {
    let done = db
        .execute_raw(stmt(
            "UPDATE proposals SET status = 'accepted', applied = $1, reason = $2, \
               decided_by = $3, decided_at = now() \
             WHERE id = $4 AND org_id = $5 AND status = 'proposed'",
            vec![
                applied.into(),
                reason.into(),
                actor.user_id.into(),
                id.into(),
                org_id.into(),
            ],
        ))
        .await?;
    let view = get(db, org_id, id).await?;
    if done.rows_affected() == 0 && view.status != ProposalStatus::Accepted {
        return Err(OntologyError::ProposalDecided);
    }
    Ok(view)
}

/// Accepts or rejects. Idempotent for the same decision; the other one on a
/// decided proposal is refused (`proposal-decided`), as is a superseded one.
pub async fn decide(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    d: &ProposalDecision,
) -> Result<ProposalView> {
    let reason: Option<String> = d
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(|r| r.chars().take(REASON_MAX).collect());
    changes::deferred(async {
        let txn = db.begin().await?;
        let raw = txn
            .query_one_raw(stmt(
                "SELECT target_id, source_id, link_target_id, link_type, base_version, status, \
                   author_id, author_may_accept, links \
                 FROM proposals WHERE id = $1 AND org_id = $2 FOR UPDATE",
                vec![id.into(), org_id.into()],
            ))
            .await?
            .ok_or(OntologyError::NotFound)?;
        let p = get(&txn, org_id, id).await?;
        let wanted = match d.decision {
            DecisionKind::Accept => ProposalStatus::Accepted,
            DecisionKind::Reject => ProposalStatus::Rejected,
        };
        if p.status == wanted {
            txn.commit().await?;
            return Ok(p);
        }
        if p.status != ProposalStatus::Proposed {
            return Err(OntologyError::ProposalDecided);
        }
        let author = raw.try_get::<Option<i64>>("", "author_id").ok().flatten();
        let may = p.approval.is_empty() && raw.try_get("", "author_may_accept").unwrap_or(false);
        if d.decision == DecisionKind::Accept && author.is_some() && author == actor.user_id && !may
        {
            return Err(OntologyError::ProposalOwn);
        }
        match d.decision {
            DecisionKind::Accept => {
                // Approvers approve what was proposed (D1064).
                if d.values.is_some() && !p.approval.is_empty() {
                    return Err(invalid("values", FIELD_INVALID));
                }
                // Only a person gives an approval.
                let person = actor
                    .user_id
                    .filter(|_| actor.performer == Some(Performer::Human));
                super::approvals::complete(&txn, org_id, person, id, reason.clone()).await?;
                let values = d.values.clone().unwrap_or_else(|| p.values.clone());
                // The person who accepts a proposal reviews it (D1066).
                // shortcut: no AI mark, the proposal does not keep whether an LLM wrote it.
                let by = Actor {
                    source_ref: format!("proposal:{id}"),
                    ai: super::AiMark {
                        approved_by: actor
                            .user_id
                            .filter(|_| actor.performer != Some(Performer::Agent)),
                        ..Default::default()
                    },
                    // Its approvers approved the transition it makes (D1062, D1064).
                    transitions: match p.approval.is_empty() {
                        true => actor.transitions.clone(),
                        false => super::TransitionRights::Approved(
                            p.approval.iter().map(step_of).collect(),
                            Box::new(actor.transitions.clone()),
                        ),
                    },
                    // A person decides for anyone; a machine never does more than who asked,
                    // and answers for the values it corrected.
                    performer: match actor.performer {
                        Some(Performer::Human) => actor.performer,
                        _ if d.values.is_some() => actor.performer,
                        _ => machine_of(&p.origin),
                    },
                    ..actor.clone()
                };
                let applied = match apply(&txn, org_id, &by, &p, &raw, &values).await {
                    // The change it makes asks for approvals: it waits for them.
                    Err(OntologyError::TransitionNeedsApproval { routing }) => {
                        drop(txn);
                        return wait_for(db, org_id, id, &routing).await;
                    }
                    r => r?,
                };
                // What PneX writes to an outside tool follows from this acceptance, and
                // commits with it (D1069).
                if matches!(
                    p.kind,
                    ProposalKind::ObjectCreate | ProposalKind::ObjectUpdate
                ) {
                    if let Ok(object) = Uuid::parse_str(&applied) {
                        super::write_back::enqueue(&txn, org_id, id, &p.type_key, object, &values)
                            .await?;
                    }
                }
                let correction = d.values.clone().map(Value::Object);
                txn.execute_raw(stmt(
                    "UPDATE proposals SET status = 'accepted', applied = $1, correction = $2, \
                       reason = $3, decided_by = $4, decided_at = now() WHERE id = $5",
                    vec![
                        applied.into(),
                        correction.into(),
                        reason.into(),
                        actor.user_id.into(),
                        id.into(),
                    ],
                ))
                .await?;
            }
            DecisionKind::Reject => {
                txn.execute_raw(stmt(
                    "UPDATE proposals SET status = 'rejected', reason = $1, decided_by = $2, \
                       decided_at = now() WHERE id = $3",
                    vec![reason.into(), actor.user_id.into(), id.into()],
                ))
                .await?;
            }
        }
        let view = get(&txn, org_id, id).await?;
        decided_changes(&txn, org_id, actor, &view, wanted).await?;
        txn.commit().await?;
        changes::flush();
        Ok(view)
    })
    .await
}

fn step_of(
    s: &pnex_core::ontology::proposal::ApprovalStepView,
) -> pnex_core::ontology::proposal::ApprovalStep {
    pnex_core::ontology::proposal::ApprovalStep {
        who: pnex_core::ontology::proposal::Assignee {
            kind: s.who.kind,
            reference: s.who.reference.clone(),
        },
        count: s.count,
    }
}

/// Gives an open proposal the approval steps of the transition it makes (D1062): it
/// stays open, handed to the first step. The delays its producer chose hold.
async fn wait_for(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    routing: &pnex_core::ontology::proposal::Routing,
) -> Result<ProposalView> {
    // Approvals given on other steps do not count on these, nor a validation.
    db.execute_raw(stmt(
        "WITH open AS (UPDATE proposals SET approval = $3, validation = NULL \
           WHERE id = $1 AND org_id = $2 AND status = 'proposed' RETURNING id) \
         DELETE FROM proposal_approvals WHERE proposal_id IN (SELECT id FROM open)",
        vec![
            id.into(),
            org_id.into(),
            serde_json::to_value(&routing.approval)
                .unwrap_or_default()
                .into(),
        ],
    ))
    .await?;
    let first = routing.approval.first().map(|s| &s.who);
    if let Some(who) = first.or(routing.assignee.as_ref()) {
        super::approvals::hand_to(db, org_id, id, who).await?;
    }
    get(db, org_id, id).await
}

/// Journals a decision on each object it concerns, which also tells the flows
/// following them (operational-platform.md D998, `ontology_trigger`).
pub(super) async fn decided_changes<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    p: &ProposalView,
    decision: ProposalStatus,
) -> Result<()> {
    let decision = match decision {
        ProposalStatus::Accepted => "accepted",
        ProposalStatus::Rejected => "rejected",
        _ => return Ok(()),
    };
    let mut written = Vec::with_capacity(p.refs.len());
    for (i, r) in p.refs.iter().enumerate() {
        let other = p
            .refs
            .iter()
            .enumerate()
            .find(|(j, _)| *j != i)
            .map(|(_, o)| o.id.clone());
        written.push(changes::Change {
            org_id,
            action: format!("proposal.{decision}"),
            object_id: r.id.clone(),
            type_key: r.type_key.clone(),
            source_ref: actor.source_ref.clone(),
            before: Value::Null.into(),
            after: serde_json::json!({
                "proposal_id": p.id,
                "origin": p.origin,
                "type_key": p.type_key,
                "other_id": other,
                "decision": decision,
            })
            .into(),
        });
    }
    changes::write(db, written).await?;
    Ok(())
}
