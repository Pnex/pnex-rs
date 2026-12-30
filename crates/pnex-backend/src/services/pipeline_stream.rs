//! Continuous pipelines (pipelines.md D1607-D1611), the server's side: it publishes the
//! rows written to the followed Tables, and writes the results of Arroyo by key. The
//! pipeline worker runs Arroyo.
//!
//! One pass at a time over the servers, under an advisory lock: the rows of a Table go to
//! its stream once and in order.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use arrow_array::cast::AsArray;
use arrow_array::types::{Float64Type, Int64Type};
use arrow_array::{
    Array, ArrayRef, BooleanArray, Float64Array, Int64Array, RecordBatch, StringArray,
    TimestampMicrosecondArray,
};
use arrow_schema::{DataType, Field, Schema, TimeUnit};
use bytes::Bytes;
use futures_util::StreamExt;
use loco_rs::app::AppContext;
use pnex_bus::log::{Entry, Logs};
use pnex_core::err_codes;
use pnex_core::pipeline::doc::{Document, Step, Stream, TableTarget};
use pnex_core::pipelines::{PipelineStream, PipelineStreamState, STREAMS_MAX};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::services::artifact_store::S3Store;
use crate::services::datasets::{self, parquet, DatasetError, Read};
use crate::services::pipeline_engine::{raw::Budget, sql::WorkerSql, store};
use crate::services::pipelines::{self, PipelineError};

/// Stream of the followed Tables and of the results.
const STREAM: &str = "pnex-tables";
/// How long Arroyo may be away without missing a row (choice of Shan, D1608).
const KEEP: Duration = Duration::from_secs(24 * 3600);
const TICK: Duration = Duration::from_secs(1);
/// Checks that need no second: rights, losses, leftovers.
const CHECK_EVERY: Duration = Duration::from_secs(60);
/// One version of the result Table per this long at most.
const WRITE_EVERY_SECS: i32 = 10;
const SEND_ROWS: usize = 500;
const READ_ROWS: u32 = 1_000;
const RESULT_ROWS_MAX: usize = 20_000;
/// A Table with much to publish leaves room for the others.
const TABLE_TIME: Duration = Duration::from_secs(20);
/// Any value: identifies the pass among advisory locks.
const PASS_LOCK: i64 = 0x7073_7472;
/// Statuses of a pipeline that should be running.
const ACTIVE: &str = "('starting', 'running', 'restarting')";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// How far in the future the time of a row may be.
const AHEAD: chrono::TimeDelta = chrono::TimeDelta::hours(1);

fn source_log(dataset: Uuid) -> String {
    format!("t-{dataset}")
}

fn result_log(pipeline: Uuid) -> String {
    format!("r-{pipeline}")
}

#[derive(Debug)]
enum Failed {
    Db(DbErr),
    Bus(pnex_bus::BusError),
    Table(DatasetError),
    Data(String),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => e.fmt(f),
            Self::Bus(e) => write!(f, "bus: {e:?}"),
            Self::Table(e) => write!(f, "table: {e:?}"),
            Self::Data(e) => e.fmt(f),
        }
    }
}

