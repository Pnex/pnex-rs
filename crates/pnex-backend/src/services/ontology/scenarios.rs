//! Scenarios (ontology-evolution.md D1448): actions played over the real data. A step is a `draft`
//! proposal of the scenario; nothing else holds its values. Each read replays the steps in
//! a transaction rolled back at the end, through the same writes as a real action, and
//! drops what they would journal: no flow hears a scenario. The merge is one
//! `scenario_merge` proposal; accepting it replays the steps for real, in one transaction,
//! with the rights of who decides.

use pnex_core::ontology::action::{ActionEvent, ActionInvocation};
use pnex_core::ontology::api::ObjectView;
use pnex_core::ontology::proposal::{
    ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, Routing,
};
use pnex_core::ontology::scenario::{
    ScenarioInput, ScenarioStatus, ScenarioStep, ScenarioStepInput, ScenarioView, SCENARIO_DAYS,
    STEPS_MAX,
};
use pnex_core::ontology::schema::Performer;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, QueryResult, Statement,
    TransactionTrait,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::flow_nodes::NodeError;
use super::{
    action_run, actions, changes, invalid, links, objects, proposals, role_allows, schema, Actor,
    OntologyError, OrgSchema, Result,
};

/// Scenarios listed at most, newest first.
const LIST_MAX: i64 = 500;

const SELECT: &str = "SELECT s.id, s.name, \
    CASE WHEN s.status = 'open' AND s.expires_at < now() THEN 'discarded' ELSE s.status END \
      AS status, \
    s.created_by, s.created_at, s.expires_at, s.proposal_id, s.branch_id, \
    (SELECT count(*) FROM proposals p WHERE p.scenario_id = s.id) AS step_count \
    FROM scenarios s";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// One step as stored: the action, its parameters and the digest of the definition played.
struct Step {
    id: Uuid,
    object_id: Uuid,
    action: String,
    params: Map<String, Value>,
    definition: String,
    /// The real properties of the object when the step was played (D1448 gap).
    before: Option<Map<String, Value>>,
    created_at: String,
    /// A write of a flow trial (D1449): the node kind, its request, and the id of the object
    /// it creates. `None` for an action.
    flow: Option<(String, Value, Uuid)>,
    /// The object a flow write wrote, as the scenario saw it: it may not exist for real.
    shown: Option<pnex_core::ontology::api::ObjectRef>,
}

fn view_of(r: &QueryResult) -> Result<ScenarioView> {
    let status: String = r.try_get("", "status")?;
    let at = |k: &str| -> Result<String> {
        Ok(r.try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", k)?
            .to_rfc3339())
    };
    Ok(ScenarioView {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        name: r.try_get("", "name")?,
        status: ScenarioStatus::parse(&status).unwrap_or(ScenarioStatus::Discarded),
        created_by: r.try_get("", "created_by")?,
        created_at: at("created_at")?,
        expires_at: at("expires_at")?,
        proposal_id: r
            .try_get::<Option<Uuid>>("", "proposal_id")?
            .map(|u| u.to_string()),
        branch_id: r
            .try_get::<Option<Uuid>>("", "branch_id")?
            .map(|u| u.to_string()),
        steps: Vec::new(),
        step_count: r.try_get("", "step_count")?,
    })
}

