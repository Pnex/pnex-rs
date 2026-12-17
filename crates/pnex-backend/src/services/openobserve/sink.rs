//! Telemetry queue → OpenObserve (D1340).
//!
//! Producers push points without ever waiting. Each org has its own queue
//! and its own worker, so an org whose writes fail never delays another. A
//! worker flushes as **Prometheus remote-write**
//! (`/api/{org}/prometheus/api/v1/write`, see promwrite.rs — points land in
//! the org's metrics, not in the logs), at `batch_max` points or after
//! `batch_flush_secs`.
//!
//! A point leaves its queue only once OpenObserve took it: an outage is
//! retried for as long as it lasts. A point is lost in three cases only (full
//! queue, batch refused as invalid, shutdown during an outage), and each lost
//! point is counted ([`report_lost`]).
//!
//! shortcut: the queue is in memory, so a killed pod loses it. The Iggy
//! journal replaces it (D1128).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use loco_rs::app::AppContext;
use redis::aio::ConnectionManager;
use sea_orm::{DatabaseConnection, EntityTrait};
use tokio::sync::{Notify, Semaphore};

use crate::models::_entities::organizations;
use crate::services::openobserve::client::Client;
use crate::services::openobserve::promwrite;
use crate::services::openobserve::{ensure_org_credentials, OpenobserveSettings, OrgCredentials};
use crate::services::settings::IngestSettings;
use crate::services::telemetry::{self, TelemetryPoint, TelemetrySink};

/// Points one org can hold in memory during an outage (about 30 MB).
const ORG_MAX: usize = 100_000;
/// Points a pod can hold, all orgs together (about 150 MB).
const POD_MAX: usize = 500_000;
/// Points of one write request.
const WRITE_MAX: usize = 5_000;
/// Write requests in flight, all orgs together.
const WRITES: usize = 16;
/// Upper bound of the delay between two attempts of one org.
const RETRY_MAX: Duration = Duration::from_secs(30);

/// Valkey counter of lost points, shared by the pods. It expires a day after
/// the last loss.
const LOST_KEY: &str = "pnex:telemetry:lost:v1";
const LOST_TTL_SECS: i64 = 24 * 3600;

/// Counts and logs points that will never reach OpenObserve.
pub async fn report_lost(valkey: Option<ConnectionManager>, org_id: i64, n: u64, why: &str) {
    if n == 0 {
        return;
    }
    tracing::error!(org = org_id, n, why, "telemetry points lost");
    let Some(mut conn) = valkey else { return };
    let counted: redis::RedisResult<()> = redis::pipe()
        .incr(LOST_KEY, n)
        .ignore()
        .expire(LOST_KEY, LOST_TTL_SECS)
        .ignore()
        .query_async(&mut conn)
        .await;
    if let Err(e) = counted {
        tracing::warn!(error = %e, "lost points counter not written");
    }
}

/// Points lost since the counter last expired (`None` = Valkey unreachable).
pub async fn lost_points(mut conn: ConnectionManager) -> Option<u64> {
    redis::AsyncCommands::get::<_, Option<u64>>(&mut conn, LOST_KEY)
        .await
        .ok()
        .map(Option::unwrap_or_default)
}

#[derive(Default)]
struct Queues {
    total: usize,
    by_org: HashMap<i64, (VecDeque<TelemetryPoint>, Arc<Notify>)>,
    /// Points dropped on a full queue, per org, not reported yet.
    dropped: HashMap<i64, u64>,
}

struct Batcher {
    db: DatabaseConnection,
    client: Client,
    ingest: IngestSettings,
    valkey: Option<ConnectionManager>,
    queues: Mutex<Queues>,
    creds: Mutex<HashMap<i64, OrgCredentials>>,
    writes: Semaphore,
}

struct BatcherSink(Arc<Batcher>);