impl From<DbErr> for Failed {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

impl From<pnex_bus::BusError> for Failed {
    fn from(e: pnex_bus::BusError) -> Self {
        Self::Bus(e)
    }
}

impl From<DatasetError> for Failed {
    fn from(e: DatasetError) -> Self {
        Self::Table(e)
    }
}

/// `host:port` of the bus, as Arroyo reaches it.
fn endpoint(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
    let host = host.split(['/', '?']).next()?;
    Some(host.to_string()).filter(|h| !h.is_empty())
}

/// What Arroyo runs for a query: the worker checks it and writes it (D1609).
async fn program(
    ctx: &AppContext,
    org: i64,
    pipeline: Uuid,
    q: &Stream,
) -> Result<(BTreeMap<String, Uuid>, String, Value), PipelineError> {
    let store = datasets::store_of(&ctx.config)
        .map_err(|e| PipelineError::Db(DbErr::Custom(e.code().to_string())))?;
    let mut tables = BTreeMap::new();
    for (name, t) in &q.tables {
        let found = ctx
            .db
            .query_one_raw(stmt(
                "SELECT id FROM datasets WHERE org_id = $1 AND name = $2",
                vec![org.into(), t.table.as_str().into()],
            ))
            .await?;
        let Some(row) = found else {
            return Err(PipelineError::Stream(
                err_codes::PIPELINE_INPUT_MISSING.into(),
                json!({ "dataset": t.table }),
            ));
        };
        tables.insert(name.clone(), row.try_get::<Uuid>("", "id")?);
    }
    let topics: BTreeMap<_, _> = tables.iter().map(|(n, id)| (n, source_log(*id))).collect();
    let url = crate::services::live_bus::url(&ctx.config).unwrap_or_default();
    let settings = json!({
        "stream": q,
        "topics": topics,
        "sink": result_log(pipeline),
        "endpoint": endpoint(&url).unwrap_or_default(),
    });
    let bytes = datasets::run_bytes(&ctx.db, org).await?;
    let sql = WorkerSql::new(&ctx.db, &store, org, &Budget::new(bytes));
    let checked = tokio::time::timeout(Duration::from_secs(60), sql.stream_check(settings)).await;
    let out = match checked {
        Ok(Ok(out)) => out,
        // A refusal of the worker comes with its own code inside.
        Ok(Err(f)) => {
            return Err(match (f.code, f.args["code"].as_str()) {
                ("sql_failed", Some(code)) => {
                    PipelineError::Stream(code.into(), f.args["args"].clone())
                }
                _ => PipelineError::Stream(f.code.into(), f.args),
            })
        }
        Err(_) => {
            let code = err_codes::PIPELINE_TIMEOUT.into();
            return Err(PipelineError::Stream(code, Value::Null));
        }
    };
    let text = out["arroyo_sql"].as_str().unwrap_or_default().to_string();
    Ok((tables, text, out["columns"].clone()))
}

/// The query of a document holds: what a save checks. The key must be of the result.
pub async fn check(ctx: &AppContext, org: i64, doc: &Document) -> Result<(), PipelineError> {
    let (Some(q), Some(t)) = (doc.stream(), target(doc)) else {
        return Ok(());
    };
    let (_, _, columns) = program(ctx, org, Uuid::nil(), q).await?;
    let named = |k: &String| {
        let mut columns = columns.as_array().into_iter().flatten();
        columns.any(|c| c["name"] == json!(k))
    };
    match t.key.iter().find(|k| !named(k)) {
        Some(k) => Err(PipelineError::Stream(
            err_codes::PIPELINE_SQL_INVALID.into(),
            json!({ "reason": format!("the key column '{k}' is not in the result") }),
        )),
        None => Ok(()),
    }
}

fn target(doc: &Document) -> Option<&TableTarget> {
    doc.steps.iter().find_map(|s| match s {
        Step::Write(w) => w.table.as_ref(),
        _ => None,
    })
}

const SELECT: &str = "SELECT version, state, code, args, rows, restarts, \
    to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS started_at, \
    to_char(checkpoint_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS checkpoint_at, \
    to_char(last_result_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_result_at \
    FROM pipeline_streams WHERE org_id = $1 AND pipeline_id = $2";

/// Where a continuous pipeline stands; `stopped` when it was never started.
pub async fn get(
    db: &DatabaseConnection,
    org: i64,
    id: Uuid,
) -> Result<PipelineStream, PipelineError> {
    let p = pipelines::get(db, org, id).await?;
    let row = db
        .query_one_raw(stmt(SELECT, vec![org.into(), id.into()]))
        .await?;
    let Some(r) = row else {
        if !pipelines::checked(&p.document).is_ok_and(|d| d.stream().is_some()) {
            return Err(PipelineError::NotContinuous);
        }
        return Ok(PipelineStream::default());
    };
    let state: String = r.try_get("", "state")?;
    Ok(PipelineStream {
        state: serde_json::from_value(json!(state)).unwrap_or(PipelineStreamState::Stopped),
        version: Some(r.try_get("", "version")?),
        code: r.try_get("", "code")?,
        args: r.try_get("", "args")?,
        rows: r.try_get("", "rows")?,
        restarts: r.try_get("", "restarts")?,
        started_at: r.try_get("", "started_at")?,
        checkpoint_at: r.try_get("", "checkpoint_at")?,
        last_result_at: r.try_get("", "last_result_at")?,
    })
}

/// Starts the current version. The same program carries on from where it stopped; another
/// one reads again what the streams still hold, and leaves out the results already written.
pub async fn start(
    ctx: &AppContext,
    org: i64,
    id: Uuid,
    user: i64,
) -> Result<PipelineStream, PipelineError> {
    let db = &ctx.db;
    let p = pipelines::get(db, org, id).await?;
    let doc = pipelines::checked(&p.document)?;
    let q = doc.stream().ok_or(PipelineError::NotContinuous)?;
    if crate::services::provenance::needs_review(
        db,
        "pipeline",
        &id.to_string(),
        i64::from(p.version),
    )
    .await?
    {
        let code = err_codes::VERSION_NEEDS_REVIEW.into();
        return Err(PipelineError::Stream(code, Value::Null));
    }
    let missing = pipelines::missing_markings(db, org, user, &p.document).await?;
    if !missing.is_empty() {
        return Err(PipelineError::MarkingRequired(missing));
    }
    let (tables, text, columns) = program(ctx, org, id, q).await?;
    let sources: Vec<Uuid> = tables
        .into_values()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let tx = db.begin().await?;
    crate::services::db_lock::xact_lock(&tx, crate::services::db_lock::ns::PIPELINE_RUN, org)
        .await?;
    let counts = tx
        .query_one_raw(stmt(
            &format!(
                "SELECT count(*) AS n, count(*) FILTER (WHERE pipeline_id = $2) AS mine \
                 FROM pipeline_streams WHERE org_id = $1 AND state IN {ACTIVE}"
            ),
            vec![org.into(), id.into()],
        ))
        .await?;
    let (n, mine): (i64, i64) = match &counts {
        Some(r) => (r.try_get("", "n")?, r.try_get("", "mine")?),
        None => (0, 0),
    };
    if mine > 0 {
        return Err(PipelineError::RunActive);
    }
    if n >= STREAMS_MAX {
        return Err(PipelineError::Stream(
            err_codes::PIPELINE_STREAM_LIMIT.into(),
            json!({ "max": STREAMS_MAX }),
        ));
    }
    for table in &sources {
        // The rows written from now on.
        tx.execute_raw(stmt(
            "INSERT INTO dataset_streams (dataset_id, seq) \
             SELECT $1, coalesce(max(seq), 0) FROM dataset_transactions \
             WHERE dataset_id = $1 AND state = 'committed' ON CONFLICT DO NOTHING",
            vec![(*table).into()],
        ))
        .await?;
    }
    let run = Uuid::new_v4();
    tx.execute_raw(stmt(
        "INSERT INTO pipeline_runs (id, org_id, pipeline, version, state, started_at, \
           heartbeat_at, continuous) VALUES ($1, $2, $3, $4, 'running', now(), now(), true)",
        vec![
            run.into(),
            org.into(),
            id.to_string().into(),
            p.version.to_string().into(),
        ],
    ))
    .await?;
    tx.execute_raw(stmt(
        "INSERT INTO pipeline_streams AS s \
           (pipeline_id, org_id, version, state, started_by, arroyo_sql, columns, sources, run_id) \
         VALUES ($1, $2, $3, 'starting', $4, $5, $6, $7, $8) \
         ON CONFLICT (pipeline_id) DO UPDATE SET version = $3, state = 'starting', \
           started_by = $4, columns = $6, sources = $7, run_id = $8, rows = 0, restarts = 0, \
           code = NULL, args = NULL, told = false, started_at = now(), \
           epoch = s.epoch + (s.arroyo_sql <> $5)::int, \
           checkpoint_at = CASE WHEN s.arroyo_sql = $5 THEN s.checkpoint_at END, \
           read_to = CASE WHEN s.arroyo_sql = $5 THEN s.read_to ELSE '{}' END, arroyo_sql = $5",
        vec![
            id.into(),
            org.into(),
            p.version.into(),
            user.into(),
            text.into(),
            columns.into(),
            sources.into(),
            run.into(),
        ],
    ))
    .await?;
    tx.commit().await?;
    get(db, org, id).await
}

/// Stops it; its state stays, so that a start carries on.
pub async fn stop(
    db: &DatabaseConnection,
    org: i64,
    id: Uuid,
) -> Result<PipelineStream, PipelineError> {
    pipelines::get(db, org, id).await?;
    db.execute_raw(stmt(
        &format!(
            "WITH s AS (UPDATE pipeline_streams SET state = 'stopped', code = NULL, args = NULL \
               WHERE org_id = $1 AND pipeline_id = $2 AND state IN {ACTIVE} RETURNING run_id) \
             UPDATE pipeline_runs r SET state = 'stopped', finished_at = now() \
             FROM s WHERE r.id = s.run_id"
        ),
        vec![org.into(), id.into()],
    ))
    .await?;
    get(db, org, id).await
}

pub async fn is_active(db: &impl ConnectionTrait, id: Uuid) -> Result<bool, DbErr> {
    let sql =
        format!("SELECT 1 AS x FROM pipeline_streams WHERE pipeline_id = $1 AND state IN {ACTIVE}");
    Ok(db
        .query_one_raw(stmt(&sql, vec![id.into()]))
        .await?
        .is_some())
}

/// Rows of people left the Table: its stream starts again without them.
pub async fn erased(db: &impl ConnectionTrait, dataset: Uuid) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE dataset_streams SET reset = true WHERE dataset_id = $1",
        vec![dataset.into()],
    ))
    .await
    .map(drop)
}

