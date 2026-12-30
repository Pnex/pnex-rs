//! Platform status probes (D72) — one [`ComponentStatus`] per infra
//! component, run concurrently, each bounded by [`PROBE_TIMEOUT`].
//!
//! Details are runtime diagnostics (English, displayed verbatim); metric
//! keys are machine tokens resolved by the UI (`system-metric-<key>`).

pub mod host;
mod topology;

use std::time::{Duration, Instant};

use loco_rs::app::AppContext;
use pnex_core::{ComponentState, ComponentStatus, MetricUnit, StatusMetric, SystemStatus};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, PaginatorTrait, QueryFilter,
    Statement,
};

use crate::auth::settings::RauthySettings;
use crate::models::_entities::{
    openobserve_orgs, organizations, sea_orm_active_enums::OpenobserveOrgStatus,
};
use crate::services::ai::config::AiSettings;
use crate::services::artifact_store::{S3Config, S3Store};
use crate::services::flow::FlowSettings;
use crate::services::last_cache::ValkeySettings;
use crate::services::openobserve::{Client as O2Client, OpenobserveSettings};
use crate::services::retention::DeploymentMode;

/// Upper bound of every network probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

const OK: ComponentState = ComponentState::Ok;
const DEGRADED: ComponentState = ComponentState::Degraded;
const DOWN: ComponentState = ComponentState::Down;
const NOT_CONFIGURED: ComponentState = ComponentState::NotConfigured;

fn component(key: &str, status: ComponentState) -> ComponentStatus {
    ComponentStatus {
        key: key.to_string(),
        status,
        latency_ms: None,
        detail: None,
        metrics: Vec::new(),
    }
}

fn metric(key: &str, unit: MetricUnit, value: Option<f64>) -> StatusMetric {
    StatusMetric {
        key: key.to_string(),
        unit,
        value,
        text: None,
        total: None,
        label: None,
    }
}

fn text_metric(key: &str, text: impl Into<String>) -> StatusMetric {
    StatusMetric {
        text: Some(text.into()),
        ..metric(key, MetricUnit::Text, None)
    }
}

fn elapsed_ms(started: Instant) -> Option<u64> {
    Some(started.elapsed().as_millis() as u64)
}

/// Full status report (every probe concurrently).
pub async fn collect(ctx: &AppContext) -> SystemStatus {
    let (database, rauthy, openobserve, valkey, iggy, objects, host_status, topology, ai, secrets) = tokio::join!(
        probe_database(ctx),
        probe_rauthy(ctx),
        probe_openobserve(ctx),
        probe_valkey(ctx),
        probe_iggy(ctx),
        probe_object_storage(ctx),
        probe_hosts(ctx),
        topology::probe(ctx),
        probe_ai(ctx),
        probe_secrets(ctx),
    );
    let mut components = vec![database, rauthy, openobserve, valkey, iggy, objects];
    components.extend(host_status);
    components.extend([topology, ai, secrets]);
    SystemStatus {
        server_version: crate::app::app_version(),
        deployment_mode: DeploymentMode::from_env().into(),
        generated_at: chrono::Utc::now().to_rfc3339(),
        components,
    }
}

async fn scalar_i64(ctx: &AppContext, sql: &str) -> Option<i64> {
    let backend = ctx.db.get_database_backend();
    let row = ctx
        .db
        .query_one_raw(Statement::from_string(backend, sql.to_string()))
        .await
        .ok()??;
    row.try_get_by_index::<i64>(0).ok()
}