impl TelemetrySink for BatcherSink {
    fn send(&self, point: TelemetryPoint) {
        // Live-only points (edge agent keys without `record_o2`, D95) never
        // reach OpenObserve — the Valkey tap above already cached them.
        if !point.record {
            return;
        }
        let org_id = point.org_id;
        let mut queues = self.0.queues.lock().expect("telemetry queues");
        let queued = queues.by_org.get(&org_id).map_or(0, |(q, _)| q.len());
        // The batch of an edge agent got its room from `has_room` before its
        // acknowledgement: it is never dropped here.
        if point.source_type != "edge_agent" && (queued >= ORG_MAX || queues.total >= POD_MAX) {
            *queues.dropped.entry(org_id).or_default() += 1;
            return;
        }
        queues.total += 1;
        let (queue, wake) = queues.by_org.entry(org_id).or_insert_with(|| {
            let wake = Arc::new(Notify::new());
            tokio::spawn(self.0.clone().work(org_id, wake.clone()));
            (VecDeque::new(), wake)
        });
        queue.push_back(point);
        if queue.len() >= self.0.ingest.batch_max {
            wake.notify_one();
        }
    }

    fn has_room(&self, org_id: i64, n: usize) -> bool {
        let queues = self.0.queues.lock().expect("telemetry queues");
        let queued = queues.by_org.get(&org_id).map_or(0, |(q, _)| q.len());
        queued + n <= ORG_MAX && queues.total + n <= POD_MAX
    }
}

/// Boot composition of the telemetry sink chain (`after_routes`): the O2
/// queue when OpenObserve is configured (noop otherwise), the Valkey
/// last-value tap when `settings.valkey.url` is set, all under the GPS tap.
/// The Valkey tap is installed independently of O2 so a Valkey-only
/// deployment still caches.
pub async fn spawn_batcher(ctx: &AppContext) {
    let valkey = crate::services::last_cache::connect_opt(&ctx.config).await;
    let inner: Arc<dyn TelemetrySink> = match OpenobserveSettings::from_config(&ctx.config) {
        Some(o2) => queue_sink(
            ctx.db.clone(),
            Client::new(&o2),
            IngestSettings::from_config(&ctx.config),
            valkey.clone(),
        ),
        None => telemetry::noop_sink(),
    };
    let chain = match valkey {
        Some(conn) => crate::services::pois::GpsTapSink::new(
            ctx.db.clone(),
            crate::services::last_cache::ValkeyTapSink::new(conn, inner),
        ),
        None => crate::services::pois::GpsTapSink::new(ctx.db.clone(), inner),
    };
    telemetry::set_sink(chain);
}

/// Testable variant: explicit db + client + settings, no Valkey.
pub fn spawn_batcher_with(db: DatabaseConnection, client: Client, ingest: IngestSettings) {
    // GPS tap (D38): the installed sink updates `device_positions` for
    // the `latitude`/`longitude`/`gps_*` metrics BEFORE forwarding to the
    // O2 queue — never blocking, errors logged (services/pois.rs).
    telemetry::set_sink(crate::services::pois::GpsTapSink::new(
        db.clone(),
        queue_sink(db, client, ingest, None),
    ));
}

fn queue_sink(
    db: DatabaseConnection,
    client: Client,
    ingest: IngestSettings,
    valkey: Option<ConnectionManager>,
) -> Arc<dyn TelemetrySink> {
    Arc::new(BatcherSink(Arc::new(Batcher {
        db,
        client,
        ingest,
        valkey,
        queues: Mutex::default(),
        creds: Mutex::default(),
        writes: Semaphore::new(WRITES),
    })))
}

enum Flush {
    Sent,
    /// OpenObserve will never take this batch.
    Refused(String),
    /// Outage: the same batch can pass later.
    Retry(String),
}

