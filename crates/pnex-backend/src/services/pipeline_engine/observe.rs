//! Observation of pipelines (pipeline-observation.md §3.15, D1076–D1080): the run
//! journal of both kinds, the progress a tracked run leaves, and the read
//! that tells a client whether to wait.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use pnex_core::pipelines::{
    CursorPosition, Eta, HostPause, InboxPosition, ItemCounts, ItemsPosition, PartitionState,
    PipelineItemPlace, PipelineProgress, PipelineReason, PipelineRunEnd, PipelineRunSummary,
    PipelineState, Position, Rate, RunWork, TableCommit, Throughput,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, Statement, TransactionTrait};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::{Live, PartitionProgress, RunOutcome, StepRecord};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// A run without a heartbeat for this long was lost with its pod.
pub const LOST_AFTER_SECS: i64 = 120;
/// How often a run writes its counts.
const BEAT: Duration = Duration::from_secs(5);

/// The journal line of a run in progress; its heartbeat writes the run's
/// counts until it is closed.
pub struct RunLine {
    pub id: Uuid,
    pub live: Arc<Mutex<Live>>,
    beat: tokio::task::JoinHandle<()>,
}

// A line dropped without its close (a database error) stops beating and ends `lost`.
impl Drop for RunLine {
    fn drop(&mut self) {
        self.beat.abort();
    }
}

/// Runs a new run may join: the pipeline's and the org's (D1086).
#[derive(Debug, Clone, Copy)]
pub struct Admission {
    pub runs: u32,
    pub org_runs: u32,
}

/// Opens the journal line of a run (D1077) when the pipeline and the org
/// have room for one more run (D1086); `None` when they do not. A line of
/// the org whose pod stopped beating ends `lost` first.
pub async fn open(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    version: &str,
    allowed: Admission,
    job: Option<Uuid>,
) -> Result<Option<RunLine>, DbErr> {
    // One admission at a time per org, held only while counting (D1086).
    let tx = db.begin().await?;
    crate::services::db_lock::xact_lock(&tx, crate::services::db_lock::ns::PIPELINE_RUN, org)
        .await?;
    tx.execute_raw(stmt(
        "UPDATE pipeline_runs SET state = 'lost', finished_at = heartbeat_at \
         WHERE org_id = $1 AND state = 'running' AND NOT continuous \
           AND heartbeat_at < now() - make_interval(secs => $2)",
        vec![org.into(), (LOST_AFTER_SECS as f64).into()],
    ))
    .await?;
    let counts = tx
        .query_one_raw(stmt(
            "SELECT count(*) AS org_runs, count(*) FILTER (WHERE pipeline = $2) AS runs \
             FROM pipeline_runs WHERE org_id = $1 AND state = 'running' AND NOT continuous",
            vec![org.into(), pipeline.into()],
        ))
        .await?;
    let (org_runs, runs): (i64, i64) = match &counts {
        Some(r) => (r.try_get("", "org_runs")?, r.try_get("", "runs")?),
        None => (0, 0),
    };
    if org_runs >= i64::from(allowed.org_runs) || runs >= i64::from(allowed.runs) {
        return Ok(None);
    }
    let id = Uuid::new_v4();
    tx.execute_raw(stmt(
        "INSERT INTO pipeline_runs (id, org_id, pipeline, version, state, started_at, heartbeat_at, job_id) \
         VALUES ($1, $2, $3, $4, 'running', now(), now(), $5)",
        vec![id.into(), org.into(), pipeline.into(), version.into(), job.into()],
    ))
    .await?;
    tx.commit().await?;
    let live = Arc::new(Mutex::new(Live::default()));
    let (db, shared) = (db.clone(), live.clone());
    let beat = tokio::spawn(async move {
        loop {
            tokio::time::sleep(BEAT).await;
            let l = shared.lock().unwrap_or_else(|p| p.into_inner()).clone();
            let beat = db
                .execute_raw(stmt(
                    "UPDATE pipeline_runs SET heartbeat_at = now(), current_item = $2, \
                       items = $3, done = $4, empty = $5, failed = $6, rows = $7, work = $8 \
                     WHERE id = $1 AND state = 'running'",
                    vec![
                        id.into(),
                        l.current.into(),
                        l.items.into(),
                        l.done.into(),
                        l.empty.into(),
                        l.failed.into(),
                        (l.rows as i64).into(),
                        l.budget
                            .and_then(|b| serde_json::to_value(b.work()).ok())
                            .into(),
                    ],
                ))
                .await;
            if let Err(e) = beat {
                tracing::warn!(error = %e, "pipeline run heartbeat");
            }
        }
    });
    Ok(Some(RunLine { id, live, beat }))
}

/// The host a push back came from: a 429, a 503 or a dropped connection.
fn pushed_by(f: &super::Failure) -> Option<String> {
    let pushed = match f.code {
        "unreachable" => true,
        "http_status" => matches!(f.args["status"].as_u64(), Some(429 | 503)),
        _ => false,
    };
    let url = f.args.get("url").and_then(Value::as_str)?;
    pushed
        .then(|| {
            reqwest::Url::parse(url)
                .ok()?
                .host_str()
                .map(str::to_string)
        })
        .flatten()
}

/// Closes the journal line with what the run did (D1077).
pub async fn close(
    db: &DatabaseConnection,
    line: RunLine,
    out: &RunOutcome,
    steps: &[StepRecord],
) -> Result<&'static str, DbErr> {
    let state = match &out.failure {
        Some(f) if super::throttled(f) => "throttled",
        Some(_) => "failed",
        None if out.written == 0 => "empty",
        None => "done",
    };
    let mut ms: BTreeMap<&str, u64> = BTreeMap::new();
    let mut pushbacks: BTreeMap<String, u64> = BTreeMap::new();
    for s in steps {
        *ms.entry(s.step).or_default() += s.ms;
        if let Some(host) = s.failure.as_ref().and_then(pushed_by) {
            *pushbacks.entry(host).or_default() += 1;
        }
    }
    let count = |want: pnex_core::pipeline::track::State| {
        out.items.iter().filter(|(i, _, _)| i.state == want).count() as i32
    };
    use pnex_core::pipeline::track::State;
    db.execute_raw(stmt(
        "UPDATE pipeline_runs SET state = $2, finished_at = now(), heartbeat_at = now(), \
           current_item = NULL, items = $3, done = $4, empty = $5, failed = $6, rows = $7, \
           bytes = $8, pushbacks = $9, steps = $10, code = $11, args = $12 \
         WHERE id = $1",
        vec![
            line.id.into(),
            state.into(),
            (out.items.len() as i32).into(),
            count(State::Done).into(),
            count(State::Empty).into(),
            count(State::Failed).into(),
            (out.written as i64).into(),
            (steps.iter().map(|s| s.bytes).sum::<u64>() as i64).into(),
            json!(pushbacks).into(),
            json!(ms).into(),
            out.failure.as_ref().map(|f| f.code.to_string()).into(),
            out.failure.as_ref().map(|f| f.args.clone()).into(),
        ],
    ))
    .await?;
    Ok(state)
}