/// Results read from the stream, on their way to the Table.
#[derive(Debug, Clone, Copy)]
pub struct Landing<'a> {
    pub pipeline: Uuid,
    /// Offsets read, the second one not included.
    pub from: i64,
    pub to: i64,
    pub keys: &'a [String],
}

/// Moves the position with the rows, or neither: `false` when another pass did, or when
/// rows were erased meanwhile.
pub async fn landed(db: &impl ConnectionTrait, l: &Landing<'_>) -> Result<bool, DbErr> {
    let moved = db
        .execute_raw(stmt(
            "WITH s AS (UPDATE pipeline_streams SET result_offset = $3, last_result_at = now(), \
                 rows = rows + $4 WHERE pipeline_id = $1 AND result_offset = $2 \
                 AND NOT EXISTS (SELECT 1 FROM dataset_streams d \
                   WHERE d.reset AND d.dataset_id = ANY(pipeline_streams.sources)) \
                 RETURNING run_id) \
             UPDATE pipeline_runs r SET rows = rows + $4 FROM s WHERE r.id = s.run_id",
            vec![
                l.pipeline.into(),
                l.from.into(),
                l.to.into(),
                (l.keys.len() as i64).into(),
            ],
        ))
        .await?;
    if moved.rows_affected() == 0 {
        return Ok(false);
    }
    db.execute_raw(stmt(
        "INSERT INTO pipeline_stream_keys (pipeline_id, key) SELECT $1, unnest($2::text[])",
        vec![l.pipeline.into(), l.keys.to_vec().into()],
    ))
    .await?;
    Ok(true)
}

struct Active {
    pipeline: Uuid,
    org: i64,
    version: i32,
    user: i64,
    columns: Vec<Column>,
    sources: Vec<Uuid>,
    offset: i64,
    epoch: i32,
    checkpoint: Option<chrono::DateTime<chrono::Utc>>,
    read_to: Value,
    document: String,
    /// Its last results went to the Table long enough ago.
    due: bool,
}

#[derive(serde::Deserialize)]
struct Column {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

impl Active {
    fn of(r: &QueryResult) -> Result<Self, DbErr> {
        let columns: Value = r.try_get("", "columns")?;
        Ok(Self {
            pipeline: r.try_get("", "pipeline_id")?,
            org: r.try_get("", "org_id")?,
            version: r.try_get("", "version")?,
            user: r.try_get("", "started_by")?,
            columns: serde_json::from_value(columns).map_err(|e| DbErr::Json(e.to_string()))?,
            sources: r.try_get("", "sources")?,
            offset: r.try_get("", "result_offset")?,
            epoch: r.try_get("", "epoch")?,
            checkpoint: r.try_get("", "checkpoint_at")?,
            read_to: r.try_get("", "read_to")?,
            document: r.try_get("", "document")?,
            due: r.try_get("", "due")?,
        })
    }
}

/// What one server keeps from a pass to the next.
#[derive(Default)]
pub struct Passes {
    logs: Option<Logs>,
    account: bool,
    checked: Option<Instant>,
}

/// The loop of this server.
pub fn spawn(ctx: &AppContext) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let mut kept = Passes::default();
        loop {
            tokio::time::sleep(TICK).await;
            pass(&ctx, &mut kept).await;
        }
    });
}