async fn probe_database(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("database", OK);
    let backend = ctx.db.get_database_backend();
    let started = Instant::now();
    let ping = tokio::time::timeout(PROBE_TIMEOUT, ctx.db.execute_unprepared("SELECT 1")).await;
    out.latency_ms = elapsed_ms(started);
    match ping {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            out.status = DOWN;
            out.detail = Some(err.to_string());
            return out;
        }
        Err(_) => {
            out.status = DOWN;
            out.detail = Some("timeout".into());
            return out;
        }
    }
    let backend_name = match backend {
        DatabaseBackend::Postgres => "postgres",
        _ => "other",
    };
    out.metrics.push(text_metric("db_backend", backend_name));
    let size = match backend {
        DatabaseBackend::Postgres => {
            scalar_i64(ctx, "SELECT pg_database_size(current_database())::bigint").await
        }
        _ => None,
    };
    out.metrics
        .push(metric("db_size", MetricUnit::Bytes, size.map(|s| s as f64)));
    if backend == DatabaseBackend::Postgres {
        let sql = "SELECT relname::text AS name, pg_total_relation_size(relid)::bigint AS size \
                   FROM pg_catalog.pg_statio_user_tables ORDER BY size DESC LIMIT 5";
        if let Ok(rows) = ctx
            .db
            .query_all_raw(Statement::from_string(backend, sql.to_string()))
            .await
        {
            for row in rows {
                let (Ok(name), Ok(size)) = (
                    row.try_get::<String>("", "name"),
                    row.try_get::<i64>("", "size"),
                ) else {
                    continue;
                };
                out.metrics.push(StatusMetric {
                    label: Some(name),
                    ..metric("db_table", MetricUnit::Bytes, Some(size as f64))
                });
            }
        }
    }
    out
}

fn probe_http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        // Rauthy rejects requests without a User-Agent.
        .user_agent("pnex-server")
        .build()
        .unwrap_or_default()
}

async fn probe_rauthy(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("rauthy", OK);
    let Ok(settings) = RauthySettings::from_config(&ctx.config) else {
        out.status = NOT_CONFIGURED;
        return out;
    };
    let base = settings.base_url.trim_end_matches('/').to_string();
    let http = probe_http();
    let started = Instant::now();
    let health = http.get(format!("{base}/auth/v1/health")).send().await;
    out.latency_ms = elapsed_ms(started);
    match health {
        Ok(resp) if resp.status().is_success() => {
            // `{"db_healthy": bool, "cache_healthy": bool}` (Rauthy 0.36).
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            let db_ok = body
                .get("db_healthy")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let cache_ok = body
                .get("cache_healthy")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !(db_ok && cache_ok) {
                out.status = DEGRADED;
                out.detail = Some(format!("db_healthy={db_ok} cache_healthy={cache_ok}"));
            }
        }
        Ok(resp) => {
            out.status = DOWN;
            out.detail = Some(format!("HTTP {}", resp.status()));
            return out;
        }
        Err(err) => {
            out.status = DOWN;
            out.detail = Some(err.to_string());
            return out;
        }
    }
    if let Ok(resp) = http.get(format!("{base}/auth/v1/version")).send().await {
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if let Some(v) = body.get("current").and_then(|v| v.as_str()) {
            out.metrics.push(text_metric("version", v));
        }
    }
    out.metrics.push(text_metric("issuer", settings.issuer()));
    out
}