/// An item still to give: never asked, waiting, or failed with a retry to come.
const OPEN_ITEM: &str =
    "(state IN ('pending', 'waiting') OR (state = 'failed' AND retry_after IS NOT NULL))";

/// The partitions of a run with items and none open (D1082).
pub async fn complete_partitions(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    partitions: &[String],
) -> Result<std::collections::HashSet<String>, DbErr> {
    if partitions.is_empty() {
        return Ok(Default::default());
    }
    db.query_all_raw(stmt(
        &format!(
            "SELECT partition FROM pipeline_items \
             WHERE org_id = $1 AND pipeline = $2 AND partition = ANY($3) \
             GROUP BY partition HAVING NOT bool_or({OPEN_ITEM})"
        ),
        vec![org.into(), pipeline.into(), partitions.to_vec().into()],
    ))
    .await?
    .iter()
    .map(|r| r.try_get::<String>("", "partition"))
    .collect()
}

/// The partitions a run took items of.
pub fn touched(out: &RunOutcome) -> Vec<String> {
    let mut p: Vec<String> = out.places.values().map(|(p, _)| p.clone()).collect();
    p.sort();
    p.dedup();
    p
}

async fn queue_event(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    event: &str,
    payload: Value,
) -> Result<(), DbErr> {
    let event = pnex_core::pipelines::PipelineEvent {
        event: event.into(),
        pipeline: pipeline.into(),
        payload,
        ts_ms: chrono::Utc::now().timestamp_millis(),
    };
    use crate::services::flow_events;
    flow_events::record(db, org, flow_events::PIPELINE, &event).await
}

/// Queues the progress events of a closed run for flows (D1082): its end,
/// each partition it made complete (`before`: those complete before it),
/// and the source caught up, once, when nothing is left on any position.
#[allow(clippy::too_many_arguments)]
pub async fn announce(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    doc: &pnex_core::pipeline::doc::Document,
    run: Uuid,
    reason: &str,
    out: &RunOutcome,
    before: &std::collections::HashSet<String>,
) -> Result<(), DbErr> {
    use pnex_core::pipelines::{
        PIPELINE_CAUGHT_UP, PIPELINE_PARTITION_COMPLETED, PIPELINE_RUN_FINISHED,
    };
    queue_event(
        db,
        org,
        pipeline,
        PIPELINE_RUN_FINISHED,
        json!({
            "run": run.to_string(),
            "reason": reason,
            "items": out.items.len(),
            "rows": out.written,
            "code": out.failure.as_ref().map(|f| f.code),
        }),
    )
    .await?;
    let touched = touched(out);
    let now = complete_partitions(db, org, pipeline, &touched).await?;
    let done: Vec<&String> = touched
        .iter()
        .filter(|p| now.contains(*p) && !before.contains(*p))
        .collect();
    if !done.is_empty() {
        let tables: Map<String, Value> = db
            .query_all_raw(stmt(
                "SELECT DISTINCT ON (d.name) d.name, t.id FROM datasets d \
                 JOIN dataset_transactions t ON t.dataset_id = d.id \
                 WHERE d.org_id = $1 AND d.name = ANY($2) AND t.state = 'committed' \
                 ORDER BY d.name, t.seq DESC",
                vec![
                    org.into(),
                    doc.table_writes()
                        .iter()
                        .map(|s| s.to_string())
                        .collect::<Vec<_>>()
                        .into(),
                ],
            ))
            .await?
            .iter()
            .map(|r| {
                Ok((
                    r.try_get::<String>("", "name")?,
                    Value::String(r.try_get::<Uuid>("", "id")?.to_string()),
                ))
            })
            .collect::<Result<_, DbErr>>()?;
        for p in done {
            let kept = db
                .query_one_raw(stmt(
                    "SELECT axes, complete_through FROM pipeline_progress \
                     WHERE org_id = $1 AND pipeline = $2 AND partition = $3",
                    vec![org.into(), pipeline.into(), p.clone().into()],
                ))
                .await?;
            let (axes, through) = match kept {
                Some(r) => (
                    r.try_get::<Value>("", "axes")?,
                    r.try_get::<Option<String>>("", "complete_through")?,
                ),
                None => (json!({}), None),
            };
            let payload = json!({
                "partition": p,
                "axes": axes,
                "complete_through": through,
                "tables": tables,
            });
            queue_event(db, org, pipeline, PIPELINE_PARTITION_COMPLETED, payload).await?;
        }
    }
    // A failed run says nothing of what the source has left.
    if out.failure.is_some() {
        return Ok(());
    }
    let items_left = db
        .query_one_raw(stmt(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM pipeline_items \
                 WHERE org_id = $1 AND pipeline = $2 AND {OPEN_ITEM}) AS left"
            ),
            vec![org.into(), pipeline.into()],
        ))
        .await?
        .map(|r| r.try_get::<bool>("", "left"))
        .transpose()?
        .unwrap_or(false);
    let left = items_left
        || connectors(db, org, pipeline, doc, None, None)
            .await?
            .iter()
            .any(|p| !matches!(p, Position::Items(_)) && has_left(p));
    let was = db
        .query_one_raw(stmt(
            "SELECT source_left FROM pipeline_runs \
             WHERE org_id = $1 AND pipeline = $2 AND id <> $3 AND source_left IS NOT NULL \
             ORDER BY started_at DESC LIMIT 1",
            vec![org.into(), pipeline.into(), run.into()],
        ))
        .await?
        .map(|r| r.try_get::<bool>("", "source_left"))
        .transpose()?;
    db.execute_raw(stmt(
        "UPDATE pipeline_runs SET source_left = $2 WHERE id = $1",
        vec![run.into(), left.into()],
    ))
    .await?;
    if !left && was != Some(false) {
        queue_event(
            db,
            org,
            pipeline,
            PIPELINE_CAUGHT_UP,
            json!({ "run": run.to_string() }),
        )
        .await?;
    }
    Ok(())
}