async fn one<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<ScenarioView> {
    let r = db
        .query_one_raw(stmt(
            &format!("{SELECT} WHERE s.org_id = $1 AND s.id = $2"),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    view_of(&r)
}

async fn steps<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<Vec<Step>> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT id, kind, target_id, vals, before, created_at FROM proposals \
             WHERE org_id = $1 AND scenario_id = $2 ORDER BY created_at, id",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let vals: Value = r.try_get("", "vals")?;
            let text = |k: &str| vals.get(k).and_then(Value::as_str).unwrap_or_default();
            let target: Option<String> = r.try_get("", "target_id")?;
            let target = target.and_then(|t| Uuid::parse_str(&t).ok());
            let flow = match r.try_get::<String>("", "kind")?.as_str() {
                "flow_write" => Some((
                    text("node").to_string(),
                    vals.get("request").cloned().unwrap_or_default(),
                    text("seed").parse().unwrap_or_default(),
                )),
                _ => None,
            };
            Ok(Step {
                id: r.try_get("", "id")?,
                // A flow write names no object when it wrote none.
                object_id: match flow.is_some() {
                    true => target.unwrap_or_default(),
                    false => target.ok_or(OntologyError::NotFound)?,
                },
                action: text("action").to_string(),
                params: vals
                    .get("params")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
                definition: text("definition").to_string(),
                before: r
                    .try_get::<Option<Value>>("", "before")?
                    .and_then(|b| b.as_object().cloned()),
                created_at: r
                    .try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", "created_at")?
                    .to_rfc3339(),
                shown: vals
                    .get("object")
                    .and_then(|o| serde_json::from_value(o.clone()).ok()),
                flow,
            })
        })
        .collect()
}

/// Runs the writes of one action inside `txn`, as `actor`. `step` numbers the action
/// played, from 1; `definition` is the digest it was played with, if any.
#[allow(clippy::too_many_arguments)]
async fn play_in<C: ConnectionTrait>(
    txn: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    run_id: Uuid,
    object_id: Uuid,
    action: &str,
    params: &Map<String, Value>,
    definition: Option<(&str, usize)>,
) -> Result<(actions::Checked, action_run::Written)> {
    let c = actions::check(txn, org_id, object_id, action, params).await?;
    if let Some((digest, step)) = definition {
        if actions::digest(&c.action) != digest {
            return Err(OntologyError::ScenarioStale { step });
        }
    }
    if !role_allows(&actor.role, c.write_role) {
        return Err(OntologyError::WriteForbidden);
    }
    let written = match c.action.writes.is_empty() {
        true => Default::default(),
        false => {
            action_run::write_in(
                txn, s, org_id, actor, run_id, object_id, &c.action, &c.params, None,
            )
            .await?
            .0
        }
    };
    Ok((c, written))
}

/// Replays `steps` in `txn`, in order, as `actor`. A flow write reads its node on `db`.
async fn replay<C: ConnectionTrait + sea_orm::TransactionTrait>(
    db: &DatabaseConnection,
    txn: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    steps: &[Step],
) -> Result<()> {
    for (i, st) in steps.iter().enumerate() {
        if let Some((node, request, seed)) = &st.flow {
            play_flow(db, txn, node, request, *seed, i + 1).await?;
            continue;
        }
        let def = Some((st.definition.as_str(), i + 1));
        play_in(
            txn,
            s,
            org_id,
            actor,
            st.id,
            st.object_id,
            &st.action,
            &st.params,
            def,
        )
        .await?;
    }
    Ok(())
}

/// Runs `then` on the data as the open scenario leaves it, over the definitions of its
/// branch (D1449), then throws everything away.
async fn inside<T>(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    branch: Option<Uuid>,
    steps: &[Step],
    then: impl AsyncFnOnce(&sea_orm::DatabaseTransaction, &OrgSchema) -> Result<T>,
) -> Result<T> {
    changes::discarded(async {
        let txn = db.begin().await?;
        if let Some(b) = branch {
            super::branches::replay_open(&txn, org_id, actor, b).await?;
        }
        let s = schema(&txn, org_id).await?;
        replay(db, &txn, &s, org_id, actor, steps).await?;
        let out = then(&txn, &s).await;
        txn.rollback().await?;
        out
    })
    .await
}

/// Plays a flow write kept as step `step`: a refusal now means the data moved under it.
async fn play_flow<C: ConnectionTrait + sea_orm::TransactionTrait>(
    db: &DatabaseConnection,
    txn: &C,
    node: &str,
    request: &Value,
    seed: Uuid,
    step: usize,
) -> Result<Value> {
    super::flow_trials::play(db, txn, node, request, seed)
        .await
        .map_err(|e| match e {
            NodeError::Onto(e @ OntologyError::Db(_)) => e,
            _ => OntologyError::ScenarioStale { step },
        })
}

