//! Ontology actions (D183): invocation of an action declared on a type.
//!
//! The server checks (live object, type write role, parameters), then
//! publishes an `ActionEvent` on the org channel where the `action-trigger`
//! nodes of the deployed flows listen, and journals the invocation in the
//! object provenance (`object_changes`, action `action.invoke`). The declared
//! writes of the action run first, in one transaction ([`super::action_run`],
//! D1438); an action with neither writes nor a deployed flow is refused.

use std::time::Duration;

use pnex_core::ontology::action::{action_channel, ActionEvent, ActionInvocation, ActionListener};
use pnex_core::ontology::action_write::{ActionCheck, PlannedLink};
use pnex_core::ontology::proposal::{
    ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, ProposalView, Routing,
};
use pnex_core::ontology::schema::Performer;
use pnex_core::ontology::ActionDef;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};
use serde_json::{Map, Value};
use sha2::Digest;
use uuid::Uuid;

use super::changes::{self, Change};
use super::{action_run, objects, proposals, role_allows, schema, Actor, OntologyError, Result};

/// Hard bound of the Valkey publish.
const VALKEY_TIMEOUT: Duration = Duration::from_secs(2);
/// How long an action a machine asked for waits for a person.
const PROPOSAL_TTL_S: i64 = 7 * 24 * 3_600;
/// Open requests of one caller: past it, nobody reads them.
const ASKS_MAX: i64 = 500;
/// Provenance action of an invocation.
pub const ACTION_INVOKE: &str = "action.invoke";

/// Deployed flows holding a trigger for `(type_key, action)`, or for the interface that
/// declares the action (D1443), oldest first.
pub async fn listeners(
    db: &DatabaseConnection,
    org_id: i64,
    type_key: &str,
    action: &ActionDef,
) -> Result<Vec<ActionListener>> {
    let deployed = crate::controllers::flows::deployed_flows_with_versions(db, org_id)
        .await
        .map_err(|e| OntologyError::Db(DbErr::Custom(e.to_string())))?;
    let wanted = (type_key.to_string(), action.key.clone());
    let on_iface = (action.interface.clone(), action.key.clone());
    Ok(deployed
        .into_iter()
        .filter(|(_, v)| {
            serde_json::from_value::<pnex_core::FlowGraph>(v.graph.clone()).is_ok_and(|g| {
                let refs = pnex_core::action_refs_of(&g);
                refs.contains(&wanted) || (!action.interface.is_empty() && refs.contains(&on_iface))
            })
        })
        .map(|(f, v)| ActionListener {
            flow_id: f.id,
            flow_name: f.name,
            version: v.version_number,
        })
        .collect())
}

/// A checked invocation: live object, declared action, valid parameters.
pub struct Checked {
    pub object: crate::models::_entities::objects::Model,
    pub action: ActionDef,
    pub write_role: pnex_core::ontology::WriteRole,
    pub params: Map<String, Value>,
}

/// Checks an invocation without sending it (shared by the HTTP route and
/// the assistant's proposals).
pub async fn check<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    object_id: Uuid,
    action_key: &str,
    params: &Map<String, Value>,
) -> Result<Checked> {
    let row = objects::find(db, org_id, object_id).await?;
    if row.valid_to.is_some() {
        return Err(OntologyError::NotFound);
    }
    let s = schema(db, org_id).await?;
    let def = s
        .object_type(&row.type_key)
        .ok_or(OntologyError::NotFound)?;
    let action = def
        .action(action_key)
        .ok_or(OntologyError::NotFound)?
        .clone();
    // Parameters are checked like properties (refs must name live objects
    // of the org, R1).
    let as_props = pnex_core::ontology::ObjectTypeDef {
        properties: action.params.clone(),
        ..def.clone()
    };
    let params = objects::check_properties(db, org_id, &as_props, params)
        .await
        .map_err(|e| match e {
            OntologyError::Invalid { field, token } => {
                super::invalid(format!("params.{field}"), token)
            }
            e => e,
        })?;
    Ok(Checked {
        object: row,
        action,
        write_role: def.write_role,
        params,
    })
}

/// What a person reads before deciding: another definition is another action.
pub(super) fn digest(action: &ActionDef) -> String {
    let text = serde_json::to_vec(action).unwrap_or_default();
    hex::encode(sha2::Sha256::digest(text))
}