/// Keeps the progress of a tracked run (D1078): a partition the run no
/// longer enumerates is retired, one it enumerates again is active.
pub async fn keep_progress(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    parts: &[PartitionProgress],
) -> Result<(), DbErr> {
    for p in parts {
        db.execute_raw(stmt(
            "INSERT INTO pipeline_progress (org_id, pipeline, partition, axes, ord, total, done, \
               empty, failed, waiting, pending, complete_through, last_done) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             ON CONFLICT (org_id, pipeline, partition) DO UPDATE SET axes = EXCLUDED.axes, \
               ord = EXCLUDED.ord, total = EXCLUDED.total, done = EXCLUDED.done, \
               empty = EXCLUDED.empty, failed = EXCLUDED.failed, waiting = EXCLUDED.waiting, \
               pending = EXCLUDED.pending, complete_through = EXCLUDED.complete_through, \
               last_done = EXCLUDED.last_done, updated_at = now(), \
               created_at = CASE WHEN pipeline_progress.retired_at IS NULL \
                 THEN pipeline_progress.created_at ELSE now() END, \
               retired_at = NULL",
            vec![
                org.into(),
                pipeline.into(),
                p.label.clone().into(),
                Value::Object(p.axes.clone()).into(),
                (p.ord as i32).into(),
                (p.total as i32).into(),
                (p.done as i32).into(),
                (p.empty as i32).into(),
                (p.failed as i32).into(),
                (p.waiting as i32).into(),
                (p.pending as i32).into(),
                p.complete_through.clone().into(),
                p.last_done.clone().into(),
            ],
        ))
        .await?;
    }
    let labels: Vec<String> = parts.iter().map(|p| p.label.clone()).collect();
    db.execute_raw(stmt(
        "UPDATE pipeline_progress SET retired_at = now() \
         WHERE org_id = $1 AND pipeline = $2 AND retired_at IS NULL \
           AND NOT (partition = ANY($3))",
        vec![org.into(), pipeline.into(), labels.into()],
    ))
    .await?;
    Ok(())
}

/// When the last run of a pipeline ended (or beat, while it runs) and how.
pub async fn last_run(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
) -> Result<Option<(DateTime<Utc>, String)>, DbErr> {
    let Some(r) = db
        .query_one_raw(stmt(
            "SELECT COALESCE(finished_at, heartbeat_at) AS at, state FROM pipeline_runs \
             WHERE org_id = $1 AND pipeline = $2 ORDER BY started_at DESC LIMIT 1",
            vec![org.into(), pipeline.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    Ok(Some((r.try_get("", "at")?, r.try_get("", "state")?)))
}

/// Rows of the active partitions never asked yet (D1084).
pub async fn pending(db: &impl ConnectionTrait, org: i64, pipeline: &str) -> Result<i64, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT COALESCE(SUM(pending), 0)::bigint AS n FROM pipeline_progress \
             WHERE org_id = $1 AND pipeline = $2 AND retired_at IS NULL",
            vec![org.into(), pipeline.into()],
        ))
        .await?
        .map(|r| r.try_get::<i64>("", "n"))
        .transpose()?
        .unwrap_or(0))
}

/// Days the journal keeps a run: `PNEX_PIPELINE_RUNS_RETENTION_DAYS`, 90 by default.
fn retention_days() -> i64 {
    std::env::var("PNEX_PIPELINE_RUNS_RETENTION_DAYS")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|d| *d > 0)
        .unwrap_or(90)
}