/// A write of a flow trial (D1449): played on the data as the open scenario `id` leaves it,
/// then kept as its next step, a `draft` proposal. Answers what the node answered.
pub(crate) async fn flow_step(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    node: &str,
    request: Value,
) -> std::result::Result<Value, NodeError> {
    let v = one(db, org_id, id).await?;
    open(&v, ScenarioStatus::Open)?;
    let held = steps(db, org_id, id).await?;
    if held.len() >= STEPS_MAX {
        return Err(OntologyError::ScenarioFull { cap: STEPS_MAX }.into());
    }
    let seed = Uuid::new_v4();
    let reply = inside(db, org_id, actor, branch_of(&v), &held, async |txn, _| {
        Ok(super::flow_trials::play(db, txn, node, &request, seed).await)
    })
    .await??;
    let object = super::flow_trials::object_of(node, &request, &reply);
    let step = Uuid::new_v4();
    // The object the write left, for the list of steps: it may exist only in the scenario.
    let shown = reply.get("object").filter(|o| o.is_object()).map(
        |o| serde_json::json!({ "id": o["id"], "type_key": o["type_key"], "title": o["title"] }),
    );
    let values = serde_json::json!({
        "node": node, "request": request, "seed": seed.to_string(), "object": shown,
    });
    db.execute_raw(stmt(
        "INSERT INTO proposals (id, org_id, kind, type_key, target_id, title, vals, refs, \
           origin, slot, fingerprint, status, scenario_id) \
         VALUES ($1, $2, 'flow_write', '', $3, $4, $5, $6, $7, $8, $8, 'draft', $9)",
        vec![
            step.into(),
            org_id.into(),
            object.map(|o| o.to_string()).into(),
            node.into(),
            values.into(),
            object.into_iter().collect::<Vec<_>>().into(),
            format!("manual:{}", actor.user_id.unwrap_or_default()).into(),
            format!("scenario:{id}:{step}").into(),
            id.into(),
        ],
    ))
    .await
    .map_err(OntologyError::from)?;
    Ok(reply)
}

/// A read of a flow trial (D1449): `then` reads on the data as the open scenario `id`
/// leaves it.
pub(crate) async fn flow_read<T>(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    then: impl AsyncFnOnce(&sea_orm::DatabaseTransaction) -> std::result::Result<T, NodeError>,
) -> std::result::Result<T, NodeError> {
    let v = one(db, org_id, id).await?;
    open(&v, ScenarioStatus::Open)?;
    let held = steps(db, org_id, id).await?;
    inside(db, org_id, actor, branch_of(&v), &held, async |txn, _| {
        Ok(then(txn).await)
    })
    .await?
}

/// The branch of the open scenario `id`, if it plays on one (D1449).
pub(crate) async fn open_branch(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Option<Uuid>> {
    let v = one(db, org_id, id).await?;
    open(&v, ScenarioStatus::Open)?;
    Ok(branch_of(&v))
}

fn branch_of(v: &ScenarioView) -> Option<Uuid> {
    v.branch_id.as_deref().and_then(|b| Uuid::parse_str(b).ok())
}

fn open(v: &ScenarioView, want: ScenarioStatus) -> Result<()> {
    match v.status == want {
        true => Ok(()),
        false => Err(OntologyError::ScenarioClosed {
            status: v.status.as_str(),
        }),
    }
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    input: &ScenarioInput,
) -> Result<ScenarioView> {
    let name = input.check().map_err(|(f, t)| invalid(f, t))?;
    let branch = match input.branch.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(b) => {
            let b = Uuid::parse_str(b)
                .map_err(|_| invalid("branch", pnex_core::err_codes::FIELD_INVALID_UUID))?;
            // A branch of another org is not found.
            super::branches::merged(db, org_id, b).await?;
            Some(b)
        }
    };
    let id = Uuid::new_v4();
    db.execute_raw(stmt(
        "INSERT INTO scenarios (id, org_id, name, created_by, expires_at, branch_id) \
         VALUES ($1, $2, $3, $4, now() + make_interval(days => COALESCE( \
           (SELECT scenario_days FROM organizations WHERE id = $2), $5)), $6)",
        vec![
            id.into(),
            org_id.into(),
            name.into(),
            actor.user_id.into(),
            (SCENARIO_DAYS as i32).into(),
            branch.into(),
        ],
    ))
    .await?;
    one(db, org_id, id).await
}

