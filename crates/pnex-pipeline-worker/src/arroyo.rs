//! Runs the continuous pipelines (pipelines.md D1607, D1611): one Arroyo process group
//! each, kept alive from the last checkpoint, killed when it takes too much memory or
//! stops moving. The server decides what runs; this only claims and reports.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use pnex_core::err_codes;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{watch, Semaphore};
use uuid::Uuid;

use crate::stream::{PASSWORD_VAR, USER_VAR};
use crate::{cut, env_or, Config, Worker};

const TICK: Duration = Duration::from_secs(3);
/// Without a beat this long, another worker takes the pipeline.
const DEAD_AFTER_SECS: i32 = 60;
/// Before that: two processes on one state would break it.
const CUT_OFF: Duration = Duration::from_secs(40);
/// Longest time without a finished checkpoint (one each 10 s when all is well).
const STALLED: Duration = Duration::from_secs(180);
/// What a stop leaves to the last checkpoint and to the copy of the state.
const GRACE: Duration = Duration::from_secs(60);
const RESTARTS_IN_A_ROW: u32 = 5;
const ACTIVE: &str = "('starting', 'running', 'restarting')";
/// Rows were erased from none of its tables: else nothing computed from them may go on.
const WHOLE: &str = "NOT EXISTS (SELECT 1 FROM dataset_streams d \
     WHERE d.reset AND d.dataset_id = ANY(pipeline_streams.sources))";

#[derive(Clone)]
pub struct Settings {
    pub bin: PathBuf,
    /// Pipelines this process runs at once.
    pub slots: usize,
    /// Most memory of one pipeline.
    pub memory_bytes: u64,
}

impl Settings {
    /// `None` when this deployment runs no continuous pipeline.
    pub fn from_env() -> Option<Self> {
        let bin = std::env::var("PNEX_ARROYO_BIN").ok()?;
        (!bin.is_empty()).then(|| Self {
            bin: bin.into(),
            slots: env_or("PNEX_ARROYO_SLOTS", 3usize),
            memory_bytes: env_or("PNEX_ARROYO_MEMORY_MB", 1024u64) * 1024 * 1024,
        })
    }
}

struct Claimed {
    pipeline: Uuid,
    org: i64,
    epoch: i32,
    run: Uuid,
    program: String,
}