impl Batcher {
    /// Worker of one org: lives as long as the org has points waiting.
    async fn work(self: Arc<Self>, org_id: i64, wake: Arc<Notify>) {
        let flush_every = Duration::from_secs(self.ingest.batch_flush_secs.max(1));
        // The installed sink is a static: shutdown comes from the drain registry.
        let mut drain = crate::services::drain::register();
        let mut stopping = false;
        let mut retry = Duration::from_secs(1);
        let mut full = false;
        loop {
            if !full && !stopping {
                tokio::select! {
                    _ = drain.stopped() => stopping = true,
                    _ = wake.notified() => {}
                    _ = tokio::time::sleep(flush_every) => {}
                }
            }
            let dropped =
                std::mem::take(&mut self.queues.lock().expect("telemetry queues").dropped);
            for (org_id, n) in dropped {
                report_lost(self.valkey.clone(), org_id, n, "queue full").await;
            }

            let batch: Vec<TelemetryPoint> = {
                let queues = self.queues.lock().expect("telemetry queues");
                let queue = queues.by_org.get(&org_id).map(|(q, _)| q);
                queue
                    .into_iter()
                    .flat_map(|q| q.iter().take(WRITE_MAX).cloned())
                    .collect()
            };
            match self.flush(org_id, &batch).await {
                Flush::Sent => {}
                Flush::Refused(why) => {
                    report_lost(self.valkey.clone(), org_id, batch.len() as u64, &why).await;
                }
                Flush::Retry(why) if stopping => {
                    let left = self.remove(org_id, usize::MAX).0 as u64;
                    report_lost(self.valkey.clone(), org_id, left, &why).await;
                    return;
                }
                Flush::Retry(why) => {
                    tracing::warn!(org = org_id, err = %why, "O2 write failed, points kept");
                    tokio::select! {
                        _ = drain.stopped() => stopping = true,
                        _ = tokio::time::sleep(retry) => {}
                    }
                    retry = (retry * 2).min(RETRY_MAX);
                    full = true;
                    continue;
                }
            }
            retry = Duration::from_secs(1);
            let left = self.remove(org_id, batch.len()).1;
            if left == 0 {
                return;
            }
            full = left >= self.ingest.batch_max;
        }
    }

    /// Takes the first `n` points out, and the org with its last point.
    /// Returns (removed, left).
    fn remove(&self, org_id: i64, n: usize) -> (usize, usize) {
        let mut queues = self.queues.lock().expect("telemetry queues");
        let Some((queue, _)) = queues.by_org.get_mut(&org_id) else {
            return (0, 0);
        };
        let removed = n.min(queue.len());
        queue.drain(..removed);
        let left = queue.len();
        if left == 0 {
            queues.by_org.remove(&org_id);
        }
        queues.total -= removed;
        (removed, left)
    }

    async fn flush(&self, org_id: i64, points: &[TelemetryPoint]) -> Flush {
        let Some(body) = promwrite::encode(points) else {
            return Flush::Sent; // no numeric point in the batch
        };
        let _write = self.writes.acquire().await.expect("never closed");
        let cred = match self.credentials_for(org_id).await {
            Ok(cred) => cred,
            Err(e) => {
                // A deleted org would otherwise retry forever.
                return match organizations::Entity::find_by_id(org_id)
                    .one(&self.db)
                    .await
                {
                    Ok(None) => Flush::Refused("organization deleted".into()),
                    _ => Flush::Retry(e),
                };
            }
        };
        match self
            .client
            .ingest_prometheus(&cred.o2_org, &body, &cred.email_passcode)
            .await
        {
            Ok(()) => Flush::Sent,
            Err(e) if e.refused => Flush::Refused(e.message),
            Err(e) => {
                // Credentials possibly stale (revoked on the O2 side).
                self.creds.lock().expect("o2 credentials").remove(&org_id);
                Flush::Retry(e.message)
            }
        }
    }

    /// The org's credentials: memory cache, otherwise resolved via the
    /// database (and idempotent provisioning if needed).
    async fn credentials_for(&self, org_id: i64) -> Result<OrgCredentials, String> {
        let cached = self
            .creds
            .lock()
            .expect("o2 credentials")
            .get(&org_id)
            .cloned();
        if let Some(c) = cached {
            return Ok(c);
        }
        let c = ensure_org_credentials(&self.db, &self.client, org_id).await?;
        self.creds
            .lock()
            .expect("o2 credentials")
            .insert(org_id, c.clone());
        // Self-healing flows: if this credential was just provisioned
        // (the org's 1st ingestion), flows deployed earlier carry an
        // empty `pnex_o2_org` stamp — the reprojection fills it without
        // waiting for a manual deploy. Errors: log only (the telemetry
        // stream must never depend on the flow reprojection).
        let db = self.db.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::controllers::flows::reproject_and_signal(&db, org_id).await {
                tracing::warn!(err = %e, "flow reprojection after O2 provisioning: failed");
            }
        });
        Ok(c)
    }
}
