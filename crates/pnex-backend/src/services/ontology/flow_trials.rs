//! Flow trials (ontology-evolution.md D1449): a flow of a branch runs once on a chosen object,
//! inside a scenario. Its writes become `flow_write` steps of the scenario, its reads see the
//! data as the scenario leaves it. Nothing real is written before the scenario merges.

use pnex_core::flow::{
    trial_graph, FlowGraph, FlowNodeKind, FlowTrialInput, FlowTrialStatus, FlowTrialView,
};
use pnex_core::ontology::aggregate::AggregateResult;
use pnex_core::ontology::flow::{
    FlowLinkRequest, FlowNodeRef, FlowQueryReply, FlowQueryRequest, FlowUpsertAck,
    FlowUpsertRequest,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    Statement,
};
use serde_json::Value;
use uuid::Uuid;

use super::flow_nodes::{self, NodeError};
use super::{objects, scenarios, Actor, OntologyError};

/// The node kinds whose writes a scenario keeps as steps.
pub(crate) const UPSERT: &str = "object_upsert";
pub(crate) const LINK: &str = "link_upsert";

fn json(e: serde_json::Error) -> NodeError {
    OntologyError::Db(sea_orm::DbErr::Json(e.to_string())).into()
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// The trial a node of `r` belongs to: its scenario, its author and its graph. Any status: a
/// merge replays the steps of a trial that ended.
struct Trial {
    scenario: Uuid,
    by: Option<i64>,
    running: bool,
    graph: Value,
}

async fn trial(db: &impl ConnectionTrait, r: &FlowNodeRef) -> Result<Option<Trial>, NodeError> {
    let Some(id) = r.trial_id.as_deref().and_then(|t| Uuid::parse_str(t).ok()) else {
        return Ok(None);
    };
    let row = db
        .query_one_raw(stmt(
            "SELECT scenario_id, created_by, status, graph FROM flow_trials \
             WHERE id = $1 AND org_id = $2 AND flow_id = $3",
            vec![id.into(), r.org_id.into(), r.flow_id.into()],
        ))
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(Trial {
        scenario: row.try_get("", "scenario_id")?,
        by: row.try_get("", "created_by")?,
        running: row.try_get::<String>("", "status")? == "running",
        graph: row.try_get("", "graph")?,
    }))
}

/// The node of a trial named by `r`, read from the graph the trial runs; never from the
/// deployed version, which the branch has not changed yet.
pub(crate) async fn node(
    db: &impl ConnectionTrait,
    r: &FlowNodeRef,
) -> Result<FlowNodeKind, NodeError> {
    let t = trial(db, r).await?.ok_or(NodeError::NotDeployed)?;
    let graph: FlowGraph = serde_json::from_value(t.graph).map_err(|_| NodeError::NotDeployed)?;
    graph
        .nodes
        .into_iter()
        .find(|n| n.id == r.node_id)
        .map(|n| n.kind)
        .ok_or(NodeError::NotDeployed)
}

/// The person who started the trial: its nodes read and write with their rights.
pub(crate) async fn author(
    db: &impl ConnectionTrait,
    r: &FlowNodeRef,
) -> Result<Option<i64>, NodeError> {
    let t = trial(db, r).await?.ok_or(NodeError::NotDeployed)?;
    t.by.map(Some).ok_or(NodeError::NotDeployed)
}

/// The running trial of `r` and the author as a person of the org.
async fn running(db: &DatabaseConnection, r: &FlowNodeRef) -> Result<(Uuid, Actor), NodeError> {
    let t = trial(db, r).await?.ok_or(NodeError::NotDeployed)?;
    let by = t.by.filter(|_| t.running).ok_or(NodeError::NotDeployed)?;
    if let Some(id) = r.trial_id.as_deref() {
        heard(id);
    }
    let role = crate::models::_entities::organization_members::Entity::find()
        .filter(crate::models::_entities::organization_members::Column::UserId.eq(by))
        .filter(crate::models::_entities::organization_members::Column::OrgId.eq(r.org_id))
        .one(db)
        .await?
        .ok_or(NodeError::NotDeployed)?
        .role;
    let grants = crate::services::iam::store::grants(db, r.org_id, by, Some(&role))
        .await
        .map_err(OntologyError::from)?;
    Ok((
        t.scenario,
        Actor {
            transitions: super::TransitionRights::Grants(grants),
            ..Actor::manual(by, role)
        },
    ))
}