/// Deletes the runs older than the retention, with the steps they journaled.
pub async fn purge(db: &impl ConnectionTrait) -> Result<u64, DbErr> {
    let days = retention_days() as i32;
    db.execute_raw(stmt(
        "DELETE FROM ingest_steps WHERE flow_id = 0 AND node_id LIKE 'pipeline:%' \
           AND created_at < now() - make_interval(days => $1)",
        vec![days.into()],
    ))
    .await?;
    // Finished jobs of the run queue (audit 2026-12-05 #12); a failed one
    // waits for its notice to be sent.
    db.execute_raw(stmt(
        "DELETE FROM pipeline_jobs WHERE state IN ('done', 'failed') \
           AND (state = 'done' OR notified_at IS NOT NULL) \
           AND finished_at < now() - make_interval(days => $1)",
        vec![days.into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "DELETE FROM pipeline_step_jobs WHERE state IN ('done', 'failed') \
           AND finished_at < now() - make_interval(days => $1)",
        vec![days.into()],
    ))
    .await?;
    Ok(db
        .execute_raw(stmt(
            "DELETE FROM pipeline_runs WHERE state <> 'running' \
               AND started_at < now() - make_interval(days => $1)",
            vec![days.into()],
        ))
        .await?
        .rows_affected())
}

pub(super) fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub(super) fn end_of(state: &str) -> PipelineRunEnd {
    match state {
        "running" => PipelineRunEnd::Running,
        "done" => PipelineRunEnd::Done,
        "empty" => PipelineRunEnd::Empty,
        "throttled" => PipelineRunEnd::Throttled,
        "stopped" => PipelineRunEnd::Stopped,
        "lost" => PipelineRunEnd::Lost,
        _ => PipelineRunEnd::Failed,
    }
}

fn place_of(v: &Value) -> Option<PipelineItemPlace> {
    let partition = v
        .get("partition")?
        .as_object()?
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
        .collect();
    Some(PipelineItemPlace {
        partition,
        label: v.get("label")?.as_str()?.to_string(),
        period: v.get("period").and_then(Value::as_str).map(str::to_string),
    })
}

/// What the caller knows of the pipeline's schedule.
pub struct Schedule {
    pub next_run_at: Option<DateTime<Utc>>,
    /// The schedule's step, to place a cursor's next full read in time.
    pub every_ms: Option<u64>,
    /// A pipeline upstream that holds this one back.
    pub upstream: Option<String>,
}

/// Rows of an active partition still to read: never asked, or waiting for
/// their navigation.
fn left(c: &ItemCounts) -> i64 {
    c.pending + c.waiting
}

fn eta(left: i64, pace: Pace, now: DateTime<Utc>) -> Eta {
    if left == 0 {
        return Eta {
            at: None,
            reason: Some("complete".into()),
        };
    }
    if pace.per_hour <= 0.0 {
        return Eta {
            at: None,
            reason: Some("no_measure".into()),
        };
    }
    if pace.stalled {
        return Eta {
            at: None,
            reason: Some("stalled".into()),
        };
    }
    let secs = (left as f64 / pace.per_hour * 3600.0).ceil() as i64;
    Eta {
        at: Some(iso(now + chrono::Duration::seconds(secs))),
        reason: None,
    }
}

/// Partitions read per call (D1081).
pub const PARTITIONS_PAGE_MAX: i64 = 200;

/// A page of the partitions of a tracked enumeration, in pick order (D1078,
/// D1079): each with the time its items left are read at `pace`, after
/// those of the partitions ahead of it.
async fn partitions(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    pace: Pace,
    now: DateTime<Utc>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<pnex_core::pipelines::PartitionProgress>), DbErr> {
    let count = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM pipeline_progress WHERE org_id = $1 AND pipeline = $2",
            vec![org.into(), pipeline.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get::<i64>("", "n"))?;
    let rows = db
        .query_all_raw(stmt(
            "SELECT * FROM (SELECT partition, axes, ord, total, done, empty, failed, waiting, \
               pending, complete_through, retired_at, \
               SUM(CASE WHEN retired_at IS NULL THEN pending + waiting ELSE 0 END) \
                 OVER (ORDER BY ord ROWS UNBOUNDED PRECEDING) AS ahead \
             FROM pipeline_progress WHERE org_id = $1 AND pipeline = $2) p \
             ORDER BY ord LIMIT $3 OFFSET $4",
            vec![org.into(), pipeline.into(), limit.into(), offset.into()],
        ))
        .await?;
    let mut out = Vec::new();
    for r in &rows {
        let n = |c: &str| -> Result<i64, DbErr> { Ok(i64::from(r.try_get::<i32>("", c)?)) };
        let retired: Option<DateTime<Utc>> = r.try_get("", "retired_at")?;
        let axes: Value = r.try_get("", "axes")?;
        let by_state = ItemCounts {
            done: n("done")?,
            empty: n("empty")?,
            failed: n("failed")?,
            waiting: n("waiting")?,
            pending: n("pending")?,
        };
        let ahead: i64 = r.try_get("", "ahead")?;
        out.push(pnex_core::pipelines::PartitionProgress {
            partition: axes
                .as_object()
                .map(|m: &Map<String, Value>| {
                    m.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                        .collect()
                })
                .unwrap_or_default(),
            label: r.try_get("", "partition")?,
            order: n("ord")?,
            state: if retired.is_some() {
                PartitionState::Retired
            } else {
                PartitionState::Active
            },
            total: n("total")?,
            eta: match (retired, left(&by_state)) {
                (Some(_), _) | (None, 0) => eta(0, pace, now),
                (None, _) => eta(ahead, pace, now),
            },
            by_state,
            complete_through: r.try_get("", "complete_through")?,
        });
    }
    Ok((count, out))
}

/// How fast a pipeline reads its items (D1079).
#[derive(Clone, Copy)]
struct Pace {
    /// Over the last day.
    per_hour: f64,
    /// No item read in the last hour, nor by the last run: a pipeline that
    /// runs every few hours is not stalled between two runs.
    stalled: bool,
}

/// [`Pace`] of the pipeline `$2` of the org `$1`, or of the row a query joins it to.
fn pace_sql(org: &str, pipeline: &str) -> String {
    format!(
        "SELECT COALESCE(SUM(items) FILTER (WHERE state <> 'running'), 0)::float8 / 24 AS rate, \
           COALESCE(SUM(items) FILTER (WHERE state = 'running' \
             OR finished_at > now() - interval '1 hour'), 0) = 0 \
           AND COALESCE((array_agg(items ORDER BY finished_at DESC) \
             FILTER (WHERE state <> 'running'))[1], 0) = 0 AS stalled \
         FROM pipeline_runs WHERE org_id = {org} AND pipeline = {pipeline} \
           AND (state = 'running' OR finished_at > now() - interval '24 hours')"
    )
}

/// The pipelines that stopped reading while items wait, and that nobody was told about:
/// `(org, pipeline, name)`. One that a pause or another pipeline holds back is not stuck.
pub async fn newly_stalled(
    db: &DatabaseConnection,
    now: DateTime<Utc>,
) -> Result<Vec<(i64, String, String)>, crate::services::datasets::DatasetError> {
    // It read again: the next stall is another one.
    db.execute_unprepared(
        "DELETE FROM pipeline_stalls s USING pipeline_runs r \
         WHERE r.org_id = s.org_id AND r.pipeline = s.pipeline AND r.items > 0 \
           AND (r.state = 'running' OR r.finished_at > s.notified_at)",
    )
    .await?;
    let due = db
        .query_all_raw(stmt(
            &format!(
                "SELECT p.org_id, p.pipeline FROM (SELECT DISTINCT org_id, pipeline \
                   FROM pipeline_progress WHERE retired_at IS NULL AND pending + waiting > 0) p \
                 JOIN LATERAL ({}) pace ON pace.rate > 0 AND pace.stalled \
                 WHERE NOT EXISTS (SELECT 1 FROM pipeline_stalls s \
                   WHERE s.org_id = p.org_id AND s.pipeline = p.pipeline)",
                pace_sql("p.org_id", "p.pipeline")
            ),
            vec![],
        ))
        .await?;
    let mut out = Vec::new();
    for r in &due {
        let (org, key): (i64, String) = (r.try_get("", "org_id")?, r.try_get("", "pipeline")?);
        let one = super::board::BoardQuery {
            state: None,
            q: None,
            origin: None,
            only: Some(vec![key.clone()]),
            limit: 1,
            offset: 0,
        };
        let page = super::board::board(db, org, &one, now).await?;
        let stuck = |s| {
            matches!(
                s,
                PipelineState::CatchingUp | PipelineState::Due | PipelineState::Failed
            )
        };
        let Some(row) = page.rows.into_iter().find(|r| stuck(r.state)) else {
            continue;
        };
        db.execute_raw(stmt(
            "INSERT INTO pipeline_stalls (org_id, pipeline) VALUES ($1, $2)",
            vec![org.into(), key.clone().into()],
        ))
        .await?;
        out.push((org, key, row.name));
    }
    Ok(out)
}

async fn pace(db: &impl ConnectionTrait, org: i64, pipeline: &str) -> Result<Pace, DbErr> {
    let r = db
        .query_one_raw(stmt(
            &pace_sql("$1", "$2"),
            vec![org.into(), pipeline.into()],
        ))
        .await?
        .ok_or_else(|| DbErr::Custom("pipeline pace".into()))?;
    Ok(Pace {
        per_hour: r.try_get("", "rate")?,
        stalled: r.try_get("", "stalled")?,
    })
}

/// A page of the partitions at the measured rate (`…/partitions`).
pub async fn partitions_page(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    now: DateTime<Utc>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<pnex_core::pipelines::PartitionProgress>), DbErr> {
    let pace = pace(db, org, pipeline).await?;
    partitions(db, org, pipeline, pace, now, limit, offset).await
}

/// The position of a tracked enumeration (D1078).
async fn items(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    e: &pnex_core::pipeline::doc::Enumerate,
    pace: Pace,
    now: DateTime<Utc>,
) -> Result<Option<ItemsPosition>, DbErr> {
    let Some(r) = db
        .query_one_raw(stmt(
            "SELECT \
               COALESCE(SUM(total) FILTER (WHERE retired_at IS NULL), 0)::bigint AS total, \
               COALESCE(SUM(done) FILTER (WHERE retired_at IS NULL), 0)::bigint AS done, \
               COALESCE(SUM(empty) FILTER (WHERE retired_at IS NULL), 0)::bigint AS empty, \
               COALESCE(SUM(failed) FILTER (WHERE retired_at IS NULL), 0)::bigint AS failed, \
               COALESCE(SUM(waiting) FILTER (WHERE retired_at IS NULL), 0)::bigint AS waiting, \
               COALESCE(SUM(pending) FILTER (WHERE retired_at IS NULL), 0)::bigint AS pending, \
               MIN(complete_through) FILTER (WHERE retired_at IS NULL) AS through, \
               bool_and(complete_through IS NOT NULL) FILTER (WHERE retired_at IS NULL) AS all_through, \
               MAX(GREATEST(created_at, COALESCE(retired_at, created_at))) AS changed, \
               count(*) AS n \
             FROM pipeline_progress WHERE org_id = $1 AND pipeline = $2",
            vec![org.into(), pipeline.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    if r.try_get::<i64>("", "n")? == 0 {
        return Ok(None);
    }
    let n = |c: &str| r.try_get::<i64>("", c);
    let (_, partitions) = partitions(db, org, pipeline, pace, now, PARTITIONS_PAGE_MAX, 0).await?;
    let progress_axis = e.progress_axis().map(|a| a.as_.clone());
    let through: Option<String> = r.try_get("", "through")?;
    let all_through: Option<bool> = r.try_get("", "all_through")?;
    Ok(Some(ItemsPosition {
        total: n("total")?,
        by_state: ItemCounts {
            done: n("done")?,
            empty: n("empty")?,
            failed: n("failed")?,
            waiting: n("waiting")?,
            pending: n("pending")?,
        },
        complete_through: through.filter(|_| progress_axis.is_some() && all_through == Some(true)),
        progress_axis,
        total_changed_at: r.try_get::<Option<DateTime<Utc>>>("", "changed")?.map(iso),
        partitions_count: n("n")?,
        partitions,
    }))
}

/// The positions of the `connector` steps (D1078): the cursor kept for a
/// database or REST read, the inbox of a webhook. Never asks the connector.
async fn connectors(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    doc: &pnex_core::pipeline::doc::Document,
    every_ms: Option<u64>,
    next_run_at: Option<DateTime<Utc>>,
) -> Result<Vec<Position>, DbErr> {
    use pnex_core::pipeline::doc::Step;
    let mut out = Vec::new();
    for c in doc.steps.iter().filter_map(|s| match s {
        Step::Connector(c) => Some(c),
        _ => None,
    }) {
        let kind = db
            .query_one_raw(stmt(
                "SELECT id, kind FROM connectors WHERE org_id = $1 AND name = $2",
                vec![org.into(), c.name.clone().into()],
            ))
            .await?;
        let kept = db
            .query_one_raw(stmt(
                "SELECT value, runs, advanced_at, capped FROM pipeline_cursors \
                 WHERE org_id = $1 AND pipeline = $2 AND step = $3",
                vec![org.into(), pipeline.into(), c.as_.clone().into()],
            ))
            .await?;
        let value: Option<String> = kept.as_ref().map(|k| k.try_get("", "value")).transpose()?;
        let runs: i32 = kept.as_ref().map_or(Ok(0), |k| k.try_get("", "runs"))?;
        let capped: bool = kept
            .as_ref()
            .map_or(Ok(false), |k| k.try_get("", "capped"))?;
        let advanced: Option<DateTime<Utc>> = kept
            .as_ref()
            .map(|k| k.try_get("", "advanced_at"))
            .transpose()?
            .flatten();
        match kind {
            Some(k) if k.try_get::<String>("", "kind")? == "webhook" => {
                let id: Uuid = k.try_get("", "id")?;
                // The inbox cursor is the id of the last call read (D795).
                let last: i64 = value.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0);
                let r = db
                    .query_one_raw(stmt(
                        "SELECT max(received_at) AS last, \
                           count(*) FILTER (WHERE id > $3) AS unread, \
                           min(received_at) FILTER (WHERE id > $3) AS oldest \
                         FROM connector_inbox WHERE org_id = $1 AND connector_id = $2",
                        vec![org.into(), id.into(), last.into()],
                    ))
                    .await?;
                let get = |c: &str| -> Result<Option<DateTime<Utc>>, DbErr> {
                    r.as_ref().map_or(Ok(None), |r| r.try_get("", c))
                };
                out.push(Position::Inbox(InboxPosition {
                    connector: c.name.clone(),
                    last_received_at: get("last")?.map(iso),
                    unread: r.as_ref().map_or(Ok(0), |r| r.try_get("", "unread"))?,
                    oldest_unread_at: get("oldest")?.map(iso),
                }));
            }
            _ => {
                let Some(cur) = &c.cursor else { continue };
                // Full reads come every `full_every` runs: in time, at the schedule's pace.
                let next_full_read_at = match (cur.full_every, every_ms, next_run_at) {
                    (Some(n), Some(every), Some(next)) => {
                        let ahead = i64::from(n).saturating_sub(i64::from(runs)).max(0);
                        Some(iso(
                            next + chrono::Duration::milliseconds(ahead * every as i64)
                        ))
                    }
                    _ => None,
                };
                out.push(Position::Cursor(CursorPosition {
                    connector: c.name.clone(),
                    column: cur.column.clone(),
                    value,
                    advanced_at: advanced.map(iso),
                    capped,
                    next_full_read_at,
                }));
            }
        }
    }
    Ok(out)
}

/// Whether a position still has something to give (§3.15).
fn has_left(p: &Position) -> bool {
    match p {
        Position::Items(i) => i.by_state.pending + i.by_state.waiting + i.by_state.failed > 0,
        Position::Cursor(c) => c.capped,
        Position::Inbox(i) => i.unread > 0,
    }
}

/// Whether the pipeline's source holds something never read: items never
/// asked, a capped cursor, calls unread. A pipeline there chains its runs
/// (D1084); items failed wait for their retry instead.
pub async fn catching_up(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    doc: &pnex_core::pipeline::doc::Document,
) -> Result<bool, DbErr> {
    if pending(db, org, pipeline).await? > 0 {
        return Ok(true);
    }
    Ok(connectors(db, org, pipeline, doc, None, None)
        .await?
        .iter()
        .any(|p| match p {
            Position::Items(_) => false,
            other => has_left(other),
        }))
}

/// The state of a pipeline and its reason (§3.15), from its last run (its
/// state, `lost` once its heartbeat stopped, and its reason), the pause of a
/// host it reads, a pipeline upstream that holds it, and whether its source
/// has something left.
pub(super) fn state_of(
    last: Option<(&str, Option<PipelineReason>)>,
    pause: Option<&HostPause>,
    upstream: Option<&str>,
    left: bool,
    next_run_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> (PipelineState, Option<PipelineReason>) {
    if let Some(("running", _)) = last {
        return (PipelineState::Running, None);
    }
    if let Some(p) = pause {
        return (
            PipelineState::Paused,
            Some(PipelineReason {
                code: pnex_core::err_codes::PIPELINE_HOST_PAUSED.into(),
                args: json!({ "host": p.host, "until": p.until }),
            }),
        );
    }
    if let Some(up) = upstream {
        return (
            PipelineState::WaitingUpstream,
            Some(PipelineReason {
                code: pnex_core::err_codes::PIPELINE_WAITING_UPSTREAM.into(),
                args: json!({ "pipeline": up }),
            }),
        );
    }
    if let Some((s @ ("failed" | "lost"), why)) = last {
        // A lost run never wrote its code: the loss is the reason.
        let why = match why {
            Some(w) if s == "failed" => w,
            _ => PipelineReason {
                code: if s == "lost" {
                    pnex_core::err_codes::PIPELINE_RUN_LOST
                } else {
                    pnex_core::err_codes::PIPELINE_RUN_FAILED
                }
                .into(),
                args: Value::Null,
            },
        };
        return (PipelineState::Failed, Some(why));
    }
    if left {
        (PipelineState::CatchingUp, None)
    } else if next_run_at.is_some_and(|t| t <= now) {
        (PipelineState::Due, None)
    } else {
        (PipelineState::UpToDate, None)
    }
}

/// The progress of a pipeline for the org (D1076–D1080). `full`: the
/// caller holds `pipelines:read` and sees the runs and the host pause.
pub async fn read(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    doc: &pnex_core::pipeline::doc::Document,
    schedule: Schedule,
    full: bool,
    now: DateTime<Utc>,
) -> Result<PipelineProgress, DbErr> {
    let last = db
        .query_one_raw(stmt(
            "SELECT state, started_at, finished_at, heartbeat_at, current_item, items, rows, \
               bytes, code, args, work FROM pipeline_runs \
             WHERE org_id = $1 AND pipeline = $2 ORDER BY started_at DESC LIMIT 1",
            vec![org.into(), pipeline.into()],
        ))
        .await?;
    let (mut run, mut work) = (None, None);
    if let Some(r) = last {
        let mut state: String = r.try_get("", "state")?;
        let beat: DateTime<Utc> = r.try_get("", "heartbeat_at")?;
        if state == "running" && (now - beat).num_seconds() > LOST_AFTER_SECS {
            state = "lost".into();
        }
        if state == "running" && full {
            work = r
                .try_get::<Option<Value>>("", "work")?
                .and_then(|w| serde_json::from_value::<RunWork>(w).ok())
                .filter(|w| w.collected_bytes > 0 || w.slices > 0);
        }
        let code: Option<String> = r.try_get("", "code")?;
        let args: Option<Value> = r.try_get("", "args")?;
        run = Some((
            state,
            PipelineRunSummary {
                started_at: iso(r.try_get("", "started_at")?),
                finished_at: r
                    .try_get::<Option<DateTime<Utc>>>("", "finished_at")?
                    .map(iso),
                reason: PipelineRunEnd::Running,
                items: i64::from(r.try_get::<i32>("", "items")?),
                rows: r.try_get("", "rows")?,
                bytes: r.try_get("", "bytes")?,
            },
            r.try_get::<Option<Value>>("", "current_item")?,
            code.map(|code| PipelineReason {
                code,
                args: args.unwrap_or(Value::Null),
            }),
        ));
    }

    // The measured rate over the last hour and day (D1079).
    let rate = |hours: i32| {
        stmt(
            "SELECT COALESCE(SUM(items), 0)::float8 AS items, COALESCE(SUM(rows), 0)::float8 AS rows, \
               COALESCE(SUM(bytes), 0)::float8 AS bytes FROM pipeline_runs \
             WHERE org_id = $1 AND pipeline = $2 AND state <> 'running' \
               AND finished_at > now() - make_interval(hours => $3)",
            vec![org.into(), pipeline.into(), hours.into()],
        )
    };
    let mut throughput = Throughput::default();
    for (hours, slot) in [(1, &mut throughput.h1), (24, &mut throughput.h24)] {
        if let Some(r) = db.query_one_raw(rate(hours)).await? {
            let per =
                |c: &str| -> Result<f64, DbErr> { Ok(r.try_get::<f64>("", c)? / f64::from(hours)) };
            *slot = Rate {
                items: per("items")?,
                rows: per("rows")?,
                bytes: per("bytes")?,
            };
        }
    }

    let pace = pace(db, org, pipeline).await?;
    let mut positions = Vec::new();
    let tracked = match doc.steps.first() {
        Some(pnex_core::pipeline::doc::Step::Enumerate(e)) if e.track => Some(e),
        _ => None,
    };
    if let Some(e) = tracked {
        if let Some(p) = items(db, org, pipeline, e, pace, now).await? {
            positions.push(Position::Items(p));
        }
    }
    positions.extend(
        connectors(
            db,
            org,
            pipeline,
            doc,
            schedule.every_ms,
            schedule.next_run_at,
        )
        .await?,
    );
    let counted = positions.iter().find_map(|p| match p {
        Position::Items(i) => Some(left(&i.by_state)),
        _ => None,
    });

    // The pause of a host the document reads (D1080).
    let mut pause = None;
    for host in &doc.hosts {
        if let Some((pushes, until)) = super::pace::pause_of(host).await {
            pause = Some(HostPause {
                host: host.clone(),
                pushes: i64::from(pushes),
                until: iso(until),
            });
            break;
        }
    }

    let running = run.as_ref().is_some_and(|(s, ..)| s == "running");
    let (state, reason) = state_of(
        run.as_ref().map(|(s, _, _, why)| (s.as_str(), why.clone())),
        pause.as_ref(),
        schedule.upstream.as_deref(),
        positions.iter().any(has_left),
        schedule.next_run_at,
        now,
    );

    let tables = tables(db, org, doc).await?;
    let (concurrency, _) = super::concurrency::effective(db, org, pipeline, doc).await?;
    let current_item = run
        .as_ref()
        .filter(|_| running)
        .and_then(|(_, _, c, _)| c.as_ref())
        .and_then(place_of);
    let last_run = run.map(|(s, mut summary, _, _)| {
        summary.reason = end_of(&s);
        summary
    });
    Ok(PipelineProgress {
        state,
        reason: reason.filter(|_| full),
        last_run: last_run.filter(|_| full),
        next_run_at: schedule.next_run_at.map(iso),
        current_item,
        work,
        pause: pause.filter(|_| full),
        eta: match counted {
            Some(n) => eta(n, pace, now),
            None => Eta {
                at: None,
                reason: Some("no_items".into()),
            },
        },
        positions,
        throughput,
        tables,
        concurrency,
    })
}

/// The last commit of each Table the document writes.
async fn tables(
    db: &DatabaseConnection,
    org: i64,
    doc: &pnex_core::pipeline::doc::Document,
) -> Result<Vec<TableCommit>, DbErr> {
    let mut out = Vec::new();
    for name in doc.table_writes() {
        let r = db
            .query_one_raw(stmt(
                "SELECT t.id, t.committed_at FROM datasets d \
                 LEFT JOIN LATERAL (SELECT id, committed_at FROM dataset_transactions \
                   WHERE dataset_id = d.id AND state = 'committed' ORDER BY seq DESC LIMIT 1) t \
                   ON true \
                 WHERE d.org_id = $1 AND d.name = $2",
                vec![org.into(), name.into()],
            ))
            .await?;
        let (id, at) = match r {
            Some(r) => (
                r.try_get::<Option<Uuid>>("", "id")?,
                r.try_get::<Option<DateTime<Utc>>>("", "committed_at")?,
            ),
            None => (None, None),
        };
        out.push(TableCommit {
            table: name.to_string(),
            transaction_id: id.map(|u| u.to_string()),
            committed_at: at.map(iso),
        });
    }
    Ok(out)
}

/// Failed items of a group a page shows at most.
const ERRORS_PER_CODE: i64 = 20;

/// The failed items of a pipeline, grouped by code, the largest first (D1083).
pub async fn errors(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
) -> Result<pnex_core::pipelines::PipelineErrors, DbErr> {
    use pnex_core::pipelines::{ErrorGroup, FailedItem, PipelineErrors};
    let rows = db
        .query_all_raw(stmt(
            "SELECT code, count, item, partition, period, args, failures, retry_after, updated_at \
             FROM (SELECT COALESCE(code, '') AS code, item, partition, period, args, failures, \
                     retry_after, updated_at, count(*) OVER (PARTITION BY code) AS count, \
                     row_number() OVER (PARTITION BY code ORDER BY updated_at DESC, item) AS n \
                   FROM pipeline_items WHERE org_id = $1 AND pipeline = $2 AND state = 'failed') f \
             WHERE n <= $3 ORDER BY count DESC, code, n",
            vec![org.into(), pipeline.into(), ERRORS_PER_CODE.into()],
        ))
        .await?;
    let mut groups: Vec<ErrorGroup> = Vec::new();
    for r in rows {
        let code: String = r.try_get("", "code")?;
        let retry: Option<DateTime<Utc>> = r.try_get("", "retry_after")?;
        let at: DateTime<Utc> = r.try_get("", "updated_at")?;
        let item = FailedItem {
            item: r.try_get("", "item")?,
            partition: r.try_get("", "partition")?,
            period: r.try_get("", "period")?,
            args: r
                .try_get::<Option<serde_json::Value>>("", "args")?
                .unwrap_or(serde_json::Value::Null),
            failures: r.try_get("", "failures")?,
            retry_at: retry.map(iso),
            failed_at: iso(at),
        };
        match groups.last_mut().filter(|g| g.code == code) {
            Some(g) => g.items.push(item),
            None => groups.push(ErrorGroup {
                code,
                count: r.try_get("", "count")?,
                items: vec![item],
            }),
        }
    }
    Ok(PipelineErrors {
        failed: groups.iter().map(|g| g.count).sum(),
        groups,
    })
}

/// Makes the failed items due at once, their failures forgotten, for the
/// next run; how many (D1083). It starts no run.
pub async fn retry(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    which: &pnex_core::pipelines::ItemsRetry,
) -> Result<i64, DbErr> {
    let done = db
        .execute_raw(stmt(
            "UPDATE pipeline_items SET retry_after = now(), failures = 0, updated_at = now() \
             WHERE org_id = $1 AND pipeline = $2 AND state = 'failed' \
               AND ($3::text IS NULL OR COALESCE(code, '') = $3) \
               AND ($4::text IS NULL OR partition = $4)",
            vec![
                org.into(),
                pipeline.into(),
                which.code.clone().into(),
                which.partition.clone().into(),
            ],
        ))
        .await?;
    Ok(done.rows_affected() as i64)
}

/// A page of the run journal of a pipeline, newest first; `reason` keeps
/// the runs that ended so (D1077), `run` only that run.
pub async fn runs_page(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    reason: Option<&str>,
    run: Option<Uuid>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<pnex_core::pipelines::PipelineRunLine>), DbErr> {
    let filter = "org_id = $1 AND pipeline = $2 AND ($3::text IS NULL OR state = $3) \
                  AND ($4::uuid IS NULL OR id = $4)";
    let args =
        || -> Vec<sea_orm::Value> { vec![org.into(), pipeline.into(), reason.into(), run.into()] };
    let total: i64 = db
        .query_one_raw(stmt(
            &format!("SELECT count(*) AS n FROM pipeline_runs WHERE {filter}"),
            args(),
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let mut values = args();
    values.extend([limit.into(), offset.into()]);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT id, version, state, started_at, finished_at, items, done, empty, failed, \
                   rows, bytes, pushbacks, steps, code, args FROM pipeline_runs WHERE {filter} \
                 ORDER BY started_at DESC, id LIMIT $5 OFFSET $6"
            ),
            values,
        ))
        .await?;
    let counts = |v: serde_json::Value| -> BTreeMap<String, i64> {
        serde_json::from_value(v).unwrap_or_default()
    };
    let lines = rows
        .iter()
        .map(|r| {
            let state: String = r.try_get("", "state")?;
            Ok(pnex_core::pipelines::PipelineRunLine {
                id: r.try_get::<Uuid>("", "id")?.to_string(),
                version: r.try_get("", "version")?,
                reason: end_of(&state),
                started_at: iso(r.try_get("", "started_at")?),
                finished_at: r
                    .try_get::<Option<DateTime<Utc>>>("", "finished_at")?
                    .map(iso),
                items: i64::from(r.try_get::<i32>("", "items")?),
                done: i64::from(r.try_get::<i32>("", "done")?),
                empty: i64::from(r.try_get::<i32>("", "empty")?),
                failed: i64::from(r.try_get::<i32>("", "failed")?),
                rows: r.try_get("", "rows")?,
                bytes: r.try_get("", "bytes")?,
                pushbacks: counts(r.try_get("", "pushbacks")?),
                steps: counts(r.try_get("", "steps")?),
                code: r.try_get("", "code")?,
                args: r.try_get("", "args")?,
            })
        })
        .collect::<Result<Vec<_>, DbErr>>()?;
    Ok((total, lines))
}

/// Most period columns one coverage read gives (D1081).
pub const COVERAGE_PERIODS_MAX: i64 = 366;

/// The coverage step of a periods axis: its own.
pub fn axis_step(axis: pnex_core::pipeline::doc::Period) -> pnex_core::pipelines::CoverageStep {
    use pnex_core::pipeline::doc::Period as P;
    use pnex_core::pipelines::CoverageStep as S;
    match axis {
        P::Hour => S::Hour,
        P::Day => S::Day,
        P::Week => S::Week,
        P::Month => S::Month,
        P::Quarter => S::Quarter,
        P::Year => S::Year,
    }
}

/// The SQL that groups an item's `period` at `step`, or none when `step` is
/// narrower than the axis or cuts its periods (an ISO week spans two months).
pub fn coverage_group(
    axis: pnex_core::pipeline::doc::Period,
    step: pnex_core::pipelines::CoverageStep,
) -> Option<&'static str> {
    use pnex_core::pipeline::doc::Period as P;
    use pnex_core::pipelines::CoverageStep as S;
    if axis_step(axis) == step {
        return Some("period");
    }
    match (axis, step) {
        (_, S::Year) => Some("left(period, 4)"),
        (P::Hour | P::Day | P::Month, S::Quarter) => {
            Some("left(period, 4) || '-Q' || ((substr(period, 6, 2)::int + 2) / 3)")
        }
        (P::Hour | P::Day, S::Month) => Some("left(period, 7)"),
        (P::Hour | P::Day, S::Week) => Some("to_char(left(period, 10)::date, 'IYYY-\"W\"IW')"),
        (P::Hour, S::Day) => Some("left(period, 10)"),
        _ => None,
    }
}

/// The coverage grid of a tracked enumeration: `group` from [`coverage_group`],
/// periods between `from` and `to` (the latest ones without `from`).
#[allow(clippy::too_many_arguments)]
pub async fn coverage(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    step: pnex_core::pipelines::CoverageStep,
    group: &str,
    from: Option<&str>,
    to: Option<&str>,
    partition_offset: i64,
) -> Result<pnex_core::pipelines::PipelineCoverage, DbErr> {
    use pnex_core::pipelines::{CoverageCell, CoverageRow, PipelineCoverage};
    let items = format!(
        "SELECT partition, {group} AS period, state, rows FROM pipeline_items \
         WHERE org_id = $1 AND pipeline = $2 AND partition IS NOT NULL AND period IS NOT NULL"
    );
    let order = if from.is_some() { "ASC" } else { "DESC" };
    let mut periods: Vec<String> = db
        .query_all_raw(stmt(
            &format!(
                "SELECT DISTINCT period FROM ({items}) g \
                 WHERE ($3::text IS NULL OR period >= $3) AND ($4::text IS NULL OR period <= $4) \
                 ORDER BY period {order} LIMIT {COVERAGE_PERIODS_MAX}"
            ),
            vec![org.into(), pipeline.into(), from.into(), to.into()],
        ))
        .await?
        .iter()
        .map(|r| r.try_get::<String>("", "period"))
        .collect::<Result<_, _>>()?;
    periods.sort();
    let count = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM pipeline_progress \
             WHERE org_id = $1 AND pipeline = $2 AND retired_at IS NULL",
            vec![org.into(), pipeline.into()],
        ))
        .await?
        .map(|r| r.try_get::<i64>("", "n"))
        .transpose()?
        .unwrap_or(0);
    let names: Vec<String> = db
        .query_all_raw(stmt(
            "SELECT partition FROM pipeline_progress \
             WHERE org_id = $1 AND pipeline = $2 AND retired_at IS NULL \
             ORDER BY ord, partition LIMIT $3 OFFSET $4",
            vec![
                org.into(),
                pipeline.into(),
                PARTITIONS_PAGE_MAX.into(),
                partition_offset.into(),
            ],
        ))
        .await?
        .iter()
        .map(|r| r.try_get::<String>("", "partition"))
        .collect::<Result<_, _>>()?;
    let cells = db
        .query_all_raw(stmt(
            &format!(
                "SELECT partition, period, \
                   count(*) FILTER (WHERE state = 'done') AS done, \
                   count(*) FILTER (WHERE state = 'empty') AS empty, \
                   count(*) FILTER (WHERE state = 'failed') AS failed, \
                   count(*) FILTER (WHERE state = 'waiting') AS waiting, \
                   count(*) FILTER (WHERE state = 'pending') AS pending, \
                   COALESCE(sum(rows), 0)::bigint AS rows \
                 FROM ({items}) g WHERE period = ANY($3) AND partition = ANY($4) \
                 GROUP BY partition, period ORDER BY period"
            ),
            vec![
                org.into(),
                pipeline.into(),
                periods.clone().into(),
                names.clone().into(),
            ],
        ))
        .await?;
    let mut by: BTreeMap<String, Vec<CoverageCell>> = BTreeMap::new();
    for r in cells {
        let n = |c: &str| r.try_get::<i64>("", c);
        by.entry(r.try_get("", "partition")?)
            .or_default()
            .push(CoverageCell {
                period: r.try_get("", "period")?,
                done: n("done")?,
                empty: n("empty")?,
                failed: n("failed")?,
                waiting: n("waiting")?,
                pending: n("pending")?,
                rows: n("rows")?,
            });
    }
    Ok(PipelineCoverage {
        step: Some(step),
        periods,
        partitions: count,
        rows: names
            .into_iter()
            .map(|p| CoverageRow {
                cells: by.remove(&p).unwrap_or_default(),
                partition: p,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D1079: the end comes from the measured rate, never from a cadence.
    #[test]
    fn eta_comes_from_the_measured_rate() {
        let now = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let pace = |per_hour, stalled| Pace { per_hour, stalled };
        assert_eq!(
            eta(0, pace(30.0, true), now).reason.as_deref(),
            Some("complete")
        );
        let none = eta(10, pace(0.0, true), now);
        assert_eq!(
            (none.at, none.reason.as_deref()),
            (None, Some("no_measure"))
        );
        let at = eta(60, pace(30.0, false), now);
        assert_eq!(at.at.as_deref(), Some("2026-12-04T12:00:00Z"));
        assert_eq!(at.reason, None);
        // Nothing advances: the rate of the day promises nothing.
        let stalled = eta(60, pace(30.0, true), now);
        assert_eq!(
            (stalled.at, stalled.reason.as_deref()),
            (None, Some("stalled"))
        );
    }

    /// A push back counts for its host: a 429, a 503 or a lost connection.
    #[test]
    fn push_backs_name_their_host() {
        let f = |code, args| super::super::fail(code, args);
        let url = "https://datafeed.example.org/a/b.bi5";
        assert_eq!(
            pushed_by(&f("http_status", json!({ "url": url, "status": 429 }))).as_deref(),
            Some("datafeed.example.org")
        );
        assert_eq!(
            pushed_by(&f("unreachable", json!({ "url": url }))).as_deref(),
            Some("datafeed.example.org")
        );
        assert_eq!(
            pushed_by(&f("http_status", json!({ "url": url, "status": 404 }))),
            None
        );
        // A refusal of the pause itself is not a push back of the host.
        assert_eq!(pushed_by(&f("throttled", json!({ "host": "x" }))), None);
    }
}