/// Why a process is no longer there.
#[derive(Debug)]
enum End {
    /// Stopped, moved to another state, or this worker leaves.
    Asked,
    /// The database did not answer: whoever has it now goes on.
    CutOff,
    Broken(&'static str),
    /// Arroyo cannot run the query: trying again changes nothing.
    Refused(String),
}

struct Supervisor {
    pool: PgPool,
    config: Config,
    settings: Settings,
    me: Uuid,
    stop: watch::Receiver<bool>,
}

/// Runs until `stop` turns true and every process ended cleanly.
pub async fn supervise(worker: &Worker, settings: Settings, stop: watch::Receiver<bool>) {
    // Arroyo runs as the same user: it must not read this process's environment in /proc.
    // SAFETY: plain syscall on this process.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };
    let slots = Arc::new(Semaphore::new(settings.slots));
    let all = settings.slots as u32;
    let s = Arc::new(Supervisor {
        pool: worker.pool.clone(),
        config: worker.config.clone(),
        settings,
        me: Uuid::new_v4(),
        stop,
    });
    while !*s.stop.borrow() {
        if let Ok(slot) = slots.clone().try_acquire_owned() {
            match s.claim().await {
                Ok(Some(c)) => {
                    let s = s.clone();
                    tokio::spawn(async move {
                        s.keep(&c).await;
                        drop(slot);
                    });
                    continue;
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("continuous pipelines unavailable: {e}"),
            }
        }
        tokio::time::sleep(TICK).await;
    }
    let _ = slots.acquire_many(all).await;
}

impl Supervisor {
    async fn claim(&self) -> Result<Option<Claimed>, sqlx::Error> {
        let sql = format!(
            "UPDATE pipeline_streams SET worker = $1, heartbeat_at = now() WHERE pipeline_id = ( \
               SELECT pipeline_id FROM pipeline_streams WHERE state IN {ACTIVE} \
                 AND (worker IS NULL OR heartbeat_at < now() - make_interval(secs => $2)) \
                 AND {WHOLE} \
               ORDER BY started_at LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING pipeline_id, org_id, epoch, run_id, arroyo_sql"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(self.me)
            .bind(f64::from(DEAD_AFTER_SECS))
            .fetch_optional(&self.pool)
            .await?;
        row.map(|r| {
            Ok(Claimed {
                pipeline: r.try_get("pipeline_id")?,
                org: r.try_get("org_id")?,
                epoch: r.try_get("epoch")?,
                run: r.try_get("run_id")?,
                program: r.try_get("arroyo_sql")?,
            })
        })
        .transpose()
    }

    /// Says it is alive, and up to when its state is safe. `false`: it must stop.
    async fn beat(&self, c: &Claimed, at: Option<DateTime<Utc>>) -> Result<bool, sqlx::Error> {
        let sql = format!(
            "UPDATE pipeline_streams SET heartbeat_at = now(), \
               state = CASE WHEN $5::timestamptz IS NULL THEN state ELSE 'running' END, \
               checkpoint_at = coalesce($5, checkpoint_at) \
             WHERE pipeline_id = $1 AND worker = $2 AND epoch = $3 AND run_id = $4 \
               AND state IN {ACTIVE} AND {WHOLE}"
        );
        let done = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(c.pipeline)
            .bind(self.me)
            .bind(c.epoch)
            .bind(c.run)
            .bind(at)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Keeps one pipeline running, then lets it go.
    async fn keep(&self, c: &Claimed) {
        let mut broken = 0u32;
        loop {
            let (end, moved) = self.run(c).await;
            tracing::info!(pipeline = %c.pipeline, ?end, "continuous pipeline ended");
            broken = if moved { 1 } else { broken + 1 };
            let (failed, code, reason) = match end {
                End::CutOff => return,
                End::Asked => break,
                End::Refused(reason) => (true, err_codes::PIPELINE_SQL_INVALID, reason),
                End::Broken(reason) => (
                    broken >= RESTARTS_IN_A_ROW,
                    err_codes::PIPELINE_STREAM_BROKEN,
                    reason.to_string(),
                ),
            };
            let sql = format!(
                "UPDATE pipeline_streams SET restarts = restarts + 1, heartbeat_at = now(), \
                   state = CASE WHEN $5 THEN 'failed' ELSE 'restarting' END, \
                   code = CASE WHEN $5 THEN $6 ELSE code END, \
                   args = CASE WHEN $5 THEN $7 ELSE args END, told = told AND NOT $5 \
                 WHERE pipeline_id = $1 AND worker = $2 AND epoch = $3 AND run_id = $4 \
                   AND state IN {ACTIVE}"
            );
            let kept = sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(c.pipeline)
                .bind(self.me)
                .bind(c.epoch)
                .bind(c.run)
                .bind(failed)
                .bind(code)
                .bind(json!({ "reason": reason }))
                .execute(&self.pool)
                .await;
            if failed || !kept.is_ok_and(|d| d.rows_affected() > 0) {
                break;
            }
            let mut stop = self.stop.clone();
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5 << broken.min(3))) => {}
                _ = asked(&mut stop) => break,
            }
        }
        let freed = sqlx::query(
            "UPDATE pipeline_streams SET worker = NULL WHERE pipeline_id = $1 AND worker = $2",
        )
        .bind(c.pipeline)
        .bind(self.me)
        .execute(&self.pool)
        .await;
        if let Err(e) = freed {
            tracing::warn!("continuous pipeline not released: {e}");
        }
    }

    /// One process, from its start to its end; whether it finished a checkpoint.
    async fn run(&self, c: &Claimed) -> (End, bool) {
        let (mut child, port, _dir) = match self.start(c) {
            Ok(started) => started,
            Err(e) => {
                tracing::error!("Arroyo not started: {e}");
                return (End::Broken("start"), false);
            }
        };
        let Some(group) = child.id() else {
            return (End::Broken("exited"), false);
        };
        let refusal = child.stderr.take().map(|e| tokio::spawn(refusal(e)));
        // Its workers live in its group: none may outlive this function.
        let _group = Group(group);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .build()
            .unwrap_or_default();
        let since = Utc::now();
        let mut last: Option<DateTime<Utc>> = None;
        let mut moved_at = Instant::now();
        let mut heard = Instant::now();
        let mut stop = self.stop.clone();
        loop {
            tokio::select! {
                _ = child.wait() => {
                    let read = tokio::time::timeout(TICK, async { refusal?.await.ok()? }).await;
                    let end = match read {
                        Ok(Some(reason)) => End::Refused(reason),
                        _ => End::Broken("exited"),
                    };
                    return (end, last.is_some());
                }
                _ = asked(&mut stop) => {
                    self.end(c, &mut child, group).await;
                    return (End::Asked, last.is_some());
                }
                _ = tokio::time::sleep(TICK) => {}
            }
            // The ones of an earlier process prove nothing of this one.
            let at = checkpoint(&http, port).await.filter(|at| *at > since);
            if at > last {
                (last, moved_at) = (at, Instant::now());
            }
            let beat = tokio::time::timeout(Duration::from_secs(10), self.beat(c, last)).await;
            match beat {
                Ok(Ok(true)) => heard = Instant::now(),
                Ok(Ok(false)) => {
                    self.end(c, &mut child, group).await;
                    return (End::Asked, last.is_some());
                }
                _ if heard.elapsed() > CUT_OFF => return (End::CutOff, last.is_some()),
                _ => {}
            }
            if moved_at.elapsed() > STALLED {
                return (End::Broken("stalled"), last.is_some());
            }
            if memory(group) > self.settings.memory_bytes {
                return (End::Broken("memory"), last.is_some());
            }
        }
    }

    fn start(&self, c: &Claimed) -> std::io::Result<(Child, u16, tempfile::TempDir)> {
        let dir = tempfile::tempdir()?;
        let program = dir.path().join("program.sql");
        std::fs::write(&program, &c.program)?;
        // Free now; a race for it ends the process, which starts again.
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let state = format!(
            "s3::{}/{}/org_{}/pipeline-streams/{}/{}",
            self.config.s3_endpoint.trim_end_matches('/'),
            self.config.s3_bucket,
            c.org,
            c.pipeline,
            c.epoch
        );
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        let user = Some(var(USER_VAR)).filter(|u| !u.is_empty());
        let mut cmd = std::process::Command::new(&self.settings.bin);
        // Nothing of this process's environment: it holds the database and the pseudonym key.
        cmd.env_clear()
            .env("PATH", var("PATH"))
            .env("HOME", dir.path())
            .env("TMPDIR", dir.path())
            .env("AWS_ACCESS_KEY_ID", &self.config.s3_access_key)
            .env("AWS_SECRET_ACCESS_KEY", &self.config.s3_secret_key)
            .env("AWS_REGION", &self.config.s3_region)
            .env(USER_VAR, user.unwrap_or_else(|| "pnex-arroyo".into()))
            .env(PASSWORD_VAR, var(PASSWORD_VAR))
            .env("ARROYO__DISABLE_TELEMETRY", "true")
            .env("NO_COLOR", "1")
            .env("ARROYO__API__RUN_HTTP_PORT", port.to_string());
        for part in ["API", "CONTROLLER", "COMPILER", "WORKER", "NODE", "ADMIN"] {
            cmd.env(format!("ARROYO__{part}__BIND_ADDRESS"), "127.0.0.1");
        }
        cmd.args(["run", "-s", &state])
            .arg(&program)
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0);
        let child = Command::from(cmd).spawn()?;
        Ok((child, port, dir))
    }