/// An `object_upsert` of a trial: played in the scenario, kept as its next step.
pub async fn upsert(
    db: &DatabaseConnection,
    req: &FlowUpsertRequest,
) -> Result<FlowUpsertAck, NodeError> {
    let (scenario, actor) = running(db, &req.node).await?;
    let request = serde_json::to_value(req).map_err(json)?;
    let reply =
        scenarios::flow_step(db, req.node.org_id, &actor, scenario, UPSERT, request).await?;
    serde_json::from_value(reply).map_err(json)
}

/// A `link_upsert` of a trial: played in the scenario, kept as its next step.
pub async fn link(db: &DatabaseConnection, req: &FlowLinkRequest) -> Result<Value, NodeError> {
    let (scenario, actor) = running(db, &req.node).await?;
    let request = serde_json::to_value(req).map_err(json)?;
    scenarios::flow_step(db, req.node.org_id, &actor, scenario, LINK, request).await
}

/// An `ontology_query` of a trial: it reads the data as the scenario leaves it.
pub async fn query(
    db: &DatabaseConnection,
    req: &FlowQueryRequest,
) -> Result<FlowQueryReply, NodeError> {
    let (scenario, actor) = running(db, &req.node).await?;
    scenarios::flow_read(db, req.node.org_id, &actor, scenario, async |txn| {
        flow_nodes::query_on(db, txn, req, false).await
    })
    .await
}

/// An `ontology_aggregate` of a trial: it reads the data as the scenario leaves it.
pub async fn aggregate(
    db: &DatabaseConnection,
    req: &FlowQueryRequest,
) -> Result<AggregateResult, NodeError> {
    let (scenario, actor) = running(db, &req.node).await?;
    scenarios::flow_read(db, req.node.org_id, &actor, scenario, async |txn| {
        flow_nodes::aggregate_on(db, txn, req, false).await
    })
    .await
}

/// Plays a kept write on `txn`: the object it created gets the same id each time.
pub(crate) async fn play<C: ConnectionTrait + sea_orm::TransactionTrait>(
    db: &DatabaseConnection,
    txn: &C,
    node: &str,
    request: &Value,
    seed: Uuid,
) -> Result<Value, NodeError> {
    objects::with_id(seed, async {
        match node {
            UPSERT => {
                let req: FlowUpsertRequest =
                    serde_json::from_value(request.clone()).map_err(json)?;
                let (ack, _) = flow_nodes::upsert_on(db, txn, &req).await?;
                serde_json::to_value(ack).map_err(json)
            }
            LINK => {
                let req: FlowLinkRequest = serde_json::from_value(request.clone()).map_err(json)?;
                flow_nodes::link_on(db, txn, &req, true).await
            }
            _ => Err(NodeError::NotDeployed),
        }
    })
    .await
}

/// The object a kept write names, for the list of steps: the object written, else the
/// source of the link.
pub(crate) fn object_of(node: &str, request: &Value, reply: &Value) -> Option<Uuid> {
    let id = match node {
        UPSERT => reply.pointer("/object/id"),
        _ => request.get("source_id"),
    };
    id.and_then(Value::as_str)
        .and_then(|i| Uuid::parse_str(i).ok())
}