/// One pass: nothing when another server holds it.
pub async fn pass(ctx: &AppContext, kept: &mut Passes) {
    if let Err(e) = locked(ctx, kept).await {
        // A send without an answer may have arrived: another connection reads the end again.
        kept.logs = None;
        tracing::warn!("continuous pipelines: pass stopped: {e}");
    }
}

async fn locked(ctx: &AppContext, kept: &mut Passes) -> Result<(), Failed> {
    let db = &ctx.db;
    let lock = db.begin().await?;
    let mine = lock
        .query_one_raw(stmt(
            "SELECT pg_try_advisory_xact_lock($1) AS mine",
            vec![PASS_LOCK.into()],
        ))
        .await?
        .map_or(Ok(false), |r| r.try_get("", "mine"))?;
    if mine {
        run(ctx, kept).await?;
    }
    lock.rollback().await?;
    Ok(())
}

async fn run(ctx: &AppContext, kept: &mut Passes) -> Result<(), Failed> {
    let db = &ctx.db;
    let mut active: Vec<Active> = db
        .query_all_raw(stmt(
            &format!(
                "SELECT s.pipeline_id, s.org_id, s.version, s.started_by, s.columns, s.sources, \
                   s.result_offset, s.epoch, s.checkpoint_at, s.read_to, v.document, \
                   coalesce(s.last_result_at < now() - make_interval(secs => $1), true) AS due \
                 FROM pipeline_streams s JOIN pipeline_versions v \
                   ON v.pipeline_id = s.pipeline_id AND v.version = s.version \
                 WHERE s.state IN {ACTIVE}"
            ),
            vec![f64::from(WRITE_EVERY_SECS).into()],
        ))
        .await?
        .iter()
        .map(Active::of)
        .collect::<Result<_, _>>()?;
    let check = kept.checked.is_none_or(|t| t.elapsed() > CHECK_EVERY);
    if check {
        kept.checked = Some(Instant::now());
        watch(db, &active).await?;
    }
    tell(db).await?;
    if active.is_empty() && !check {
        return Ok(());
    }
    let Some(url) = crate::services::live_bus::url(&ctx.config) else {
        return Ok(());
    };
    let store = datasets::store_of(&ctx.config)?;
    if check {
        sweep_states(db, &store).await?;
    }
    if kept.logs.is_none() {
        kept.logs = Some(Logs::open(&url, STREAM).await?);
        kept.account = false;
    }
    let Some(logs) = kept.logs.as_ref() else {
        return Ok(());
    };
    if !kept.account {
        if let Some((user, password)) = account() {
            logs.account(&user, &password).await?;
        }
        kept.account = true;
    }
    let mut tables: Vec<Uuid> = active.iter().flat_map(|a| a.sources.clone()).collect();
    tables.sort_unstable();
    tables.dedup();
    if check {
        for r in &db
            .query_all_raw(stmt(
                "SELECT dataset_id FROM dataset_streams WHERE reset",
                vec![],
            ))
            .await?
        {
            start_over(db, logs, r.try_get("", "dataset_id")?).await?;
        }
    }
    for table in tables {
        let times: HashSet<String> = active
            .iter()
            .filter(|a| a.sources.contains(&table))
            .filter_map(|a| pipelines::checked(&a.document).ok())
            .flat_map(|d| d.stream().map(|q| q.tables.clone()).unwrap_or_default())
            .map(|(_, followed)| followed.time)
            .collect();
        match feed(db, &store, logs, table, &times).await {
            // One Table that cannot be read holds only the pipelines that follow it.
            Err(Failed::Table(e)) => tracing::warn!(%table, "rows not published: {e:?}"),
            out => out?,
        }
    }
    let erased: HashSet<Uuid> = db
        .query_all_raw(stmt(
            "SELECT dataset_id FROM dataset_streams WHERE reset",
            vec![],
        ))
        .await?
        .iter()
        .map(|r| r.try_get("", "dataset_id"))
        .collect::<Result<_, _>>()?;
    // Their results wait for the new start.
    active.retain(|a| !a.sources.iter().any(|t| erased.contains(t)));
    for a in &active {
        if logs.ensure(&result_log(a.pipeline), KEEP).await? && a.offset > 0 {
            db.execute_raw(stmt(
                "UPDATE pipeline_streams SET result_offset = 0 WHERE pipeline_id = $1",
                vec![a.pipeline.into()],
            ))
            .await?;
            continue;
        }
        match results(ctx, &store, logs, a).await {
            Err(Failed::Table(e)) if lasting(&e) => {
                fail(db, a.pipeline, e.code(), Value::Null).await?
            }
            Err(Failed::Data(e)) => {
                let code = err_codes::PIPELINE_SQL_INVALID;
                fail(db, a.pipeline, code, json!({ "reason": e })).await?
            }
            Err(e @ Failed::Table(_)) => {
                tracing::warn!(pipeline = %a.pipeline, "results not written: {e}")
            }
            out => out?,
        }
    }
    if check {
        for a in &active {
            forget_keys(db, logs, a).await?;
        }
        sweep_logs(db, logs).await?;
    }
    Ok(())
}

/// The account Arroyo connects with, made by the server.
fn account() -> Option<(String, String)> {
    let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    Some((
        var("PNEX_ARROYO_IGGY_USER").unwrap_or_else(|| "pnex-arroyo".into()),
        var("PNEX_ARROYO_IGGY_PASSWORD")?,
    ))
}

/// A failure the next pass would meet again.
fn lasting(e: &DatasetError) -> bool {
    matches!(
        e,
        DatasetError::QuotaExceeded
            | DatasetError::SchemaMismatch { .. }
            | DatasetError::Reserved
            | DatasetError::Invalid { .. }
    )
}