    /// A clean end: the last checkpoint is written, and nobody else takes the state yet.
    async fn end(&self, c: &Claimed, child: &mut Child, group: u32) {
        signal(group, libc::SIGTERM);
        let until = Instant::now() + GRACE;
        while Instant::now() < until {
            if tokio::time::timeout(TICK, child.wait()).await.is_ok() {
                return;
            }
            let _ = tokio::time::timeout(
                TICK,
                sqlx::query(
                    "UPDATE pipeline_streams SET heartbeat_at = now() \
                     WHERE pipeline_id = $1 AND worker = $2",
                )
                .bind(c.pipeline)
                .bind(self.me)
                .execute(&self.pool),
            )
            .await;
        }
        tracing::warn!(pipeline = %c.pipeline, "Arroyo killed: it did not stop in time");
    }
}

/// Passes on what Arroyo says, and keeps what it holds against the query.
async fn refusal(said: tokio::process::ChildStderr) -> Option<String> {
    let mut lines = BufReader::new(said).lines();
    let mut found: Option<String> = None;
    while let Ok(Some(line)) = lines.next_line().await {
        if routine(&line) {
            tracing::info!("arroyo: {line}");
        } else {
            tracing::warn!("arroyo: {line}");
        }
        match &mut found {
            Some(reason) => {
                *reason = format!("{reason} {}", line.trim().trim_start_matches("* "));
            }
            None if line.contains("issues with the provided query") => {
                found = Some(String::new());
            }
            None => {}
        }
    }
    found.map(|r| cut(r.trim()))
}

