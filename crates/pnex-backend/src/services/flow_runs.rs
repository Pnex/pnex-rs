//! Runs of exposed flows (business-automation.md §3.4–3.6): the call that starts one, its
//! wait, its answer, and the caller whose rights its nodes use (D1422). A run that made a
//! proposal waits for the person who decides it, and its caller hears of it (D1424, D1425).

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
use crate::services::secrets::Keyring;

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
    /// The `api_out` nodes of its flow: the answers it may give.
    pub answers: Vec<pnex_core::flow_api::ApiOutConfig>,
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
        let answers: Vec<_> = graph
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                FlowNodeKind::ApiOut { config } => Some(config.clone()),
                _ => None,
            })
            .collect();
        for n in graph.nodes {
            if let FlowNodeKind::ApiIn { config } = n.kind {
                out.push(Exposure {
                    flow_id: row.try_get("", "id")?,
                    flow_name: row.try_get("", "name")?,
                    version: row.try_get("", "version_number")?,
                    node_id: n.id,
                    config,
                    answers: answers.clone(),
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
    /// Set while the run waits for a person.
    pub waiting: Option<Waiting>,
}

/// The proposal a run waits for, as its caller may see it: never who the person is.
#[derive(Debug, Clone)]
pub struct Waiting {
    pub proposal_id: Uuid,
    /// `user`, `team`, `role` or `agent`; none means any member who may decide.
    pub assignee_kind: Option<String>,
    pub due_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

/// A run of an exposed flow, as its caller reads it.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct FlowRunView {
    #[schema(format = "uuid")]
    pub id: String,
    pub flow_id: i64,
    pub status: RunStatus,
    /// The answer of `api_out`, once the run succeeded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The proposal the run waits for, while it is `waiting_human`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<FlowRunProposal>,
    #[schema(format = "date-time")]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = "date-time")]
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct FlowRunProposal {
    #[schema(format = "uuid")]
    pub id: String,
    /// `user`, `team`, `role` or `agent`; absent when any member who may decide can.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = "date-time")]
    pub due_at: Option<String>,
}

impl From<&Run> for FlowRunView {
    fn from(r: &Run) -> Self {
        Self {
            id: r.id.to_string(),
            flow_id: r.flow_id,
            status: r.status,
            output: r.output.clone(),
            error: r.error.clone(),
            proposal: r.waiting.as_ref().map(|w| FlowRunProposal {
                id: w.proposal_id.to_string(),
                assignee_kind: w.assignee_kind.clone(),
                due_at: w.due_at.map(|t| t.to_rfc3339()),
            }),
            created_at: r.created_at.to_rfc3339(),
            finished_at: r.finished_at.map(|t| t.to_rfc3339()),
        }
    }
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
        waiting: None,
    })
}

pub async fn get(db: &impl ConnectionTrait, org_id: i64, id: Uuid) -> Result<Option<Run>, DbErr> {
    let Some(mut run) = db
        .query_one_raw(stmt(
            &format!("SELECT {RUN_COLUMNS} FROM flow_runs WHERE id = $1 AND org_id = $2"),
            vec![id.into(), org_id.into()],
        ))
        .await?
        .as_ref()
        .map(run_of)
        .transpose()?
    else {
        return Ok(None);
    };
    if run.status == RunStatus::WaitingHuman {
        let row = db
            .query_one_raw(stmt(
                "SELECT p.id, p.assignee_kind, p.due_at FROM flow_runs r \
                 JOIN proposals p ON p.id = r.proposal_id WHERE r.id = $1",
                vec![id.into()],
            ))
            .await?;
        run.waiting = row
            .map(|r| -> Result<Waiting, DbErr> {
                Ok(Waiting {
                    proposal_id: r.try_get("", "id")?,
                    assignee_kind: r.try_get("", "assignee_kind")?,
                    due_at: r.try_get("", "due_at")?,
                })
            })
            .transpose()?;
    }
    Ok(Some(run))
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
    callback_url: Option<&str>,
    acts_as: Option<i64>,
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
            let id = run_of(&row)?.id;
            txn.commit().await?;
            return get(db, org_id, id)
                .await?
                .ok_or(DbErr::RecordNotFound(id.to_string()));
        }
    }
    let id = Uuid::new_v4();
    let row = txn
        .query_one_raw(stmt(
            &format!(
                "INSERT INTO flow_runs (id, org_id, flow_id, version, node_id, caller_id, status, \
                   input, idempotency_key, callback_url, acts_as) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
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
                callback_url.map(str::to_string).into(),
                acts_as.into(),
            ],
        ))
        .await?
        .ok_or_else(|| DbErr::RecordNotInserted)?;
    let event = ApiCallEvent {
        run_id: id.to_string(),
        flow_id: exposure.flow_id,
        node_id: exposure.node_id.clone(),
        input,
        decision: None,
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
        // A run that waits for a person answers at once: nobody decides within a call.
        let settled = |r: &Run| r.status.is_over() || r.status == RunStatus::WaitingHuman;
        if run.as_ref().is_none_or(settled) || tokio::time::Instant::now() >= until {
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

/// A node of a run made `proposal`: the run waits for the person who decides it (D1424).
/// The proposal row is locked first, so a decision made at the same moment is never missed.
pub async fn hold(
    db: &DatabaseConnection,
    valkey: Option<ConnectionManager>,
    node: &FlowNodeRef,
    proposal: &str,
) -> Result<(), DbErr> {
    let run = node.run_id.as_deref().and_then(|r| Uuid::parse_str(r).ok());
    let (Some(run), Ok(proposal)) = (run, Uuid::parse_str(proposal)) else {
        return Ok(());
    };
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "SELECT 1 FROM proposals WHERE id = $1 AND org_id = $2 FOR UPDATE",
        vec![proposal.into(), node.org_id.into()],
    ))
    .await?;
    let held = txn
        .execute_raw(stmt(
            "UPDATE flow_runs SET status = 'waiting_human', proposal_id = $1 \
             WHERE id = $2 AND org_id = $3 AND flow_id = $4 AND status IN ('queued', 'running')",
            vec![
                proposal.into(),
                run.into(),
                node.org_id.into(),
                node.flow_id.into(),
            ],
        ))
        .await?
        .rows_affected();
    // Decided already (a rule that accepts, a quick validator): the run resumes now.
    txn.execute_raw(stmt(
        "SELECT pnex_flow_runs_decided(ARRAY[$1]::uuid[])",
        vec![proposal.into()],
    ))
    .await?;
    txn.commit().await?;
    if held > 0 {
        flow_events::publish(db, valkey, node.org_id).await?;
    }
    Ok(())
}

/// Tries of one callback before PNeX stops: about four hours with the backoff.
const CALLBACK_TRIES: i32 = 8;
/// Callbacks one pass sends, all at once, and the most of them one org gets: slow addresses
/// hold neither the pass nor the other orgs.
const CALLBACK_BATCH: i64 = 100;
const CALLBACK_ORG_SHARE: i64 = 20;

/// Sends the callbacks that are due: one per state a caller has not heard of yet, signed
/// with the key of the flow. A failure tries again later, a refused address never.
pub async fn send_callbacks(db: &DatabaseConnection, ring: &Keyring) -> Result<usize, DbErr> {
    // The claim moves the next try forward: another pod skips these rows meanwhile.
    let rows = db
        .query_all_raw(stmt(
            "UPDATE flow_runs r SET callback_next_at = now() + interval '5 minutes' \
             FROM (SELECT id FROM flow_runs WHERE id IN ( \
                     SELECT id FROM (SELECT id, callback_next_at, row_number() OVER \
                         (PARTITION BY org_id ORDER BY callback_next_at NULLS FIRST) AS place \
                       FROM flow_runs WHERE callback_url IS NOT NULL \
                         AND callback_sent IS DISTINCT FROM status \
                         AND status NOT IN ('queued', 'running') AND callback_attempts < $1 \
                         AND (callback_next_at IS NULL OR callback_next_at <= now())) due \
                     WHERE place <= $3 ORDER BY place, callback_next_at NULLS FIRST LIMIT $2) \
                   AND (callback_next_at IS NULL OR callback_next_at <= now()) \
                   FOR UPDATE SKIP LOCKED) w \
             WHERE r.id = w.id \
             RETURNING r.id, r.org_id, r.status, r.callback_url, r.callback_attempts, \
               (SELECT f.callback_secret_id FROM flows f WHERE f.id = r.flow_id) AS secret_id",
            vec![
                CALLBACK_TRIES.into(),
                CALLBACK_BATCH.into(),
                CALLBACK_ORG_SHARE.into(),
            ],
        ))
        .await?;
    let client = pnex_core::egress::guarded(reqwest::Client::builder())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| DbErr::Custom(e.to_string()))?;
    let sent =
        futures_util::future::join_all(rows.iter().map(|row| send_one(db, ring, &client, row)));
    let mut count = 0;
    for sent in sent.await {
        match sent {
            Ok(sent) => count += usize::from(sent),
            // Tried again once its claim ends.
            Err(e) => tracing::warn!(error = %e, "flow run callback not sent"),
        }
    }
    Ok(count)
}

