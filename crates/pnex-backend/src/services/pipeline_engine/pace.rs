//! The cadence and the pause of a paced host (pipelines.md D938, pipeline-observation.md D1080),
//! shared by every pod through Valkey. Without Valkey (tests, a lone dev
//! server) the process keeps them in memory, like `shared_valkey` callers.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use serde_json::json;

use super::{fail, Failure};

/// The Valkey address the pace is kept at, set once at boot.
static VALKEY_URL: OnceLock<String> = OnceLock::new();

/// Shares the pace through Valkey from now on (the server's boot).
pub fn share(config: &loco_rs::config::Config) {
    if let Some(url) =
        crate::services::last_cache::ValkeySettings::from_config(config).and_then(|s| s.url)
    {
        let _ = VALKEY_URL.set(url);
    }
}

async fn valkey() -> Option<ConnectionManager> {
    crate::services::shared_valkey::conn_url(VALKEY_URL.get()?).await
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

// In-process pace when Valkey is not configured: next slot and pause (pushes, until), in ms.
static NEXT: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(Default::default);
static PAUSE: LazyLock<Mutex<HashMap<String, (u32, i64)>>> = LazyLock::new(Default::default);

fn next_key(host: &str) -> String {
    format!("pnex:pipeline:pace:next:{host}")
}

fn pause_key(host: &str) -> String {
    format!("pnex:pipeline:pace:pause:{host}")
}

/// The pause after the n-th push back in a row: a minute, doubled each
/// time, an hour at most.
pub fn cooldown(pushes: u32) -> Duration {
    Duration::from_secs((60u64 << pushes.saturating_sub(1).min(6)).min(3600))
}

/// Pushes in a row are forgotten a day after the last one.
const PUSHES_KEPT_MS: i64 = 86_400_000;

// Takes the host's next slot: max(now, last slot + every); the wait until it.
const TAKE_SLOT: &str = r"
local now = tonumber(ARGV[1])
local at = tonumber(redis.call('GET', KEYS[1]) or '0') + tonumber(ARGV[2])
if at < now then at = now end
redis.call('SET', KEYS[1], at, 'PX', tonumber(ARGV[2]) + 60000)
return at - now
";

/// Waits for the host's turn: one call per `every_ms` on the host, for
/// every pod.
pub async fn wait_turn(host: &str, every_ms: u64) {
    let now = now_ms();
    let wait = match valkey().await {
        Some(mut c) => redis::Script::new(TAKE_SLOT)
            .key(next_key(host))
            .arg(now)
            .arg(every_ms as i64)
            .invoke_async::<i64>(&mut c)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "pipeline pace: valkey error");
                0
            }),
        None => {
            let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
            let at = next
                .get(host)
                .map_or(now, |t| (*t + every_ms as i64).max(now));
            next.insert(host.to_string(), at);
            at - now
        }
    };
    tokio::time::sleep(Duration::from_millis(wait.max(0) as u64)).await;
}

/// The pause of a host: push backs in a row and when it ends; `None`
/// when the host is not paused.
pub async fn pause_of(host: &str) -> Option<(u32, DateTime<Utc>)> {
    let (pushes, until) = match valkey().await {
        Some(mut c) => {
            let (pushes, until): (Option<u32>, Option<i64>) = redis::cmd("HMGET")
                .arg(pause_key(host))
                .arg("pushes")
                .arg("until")
                .query_async(&mut c)
                .await
                .ok()?;
            (pushes?, until?)
        }
        None => *PAUSE.lock().unwrap_or_else(|e| e.into_inner()).get(host)?,
    };
    (until > now_ms())
        .then(|| DateTime::from_timestamp_millis(until))
        .flatten()
        .map(|t| (pushes, t))
}

/// Refuses a host still paused, without a request.
pub async fn cooled(host: &str) -> Result<(), Failure> {
    match pause_of(host).await {
        Some((_, until)) => Err(fail(
            "throttled",
            json!({ "host": host, "seconds": (until - Utc::now()).num_seconds().max(0) }),
        )),
        None => Ok(()),
    }
}

/// A push back lengthens the host's pause; an answer ends it.
pub async fn settle<T>(host: &str, out: &Result<T, Failure>) {
    let pushed = match out {
        Ok(_) => false,
        Err(f) if super::throttled(f) => true,
        Err(_) => return,
    };
    match valkey().await {
        Some(mut c) => {
            let key = pause_key(host);
            let done: redis::RedisResult<()> = if pushed {
                async {
                    let pushes: u32 = redis::cmd("HINCRBY")
                        .arg(&key)
                        .arg("pushes")
                        .arg(1)
                        .query_async(&mut c)
                        .await?;
                    let until = now_ms() + cooldown(pushes).as_millis() as i64;
                    redis::pipe()
                        .hset(&key, "until", until)
                        .pexpire(&key, PUSHES_KEPT_MS)
                        .query_async(&mut c)
                        .await
                }
                .await
            } else {
                redis::cmd("DEL").arg(&key).query_async(&mut c).await
            };
            if let Err(e) = done {
                tracing::warn!(error = %e, "pipeline pause: valkey error");
            }
        }
        None => {
            let mut pause = PAUSE.lock().unwrap_or_else(|e| e.into_inner());
            if pushed {
                let pushes = pause.get(host).map_or(0, |(n, _)| *n) + 1;
                let until = now_ms() + cooldown(pushes).as_millis() as i64;
                pause.insert(host.to_string(), (pushes, until));
            } else {
                pause.remove(host);
            }
        }
    }
}