async fn probe_openobserve(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("openobserve", OK);
    let Some(settings) = OpenobserveSettings::from_config(&ctx.config) else {
        out.status = NOT_CONFIGURED;
        return out;
    };
    let client = O2Client::new(&settings);
    let started = Instant::now();
    let healthy = tokio::time::timeout(PROBE_TIMEOUT, client.healthy())
        .await
        .unwrap_or(false);
    out.latency_ms = elapsed_ms(started);
    if !healthy {
        out.status = DOWN;
        out.detail = Some(format!("{}/healthz unreachable", settings.base_url));
        return out;
    }

    let rows = openobserve_orgs::Entity::find()
        .find_also_related(organizations::Entity)
        .all(&ctx.db)
        .await
        .unwrap_or_default();
    let mut storage = 0f64;
    let mut compressed = 0f64;
    let mut docs = 0i64;
    let mut streams = 0usize;
    let mut per_org: Vec<(String, f64)> = Vec::new();
    let mut failures = 0usize;
    for (row, org) in rows {
        if row.status != OpenobserveOrgStatus::Provisioned {
            continue;
        }
        let listing =
            tokio::time::timeout(PROBE_TIMEOUT, client.metric_streams_detailed(&row.o2_org)).await;
        let Ok(Ok(list)) = listing else {
            failures += 1;
            continue;
        };
        let mut org_bytes = 0f64;
        for stream in &list {
            // O2 reports sizes in MB.
            let size = stream.stats.storage_size.unwrap_or(0.0) * 1024.0 * 1024.0;
            org_bytes += size;
            storage += size;
            compressed += stream.stats.compressed_size.unwrap_or(0.0) * 1024.0 * 1024.0;
            docs += stream.stats.doc_num.unwrap_or(0);
        }
        streams += list.len();
        let name = org.map(|o| o.name).unwrap_or_else(|| row.o2_org.clone());
        per_org.push((name, org_bytes));
    }
    if failures > 0 {
        out.status = DEGRADED;
        out.detail = Some(format!("{failures} org(s) could not be listed"));
    }
    out.metrics
        .push(metric("o2_storage", MetricUnit::Bytes, Some(storage)));
    out.metrics
        .push(metric("o2_compressed", MetricUnit::Bytes, Some(compressed)));
    out.metrics
        .push(metric("o2_docs", MetricUnit::Count, Some(docs as f64)));
    out.metrics.push(metric(
        "o2_streams",
        MetricUnit::Count,
        Some(streams as f64),
    ));
    let lost = match crate::services::shared_valkey::conn(&ctx.config).await {
        Some(conn) => {
            let read = crate::services::openobserve::sink::lost_points(conn);
            tokio::time::timeout(PROBE_TIMEOUT, read)
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    if lost.is_some_and(|n| n > 0) {
        out.status = DEGRADED;
    }
    out.metrics.push(metric(
        "o2_lost_points",
        MetricUnit::Count,
        lost.map(|n| n as f64),
    ));
    per_org.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (name, bytes) in per_org.into_iter().take(5) {
        out.metrics.push(StatusMetric {
            label: Some(name),
            ..metric("o2_org", MetricUnit::Bytes, Some(bytes))
        });
    }
    out
}

async fn probe_iggy(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("iggy", OK);
    let Some(bus) = crate::services::live_bus::bus(&ctx.config) else {
        out.status = NOT_CONFIGURED;
        return out;
    };
    let started = Instant::now();
    match tokio::time::timeout(PROBE_TIMEOUT, bus.stats()).await {
        Ok(Ok(stats)) => {
            out.latency_ms = elapsed_ms(started);
            let bytes = |n: u64| Some(n as f64);
            out.metrics = vec![
                metric(
                    "iggy_memory",
                    MetricUnit::Bytes,
                    bytes(stats.memory_usage.as_bytes_u64()),
                ),
                metric(
                    "iggy_stored",
                    MetricUnit::Bytes,
                    bytes(stats.messages_size_bytes.as_bytes_u64()),
                ),
                text_metric("version", stats.iggy_server_version),
            ];
        }
        Ok(Err(err)) => {
            out.status = DOWN;
            out.detail = Some(err.to_string());
        }
        Err(_) => {
            out.status = DOWN;
            out.detail = Some("timeout".into());
        }
    }
    out
}

async fn probe_valkey(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("valkey", OK);
    let Some(url) = ValkeySettings::from_config(&ctx.config).and_then(|s| s.url) else {
        out.status = NOT_CONFIGURED;
        return out;
    };
    let started = Instant::now();
    let probe = async {
        let client = redis::Client::open(url.as_str()).map_err(|e| e.to_string())?;
        let mut conn = client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| e.to_string())?;
        let _: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        let info: String = redis::cmd("INFO")
            .arg("memory")
            .query_async(&mut conn)
            .await
            .unwrap_or_default();
        let server: String = redis::cmd("INFO")
            .arg("server")
            .query_async(&mut conn)
            .await
            .unwrap_or_default();
        Ok::<_, String>((info, server))
    };
    match tokio::time::timeout(PROBE_TIMEOUT, probe).await {
        Ok(Ok((memory, server))) => {
            out.latency_ms = elapsed_ms(started);
            let field = |text: &str, name: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(name))
                    .map(|v| v.trim().to_string())
            };
            let used = field(&memory, "used_memory:").and_then(|v| v.parse::<f64>().ok());
            out.metrics
                .push(metric("valkey_memory", MetricUnit::Bytes, used));
            if let Some(v) =
                field(&server, "valkey_version:").or_else(|| field(&server, "redis_version:"))
            {
                out.metrics.push(text_metric("version", v));
            }
        }
        Ok(Err(err)) => {
            out.status = DOWN;
            out.detail = Some(err);
        }
        Err(_) => {
            out.status = DOWN;
            out.detail = Some("timeout".into());
        }
    }
    out
}