async fn fail(
    db: &impl ConnectionTrait,
    pipeline: Uuid,
    code: &str,
    args: Value,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        &format!(
            "UPDATE pipeline_streams SET state = 'failed', code = $2, args = $3 \
             WHERE pipeline_id = $1 AND state IN {ACTIVE}"
        ),
        vec![pipeline.into(), code.into(), args.into()],
    ))
    .await
    .map(drop)
}

/// The rights of who started it, and a worker that never came.
async fn watch(db: &DatabaseConnection, active: &[Active]) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        &format!(
            "UPDATE pipeline_runs r SET heartbeat_at = now() FROM pipeline_streams s \
             WHERE r.id = s.run_id AND s.state IN {ACTIVE}"
        ),
        vec![],
    ))
    .await?;
    for a in active {
        let Ok(doc) = pipelines::checked(&a.document) else {
            fail(
                db,
                a.pipeline,
                err_codes::PIPELINE_DOCUMENT_INVALID,
                Value::Null,
            )
            .await?;
            continue;
        };
        if let Some((code, args)) =
            pipelines::denied(db, a.org, Some(a.user), &doc, &a.document).await?
        {
            fail(db, a.pipeline, code, args).await?;
        }
    }
    db.execute_raw(stmt(
        &format!(
            "UPDATE pipeline_streams SET state = 'failed', code = $1, args = NULL \
             WHERE state IN {ACTIVE} \
               AND greatest(heartbeat_at, started_at) < now() - interval '10 minutes'"
        ),
        vec![err_codes::PIPELINE_WORKER_LOST.into()],
    ))
    .await?;
    Ok(())
}

/// Ends the run of one that failed, and warns the org once: of a failure, or of rows lost
/// while it goes on.
async fn tell(db: &DatabaseConnection) -> Result<(), DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "UPDATE pipeline_streams s SET told = true FROM pipelines p \
             WHERE p.id = s.pipeline_id AND NOT s.told AND s.code IS NOT NULL \
             RETURNING s.pipeline_id, s.org_id, s.run_id, s.state, s.code, s.args, p.name",
            vec![],
        ))
        .await?;
    for r in &rows {
        let state: String = r.try_get("", "state")?;
        let code: String = r.try_get("", "code")?;
        let args: Option<Value> = r.try_get("", "args")?;
        let name: String = r.try_get("", "name")?;
        let id: Uuid = r.try_get("", "pipeline_id")?;
        let failed = state == "failed";
        db.execute_raw(stmt(
            "UPDATE pipeline_runs SET code = $2, args = $3, \
               state = CASE WHEN $4 THEN 'failed' ELSE state END, \
               finished_at = CASE WHEN $4 THEN now() END WHERE id = $1",
            vec![
                r.try_get::<Uuid>("", "run_id")?.into(),
                code.clone().into(),
                args.into(),
                failed.into(),
            ],
        ))
        .await?;
        let (subject, body) = match failed {
            true => (
                format!("Pipeline {name} stopped"),
                format!("The continuous pipeline {name} stopped ({code}). Start it again once fixed."),
            ),
            false => (
                format!("Pipeline {name} missed rows"),
                format!("The continuous pipeline {name} was away longer than its stream keeps rows: some results lack them."),
            ),
        };
        let msg = pnex_notify::Message {
            subject: Some(subject),
            body,
            meta: json!({ "kind": "pipeline-stream", "pipeline": name, "ref": id }),
        };
        let org: i64 = r.try_get("", "org_id")?;
        crate::services::data_builds::notify_org(db, org, "pipeline", msg).await;
    }
    Ok(())
}

/// Says that rows between two instants did not reach the pipelines that follow `table`,
/// or only `pipeline`.
async fn lost(
    db: &impl ConnectionTrait,
    table: Uuid,
    pipeline: Option<Uuid>,
    from: Option<chrono::DateTime<chrono::Utc>>,
    until: chrono::DateTime<chrono::Utc>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        &format!(
            "UPDATE pipeline_streams SET code = $2, told = false, args = jsonb_build_object( \
               'from', coalesce($3, checkpoint_at, started_at), 'until', $4::timestamptz) \
             WHERE $1 = ANY(sources) AND ($5::uuid IS NULL OR pipeline_id = $5) \
               AND state IN {ACTIVE}"
        ),
        vec![
            table.into(),
            err_codes::PIPELINE_STREAM_LOST.into(),
            from.into(),
            until.into(),
            pipeline.into(),
        ],
    ))
    .await
    .map(drop)
}