/// Whether the callback of `row` was delivered.
async fn send_one(
    db: &DatabaseConnection,
    ring: &Keyring,
    client: &reqwest::Client,
    row: &sea_orm::QueryResult,
) -> Result<bool, DbErr> {
    let id: Uuid = row.try_get("", "id")?;
    let org_id: i64 = row.try_get("", "org_id")?;
    let status: String = row.try_get("", "status")?;
    let url: String = row.try_get("", "callback_url")?;
    let attempts: i32 = row.try_get("", "callback_attempts")?;
    let secret: Option<Uuid> = row.try_get("", "secret_id")?;
    let Some(run) = get(db, org_id, id).await? else {
        return Ok(false);
    };
    let outcome = deliver(db, ring, client, org_id, secret, &url, &run).await;
    let sent = matches!(outcome, Delivery::Sent);
    let (sql, values): (&str, Vec<sea_orm::Value>) = match outcome {
        Delivery::Sent => (
            "UPDATE flow_runs SET callback_sent = $2, callback_attempts = 0, \
                     callback_next_at = NULL WHERE id = $1",
            vec![id.into(), status.into()],
        ),
        Delivery::Retry(why) => {
            tracing::warn!(%id, why, "flow run callback not delivered");
            let wait = 30_i64 << attempts.clamp(0, 10);
            (
                "UPDATE flow_runs SET callback_attempts = callback_attempts + 1, \
                     callback_next_at = now() + make_interval(secs => $2) WHERE id = $1",
                vec![id.into(), (wait as f64).into()],
            )
        }
        Delivery::Never(why) => {
            tracing::warn!(%id, why, "flow run callback refused");
            (
                "UPDATE flow_runs SET callback_attempts = $2 WHERE id = $1",
                vec![id.into(), CALLBACK_TRIES.into()],
            )
        }
    };
    db.execute_raw(stmt(sql, values)).await?;
    Ok(sent)
}