/// `SUM(size_bytes)` of a catalog table, cast to BIGINT (PG returns
/// NUMERIC for a bigint sum).
async fn sum_bytes(ctx: &AppContext, table: &str) -> Option<i64> {
    scalar_i64(
        ctx,
        &format!("SELECT CAST(COALESCE(SUM(size_bytes), 0) AS BIGINT) FROM {table}"),
    )
    .await
}

async fn probe_object_storage(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("object_storage", OK);
    let target = S3Config::from_config(&ctx.config);
    // Stored size comes from the DB catalog: listing a whole bucket is too
    // expensive for a status page.
    let media_bytes = sum_bytes(ctx, "media_versions").await;
    out.metrics.push(metric(
        "media_bytes",
        MetricUnit::Bytes,
        Some(media_bytes.unwrap_or(0) as f64),
    ));
    out.metrics.push(StatusMetric {
        label: Some(target.endpoint.clone()),
        ..text_metric("s3_bucket", target.bucket.clone())
    });
    let started = Instant::now();
    let result = match S3Store::connect(&target) {
        Ok(store) => tokio::time::timeout(PROBE_TIMEOUT, store.check())
            .await
            .unwrap_or_else(|_| Err("timeout".into())),
        Err(err) => Err(err),
    };
    out.latency_ms = elapsed_ms(started);
    if let Err(err) = result {
        out.status = DOWN;
        out.detail = Some(format!("{}: {err}", target.bucket));
    }
    out
}

/// Valkey key of a process's host facts: `<prefix><boot id>:<node>`.
const HOST_KEY_PREFIX: &str = "pnex:host:v1:";
const HOST_PUBLISH_EVERY: Duration = Duration::from_secs(30);
const HOST_TTL_SECS: u64 = 90;

/// Publishes this process's host facts every 30 s (no-op without Valkey),
/// so that the status page shows every machine of the cluster.
pub async fn spawn_host_publisher(ctx: &AppContext) {
    use redis::AsyncCommands;
    let Some(mut conn) = crate::services::last_cache::connect_opt(&ctx.config).await else {
        return;
    };
    let node = topology::node_name(crate::services::device_bus::pod_id()).to_string();
    let boot = host::boot_id().unwrap_or_else(|| node.clone());
    let key = format!("{HOST_KEY_PREFIX}{boot}:{node}");
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            if let Ok(json) = serde_json::to_string(&probe_host(&ctx).await) {
                if let Err(e) = conn.set_ex::<_, _, ()>(&key, json, HOST_TTL_SECS).await {
                    tracing::debug!(error = %e, "host facts: publish failed");
                }
            }
            tokio::time::sleep(HOST_PUBLISH_EVERY).await;
        }
    });
}

/// One card per machine, from the facts each process publishes; this
/// process's machine alone without Valkey or before the first publish.
async fn probe_hosts(ctx: &AppContext) -> Vec<ComponentStatus> {
    let published = tokio::time::timeout(PROBE_TIMEOUT, published_hosts(ctx))
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let machines = group_hosts(published);
    if machines.is_empty() {
        vec![probe_host(ctx).await]
    } else {
        machines
    }
}