/// Rows were erased from the Table: what was published of it goes, and what Arroyo
/// computed from it. `false`: an Arroyo that read them still runs, its worker stops it.
async fn start_over(db: &DatabaseConnection, logs: &Logs, table: Uuid) -> Result<bool, Failed> {
    let busy = db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM pipeline_streams WHERE $1 = ANY(sources) \
             AND worker IS NOT NULL AND heartbeat_at > now() - interval '1 minute' LIMIT 1",
            vec![table.into()],
        ))
        .await?;
    if busy.is_some() {
        return Ok(false);
    }
    let mut gone = vec![source_log(table)];
    let followers = db
        .query_all_raw(stmt(
            "SELECT pipeline_id FROM pipeline_streams WHERE $1 = ANY(sources)",
            vec![table.into()],
        ))
        .await?;
    for r in &followers {
        gone.push(result_log(r.try_get("", "pipeline_id")?));
    }
    for log in logs.names().await? {
        if gone.contains(&log) {
            logs.delete(&log).await?;
        }
    }
    // The Tables of the results were emptied: all they held is to compute again.
    let since = db
        .query_one_raw(stmt(
            "SELECT created_at FROM datasets WHERE id = $1",
            vec![table.into()],
        ))
        .await?
        .map(|r| r.try_get("", "created_at"))
        .transpose()?;
    let tx = db.begin().await?;
    renew(&tx, table, since).await?;
    tx.execute_raw(stmt(
        "DELETE FROM pipeline_stream_keys k USING pipeline_streams s \
         WHERE s.pipeline_id = k.pipeline_id AND $1 = ANY(s.sources)",
        vec![table.into()],
    ))
    .await?;
    tx.execute_raw(stmt(
        "UPDATE dataset_streams SET reset = false WHERE dataset_id = $1",
        vec![table.into()],
    ))
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// The offsets Arroyo kept of `table` mean nothing any more: it starts from no state.
async fn renew(
    db: &impl ConnectionTrait,
    table: Uuid,
    since: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<(), DbErr> {
    lost(db, table, None, since, chrono::Utc::now()).await?;
    db.execute_raw(stmt(
        "UPDATE pipeline_streams SET epoch = epoch + 1, checkpoint_at = NULL, read_to = '{}' \
         WHERE $1 = ANY(sources)",
        vec![table.into()],
    ))
    .await
    .map(drop)
}

/// Position of a row in the writes of its Table.
fn position(seq: i64, row: u64) -> String {
    format!("{seq}:{row}")
}

fn position_of(e: &Entry) -> Option<(i64, u64)> {
    let (seq, row) = e.position.as_deref()?.split_once(':')?;
    Some((seq.parse().ok()?, row.parse().ok()?))
}

/// Publishes the rows of the writes that follow the last one published.
async fn feed(
    db: &DatabaseConnection,
    store: &S3Store,
    logs: &Logs,
    table: Uuid,
    times: &HashSet<String>,
) -> Result<(), Failed> {
    let Some(r) = db
        .query_one_raw(stmt(
            "SELECT seq, reset, EXISTS (SELECT 1 FROM pipeline_streams \
               WHERE $1 = ANY(sources) AND checkpoint_at IS NOT NULL) AS read \
             FROM dataset_streams WHERE dataset_id = $1",
            vec![table.into()],
        ))
        .await?
    else {
        return Ok(());
    };
    let known: i64 = r.try_get("", "seq")?;
    if r.try_get("", "reset")? && !start_over(db, logs, table).await? {
        return Ok(());
    }
    let log = source_log(table);
    if logs.ensure(&log, KEEP).await? && r.try_get("", "read")? && !r.try_get("", "reset")? {
        renew(db, table, None).await?;
    }
    let last = logs.last(&log).await?.as_ref().and_then(position_of);
    // The first row to send: `(write, row)`, the write known to be whole left out.
    let (mut seq, mut row) = match last {
        Some((seq, row)) if seq > known => (seq, row + 1),
        _ => (known + 1, 0),
    };
    let until = Instant::now() + TABLE_TIME;
    while Instant::now() < until {
        let next = db
            .query_one_raw(stmt(
                "SELECT id, seq, snapshot_id, rows, committed_at FROM dataset_transactions \
                 WHERE dataset_id = $1 AND state = 'committed' AND kind = 'append' AND seq >= $2 \
                 ORDER BY seq LIMIT 1",
                vec![table.into(), seq.into()],
            ))
            .await?;
        let Some(w) = next else { break };
        let at: i64 = w.try_get("", "seq")?;
        if at != seq {
            (seq, row) = (at, 0);
        }
        let id: Uuid = w.try_get("", "id")?;
        let snapshot = w.try_get("", "snapshot_id")?;
        let mut files = datasets::files_at(db, store, table, snapshot).await?;
        files.retain(|f| f.transaction == id);
        if files.is_empty() && w.try_get::<i64>("", "rows")? > 0 {
            // Its files were merged with others before their turn came.
            let when = w.try_get("", "committed_at")?;
            lost(db, table, None, Some(when), when).await?;
        }
        let mut before = 0u64;
        for f in files {
            if before + f.rows <= row {
                before += f.rows;
                continue;
            }
            let read = parquet::batches(store, &f.key, f.bytes).await;
            let mut batches = read.map_err(|e| DatasetError::Storage(e.to_string()))?;
            while let Some(b) = batches.next().await {
                let b = b.map_err(|e| DatasetError::Storage(e.to_string()))?;
                let rows = json_rows(&b, times, chrono::Utc::now() + AHEAD)
                    .map_err(|e| DatasetError::Storage(e.to_string()))?;
                let due: Vec<_> = (before..)
                    .zip(rows)
                    .filter(|(n, _)| *n >= row)
                    .map(|(n, r)| (position(seq, n), Bytes::from(r.to_string())))
                    .collect();
                before += b.num_rows() as u64;
                for part in due.chunks(SEND_ROWS) {
                    logs.append(&log, part.to_vec()).await?;
                }
            }
        }
        db.execute_raw(stmt(
            "UPDATE dataset_streams SET seq = $2 WHERE dataset_id = $1",
            vec![table.into(), seq.into()],
        ))
        .await?;
        (seq, row) = (seq + 1, 0);
    }
    Ok(())
}

/// Rows as Arroyo reads them: a null is absent, a time is RFC 3339 in UTC. A row whose
/// time (one of `times`) is after `latest` loses it, and Arroyo leaves a row without a
/// time out: kept, one wrong clock would hold every window until that date.
fn json_rows(
    b: &RecordBatch,
    times: &HashSet<String>,
    latest: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<Value>, arrow_schema::ArrowError> {
    let mut rows = vec![Map::new(); b.num_rows()];
    for (f, column) in b.schema().fields().iter().zip(b.columns()) {
        let mut put = |n: usize, v: Value| {
            if !column.is_null(n) && !v.is_null() {
                rows[n].insert(f.name().clone(), v);
            }
        };
        match f.data_type() {
            DataType::Boolean => {
                let c = column.as_boolean();
                (0..c.len()).for_each(|n| put(n, c.value(n).into()));
            }
            t if t.is_integer() => {
                let c = arrow_cast::cast(column, &DataType::Int64)?;
                let c = c.as_primitive::<Int64Type>();
                (0..c.len()).for_each(|n| put(n, c.value(n).into()));
            }
            t if t.is_floating() => {
                let c = arrow_cast::cast(column, &DataType::Float64)?;
                let c = c.as_primitive::<Float64Type>();
                (0..c.len()).for_each(|n| put(n, c.value(n).into()));
            }
            DataType::Timestamp(_, zone) => {
                let us = DataType::Timestamp(TimeUnit::Microsecond, zone.clone());
                let c = arrow_cast::cast(column, &us)?;
                let c = c.as_primitive::<arrow_array::types::TimestampMicrosecondType>();
                let limit = times.contains(f.name()).then_some(latest);
                (0..c.len()).for_each(|n| {
                    let at = chrono::DateTime::from_timestamp_micros(c.value(n))
                        .filter(|t| limit.is_none_or(|l| *t <= l));
                    let text = at.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true));
                    put(n, text.into());
                });
            }
            _ => {
                let c = arrow_cast::cast(column, &DataType::Utf8)?;
                let c = c.as_string::<i32>();
                (0..c.len()).for_each(|n| put(n, c.value(n).into()));
            }
        }
    }
    Ok(rows.into_iter().map(Value::Object).collect())
}