/// Sets how long the new open scenarios of the org live; `None` keeps the default.
pub async fn set_duration(
    db: &DatabaseConnection,
    org: &crate::models::_entities::organizations::Model,
    days: Option<u32>,
) -> Result<crate::models::_entities::organizations::Model> {
    use sea_orm::ActiveModelTrait;
    if days.is_some_and(|d| !(1..=pnex_core::ontology::scenario::SCENARIO_DAYS_MAX).contains(&d)) {
        return Err(invalid("days", pnex_core::err_codes::FIELD_INVALID));
    }
    let mut active: crate::models::_entities::organizations::ActiveModel = org.clone().into();
    active.scenario_days = sea_orm::Set(days.map(|d| d as i32));
    Ok(active.update(db).await?)
}

/// Who decides the merges of the org (D1448): its routing, none when a person decides.
pub fn merge_rule(org: &crate::models::_entities::organizations::Model) -> Routing {
    org.scenario_routing
        .clone()
        .and_then(|r| serde_json::from_value(r).ok())
        .unwrap_or_default()
}

/// Sets who decides the merges of the org: a validator agent may read first, then people.
pub async fn set_merge_rule(
    db: &DatabaseConnection,
    org: &crate::models::_entities::organizations::Model,
    routing: &Routing,
) -> Result<crate::models::_entities::organizations::Model> {
    use sea_orm::ActiveModelTrait;
    super::proposal_routing::check(db, org.id, routing, true).await?;
    let mut active: crate::models::_entities::organizations::ActiveModel = org.clone().into();
    active.scenario_routing = sea_orm::Set(match routing == &Routing::default() {
        true => None,
        false => Some(serde_json::json!(routing)),
    });
    Ok(active.update(db).await?)
}

/// The scenarios of the org, newest first, without their steps.
pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<ScenarioView>> {
    let rows = db
        .query_all_raw(stmt(
            &format!("{SELECT} WHERE s.org_id = $1 ORDER BY s.created_at DESC LIMIT {LIST_MAX}"),
            vec![org_id.into()],
        ))
        .await?;
    rows.iter().map(view_of).collect()
}