/// `(key, facts)` of every published host entry.
async fn published_hosts(ctx: &AppContext) -> Option<Vec<(String, String)>> {
    let url = ValkeySettings::from_config(&ctx.config).and_then(|s| s.url)?;
    let client = redis::Client::open(url.as_str()).ok()?;
    let mut conn = client.get_multiplexed_async_connection().await.ok()?;
    let mut keys: Vec<String> = Vec::new();
    let mut cursor = 0u64;
    loop {
        let (next, batch): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(format!("{HOST_KEY_PREFIX}*"))
            .arg("COUNT")
            .arg(500)
            .query_async(&mut conn)
            .await
            .ok()?;
        keys.extend(batch);
        cursor = next;
        if cursor == 0 {
            break;
        }
    }
    if keys.is_empty() {
        return Some(Vec::new());
    }
    let values: Vec<Option<String>> = redis::cmd("MGET")
        .arg(&keys)
        .query_async(&mut conn)
        .await
        .ok()?;
    Some(
        keys.into_iter()
            .zip(values)
            .filter_map(|(k, v)| Some((k, v?)))
            .collect(),
    )
}

/// Groups published entries by boot id: the facts of the first node, with
/// the `host_nodes` metric listing every node of that machine.
fn group_hosts(entries: Vec<(String, String)>) -> Vec<ComponentStatus> {
    let mut machines: std::collections::BTreeMap<String, (ComponentStatus, Vec<String>)> =
        Default::default();
    for (key, json) in entries {
        let Some((boot, node)) = key
            .strip_prefix(HOST_KEY_PREFIX)
            .and_then(|rest| rest.split_once(':'))
        else {
            continue;
        };
        let Ok(facts) = serde_json::from_str::<ComponentStatus>(&json) else {
            continue;
        };
        machines
            .entry(boot.to_string())
            .or_insert_with(|| (facts, Vec::new()))
            .1
            .push(node.to_string());
    }
    let mut out: Vec<ComponentStatus> = machines
        .into_values()
        .map(|(mut facts, mut nodes)| {
            nodes.sort();
            facts
                .metrics
                .insert(0, text_metric("host_nodes", nodes.join(", ")));
            facts
        })
        .collect();
    out.sort_by(|a, b| a.metrics[0].text.cmp(&b.metrics[0].text));
    out
}

/// Host facts of this process's machine.
async fn probe_host(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("host", OK);
    if !cfg!(target_os = "linux") {
        out.status = NOT_CONFIGURED;
        out.detail = Some("host metrics are only collected on Linux".into());
        return out;
    }
    let state_dir = FlowSettings::from_config(&ctx.config).state_dir;
    let facts = tokio::task::spawn_blocking(move || {
        let mut disks = Vec::new();
        if let Some(root) = host::disk_usage("/") {
            disks.push(root);
        }
        // The data directory often sits on another volume (Docker `/data`).
        let data_dir = std::path::Path::new(&state_dir)
            .ancestors()
            .find(|p| p.exists())
            .map(|p| p.to_string_lossy().to_string());
        if let Some(dir) = data_dir {
            if let Some(disk) = host::disk_usage(&dir) {
                if !disks.iter().any(|d| {
                    d.total_bytes == disk.total_bytes && d.available_bytes == disk.available_bytes
                }) {
                    disks.push(disk);
                }
            }
        }
        (
            host::machine_kind(),
            disks,
            host::memory(),
            host::load1(),
            host::uptime_secs(),
        )
    })
    .await;
    let Ok((kind, disks, memory, load, uptime)) = facts else {
        out.status = DEGRADED;
        return out;
    };
    out.metrics.push(StatusMetric {
        label: kind.model.clone(),
        ..text_metric("machine_kind", kind.kind)
    });
    out.metrics
        .push(text_metric("arch", std::env::consts::ARCH));
    let cpus = std::thread::available_parallelism().map(|n| n.get()).ok();
    out.metrics.push(metric(
        "cpu_count",
        MetricUnit::Count,
        cpus.map(|n| n as f64),
    ));
    let mut low_disk = false;
    for disk in disks {
        let used = disk.total_bytes.saturating_sub(disk.available_bytes);
        if disk.total_bytes > 0 && (disk.available_bytes as f64) < disk.total_bytes as f64 * 0.1 {
            low_disk = true;
        }
        out.metrics.push(StatusMetric {
            total: Some(disk.total_bytes as f64),
            label: Some(disk.path),
            ..metric("disk", MetricUnit::Bytes, Some(used as f64))
        });
    }
    if let Some(mem) = memory {
        out.metrics.push(StatusMetric {
            total: Some(mem.total_bytes as f64),
            ..metric(
                "memory",
                MetricUnit::Bytes,
                Some(mem.total_bytes.saturating_sub(mem.available_bytes) as f64),
            )
        });
    }
    out.metrics.push(metric("load1", MetricUnit::Count, load));
    out.metrics
        .push(metric("uptime", MetricUnit::Seconds, uptime));
    if low_disk {
        out.status = DEGRADED;
        out.detail = Some("less than 10% disk space available".into());
    }
    out
}

