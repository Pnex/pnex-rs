//! Runs of exposed flows (business-automation.md §3.4–3.6): the call that starts one, its
//! wait, its answer, and the caller whose rights its nodes use (D1422).

use std::collections::BTreeMap;
use std::time::Duration;

use pnex_core::flow::{FlowGraph, FlowNodeKind};
use pnex_core::flow_api::{ApiCallEvent, ApiInConfig, ApiMethod, FlowApiOut, RunStatus};
use pnex_core::ontology::flow::FlowNodeRef;
use redis::aio::ConnectionManager;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement, TransactionTrait,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::services::db_lock::{ns, xact_lock};
use crate::services::flow_events;
use crate::services::ontology::flow_nodes::{deployed, NodeError};

/// An idempotency key gives the same run for this long (requirement 2).
const IDEMPOTENT: &str = "24 hours";
/// Largest answer kept with its run.
const OUTPUT_MAX: usize = 1 << 20;
const POLL: Duration = Duration::from_millis(250);
const HAS_API_IN: &str = r#"{"nodes":[{"kind":"api_in"}]}"#;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// One deployed `api_in` node.
#[derive(Debug, Clone)]
pub struct Exposure {
    pub flow_id: i64,
    pub flow_name: String,
    pub version: i64,
    pub node_id: String,
    pub config: ApiInConfig,
}

/// The deployed `api_in` nodes of the org, `but` one flow.
pub async fn exposures(
    db: &impl ConnectionTrait,
    org_id: i64,
    but: Option<i64>,
) -> Result<Vec<Exposure>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT f.id, f.name, v.version_number, v.graph FROM flows f \
             JOIN flow_versions v ON v.id = f.deployed_version_id \
             WHERE f.org_id = $1 AND f.status = $2 AND v.graph @> $3::jsonb \
               AND f.id <> $4",
            vec![
                org_id.into(),
                pnex_core::FLOW_STATUS_DEPLOYED.into(),
                HAS_API_IN.into(),
                but.unwrap_or(0).into(),
            ],
        ))
        .await?;
    let mut out = Vec::new();
    for row in rows {
        let graph: Value = row.try_get("", "graph")?;
        let Ok(graph) = serde_json::from_value::<FlowGraph>(graph) else {
            continue;
        };
        for n in graph.nodes {
            if let FlowNodeKind::ApiIn { config } = n.kind {
                out.push(Exposure {
                    flow_id: row.try_get("", "id")?,
                    flow_name: row.try_get("", "name")?,
                    version: row.try_get("", "version_number")?,
                    node_id: n.id,
                    config,
                });
            }
        }
    }
    Ok(out)
}

/// The exposure that takes this call, with the values of its path. A literal segment wins
/// over a `{param}` one.
pub fn route_of<'a>(
    list: &'a [Exposure],
    method: ApiMethod,
    path: &str,
) -> Option<(&'a Exposure, BTreeMap<String, String>)> {
    let literals = |e: &Exposure| {
        e.config
            .route
            .split('/')
            .filter(|s| !s.starts_with('{'))
            .count()
    };
    list.iter()
        .filter(|e| e.config.method == method)
        .filter_map(|e| pnex_core::flow_api::match_route(&e.config.route, path).map(|v| (e, v)))
        .max_by_key(|(e, _)| literals(e))
}