/// Days an ended run is kept, its input and output with it.
const KEPT_DAYS: i32 = 90;

/// Deletes the runs ended for longer than [`KEPT_DAYS`].
pub async fn purge(db: &impl ConnectionTrait) -> Result<u64, DbErr> {
    let r = db
        .execute_raw(stmt(
            "DELETE FROM flow_runs WHERE finished_at < now() - make_interval(days => $1)",
            vec![KEPT_DAYS.into()],
        ))
        .await?;
    Ok(r.rows_affected())
}

/// Deletes the ended runs whose input or output holds one of `values`: the id or a contact
/// of an erased object.
// shortcut: a run still waiting keeps its input until it ends and is purged, since it
// resumes on it; blank it if runs come to wait for months.
pub async fn forget(
    db: &impl ConnectionTrait,
    org_id: i64,
    values: Vec<String>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "DELETE FROM flow_runs WHERE org_id = $1 AND finished_at IS NOT NULL AND EXISTS ( \
           SELECT 1 FROM unnest($2::text[]) v \
           WHERE strpos(lower(input::text || coalesce(output::text, '')), lower(v)) > 0)",
        vec![org_id.into(), values.into()],
    ))
    .await?;
    Ok(())
}

enum Delivery {
    Sent,
    Retry(&'static str),
    Never(&'static str),
}

async fn deliver(
    db: &DatabaseConnection,
    ring: &Keyring,
    client: &reqwest::Client,
    org_id: i64,
    secret: Option<Uuid>,
    url: &str,
    run: &Run,
) -> Delivery {
    let Ok(url) = reqwest::Url::parse(url) else {
        return Delivery::Never("address");
    };
    // R8: the caller chose the address, so the egress policy decides, at every try.
    if let Some(code) = pnex_core::egress::check_url(&url) {
        return Delivery::Never(code);
    }
    let Some(secret) = secret else {
        return Delivery::Retry("no key");
    };
    let Ok(key) = crate::services::secrets::store::reveal(db, ring, Some(org_id), secret).await
    else {
        return Delivery::Retry("key unreadable");
    };
    let Ok(body) = serde_json::to_vec(&FlowRunView::from(run)) else {
        return Delivery::Never("body");
    };
    let ts = chrono::Utc::now().timestamp();
    let signature = pnex_notify::channels::webhook::signature(&key, ts, &body);
    let res = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(
            pnex_core::flow_api::CALLBACK_TIMESTAMP_HEADER,
            ts.to_string(),
        )
        .header(pnex_core::flow_api::CALLBACK_SIGNATURE_HEADER, signature)
        .body(body)
        .send()
        .await;
    match res {
        Ok(r) if r.status().is_success() => Delivery::Sent,
        Ok(_) => Delivery::Retry("status"),
        Err(_) => Delivery::Retry("send"),
    }
}

/// Starts the callback sender: every few seconds, the callbacks that are due.
pub fn spawn_callbacks(ctx: &loco_rs::app::AppContext) {
    let Ok(ring) = Keyring::from_config(&ctx.config) else {
        tracing::warn!("no keyring: flow run callbacks are not sent");
        return;
    };
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            if let Err(e) = send_callbacks(&db, &ring).await {
                tracing::warn!(error = %e, "flow run callbacks stopped");
            }
        }
    });
}