/// Vault keyring (security.md D112, S8): write key, rows still under an
/// older key (rekey candidates) and rows under a key the keyring lacks.
async fn probe_secrets(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("secrets", OK);
    let ring = match crate::services::secrets::Keyring::from_config(&ctx.config) {
        Ok(ring) => ring,
        Err(err) => {
            out.status = DOWN;
            out.detail = Some(err.to_string());
            return out;
        }
    };
    out.metrics
        .push(text_metric("secrets_write_key", ring.primary_id()));
    out.metrics.push(metric(
        "secrets_keys",
        MetricUnit::Count,
        Some(ring.key_ids().count() as f64),
    ));
    match crate::services::secrets::rekey::stats(&ctx.db, &ring).await {
        Ok(stats) => {
            out.metrics.push(metric(
                "secrets_total",
                MetricUnit::Count,
                Some(stats.total as f64),
            ));
            out.metrics.push(metric(
                "secrets_stale",
                MetricUnit::Count,
                Some(stats.stale as f64),
            ));
            if stats.unknown_key > 0 {
                out.status = DEGRADED;
                out.detail = Some(format!(
                    "{} secret(s) encrypted with a key missing from PNEX_SECRETS_KEYS",
                    stats.unknown_key
                ));
            }
        }
        Err(err) => {
            out.status = DOWN;
            out.detail = Some(err.to_string());
        }
    }
    out
}

async fn probe_ai(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("ai", OK);
    if !AiSettings::from_config(&ctx.config).enabled {
        out.status = NOT_CONFIGURED;
        out.detail = Some("AI disabled (settings.ai.enabled = false)".into());
        return out;
    }
    let org_providers = crate::models::_entities::llm_providers::Entity::find()
        .filter(crate::models::_entities::llm_providers::Column::OrgId.is_not_null())
        .count(&ctx.db)
        .await
        .unwrap_or(0);
    out.metrics.push(metric(
        "ai_org_providers",
        MetricUnit::Count,
        Some(org_providers as f64),
    ));
    // Users bring their own LLM (D119): only the org providers count, and
    // none means the assistant cannot answer anyone yet.
    if org_providers == 0 {
        out.status = NOT_CONFIGURED;
    }
    out
}

#[cfg(test)]
mod host_tests {
    use super::*;

    fn entry(boot: &str, node: &str, kind: &str) -> (String, String) {
        let mut facts = component("host", OK);
        facts.metrics.push(text_metric("machine_kind", kind));
        (
            format!("{HOST_KEY_PREFIX}{boot}:{node}"),
            serde_json::to_string(&facts).unwrap(),
        )
    }

    #[test]
    fn nodes_of_one_machine_share_a_card() {
        let cards = group_hosts(vec![
            entry("b2", "worker-1", "vm"),
            entry("b1", "api-1", "vm"),
            entry("b2", "api-2", "vm"),
            ("pnex:host:v1:bad".into(), "{}".into()),
        ]);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].metrics[0].text.as_deref(), Some("api-1"));
        assert_eq!(cards[1].metrics[0].text.as_deref(), Some("api-2, worker-1"));
        assert_eq!(cards[1].metrics[1].key, "machine_kind");
    }
}