/// Whether Arroyo itself logs this line below a warning: `<time>  INFO <target>: ...`.
fn routine(line: &str) -> bool {
    matches!(
        line.split_whitespace().nth(1),
        Some("INFO" | "DEBUG" | "TRACE")
    )
}

/// Ends when this worker leaves.
async fn asked(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// Kills what is left of a process group.
struct Group(u32);

impl Drop for Group {
    fn drop(&mut self) {
        signal(self.0, libc::SIGKILL);
    }
}

fn signal(group: u32, signal: i32) {
    // SAFETY: plain syscall on a group this process created.
    unsafe { libc::killpg(group as i32, signal) };
}

/// When the last finished checkpoint of the only job started.
async fn checkpoint(http: &reqwest::Client, port: u16) -> Option<DateTime<Utc>> {
    let base = format!("http://127.0.0.1:{port}/api/v1/pipelines");
    let get = |url: String| async move {
        let answer = http.get(url).send().await.ok()?.error_for_status().ok()?;
        serde_json::from_slice::<Value>(&answer.bytes().await.ok()?).ok()
    };
    let pipelines = get(base.clone()).await?;
    let pipeline = pipelines["data"][0]["id"].as_str()?.to_string();
    let jobs = get(format!("{base}/{pipeline}/jobs")).await?;
    let job = jobs["data"][0]["id"].as_str()?.to_string();
    let found = get(format!("{base}/{pipeline}/jobs/{job}/checkpoints")).await?;
    let done = found["data"].as_array()?.iter();
    let started = done
        .filter(|c| c["finish_time"].as_u64().is_some())
        .filter_map(|c| c["start_time"].as_i64())
        .max()?;
    DateTime::from_timestamp_micros(started)
}

/// Memory a group holds that is not a file's.
fn memory(group: u32) -> u64 {
    let mut total = 0;
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        // SAFETY: plain syscall; -1 for a process already gone.
        if unsafe { libc::getpgid(pid) } as u32 != group {
            continue;
        }
        let status = std::fs::read_to_string(entry.path().join("status")).unwrap_or_default();
        let kb = status
            .lines()
            .find_map(|l| l.strip_prefix("RssAnon:"))
            .and_then(|l| l.trim().trim_end_matches(" kB").parse::<u64>().ok());
        total += kb.unwrap_or(0) * 1024;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::routine;

    #[test]
    fn only_the_routine_lines_of_arroyo_are_not_warnings() {
        let at = "2026-12-31T19:17:27.568327Z";
        assert!(routine(&format!(
            "{at}  INFO arroyo::run: Job transitioned to Scheduling"
        )));
        assert!(!routine(&format!(
            "{at} ERROR arroyo_server_common: panicked at engine.rs"
        )));
        assert!(!routine("There were some issues with the provided query"));
        assert!(!routine(""));
    }
}