/// A run as its caller reads it.
#[derive(Debug, Clone)]
pub struct Run {
    pub id: Uuid,
    pub flow_id: i64,
    pub caller_id: i64,
    pub status: RunStatus,
    pub output: Option<Value>,
    pub error: Option<String>,
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    pub finished_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

const RUN_COLUMNS: &str = "id, flow_id, caller_id, status, output, error, created_at, finished_at";

fn run_of(row: &sea_orm::QueryResult) -> Result<Run, DbErr> {
    let status: String = row.try_get("", "status")?;
    Ok(Run {
        id: row.try_get("", "id")?,
        flow_id: row.try_get("", "flow_id")?,
        caller_id: row.try_get("", "caller_id")?,
        status: RunStatus::parse(&status).unwrap_or(RunStatus::Failed),
        output: row.try_get("", "output")?,
        error: row.try_get("", "error")?,
        created_at: row.try_get("", "created_at")?,
        finished_at: row.try_get("", "finished_at")?,
    })
}

pub async fn get(db: &impl ConnectionTrait, org_id: i64, id: Uuid) -> Result<Option<Run>, DbErr> {
    db.query_one_raw(stmt(
        &format!("SELECT {RUN_COLUMNS} FROM flow_runs WHERE id = $1 AND org_id = $2"),
        vec![id.into(), org_id.into()],
    ))
    .await?
    .as_ref()
    .map(run_of)
    .transpose()
}

/// Starts a run and hands its call to the flow, in one transaction. With an idempotency
/// key seen in the last 24 hours, the run of that key instead.
pub async fn start(
    db: &DatabaseConnection,
    valkey: Option<ConnectionManager>,
    org_id: i64,
    caller_id: i64,
    exposure: &Exposure,
    input: Map<String, Value>,
    idempotency_key: Option<&str>,
) -> Result<Run, DbErr> {
    let txn = db.begin().await?;
    if let Some(key) = idempotency_key {
        // Two calls with one key at once: the second waits, then finds the first.
        xact_lock(&txn, ns::FLOW_RUNS, org_id).await?;
        let found = txn
            .query_one_raw(stmt(
                &format!(
                    "SELECT {RUN_COLUMNS} FROM flow_runs WHERE org_id = $1 AND caller_id = $2 \
                     AND idempotency_key = $3 AND flow_id = $4 AND created_at > now() - interval '{IDEMPOTENT}' \
                     ORDER BY created_at DESC LIMIT 1"
                ),
                vec![org_id.into(), caller_id.into(), key.into(), exposure.flow_id.into()],
            ))
            .await?;
        if let Some(row) = found {
            let run = run_of(&row)?;
            txn.commit().await?;
            return Ok(run);
        }
    }
    let id = Uuid::new_v4();
    let row = txn
        .query_one_raw(stmt(
            &format!(
                "INSERT INTO flow_runs (id, org_id, flow_id, version, node_id, caller_id, status, \
                   input, idempotency_key) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
                 RETURNING {RUN_COLUMNS}"
            ),
            vec![
                id.into(),
                org_id.into(),
                exposure.flow_id.into(),
                exposure.version.into(),
                exposure.node_id.clone().into(),
                caller_id.into(),
                RunStatus::Queued.as_str().into(),
                Value::Object(input.clone()).into(),
                idempotency_key.map(str::to_string).into(),
            ],
        ))
        .await?
        .ok_or_else(|| DbErr::RecordNotInserted)?;
    let event = ApiCallEvent {
        run_id: id.to_string(),
        flow_id: exposure.flow_id,
        node_id: exposure.node_id.clone(),
        input,
    };
    flow_events::record(&txn, org_id, flow_events::API_CALL, &event).await?;
    txn.commit().await?;
    flow_events::publish(db, valkey, org_id).await?;
    run_of(&row)
}

/// The run once it is over, or as it is after `timeout`.
pub async fn wait(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    timeout: Duration,
) -> Result<Option<Run>, DbErr> {
    let until = tokio::time::Instant::now() + timeout;
    loop {
        let run = get(db, org_id, id).await?;
        if run.as_ref().is_none_or(|r| r.status.is_over()) || tokio::time::Instant::now() >= until {
            return Ok(run);
        }
        // shortcut: polls the row; wake on a Valkey channel if many calls wait at once.
        tokio::time::sleep(POLL).await;
    }
}

/// Cancels a run that is not over (D1423: a sync call past its wait).
pub async fn cancel(db: &impl ConnectionTrait, id: Uuid) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE flow_runs SET status = 'cancelled', finished_at = now() \
         WHERE id = $1 AND status IN ('queued', 'running')",
        vec![id.into()],
    ))
    .await?;
    Ok(())
}

/// The flow received these runs.
pub async fn mark_running(db: &impl ConnectionTrait, ids: Vec<Uuid>) -> Result<(), DbErr> {
    if ids.is_empty() {
        return Ok(());
    }
    db.execute_raw(stmt(
        "UPDATE flow_runs SET status = 'running' WHERE id = ANY($1) AND status = 'queued'",
        vec![ids.into()],
    ))
    .await?;
    Ok(())
}