/// The key that signs the callbacks of exposed flow `flow_id`, kept in the vault of the
/// org. Made when it has none, or again with `renew`: the new key is given once, here.
pub async fn callback_key(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    user_id: i64,
    flow_id: i64,
    renew: bool,
) -> Result<Option<String>, crate::services::secrets::store::StoreError> {
    use crate::services::secrets::store::{self, Writer};
    let current: Option<Uuid> = db
        .query_one_raw(stmt(
            "SELECT callback_secret_id FROM flows WHERE id = $1 AND org_id = $2",
            vec![flow_id.into(), org_id.into()],
        ))
        .await?
        .map(|r| r.try_get("", "callback_secret_id"))
        .transpose()?
        .flatten();
    if current.is_some() && !renew {
        return Ok(None);
    }
    let key = {
        use rand::RngExt;
        let mut bytes = [0u8; 32];
        rand::rng().fill(&mut bytes);
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        format!("pnexcb_{hex}")
    };
    let writer = Writer {
        org_id: Some(org_id),
        user_id: Some(user_id),
    };
    let name = format!("flow-{flow_id}-callback");
    let description = Some("Signs the callbacks of an exposed flow");
    let txn = db.begin().await?;
    match current {
        Some(id) => {
            store::update(&txn, ring, writer, id, &name, description, Some(&key)).await?;
        }
        None => {
            let secret = store::create(&txn, ring, writer, &name, description, &key).await?;
            txn.execute_raw(stmt(
                "UPDATE flows SET callback_secret_id = $1 WHERE id = $2 AND org_id = $3",
                vec![secret.id.into(), flow_id.into(), org_id.into()],
            ))
            .await?;
        }
    }
    txn.commit().await?;
    Ok(Some(key))
}

/// Whose rights the run of `node.run_id` acts with, while it is not over: the service
/// account of `run_as`, else its caller.
async fn live(db: &impl ConnectionTrait, node: &FlowNodeRef) -> Result<Option<i64>, DbErr> {
    let Some(id) = node.run_id.as_deref().and_then(|r| Uuid::parse_str(r).ok()) else {
        return Ok(None);
    };
    let row = db
        .query_one_raw(stmt(
            "SELECT COALESCE(acts_as, caller_id) AS holder FROM flow_runs \
             WHERE id = $1 AND org_id = $2 AND flow_id = $3 AND status IN ('queued', 'running')",
            vec![id.into(), node.org_id.into(), node.flow_id.into()],
        ))
        .await?;
    row.map(|r| r.try_get("", "holder")).transpose()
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
    // A trial runs with the rights of the person who started it (D1449).
    if node.trial_id.is_some() {
        return crate::services::ontology::flow_trials::author(db, node).await;
    }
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

/// The user id of service account `name` of the org.
pub async fn service_account_id(
    db: &impl ConnectionTrait,
    org_id: i64,
    name: &str,
) -> Result<Option<i64>, DbErr> {
    db.query_one_raw(stmt(
        "SELECT user_id FROM iam_service_accounts WHERE org_id = $1 AND name = $2",
        vec![org_id.into(), name.into()],
    ))
    .await?
    .map(|r| r.try_get("", "user_id"))
    .transpose()
}

/// The grants of who holds the rights of a run, and whether it is a service account: a
/// member's, or an account's own assignments (iam.md §7). Nobody else holds any.
pub async fn holder_grants(
    db: &impl ConnectionTrait,
    org_id: i64,
    user: i64,
) -> Result<Option<(crate::services::iam::Grants, bool)>, DbErr> {
    let service = db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM iam_service_accounts WHERE org_id = $1 AND user_id = $2",
            vec![org_id.into(), user.into()],
        ))
        .await?
        .is_some();
    if service {
        let g = crate::services::iam::store::grants(db, org_id, user, None).await?;
        return Ok(Some((g, true)));
    }
    let g = crate::services::iam::store::member_grants(db, org_id, user).await?;
    Ok(g.map(|g| (g, false)))
}