/// Starts a trial of a flow in the open scenario `scenario`, by a person: the flow as the
/// scenario's branch leaves it, its trigger fed by the object chosen. The nodes out of the
/// allowlist are kept as blocked (D1449).
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    scenario: Uuid,
    input: &FlowTrialInput,
) -> super::Result<FlowTrialView> {
    if actor.performer != Some(pnex_core::ontology::schema::Performer::Human) {
        return Err(OntologyError::WriteForbidden);
    }
    let branch = scenarios::open_branch(db, org_id, scenario).await?;
    let object_id = Uuid::parse_str(input.object_id.trim())
        .map_err(|_| super::invalid("object_id", pnex_core::err_codes::FIELD_INVALID_UUID))?;
    let object = objects::get(db, org_id, object_id).await?;
    let graph = super::branches::flow_graph(db, org_id, actor, branch, input.flow_id).await?;
    let graph: FlowGraph = serde_json::from_value(graph)
        .map_err(|_| super::invalid("flow_id", pnex_core::err_codes::FIELD_INVALID))?;
    // The message the trigger sends when a person changes the object.
    let event = serde_json::json!({
        "event": "object", "action": "object.update", "object_id": object.id,
        "object_type": object.type_key, "changed": [],
    });
    let (graph, blocked) = trial_graph(&graph, &input.trigger, &event)
        .map_err(|_| super::invalid("trigger", pnex_core::err_codes::FIELD_INVALID))?;
    let id = Uuid::new_v4();
    let row = db
        .query_one_raw(stmt(
            "INSERT INTO flow_trials (id, org_id, scenario_id, flow_id, object_id, graph, \
               blocked, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING created_at",
            vec![
                id.into(),
                org_id.into(),
                scenario.into(),
                input.flow_id.into(),
                object_id.into(),
                serde_json::to_value(&graph).unwrap_or_default().into(),
                serde_json::to_value(&blocked).unwrap_or_default().into(),
                actor.user_id.into(),
            ],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    Ok(FlowTrialView {
        id: id.to_string(),
        scenario_id: scenario.to_string(),
        flow_id: input.flow_id,
        object_id: object_id.to_string(),
        status: FlowTrialStatus::Running,
        blocked,
        created_at: row
            .try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", "created_at")?
            .to_rfc3339(),
    })
}

/// Ends a trial: its nodes are refused from now on; its steps stay in the scenario.
pub async fn finish(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    status: FlowTrialStatus,
) -> super::Result<()> {
    let status = match status {
        FlowTrialStatus::Running => {
            return Err(super::invalid(
                "status",
                pnex_core::err_codes::FIELD_INVALID,
            ))
        }
        FlowTrialStatus::Done => "done",
        FlowTrialStatus::Failed => "failed",
    };
    db.execute_raw(stmt(
        "UPDATE flow_trials SET status = $3, ended_at = now() \
         WHERE org_id = $1 AND id = $2 AND status = 'running'",
        vec![org_id.into(), id.into(), status.into()],
    ))
    .await?;
    Ok(())
}

/// Quiet time after which a trial is over: its last node call ended this long ago.
const QUIET: std::time::Duration = std::time::Duration::from_millis(1500);
/// Longest run of a trial.
const CAP: std::time::Duration = std::time::Duration::from_secs(15);

/// The last node call of each running trial (this process).
// shortcut: per pod; a node call that reaches another pod does not delay the end here.
// Move to Valkey if trials ever run behind several pods.
static HEARD: std::sync::Mutex<Option<std::collections::HashMap<String, std::time::Instant>>> =
    std::sync::Mutex::new(None);

fn heard(id: &str) {
    let mut g = HEARD.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(Default::default)
        .insert(id.to_string(), std::time::Instant::now());
}

fn last_heard(id: &str) -> Option<std::time::Instant> {
    let g = HEARD.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(id).copied())
}

fn forget(id: &str) {
    let mut g = HEARD.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(m) = g.as_mut() {
        m.remove(id);
    }
}

/// Runs the trial `id` once in its own runtime process, then ends it: done once its
/// nodes went quiet, failed when the runtime cannot start or runs past the cap.
pub async fn run(
    db: &DatabaseConnection,
    settings: &crate::services::flow::FlowSettings,
    org_id: i64,
    id: Uuid,
) -> super::Result<()> {
    let key = id.to_string();
    let status = match launch(db, settings, org_id, id, &key).await {
        Ok(true) => FlowTrialStatus::Done,
        Ok(false) => FlowTrialStatus::Failed,
        Err(e) => {
            tracing::warn!(error = %e, trial = %id, "flow trial did not run");
            FlowTrialStatus::Failed
        }
    };
    forget(&key);
    finish(db, org_id, id, status).await
}

/// Starts the runtime on the trial graph and waits for its end. `false`: past the cap.
async fn launch(
    db: &DatabaseConnection,
    settings: &crate::services::flow::FlowSettings,
    org_id: i64,
    id: Uuid,
    key: &str,
) -> Result<bool, String> {
    use crate::models::_entities::{flow_versions, flows};
    let err = |e: sea_orm::DbErr| e.to_string();
    let row = db
        .query_one_raw(stmt(
            "SELECT flow_id, graph FROM flow_trials WHERE id = $1 AND org_id = $2",
            vec![id.into(), org_id.into()],
        ))
        .await
        .map_err(err)?
        .ok_or("trial not found")?;
    let flow_id: i64 = row.try_get("", "flow_id").map_err(err)?;
    let flow = flows::Entity::find_by_id(flow_id)
        .filter(flows::Column::OrgId.eq(org_id))
        .one(db)
        .await
        .map_err(err)?
        .ok_or("flow not found")?;
    let mut version = flow_versions::Entity::find()
        .filter(flow_versions::Column::FlowId.eq(flow_id))
        .order_by_desc(flow_versions::Column::VersionNumber)
        .one(db)
        .await
        .map_err(err)?
        .ok_or("flow has no version")?;
    version.graph = row.try_get("", "graph").map_err(err)?;
    let graph: FlowGraph =
        serde_json::from_value(version.graph.clone()).map_err(|e| e.to_string())?;
    let meta = pnex_core::flow::FlowArtifactMeta {
        flow_id,
        version_number: version.version_number,
        org_id,
        o2_org: String::new(),
    };
    let (fns, _) = crate::services::functions::resolve_for_projection(db, &[(flow, version)])
        .await
        .map_err(err)?;
    let mut entries = pnex_core::to_red_flows_json_with(&graph, &meta, &fns);
    pnex_core::flow::stamp_trial(&mut entries, key);

    let dir = std::env::temp_dir().join(format!("pnex-flow-trial-{key}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("flows.json");
    std::fs::write(&file, entries.to_string()).map_err(|e| e.to_string())?;
    let program = crate::services::flow_supervisor::resolve_program(&settings.runtime_cmd);
    let mut cmd = tokio::process::Command::new(&program);
    cmd.arg(&file)
        .arg("--flow")
        .arg("--home")
        .arg(&dir)
        .env_clear()
        .kill_on_drop(true)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::services::flow_supervisor::apply_runtime_env(&mut cmd, settings);
    let started = std::time::Instant::now();
    let mut child = cmd.spawn().map_err(|e| format!("runtime launch: {e}"))?;
    let ended = loop {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        if let Ok(Some(status)) = child.try_wait() {
            break status.success();
        }
        let since = last_heard(key).unwrap_or(started);
        if started.elapsed() > QUIET && since.elapsed() > QUIET {
            break true;
        }
        if started.elapsed() > CAP {
            break false;
        }
    };
    let _ = child.kill().await;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(ended)
}

/// Trials of a scenario listed at most, newest first.
const TRIALS_MAX: i64 = 200;

/// The trials of the scenario `scenario`, newest first.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    scenario: Uuid,
) -> super::Result<Vec<FlowTrialView>> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT id, flow_id, object_id, status, blocked, created_at FROM flow_trials \
             WHERE org_id = $1 AND scenario_id = $2 ORDER BY created_at DESC LIMIT $3",
            vec![org_id.into(), scenario.into(), TRIALS_MAX.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let status = match r.try_get::<String>("", "status")?.as_str() {
                "running" => FlowTrialStatus::Running,
                "done" => FlowTrialStatus::Done,
                _ => FlowTrialStatus::Failed,
            };
            Ok(FlowTrialView {
                id: r.try_get::<Uuid>("", "id")?.to_string(),
                scenario_id: scenario.to_string(),
                flow_id: r.try_get("", "flow_id")?,
                object_id: r.try_get::<Uuid>("", "object_id")?.to_string(),
                status,
                blocked: serde_json::from_value(r.try_get("", "blocked")?).unwrap_or_default(),
                created_at: r
                    .try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", "created_at")?
                    .to_rfc3339(),
            })
        })
        .collect()
}