/// The results as rows of the Table.
fn batch_of(columns: &[Column], rows: &[&Map<String, Value>]) -> Result<RecordBatch, String> {
    let mut fields = Vec::new();
    let mut arrays: Vec<ArrayRef> = Vec::new();
    for c in columns {
        let of = || rows.iter().map(|r| r.get(&c.name).filter(|v| !v.is_null()));
        let array: ArrayRef = match c.kind.as_str() {
            "BIGINT" => Arc::new(of().map(|v| v?.as_i64()).collect::<Int64Array>()),
            "DOUBLE" => Arc::new(of().map(|v| v?.as_f64()).collect::<Float64Array>()),
            "BOOLEAN" => Arc::new(of().map(|v| v?.as_bool()).collect::<BooleanArray>()),
            "TIMESTAMP" => {
                let read = |v: Option<&Value>| -> Result<Option<i64>, String> {
                    let Some(v) = v else { return Ok(None) };
                    let text = v.as_str().unwrap_or_default().trim_end_matches('Z');
                    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
                        .map(|t| Some(t.and_utc().timestamp_micros()))
                        .map_err(|_| format!("column '{}' holds no time: {v}", c.name))
                };
                let at = of().map(read).collect::<Result<Vec<_>, _>>()?;
                Arc::new(TimestampMicrosecondArray::from(at).with_timezone("+00:00"))
            }
            _ => Arc::new(of().map(|v| v?.as_str()).collect::<StringArray>()),
        };
        fields.push(Field::new(&c.name, array.data_type().clone(), true));
        arrays.push(array);
    }
    RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).map_err(|e| e.to_string())
}

/// What tells a result from another: the values of its key.
fn key_of(target: &TableTarget, row: &Map<String, Value>) -> String {
    let values: Vec<_> = target.key.iter().map(|k| (k, row.get(k))).collect();
    let digest = Sha256::digest(json!(values).to_string());
    hex::encode(&digest[..16])
}