/// What a service account may do, as over the API: it reads, never the access service,
/// and writes only [`SERVICE_WRITES`](pnex_api_contract::iam::SERVICE_WRITES).
pub fn service_may(permission: &str) -> bool {
    let access = permission.starts_with("iam:") || permission.starts_with("iam.");
    (!access && permission.ends_with(":read"))
        || pnex_api_contract::iam::SERVICE_WRITES.contains(&permission)
}

/// `grants` tightened to what `holder` holds (agents.md D757): the rights of an agent run
/// for who started it, or for the caller of an exposed flow. `None` once the holder left.
pub async fn held_by(
    db: &impl ConnectionTrait,
    org_id: i64,
    grants: &crate::services::iam::Grants,
    holder: i64,
) -> Result<Option<crate::services::iam::Grants>, DbErr> {
    Ok(holder_grants(db, org_id, holder)
        .await?
        .map(|(held, service)| grants.and(|p| held.can(p) && (!service || service_may(p)))))
}

/// A service account writes objects and links only by a proposal a person decides.
const SERVICE_ONTOLOGY_WRITE: &str = "ontology.actions:ask";

/// The holder's grants, when they still belong to the org and hold `permission`. For a
/// service account, an ontology write needs the right to propose, and nothing above its
/// closed list passes. Returns whether the holder is a service account.
pub async fn caller_grants(
    db: &impl ConnectionTrait,
    org_id: i64,
    caller: i64,
    permission: &'static str,
) -> Result<(crate::services::iam::Grants, bool), NodeError> {
    let Some((grants, service)) = holder_grants(db, org_id, caller).await? else {
        return Err(NodeError::Denied(permission));
    };
    let needed = match (service, permission) {
        (true, "ontology:write") => SERVICE_ONTOLOGY_WRITE,
        _ => permission,
    };
    match (!service || service_may(needed)) && grants.can(needed) {
        true => Ok((grants, service)),
        false => Err(NodeError::Denied(permission)),
    }
}

/// What the caller of a run may do and read, when a node acts for one (D1422).
pub struct CallerRights {
    pub user: i64,
    pub grants: crate::services::iam::Grants,
    /// A service account: its writes are proposals only.
    pub service: bool,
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
    let (grants, service) = caller_grants(db, node.org_id, user, permission).await?;
    let hide = crate::services::ontology::redact::Redaction::of(|p| grants.can(p))
        .with_markings(db, node.org_id, user)
        .await?;
    Ok(Some(CallerRights {
        user,
        grants,
        service,
        hide,
    }))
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
            format!("an exposed flow cannot hold a {kind} node"),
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
                    .then(String::new)
            });
        if let Some(flow) = taken {
            v.push(FlowViolation::with_args(
                Some(n.id.as_str()),
                err_codes::FLOW_API_ROUTE_TAKEN,
                "another flow already takes this route",
                serde_json::json!({ "flow": flow }),
            ));
        }
        // Q-BA9: an account made for one exposure, so its rights say what this one does.
        let Some(account) = c.service_account() else {
            continue;
        };
        if service_account_id(db, org.org.id, account).await?.is_none() {
            v.push(FlowViolation::with_args(
                Some(n.id.as_str()),
                err_codes::FLOW_API_RUN_AS_UNKNOWN,
                "the organization has no service account of this name",
                serde_json::json!({ "name": account }),
            ));
            continue;
        }
        let shared = others
            .iter()
            .find(|e| e.config.service_account() == Some(account))
            .map(|e| e.flow_name.clone())
            .or_else(|| {
                ins[..i]
                    .iter()
                    .any(|(_, o)| o.service_account() == Some(account))
                    .then(String::new)
            });
        if let Some(flow) = shared {
            v.push(FlowViolation::with_args(
                Some(n.id.as_str()),
                err_codes::FLOW_API_RUN_AS_TAKEN,
                "this service account already serves another exposure",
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
            answers: Vec::new(),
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