/// Files the whole action as one proposal (D1438). The same request answers the proposal
/// still open, or the one a person refused until it expires.
async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    row: &crate::models::_entities::objects::Model,
    action: &ActionDef,
    params: &Map<String, Value>,
) -> Result<ActionInvocation> {
    let waits = |id: Uuid| ActionInvocation {
        invocation_id: id,
        flows: Vec::new(),
        written: false,
        proposed: true,
        links_opened: Vec::new(),
        links_closed: Vec::new(),
        flows_unreached: false,
    };
    let values = serde_json::json!({
        "action": action.key, "params": params, "definition": digest(action),
    });
    let same = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM proposals WHERE org_id = $1 AND kind = 'action_run' \
               AND target_id = $2 AND vals = $3 AND base_version = $4 \
               AND status IN ('proposed', 'rejected') AND expires_at > now() \
             ORDER BY created_at DESC LIMIT 1",
            vec![
                org_id.into(),
                row.id.to_string().into(),
                values.clone().into(),
                row.version.into(),
            ],
        ))
        .await?;
    if let Some(r) = same {
        return Ok(waits(r.try_get("", "id")?));
    }
    let by = match actor.performer {
        Some(Performer::Human) => "manual",
        Some(Performer::Agent) => "assistant",
        _ => "service",
    };
    let origin = format!("{by}:{}", actor.user_id.unwrap_or_default());
    let waiting = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS n FROM proposals WHERE org_id = $1 AND kind = 'action_run' \
               AND origin = $2 AND status = 'proposed' AND expires_at > now()",
            vec![org_id.into(), origin.clone().into()],
        ))
        .await?;
    if waiting.map_or(Ok(0), |r| r.try_get::<i64>("", "n"))? >= ASKS_MAX {
        return Err(OntologyError::AsksFull { cap: ASKS_MAX });
    }
    let input = ProposalInput {
        kind: Some(ProposalKind::ActionRun),
        type_key: row.type_key.clone(),
        target_id: Some(row.id.to_string()),
        title: Some(format!("{} · {}", action.name, row.title)),
        values: values.as_object().cloned().unwrap_or_default(),
        base_version: Some(row.version),
        origin,
        routing: Routing {
            expires_in_s: Some(PROPOSAL_TTL_S),
            ..Default::default()
        },
        ..Default::default()
    };
    let scope = format!("|{}", Uuid::new_v4());
    proposals::propose_by(db, org_id, &input, None, &scope, &[])
        .await?
        .map(waits)
        .ok_or(OntologyError::NotFound)
}

/// Asks for an action without running it, whoever asks: one proposal, that a person
/// accepts with their own rights. Conditions on the person are read then.
pub async fn ask(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    object_id: Uuid,
    action_key: &str,
    params: &Map<String, Value>,
) -> Result<ActionInvocation> {
    let c = check(db, org_id, object_id, action_key, params).await?;
    let mut now = c.action.clone();
    now.conditions.retain(|c| !c.reads_caller());
    let refused = action_run::refusals(&now, &c.object, &c.params, &Default::default());
    if !refused.is_empty() {
        return Err(OntologyError::ActionRefused { refused });
    }
    if c.action.writes.is_empty()
        && listeners(db, org_id, &c.object.type_key, &c.action)
            .await?
            .is_empty()
    {
        return Err(OntologyError::ActionNoFlow);
    }
    propose(db, org_id, actor, &c.object, &c.action, &c.params).await
}

/// A person accepts the action a machine asked for: it runs whole, with their rights, on
/// the object and the definition as they were proposed.
pub async fn accept(
    db: &DatabaseConnection,
    valkey: Option<redis::aio::ConnectionManager>,
    org_id: i64,
    actor: &Actor,
    by: &str,
    id: Uuid,
    d: &ProposalDecision,
) -> Result<ProposalView> {
    if actor.performer != Some(Performer::Human) {
        return Err(OntologyError::WriteForbidden);
    }
    let p = proposals::get(db, org_id, id).await?;
    match (p.kind, p.status) {
        (ProposalKind::ActionRun, ProposalStatus::Accepted) => return Ok(p),
        (ProposalKind::ActionRun, ProposalStatus::Proposed) => {}
        (ProposalKind::ActionRun, _) => return Err(OntologyError::ProposalDecided),
        _ => return Err(OntologyError::NotFound),
    }
    let text = |k: &str| p.values.get(k).and_then(Value::as_str).unwrap_or_default();
    let object = p.refs.first().ok_or(OntologyError::NotFound)?;
    let object = Uuid::parse_str(&object.id).map_err(|_| OntologyError::NotFound)?;
    let params = p.values.get("params").and_then(Value::as_object);
    let (key, params) = (text("action"), params.cloned().unwrap_or_default());
    let now = check(db, org_id, object, key, &params).await?;
    if digest(&now.action) != text("definition") {
        let current = now.object.version;
        return Err(OntologyError::VersionConflict { current });
    }
    let actor = Actor {
        source_ref: format!("proposal:{id}"),
        ..actor.clone()
    };
    let accepts = Some((id, d));
    invoke(
        db, valkey, org_id, &actor, by, object, key, &params, accepts,
    )
    .await?;
    proposals::get(db, org_id, id).await
}