/// Writes the results waiting, each key once.
async fn results(ctx: &AppContext, store: &S3Store, logs: &Logs, a: &Active) -> Result<(), Failed> {
    let db = &ctx.db;
    if !a.due {
        return Ok(());
    }
    let doc: Document = pipelines::checked(&a.document)
        .map_err(|_| Failed::Data("the document is no longer valid".into()))?;
    let Some(target) = target(&doc) else {
        return Ok(());
    };
    let log = result_log(a.pipeline);
    let mut to = a.offset;
    let mut rows: Vec<Map<String, Value>> = Vec::new();
    while rows.len() < RESULT_ROWS_MAX {
        let got = logs.read(&log, to.max(0) as u64, READ_ROWS).await?;
        let Some(end) = got.last() else { break };
        to = end.offset as i64 + 1;
        for e in &got {
            let row = serde_json::from_slice(&e.payload)
                .map_err(|e| Failed::Data(format!("result unreadable: {e}")))?;
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return Ok(());
    }
    let keys: Vec<String> = rows.iter().map(|r| key_of(target, r)).collect();
    let mut seen: HashSet<String> = db
        .query_all_raw(stmt(
            "SELECT key FROM pipeline_stream_keys WHERE pipeline_id = $1 AND key = ANY($2)",
            vec![a.pipeline.into(), keys.clone().into()],
        ))
        .await?
        .iter()
        .map(|r| r.try_get("", "key"))
        .collect::<Result<_, _>>()?;
    let (keys, fresh): (Vec<_>, Vec<_>) = keys
        .into_iter()
        .zip(&rows)
        .filter(|(k, _)| seen.insert(k.clone()))
        .unzip();
    let landing = Landing {
        pipeline: a.pipeline,
        from: a.offset,
        to,
        keys: &keys,
    };
    if fresh.is_empty() {
        landed(db, &landing).await?;
        return Ok(());
    }
    let batch = batch_of(&a.columns, &fresh).map_err(Failed::Data)?;
    let table = store::table_of(db, a.org, &target.name).await?;
    datasets::check_loadable(db, a.org, table).await?;
    store::table_options(db, table, target).await?;
    let tables: Vec<String> = doc.table_reads().into_iter().map(str::to_string).collect();
    let read = Read {
        tables: &tables,
        pipeline: Some((a.pipeline, a.version)),
        landing: Some(landing),
        ..Read::default()
    };
    let turn = store::table_turn(db, table).await?;
    let written = datasets::append_read(db, store, a.org, table, &batch, read).await;
    turn.release().await;
    written?;
    Ok(())
}

/// Forgets the results no message still in the streams can give again, and says what left
/// a stream before Arroyo read it.
async fn forget_keys(db: &DatabaseConnection, logs: &Logs, a: &Active) -> Result<(), Failed> {
    let mut oldest: Option<SystemTime> = Some(SystemTime::now());
    let mut read_to = Map::new();
    for table in &a.sources {
        let log = source_log(*table);
        let Some(first) = logs.first(&log).await? else {
            oldest = None;
            continue;
        };
        oldest = oldest.map(|o| o.min(first.sent_at));
        let before = &a.read_to[table.to_string()];
        if before["offset"].as_u64().is_some_and(|o| first.offset > o) {
            let from = before["at"].as_str().and_then(|t| t.parse().ok());
            lost(db, *table, Some(a.pipeline), from, first.sent_at.into()).await?;
        }
        if let Some(at) = a.checkpoint {
            let next = match logs.since(&log, at.into()).await? {
                Some(e) => e.offset,
                None => logs.last(&log).await?.map_or(0, |e| e.offset + 1),
            };
            read_to.insert(table.to_string(), json!({ "offset": next, "at": at }));
        }
    }
    if !read_to.is_empty() {
        // Not over a newer epoch, whose offsets are others.
        db.execute_raw(stmt(
            "UPDATE pipeline_streams SET read_to = $2 WHERE pipeline_id = $1 AND epoch = $3",
            vec![
                a.pipeline.into(),
                Value::Object(read_to).into(),
                a.epoch.into(),
            ],
        ))
        .await?;
    }
    if let Some(oldest) = oldest {
        let before: chrono::DateTime<chrono::Utc> = oldest.into();
        db.execute_raw(stmt(
            "DELETE FROM pipeline_stream_keys WHERE pipeline_id = $1 \
             AND at < $2::timestamptz - interval '1 hour'",
            vec![a.pipeline.into(), before.into()],
        ))
        .await?;
    }
    Ok(())
}

/// Logs whose Table or pipeline is gone.
async fn sweep_logs(db: &DatabaseConnection, logs: &Logs) -> Result<(), Failed> {
    let known: HashSet<String> = db
        .query_all_raw(stmt(
            "SELECT 't-' || dataset_id AS name FROM dataset_streams \
             UNION ALL SELECT 'r-' || pipeline_id FROM pipeline_streams",
            vec![],
        ))
        .await?
        .iter()
        .map(|r| r.try_get("", "name"))
        .collect::<Result<_, _>>()?;
    for name in logs.names().await? {
        if !known.contains(&name) {
            logs.delete(&name).await?;
        }
    }
    Ok(())
}

/// States of Arroyo left behind; the worker had time to stop what used them.
async fn sweep_states(db: &DatabaseConnection, store: &S3Store) -> Result<(), DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT prefix FROM pipeline_stream_leftovers \
             WHERE at < now() - interval '10 minutes' LIMIT 20",
            vec![],
        ))
        .await?;
    for r in &rows {
        let prefix: String = r.try_get("", "prefix")?;
        if let Err(e) = store.delete_prefix(&prefix).await {
            tracing::warn!("state of a continuous pipeline not deleted: {e}");
            continue;
        }
        db.execute_raw(stmt(
            "DELETE FROM pipeline_stream_leftovers WHERE prefix = $1",
            vec![prefix.into()],
        ))
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_endpoint_is_the_address_without_the_account() {
        let of = |u| endpoint(u);
        assert_eq!(of("iggy://a:b@iggy:8090").as_deref(), Some("iggy:8090"));
        assert_eq!(of("iggy+tcp://a:b@h:1?tls=true").as_deref(), Some("h:1"));
        assert_eq!(of("iggy"), None);
    }

    /// What goes to Arroyo comes back as the same values.
    #[test]
    fn rows_keep_their_values() {
        let columns: Vec<Column> = serde_json::from_value(json!([
            {"name": "at", "type": "TIMESTAMP"}, {"name": "host", "type": "TEXT"},
            {"name": "n", "type": "BIGINT"}, {"name": "x", "type": "DOUBLE"},
            {"name": "ok", "type": "BOOLEAN"}
        ]))
        .unwrap();
        let row = json!({
            "at": "2026-12-30T19:33:48", "host": "a", "n": 9007199254740993i64, "x": 0.1, "ok": true
        });
        let empty = Map::new();
        let batch = batch_of(&columns, &[row.as_object().unwrap(), &empty]).unwrap();
        let at = |s: &str| s.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        let times = HashSet::from(["at".to_string()]);
        let back = json_rows(&batch, &times, at("2026-12-30T20:00:00Z")).unwrap();
        let mut same = row.clone();
        same["at"] = json!("2026-12-30T19:33:48.000000Z");
        assert_eq!(back, [same, json!({})]);
        let ahead = json_rows(&batch, &times, at("2026-12-30T19:00:00Z")).unwrap();
        assert_eq!((ahead[0].get("at"), &ahead[0]["host"]), (None, &json!("a")));
        let free = json_rows(&batch, &HashSet::new(), at("2026-12-30T19:00:00Z")).unwrap();
        assert!(free[0].get("at").is_some(), "not the time of a stream");
        let bad = json!({ "at": "soon" });
        assert!(batch_of(&columns, &[bad.as_object().unwrap()]).is_err());
    }
}