/// A scenario with its steps. The caller masks the objects they name.
pub async fn get(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<ScenarioView> {
    let mut v = one(db, org_id, id).await?;
    let held = steps(db, org_id, id).await?;
    let found = links::refs(db, org_id, held.iter().map(|s| s.object_id)).await?;
    v.steps = held
        .into_iter()
        .filter_map(|st| {
            let object = match found.get(&st.object_id) {
                Some(o) => links::object_ref(o),
                None => st.shown?,
            };
            let (flow_node, params) = match st.flow {
                Some((node, request, _)) => {
                    let props = request.get("properties").and_then(Value::as_object);
                    (Some(node), props.cloned().unwrap_or_default())
                }
                None => (None, st.params),
            };
            Some(ScenarioStep {
                id: st.id.to_string(),
                object,
                action: st.action,
                params,
                flow_node,
                created_at: st.created_at,
            })
        })
        .collect();
    Ok(v)
}

/// Plays one action in an open scenario: it must run on the data as the scenario leaves
/// it. Nothing real is written; the step is kept as a `draft` proposal.
pub async fn play(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &ScenarioStepInput,
) -> Result<ScenarioView> {
    let v = one(db, org_id, id).await?;
    open(&v, ScenarioStatus::Open)?;
    let held = steps(db, org_id, id).await?;
    if held.len() >= STEPS_MAX {
        return Err(OntologyError::ScenarioFull { cap: STEPS_MAX });
    }
    let object_id = Uuid::parse_str(input.object_id.trim())
        .map_err(|_| invalid("object_id", pnex_core::err_codes::FIELD_INVALID_UUID))?;
    let step = Uuid::new_v4();
    let before = objects::get(db, org_id, object_id).await?.properties;
    let (action, params, type_key, title, version) =
        inside(db, org_id, actor, branch_of(&v), &held, async |txn, s| {
            let (c, _) = play_in(
                txn,
                s,
                org_id,
                actor,
                step,
                object_id,
                &input.action,
                &input.params,
                None,
            )
            .await?;
            if c.action.writes.is_empty()
                && actions::listeners(db, org_id, &c.object.type_key, &c.action)
                    .await?
                    .is_empty()
            {
                return Err(OntologyError::ActionNoFlow);
            }
            Ok((
                c.action.clone(),
                c.params,
                c.object.type_key,
                c.object.title,
                c.object.version,
            ))
        })
        .await?;
    let values = serde_json::json!({
        "action": action.key, "params": params, "definition": actions::digest(&action),
    });
    db.execute_raw(stmt(
        "INSERT INTO proposals (id, org_id, kind, type_key, target_id, title, vals, \
           base_version, refs, origin, slot, fingerprint, status, scenario_id, before) \
         VALUES ($1, $2, 'action_run', $3, $4, $5, $6, $7, ARRAY[$8::uuid], $9, $10, $10, \
           'draft', $11, $12)",
        vec![
            step.into(),
            org_id.into(),
            type_key.into(),
            object_id.to_string().into(),
            format!("{} · {title}", action.name).into(),
            values.into(),
            version.into(),
            object_id.into(),
            format!("manual:{}", actor.user_id.unwrap_or_default()).into(),
            format!("scenario:{id}:{step}").into(),
            id.into(),
            Value::Object(before).into(),
        ],
    ))
    .await?;
    get(db, org_id, id).await
}

/// Takes one action out of an open scenario; the later ones are read again without it.
pub async fn remove(db: &DatabaseConnection, org_id: i64, id: Uuid, step: Uuid) -> Result<()> {
    open(&one(db, org_id, id).await?, ScenarioStatus::Open)?;
    let gone = db
        .execute_raw(stmt(
            "DELETE FROM proposals WHERE org_id = $1 AND scenario_id = $2 AND id = $3 \
               AND status = 'draft'",
            vec![org_id.into(), id.into(), step.into()],
        ))
        .await?;
    match gone.rows_affected() {
        0 => Err(OntologyError::NotFound),
        _ => Ok(()),
    }
}

/// An object as the scenario leaves it, read with the steps replayed as `actor`.
pub async fn object(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    object_id: Uuid,
) -> Result<ObjectView> {
    let v = one(db, org_id, id).await?;
    let held = steps(db, org_id, id).await?;
    inside(db, org_id, actor, branch_of(&v), &held, async |txn, _| {
        objects::get(txn, org_id, object_id).await
    })
    .await
}

/// The objects `left` or `right` acts on, in the order of their first action, read in the
/// real data, then as each scenario leaves them (replayed as `actor`). An object one
/// read cannot find (archived since) is left out.
pub async fn compare(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    left: Uuid,
    right: Uuid,
) -> Result<Vec<(ObjectView, ObjectView, ObjectView)>> {
    let lv = one(db, org_id, left).await?;
    let rv = one(db, org_id, right).await?;
    let (a, b) = (
        steps(db, org_id, left).await?,
        steps(db, org_id, right).await?,
    );
    let mut ids: Vec<Uuid> = Vec::new();
    for st in a.iter().chain(&b) {
        if !ids.contains(&st.object_id) {
            ids.push(st.object_id);
        }
    }
    let read_all = async |c: &sea_orm::DatabaseTransaction| {
        let mut out = std::collections::HashMap::new();
        for id in &ids {
            if let Ok(v) = objects::get(c, org_id, *id).await {
                out.insert(*id, v);
            }
        }
        Ok(out)
    };
    let (lb, rb) = (branch_of(&lv), branch_of(&rv));
    let mut l = inside(db, org_id, actor, lb, &a, async |txn, _| {
        read_all(txn).await
    })
    .await?;
    let mut r = inside(db, org_id, actor, rb, &b, async |txn, _| {
        read_all(txn).await
    })
    .await?;
    let mut out = Vec::new();
    for id in &ids {
        let Ok(real) = objects::get(db, org_id, *id).await else {
            continue;
        };
        if let (Some(lv), Some(rv)) = (l.remove(id), r.remove(id)) {
            out.push((real, lv, rv));
        }
    }
    Ok(out)
}

/// The real objects changed since the scenario first acted on each (D1448), with the time
/// of that action: as the step found them, and now. A step kept before the step recorded
/// them reads the history instead (D900). One archived since is left out.
pub async fn gap(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Vec<(String, ObjectView, ObjectView)>> {
    one(db, org_id, id).await?;
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for st in steps(db, org_id, id).await? {
        if seen.contains(&st.object_id) {
            continue;
        }
        seen.push(st.object_id);
        let Ok(now) = objects::get(db, org_id, st.object_id).await else {
            continue;
        };
        let then = match st.before {
            Some(properties) => Ok(ObjectView {
                properties,
                properties_as_of: Some("exact".into()),
                ..now.clone()
            }),
            None => match chrono::DateTime::parse_from_rfc3339(&st.created_at) {
                Ok(at) => objects::get_as_of(db, org_id, st.object_id, at).await,
                Err(_) => continue,
            },
        };
        if let Ok(then) = then {
            if then.properties != now.properties {
                out.push((st.created_at, then, now));
            }
        }
    }
    Ok(out)
}

/// A query (D185) over the objects as the scenario leaves them, read with the steps
/// replayed as `actor`; the instant is now.
pub async fn query(
    db: &DatabaseConnection,
    client: Option<&crate::services::openobserve::client::Client>,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    q: &pnex_core::ontology::api::OntologyQuery,
    hide: super::redact::Redaction,
) -> Result<pnex_core::ontology::api::QueryResult> {
    if q.as_of.is_some() || q.valid_at.is_some() {
        return Err(super::invalid(
            "scenario",
            pnex_core::err_codes::FIELD_INVALID,
        ));
    }
    let v = one(db, org_id, id).await?;
    let held = steps(db, org_id, id).await?;
    let q = pnex_core::ontology::api::OntologyQuery {
        scenario: None,
        ..q.clone()
    };
    inside(db, org_id, actor, branch_of(&v), &held, async |txn, _| {
        super::query::run_on(txn, None, client, org_id, &q, hide, false).await
    })
    .await
}

/// Throws an open scenario away.
pub async fn discard(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<()> {
    open(&one(db, org_id, id).await?, ScenarioStatus::Open)?;
    db.execute_raw(stmt(
        "UPDATE scenarios SET status = 'discarded' WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    Ok(())
}

/// Asks for the merge: one `scenario_merge` proposal, decided like any other (D1064).
/// The scenario must still play from start to end.
pub async fn submit(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
) -> Result<ScenarioView> {
    let v = one(db, org_id, id).await?;
    open(&v, ScenarioStatus::Open)?;
    let held = steps(db, org_id, id).await?;
    if held.is_empty() {
        return Err(invalid("steps", pnex_core::err_codes::FIELD_REQUIRED));
    }
    inside(db, org_id, actor, branch_of(&v), &held, async |_, _| Ok(())).await?;
    let rule = match crate::models::_entities::organizations::Entity::find_by_id(org_id)
        .one(db)
        .await?
    {
        Some(org) => merge_rule(&org),
        None => Routing::default(),
    };
    let input = ProposalInput {
        kind: Some(ProposalKind::ScenarioMerge),
        type_key: "scenario".into(),
        target_id: Some(id.to_string()),
        title: Some(v.name.clone()),
        values: serde_json::json!({ "steps": held.len() })
            .as_object()
            .cloned()
            .unwrap_or_default(),
        origin: format!("manual:{}", actor.user_id.unwrap_or_default()),
        routing: rule,
        ..Default::default()
    };
    let scope = format!("|{}", Uuid::new_v4());
    let proposal = proposals::propose_by(db, org_id, &input, actor.user_id, &scope, &[])
        .await?
        .ok_or(OntologyError::NotFound)?;
    db.execute_raw(stmt(
        "UPDATE scenarios SET status = 'submitted', proposal_id = $3 \
         WHERE org_id = $1 AND id = $2 AND status = 'open'",
        vec![org_id.into(), id.into(), proposal.into()],
    ))
    .await?;
    one(db, org_id, id).await
}

/// Takes a submitted scenario back to correct it: its merge proposal is withdrawn.
pub async fn reopen(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<ScenarioView> {
    let v = one(db, org_id, id).await?;
    open(&v, ScenarioStatus::Submitted)?;
    let txn = db.begin().await?;
    if let Some(p) = v
        .proposal_id
        .as_deref()
        .and_then(|p| Uuid::parse_str(p).ok())
    {
        txn.execute_raw(stmt(
            "UPDATE proposals SET status = 'superseded' \
             WHERE org_id = $1 AND id = $2 AND status = 'proposed'",
            vec![org_id.into(), p.into()],
        ))
        .await?;
    }
    txn.execute_raw(stmt(
        "UPDATE scenarios SET status = 'open', proposal_id = NULL WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    txn.commit().await?;
    one(db, org_id, id).await
}

/// The scenario a `scenario_merge` proposal merges, while it waits.
pub async fn of_proposal(
    db: &DatabaseConnection,
    org_id: i64,
    proposal: Uuid,
) -> Result<ScenarioView> {
    let r = db
        .query_one_raw(stmt(
            &format!("{SELECT} WHERE s.org_id = $1 AND s.proposal_id = $2"),
            vec![org_id.into(), proposal.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let v = view_of(&r)?;
    open(&v, ScenarioStatus::Submitted)?;
    Ok(v)
}

/// The objects the steps of a waiting merge act on: the decider must see each one.
pub async fn merge_objects(
    db: &DatabaseConnection,
    org_id: i64,
    proposal: Uuid,
) -> Result<Vec<Uuid>> {
    let v = of_proposal(db, org_id, proposal).await?;
    let id = Uuid::parse_str(&v.id).map_err(|_| OntologyError::NotFound)?;
    Ok(steps(db, org_id, id)
        .await?
        .into_iter()
        .map(|s| s.object_id)
        .collect())
}

/// A person accepts the merge: every step runs for real, in order, in one transaction,
/// with their rights; conditions and definitions are read again. The flows of each action
/// hear it after the commit.
#[allow(clippy::too_many_arguments)]
pub async fn accept(
    db: &DatabaseConnection,
    valkey: Option<redis::aio::ConnectionManager>,
    org_id: i64,
    actor: &Actor,
    by: &str,
    proposal: Uuid,
    d: &ProposalDecision,
) -> Result<()> {
    // A person, or the validator agent the org named (`agent_gate`).
    if !matches!(actor.performer, Some(Performer::Human | Performer::Agent)) {
        return Err(OntologyError::WriteForbidden);
    }
    let v = of_proposal(db, org_id, proposal).await?;
    if let Some(b) = branch_of(&v) {
        if !super::branches::merged(db, org_id, b).await? {
            return Err(OntologyError::ScenarioBranchOpen);
        }
    }
    let id = Uuid::parse_str(&v.id).map_err(|_| OntologyError::NotFound)?;
    let held = steps(db, org_id, id).await?;
    let ran = changes::deferred(async {
        let s = schema(db, org_id).await?;
        let txn = db.begin().await?;
        let mut ran = Vec::new();
        for (i, st) in held.iter().enumerate() {
            // A flow write runs as its trial's author, as when it was tried; its flow heard it.
            if let Some((node, request, seed)) = &st.flow {
                play_flow(db, &txn, node, request, *seed, i + 1).await?;
                continue;
            }
            let actor = Actor {
                source_ref: format!("proposal:{}", st.id),
                ..actor.clone()
            };
            let def = Some((st.definition.as_str(), i + 1));
            let (c, written) = play_in(
                &txn,
                &s,
                org_id,
                &actor,
                st.id,
                st.object_id,
                &st.action,
                &st.params,
                def,
            )
            .await?;
            ran.push((actor, st.id, c, written));
        }
        let reason = d.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
        let reason = reason.map(|r| {
            r.chars()
                .take(pnex_core::ontology::proposal::REASON_MAX)
                .collect()
        });
        let done = proposals::mark_accepted(&txn, org_id, actor, proposal, &v.id, reason).await?;
        proposals::decided_changes(&txn, org_id, actor, &done, ProposalStatus::Accepted).await?;
        txn.execute_raw(stmt(
            "UPDATE proposals SET status = 'accepted', decided_by = $3, decided_at = now() \
             WHERE org_id = $1 AND scenario_id = $2 AND status = 'draft'",
            vec![org_id.into(), id.into(), actor.user_id.into()],
        ))
        .await?;
        txn.execute_raw(stmt(
            "UPDATE scenarios SET status = 'merged' WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
        txn.commit().await?;
        changes::flush();
        Ok::<_, OntologyError>(ran)
    })
    .await?;
    // After the commit: each action is heard and journaled as if run alone.
    for (actor, run_id, c, written) in ran {
        let flows = actions::listeners(db, org_id, &c.object.type_key, &c.action).await?;
        let event = ActionEvent {
            invocation_id: run_id,
            object_id: c.object.id,
            object_type: c.object.type_key.clone(),
            object_title: c.object.title.clone(),
            action: c.action.key.clone(),
            params: c.params.clone(),
            by: Some(by.to_string()),
            interface: c.action.interface.clone(),
            ts_ms: chrono::Utc::now().timestamp_millis(),
        };
        let flows_unreached = match flows.is_empty() {
            true => false,
            false => actions::publish(valkey.clone(), org_id, &event)
                .await
                .is_err(),
        };
        let out = ActionInvocation {
            invocation_id: run_id,
            flows_unreached,
            flows,
            written: !c.action.writes.is_empty(),
            proposed: false,
            links_opened: written.links_opened,
            links_closed: written.links_closed,
        };
        actions::journal(org_id, &actor, &c.object, &event, &out);
    }
    Ok(())
}

/// A person rejects the merge: the scenario is thrown away, its steps keep the reason.
pub async fn reject(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    proposal: Uuid,
) -> Result<()> {
    let v = of_proposal(db, org_id, proposal).await?;
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "UPDATE proposals SET status = 'rejected', decided_by = $3, decided_at = now() \
         WHERE org_id = $1 AND scenario_id = $2 AND status = 'draft'",
        vec![
            org_id.into(),
            Uuid::parse_str(&v.id).unwrap_or_default().into(),
            actor.user_id.into(),
        ],
    ))
    .await?;
    txn.execute_raw(stmt(
        "UPDATE scenarios SET status = 'discarded' WHERE org_id = $1 AND proposal_id = $2",
        vec![org_id.into(), proposal.into()],
    ))
    .await?;
    txn.commit().await?;
    Ok(())
}