/// Checks then dispatches one invocation. `by` is the display name carried
/// to the flow. `accepts`: the proposal this run answers.
pub async fn invoke(
    db: &DatabaseConnection,
    valkey: Option<redis::aio::ConnectionManager>,
    org_id: i64,
    actor: &Actor,
    by: &str,
    object_id: Uuid,
    action_key: &str,
    params: &Map<String, Value>,
    accepts: Option<(Uuid, &ProposalDecision)>,
) -> Result<ActionInvocation> {
    let Checked {
        object: row,
        action,
        write_role,
        params,
    } = check(db, org_id, object_id, action_key, params).await?;
    if !role_allows(&actor.role, write_role) {
        return Err(OntologyError::WriteForbidden);
    }
    let writes = !action.writes.is_empty();
    let caller = action_run::caller(db, org_id, actor).await?;
    let refused = action_run::refusals(&action, &row, &params, &caller);
    if !refused.is_empty() {
        return Err(OntologyError::ActionRefused { refused });
    }
    // D563: nobody chose that a machine runs such an action alone, so a person decides.
    if writes && actor.performer != Some(Performer::Human) {
        return propose(db, org_id, actor, &row, &action, &params).await;
    }
    let flows = listeners(db, org_id, &row.type_key, &action).await?;
    if flows.is_empty() && !writes {
        return Err(OntologyError::ActionNoFlow);
    }
    let event = ActionEvent {
        invocation_id: accepts.map_or_else(Uuid::new_v4, |(id, _)| id),
        object_id,
        object_type: row.type_key.clone(),
        object_title: row.title.clone(),
        action: action_key.to_string(),
        params,
        by: Some(by.to_string()),
        interface: action.interface.clone(),
        ts_ms: chrono::Utc::now().timestamp_millis(),
    };
    let run_id = event.invocation_id;
    let written = match writes {
        true => {
            let accepts = accepts.map(|(_, d)| d);
            let params = &event.params;
            action_run::run(
                db, org_id, actor, run_id, object_id, &action, params, accepts,
            )
            .await?
        }
        false => Default::default(),
    };
    // After the commit: a flow reads what the action wrote. What is written stays.
    let sent = match (flows.is_empty(), accepts) {
        (true, _) => Ok(()),
        (false, Some(p)) if !writes => {
            let send = publish(valkey, org_id, &event);
            action_run::accept_sent(db, org_id, actor, p, object_id, send).await
        }
        (false, _) => publish(valkey, org_id, &event).await,
    };
    let flows_unreached = sent.is_err();
    if !writes {
        sent?;
    }
    let out = ActionInvocation {
        invocation_id: run_id,
        flows_unreached,
        flows,
        written: writes,
        proposed: false,
        links_opened: written.links_opened,
        links_closed: written.links_closed,
    };
    journal(org_id, actor, &row, &event, &out);
    Ok(out)
}

/// One journal entry links the author, the action, its version, its parameters and every
/// object touched (D1438).
pub(super) fn journal(
    org_id: i64,
    actor: &Actor,
    row: &crate::models::_entities::objects::Model,
    event: &ActionEvent,
    out: &ActionInvocation,
) {
    changes::submit(Change {
        org_id,
        action: ACTION_INVOKE.into(),
        object_id: event.object_id.to_string(),
        type_key: row.type_key.clone(),
        source_ref: actor.source_ref.clone(),
        before: Value::Null.into(),
        after: serde_json::json!({
            "action": event.action,
            "invocation_id": event.invocation_id,
            "type_version": row.type_version,
            "params": event.params,
            "flows": out.flows,
            "links_opened": out.links_opened,
            "links_closed": out.links_closed,
        })
        .into(),
    });
}

/// The dry run of an action (D1438): its conditions and its writes, nothing written.
pub async fn dry_run(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    object_id: Uuid,
    action_key: &str,
    params: &Map<String, Value>,
) -> Result<ActionCheck> {
    let c = check(db, org_id, object_id, action_key, params).await?;
    if !role_allows(&actor.role, c.write_role) {
        return Err(OntologyError::WriteForbidden);
    }
    let s = schema(db, org_id).await?;
    let planned = action_run::plan(db, org_id, &s, &c.action, object_id, &c.params).await?;
    let caller = action_run::caller(db, org_id, actor).await?;
    Ok(ActionCheck {
        refused: action_run::refusals(&c.action, &c.object, &c.params, &caller),
        set: planned.set,
        opens: planned
            .opens
            .into_iter()
            .map(|(link_type, target_id, _)| PlannedLink {
                link_type,
                target_id,
            })
            .collect(),
        closes: planned.closes,
        flows: listeners(db, org_id, &c.object.type_key, &c.action).await?,
    })
}

pub(super) async fn publish(
    conn: Option<redis::aio::ConnectionManager>,
    org_id: i64,
    event: &ActionEvent,
) -> Result<()> {
    let Some(mut conn) = conn else {
        return Err(OntologyError::ActionUnavailable);
    };
    let frame = serde_json::to_string(event).map_err(|_| OntologyError::ActionUnavailable)?;
    let op = redis::AsyncCommands::publish::<_, _, i64>(&mut conn, action_channel(org_id), frame);
    match tokio::time::timeout(VALKEY_TIMEOUT, op).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "action publish: valkey error");
            Err(OntologyError::ActionUnavailable)
        }
        Err(_) => {
            tracing::warn!("action publish: valkey timeout");
            Err(OntologyError::ActionUnavailable)
        }
    }
}