/// The caller of the run of `node.run_id`, while the run is not over.
async fn live(db: &impl ConnectionTrait, node: &FlowNodeRef) -> Result<Option<i64>, DbErr> {
    let Some(id) = node.run_id.as_deref().and_then(|r| Uuid::parse_str(r).ok()) else {
        return Ok(None);
    };
    let row = db
        .query_one_raw(stmt(
            "SELECT caller_id FROM flow_runs WHERE id = $1 AND org_id = $2 AND flow_id = $3 \
             AND status IN ('queued', 'running')",
            vec![id.into(), node.org_id.into(), node.flow_id.into()],
        ))
        .await?;
    row.map(|r| r.try_get("", "caller_id")).transpose()
}

/// `api_out`: the first answer of a live run of this flow ends it. A message without one
/// is dropped (a late answer, a run cancelled at the end of its wait).
pub async fn answer(db: &DatabaseConnection, out: &FlowApiOut) -> Result<(), NodeError> {
    let FlowNodeKind::ApiOut { .. } = deployed(db, &out.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    let Some(id) = out
        .node
        .run_id
        .as_deref()
        .and_then(|r| Uuid::parse_str(r).ok())
    else {
        return Ok(());
    };
    let size = serde_json::to_vec(&out.body).map_or(usize::MAX, |b| b.len());
    let (status, output, error) = match size <= OUTPUT_MAX {
        true => (RunStatus::Succeeded, Some(out.body.clone()), None),
        false => (RunStatus::Failed, None, Some("output larger than 1 MiB")),
    };
    db.execute_raw(stmt(
        "UPDATE flow_runs SET status = $1, output = $2, error = $3, finished_at = now() \
         WHERE id = $4 AND org_id = $5 AND flow_id = $6 AND status IN ('queued', 'running')",
        vec![
            status.as_str().into(),
            output.into(),
            error.map(str::to_string).into(),
            id.into(),
            out.node.org_id.into(),
            out.node.flow_id.into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Whose rights a node acts with: the caller of its run in an exposed flow, `None` in a
/// flow that is not exposed. A node of an exposed flow outside a live run is refused, so
/// it never falls back on the rights of who deployed (D1422).
pub async fn caller_of(
    db: &impl ConnectionTrait,
    node: &FlowNodeRef,
) -> Result<Option<i64>, NodeError> {
    if let Some(caller) = live(db, node).await? {
        return Ok(Some(caller));
    }
    let exposed = db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM flows f JOIN flow_versions v ON v.id = f.deployed_version_id \
             WHERE f.id = $1 AND f.org_id = $2 AND v.graph @> $3::jsonb",
            vec![node.flow_id.into(), node.org_id.into(), HAS_API_IN.into()],
        ))
        .await?
        .is_some();
    match exposed || node.run_id.is_some() {
        true => Err(NodeError::OutsideRun),
        false => Ok(None),
    }
}

/// The caller's grants, when they still belong to the org and hold `permission`.
pub async fn caller_grants(
    db: &impl ConnectionTrait,
    org_id: i64,
    caller: i64,
    permission: &'static str,
) -> Result<crate::services::iam::Grants, NodeError> {
    crate::services::iam::store::member_grants(db, org_id, caller)
        .await?
        .filter(|g| g.can(permission))
        .ok_or(NodeError::Denied(permission))
}

/// What the caller of a run may do and read, when a node acts for one (D1422).
pub struct CallerRights {
    pub user: i64,
    pub grants: crate::services::iam::Grants,
    /// Their classification by role, markings and visible rows.
    pub hide: crate::services::ontology::redact::Redaction,
}

/// [`caller_of`] with the caller's rights; `permission` is the one the node needs.
pub async fn caller_rights(
    db: &impl ConnectionTrait,
    node: &FlowNodeRef,
    permission: &'static str,
) -> Result<Option<CallerRights>, NodeError> {
    let Some(user) = caller_of(db, node).await? else {
        return Ok(None);
    };
    let grants = caller_grants(db, node.org_id, user, permission).await?;
    let hide = crate::services::ontology::redact::Redaction::of(|p| grants.can(p))
        .with_markings(db, node.org_id, user)
        .await?;
    Ok(Some(CallerRights { user, grants, hide }))
}

impl CallerRights {
    /// Refuses an object the caller may not read: a write on it would reveal it.
    pub async fn sees(
        &self,
        db: &impl ConnectionTrait,
        org_id: i64,
        id: &str,
    ) -> Result<(), NodeError> {
        let marked = self.hide.objects.as_ref().is_some_and(|o| o.contains(id));
        let out = match Uuid::parse_str(id) {
            Ok(u) => !crate::services::ontology::row_policies::out_of_rows(
                db,
                org_id,
                self.hide.rules(),
                [u].into(),
            )
            .await?
            .is_empty(),
            Err(_) => false,
        };
        match marked || out {
            true => Err(crate::services::ontology::OntologyError::NotFound.into()),
            false => Ok(()),
        }
    }
}

/// Deploy gate (D1422, requirement 12): who deploys may expose, the flow holds only nodes
/// that act with the caller's rights, and no other flow takes its route.
pub async fn deploy_violations(
    db: &impl ConnectionTrait,
    org: &crate::auth::OrgContext,
    flow_id: i64,
    graph: &FlowGraph,
) -> Result<Vec<pnex_core::FlowViolation>, DbErr> {
    use pnex_core::{err_codes, flow_api, FlowViolation};
    let ins: Vec<_> = graph
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            FlowNodeKind::ApiIn { config } => Some((n, config)),
            _ => None,
        })
        .collect();
    let Some((first, _)) = ins.first() else {
        return Ok(Vec::new());
    };
    let mut v = Vec::new();
    if !org.can(flow_api::EXPOSE) {
        v.push(FlowViolation::with_args(
            Some(first.id.as_str()),
            err_codes::ACCESS_DENIED,
            "the person deploying may not expose a flow",
            serde_json::json!({ "permission": flow_api::EXPOSE }),
        ));
    }
    for n in graph
        .nodes
        .iter()
        .filter(|n| !flow_api::may_be_exposed(&n.kind))
    {
        let kind = flow_api::kind_name(&n.kind);
        v.push(FlowViolation::with_args(
            Some(n.id.as_str()),
            err_codes::FLOW_API_NODE_NOT_ALLOWED,
            &format!("an exposed flow cannot hold a {kind} node"),
            serde_json::json!({ "kind": kind }),
        ));
    }
    let others = exposures(db, org.org.id, Some(flow_id)).await?;
    for (i, (n, c)) in ins.iter().enumerate() {
        let shape = flow_api::route_shape(&c.route);
        let same = |r: &str, m| m == c.method && flow_api::route_shape(r) == shape;
        let taken = others
            .iter()
            .find(|e| same(&e.config.route, e.config.method))
            .map(|e| e.flow_name.clone())
            .or_else(|| {
                ins[..i]
                    .iter()
                    .any(|(_, o)| same(&o.route, o.method))
                    .then(|| String::new())
            });
        if let Some(flow) = taken {
            v.push(FlowViolation::with_args(
                Some(n.id.as_str()),
                err_codes::FLOW_API_ROUTE_TAKEN,
                "another flow already takes this route",
                serde_json::json!({ "flow": flow }),
            ));
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exposure(route: &str, method: ApiMethod) -> Exposure {
        Exposure {
            flow_id: 1,
            flow_name: route.into(),
            version: 1,
            node_id: "in".into(),
            config: ApiInConfig {
                route: route.into(),
                method,
                ..Default::default()
            },
        }
    }

    #[test]
    fn a_literal_route_wins_over_a_param() {
        let list = [
            exposure("orders/{id}", ApiMethod::Get),
            exposure("orders/open", ApiMethod::Get),
            exposure("orders/{id}", ApiMethod::Post),
        ];
        let (e, _) = route_of(&list, ApiMethod::Get, "orders/open").unwrap();
        assert_eq!(e.config.route, "orders/open");
        let (e, values) = route_of(&list, ApiMethod::Get, "orders/12").unwrap();
        assert_eq!(
            (e.config.route.as_str(), values["id"].as_str()),
            ("orders/{id}", "12")
        );
        assert!(route_of(&list, ApiMethod::Post, "orders").is_none());
    }
}
