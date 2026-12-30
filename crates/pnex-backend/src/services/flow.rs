//! ETL flow engine settings (D18) — `settings.flow` of the Loco config,
//! field by field with defaults (`FirmwareSettings` pattern).
//!
//! The runtime (`pnex-flow-runtime`) is a **supervised child process** (mode
//! B): the backend never links the PNeX Flow crates — alpha-stage
//! isolation. `enabled` (default `false`) turns everything off: without it,
//! no process and no deploy (flows stay editable in the database).

use crate::services::openobserve::OpenobserveSettings;
use loco_rs::config::Config;
use serde::Deserialize;

/// Resolved settings of the flow supervisor.
///
/// Manual debug: the env allowlist holds only variable *names*
/// (values never pass through here).
#[derive(Clone)]
pub struct FlowSettings {
    /// Supervision + deploy enabled (default: no).
    pub enabled: bool,
    /// Runtime command (resolved like the firmware's `resolve_program`:
    /// relative path → cwd → monorepo root).
    pub runtime_cmd: String,
    /// State directory (flows.json + runtime.json).
    pub state_dir: String,
    /// Initial restart backoff after a crash (exponential, bounded).
    pub restart_backoff_secs: u64,
    /// Maximum restart backoff.
    pub restart_backoff_max_secs: u64,
    /// SIGTERM → SIGKILL delay when stopping the runtime.
    pub terminate_secs: u64,
    /// Wait time for the reload acknowledgement (runtime.json).
    pub reload_ack_secs: u64,
    /// Deploy pre-flight timeout (runtime `--check` on the candidate).
    pub check_timeout_secs: u64,
    /// Environment variables allowed to cross the boundary to the
    /// runtime (names only — e.g. `VALKEY_URL`; the runtime never gets
    /// `DATABASE_URL`).
    pub env_allowlist: Vec<String>,
    /// Debug tools (Debug panel) enabled — **dev/debug mode only**:
    /// default `false`, enabled by the dev config; in run mode the endpoint
    /// answers 403 and the editor hides the button.
    pub debug_tools: bool,
    /// OpenObserve credentials resolved from the yaml's `settings.openobserve`
    /// — **injected** into the child env (OPENOBSERVE_URL/_ROOT_EMAIL/
    /// _ROOT_PASSWORD) beyond the allowlist: the server holds these creds from
    /// the yaml, not from its process env (which never has them — e2e feedback
    /// 2026-09-04: the device node failed at build and the engine
    /// crash-looped without acknowledgement). Same trust domain as
    /// `DATABASE_URL`. `None` = O2 not configured (tests).
    pub o2: Option<OpenobserveSettings>,
    /// URL of the Valkey for the live last-point cache (`settings.valkey.url`)
    /// — injected into the child env (`VALKEY_URL`) beyond the allowlist,
    /// mirroring the O2 injection: the server holds the URL from the yaml, not
    /// from its process env. `None` = cache disabled (the `device-read` node
    /// falls back to the OpenObserve path).
    pub valkey_url: Option<String>,
    /// Message bus of the runtime (`IGGY_URL`), injected the same way (D1128).
    pub iggy_url: Option<String>,
    /// Notify delivery coordinates (D50/D54) — `Some((deliver_url,
    /// token))` injected into the child env (`PNEX_NOTIFY_DELIVER_URL` /
    /// `_TOKEN`) when `settings.notifications.internal_token` is set;
    /// `None` = websocket channel unavailable for flow nodes (env
    /// missing → `BadFlowsJson` at node build, explicitly).
    pub notify_deliver: Option<(String, String)>,
    /// Device write coordinates (`pnex-device-write`) — `Some((url,
    /// token))` injected into the child env (`PNEX_FLOW_WRITE_URL` /
    /// `_TOKEN`) when `settings.flow.runtime_token` is set (env
    /// `PNEX_FLOW_RUNTIME_TOKEN` takes precedence); `None` = the
    /// `device-write` node fails hard at build (BadFlowsJson, notify pattern).
    pub device_write: Option<(String, String)>,
    /// Fencing identity of the worker running this runtime (`<id>:<boot>`,
    /// D106) — injected as `PNEX_FLOW_WORKER_FENCE`; the runtime stamps it on
    /// every internal backend call so writes of a superseded worker are
    /// rejected. Set by the flow cluster, never by the yaml.
    pub worker_fence: Option<String>,
}

impl std::fmt::Debug for FlowSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowSettings")
            .field("enabled", &self.enabled)
            .field("runtime_cmd", &self.runtime_cmd)
            .field("state_dir", &self.state_dir)
            .field("restart_backoff_secs", &self.restart_backoff_secs)
            .field("restart_backoff_max_secs", &self.restart_backoff_max_secs)
            .field("terminate_secs", &self.terminate_secs)
            .field("reload_ack_secs", &self.reload_ack_secs)
            .field("check_timeout_secs", &self.check_timeout_secs)
            .field("env_allowlist", &self.env_allowlist)
            .field("debug_tools", &self.debug_tools)
            .field("o2_configured", &self.o2.is_some())
            .field("valkey_configured", &self.valkey_url.is_some())
            .finish()
    }
}

impl Default for FlowSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            runtime_cmd: "pnex-flow-runtime".into(),
            state_dir: "./flow-state".into(),
            restart_backoff_secs: 5,
            restart_backoff_max_secs: 60,
            terminate_secs: 10,
            reload_ack_secs: 10,
            check_timeout_secs: 10,
            env_allowlist: vec![
                "OPENOBSERVE_URL".into(),
                "OPENOBSERVE_ROOT_EMAIL".into(),
                "OPENOBSERVE_ROOT_PASSWORD".into(),
                "VALKEY_URL".into(),
            ],
            debug_tools: false,
            o2: None,
            valkey_url: None,
            iggy_url: None,
            notify_deliver: None,
            device_write: None,
            worker_fence: None,
        }
    }
}

/// Partial serializable form of `settings.flow` (all optional).
#[derive(Default, Deserialize)]
struct FlowPartial {
    enabled: Option<bool>,
    runtime_cmd: Option<String>,
    state_dir: Option<String>,
    restart_backoff_secs: Option<u64>,
    restart_backoff_max_secs: Option<u64>,
    terminate_secs: Option<u64>,
    reload_ack_secs: Option<u64>,
    check_timeout_secs: Option<u64>,
    env_allowlist: Option<Vec<String>>,
    debug_tools: Option<bool>,
    /// Internal token of the `device-write` nodes (env `PNEX_FLOW_RUNTIME_TOKEN`
    /// takes precedence over the yaml).
    runtime_token: Option<String>,
}

impl FlowSettings {
    /// Optional `settings.flow` — defaults field by field.
    pub fn from_config(config: &Config) -> Self {
        let partial: FlowPartial = config
            .settings
            .as_ref()
            .and_then(|s| s.get("flow"))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let d = Self::default();
        Self {
            enabled: partial.enabled.unwrap_or(d.enabled),
            runtime_cmd: partial.runtime_cmd.unwrap_or(d.runtime_cmd),
            state_dir: partial.state_dir.unwrap_or(d.state_dir),
            restart_backoff_secs: partial
                .restart_backoff_secs
                .unwrap_or(d.restart_backoff_secs),
            restart_backoff_max_secs: partial
                .restart_backoff_max_secs
                .unwrap_or(d.restart_backoff_max_secs),
            terminate_secs: partial.terminate_secs.unwrap_or(d.terminate_secs),
            reload_ack_secs: partial.reload_ack_secs.unwrap_or(d.reload_ack_secs),
            check_timeout_secs: partial.check_timeout_secs.unwrap_or(d.check_timeout_secs),
            env_allowlist: partial.env_allowlist.unwrap_or(d.env_allowlist),
            debug_tools: partial.debug_tools.unwrap_or(d.debug_tools),
            o2: OpenobserveSettings::from_config(config),
            valkey_url: crate::services::last_cache::ValkeySettings::from_config(config)
                .and_then(|s| s.url),
            iggy_url: crate::services::live_bus::url(config),
            notify_deliver: {
                let n = crate::services::settings::NotifySettings::from_config(config);
                n.internal_token.map(|t| (n.deliver_url, t))
            },
            device_write: {
                let mut token = partial.runtime_token;
                if let Ok(env) = std::env::var("PNEX_FLOW_RUNTIME_TOKEN") {
                    let env = env.trim().to_string();
                    if !env.is_empty() {
                        token = Some(env);
                    }
                }
                // Loopback to THIS server (its real port: a pod listening
                // elsewhere than 5150 must not write through another one).
                token.map(|t| {
                    (
                        format!(
                            "http://127.0.0.1:{}/internal/flow/device-write",
                            config.server.port
                        ),
                        t,
                    )
                })
            },
            worker_fence: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial() {
        let d = FlowSettings::default();
        assert!(!d.enabled, "the engine is off by default");
        assert_eq!(d.runtime_cmd, "pnex-flow-runtime");
        assert_eq!(
            d.env_allowlist,
            vec![
                "OPENOBSERVE_URL".to_string(),
                "OPENOBSERVE_ROOT_EMAIL".to_string(),
                "OPENOBSERVE_ROOT_PASSWORD".to_string(),
                "VALKEY_URL".to_string(),
            ]
        );

        // Config without a `flow` section → defaults (logger is the only required field).
        let minimal = serde_json::json!({
            "logger": { "enable": false, "level": "info", "format": "compact" },
            "server": { "port": 5150, "host": "http://localhost" },
            "database": { "uri": "postgres://pnex:pnex@localhost:5432/pnex", "enable_logging": false, "auto_migrate": false, "connect_timeout": 500, "idle_timeout": 500, "min_connections": 1, "max_connections": 5 }
        });
        let config: Config =
            serde_json::from_value(minimal.clone()).expect("minimal config deserializable");
        let s = FlowSettings::from_config(&config);
        assert_eq!(s.state_dir, d.state_dir);
        assert!(
            s.o2.is_none(),
            "without an openobserve section: no creds to inject"
        );

        // Partial section: only the provided fields override.
        let config: Config = serde_json::from_value(serde_json::json!({
            "logger": { "enable": false, "level": "info", "format": "compact" },
            "server": { "port": 5150, "host": "http://localhost" },
            "database": { "uri": "postgres://pnex:pnex@localhost:5432/pnex", "enable_logging": false, "auto_migrate": false, "connect_timeout": 500, "idle_timeout": 500, "min_connections": 1, "max_connections": 5 },
            "settings": { "flow": { "enabled": true, "state_dir": "/tmp/flow-etat" } }
        }))
        .expect("partial config deserializable");
        let s = FlowSettings::from_config(&config);
        assert!(s.enabled);
        assert_eq!(s.state_dir, "/tmp/flow-etat");
        assert_eq!(s.runtime_cmd, d.runtime_cmd, "missing field → default");

        // `openobserve` section present: creds are resolved for
        // injection into the child env (Debug never prints the value).
        let config: Config = serde_json::from_value(serde_json::json!({
            "logger": { "enable": false, "level": "info", "format": "compact" },
            "server": { "port": 5150, "host": "http://localhost" },
            "database": { "uri": "postgres://pnex:pnex@localhost:5432/pnex", "enable_logging": false, "auto_migrate": false, "connect_timeout": 500, "idle_timeout": 500, "min_connections": 1, "max_connections": 5 },
            "settings": {
                "openobserve": {
                    "base_url": "http://localhost:5080",
                    "root_email": "root@example.com",
                    "root_password": "pass"
                }
            }
        }))
        .expect("config with openobserve deserializable");
        let s = FlowSettings::from_config(&config);
        assert!(s.o2.is_some(), "O2 creds resolved from the yaml");
        assert!(
            !format!("{s:?}").contains("pass"),
            "Debug does not leak the secret"
        );

        // `valkey` section present: the URL is resolved for injection into
        // the child env (Debug prints only the boolean, never the URL).
        let config: Config = serde_json::from_value(serde_json::json!({
            "logger": { "enable": false, "level": "info", "format": "compact" },
            "server": { "port": 5150, "host": "http://localhost" },
            "database": { "uri": "postgres://pnex:pnex@localhost:5432/pnex", "enable_logging": false, "auto_migrate": false, "connect_timeout": 500, "idle_timeout": 500, "min_connections": 1, "max_connections": 5 },
            "settings": {
                "valkey": { "url": "redis://127.0.0.1:6379" }
            }
        }))
        .expect("config with valkey deserializable");
        let s = FlowSettings::from_config(&config);
        assert_eq!(
            s.valkey_url.as_deref(),
            Some("redis://127.0.0.1:6379"),
            "valkey URL resolved from the yaml"
        );
        assert!(
            !format!("{s:?}").contains("redis://"),
            "Debug does not leak the URL"
        );
    }
}

// ─────────── Flow writes (shared controller ↔ AI assistant) ───────────
//
// **Single** write point for flow versions: the HTTP controller
// (`controllers/flows.rs`) and the AI assistant tools
// (`services/ai/tools.rs`) both go through here — never an HTTP
// self-call, one single place to validate before persisting. Deploy
// (`flow_supervisor`) stays outside this module: the AI has no access to it.

use pnex_core::{FlowGraph, FlowViolation};
use sea_orm::TransactionSession;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect, Set,
    TransactionTrait,
};

use crate::models::_entities::{device_registries, flow_versions, flows};

/// Flow write errors — the controller maps them to HTTP
/// (400 field/violations, 409 conflict, 500); the assistant renders them
/// readable for the model.
#[derive(Debug)]
pub enum FlowWriteError {
    /// `validate_graph` not satisfied (client correction expected).
    Violations(Vec<FlowViolation>),
    /// Name empty after trim.
    NameRequired,
    /// Name > 200 characters.
    NameTooLong,
    /// device_registry_id outside the org.
    DeviceUnknown,
    /// Optimistic concurrency lost.
    Conflict { expected: i64, current: i64 },
    /// Database failure.
    Db,
    /// A secret field could not be stored (unknown secret, value typed
    /// without the right, vault failure).
    Secret(crate::services::secrets::store::StoreError),
    /// The flow is deployed and the writer may only change a stopped flow
    /// (the assistant, D143); checked under the flow's row lock.
    Deployed,
}

/// Shared validation (name + graph + device) before any write.
async fn validate_flow_write<C: sea_orm::ConnectionTrait>(
    db: &C,
    org_id: i64,
    name: &str,
    graph: &FlowGraph,
    device_registry_id: Option<i64>,
) -> Result<(), FlowWriteError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(FlowWriteError::NameRequired);
    }
    if name.chars().count() > 200 {
        return Err(FlowWriteError::NameTooLong);
    }
    let violations = pnex_core::validate_graph(graph);
    if !violations.is_empty() {
        return Err(FlowWriteError::Violations(violations));
    }
    if let Some(device_id) = device_registry_id {
        let known = device_registries::Entity::find()
            .filter(device_registries::Column::OrgId.eq(org_id))
            .filter(device_registries::Column::Id.eq(device_id))
            .one(db)
            .await
            .map_err(|_| FlowWriteError::Db)?
            .is_some();
        if !known {
            return Err(FlowWriteError::DeviceUnknown);
        }
    }
    Ok(())
}

/// Creates a flow **and its version 1** (one transaction). No runtime effect:
/// the flow stays `draft` until deploy (which never goes through here).
///
/// Secret fields are stored as vault references (lot S5): the returned
/// graph is the stored one, never the typed values.
#[allow(clippy::too_many_arguments)]
pub async fn create_flow(
    db: &DatabaseConnection,
    org_id: i64,
    key: Option<&str>,
    name: &str,
    graph: &FlowGraph,
    device_registry_id: Option<i64>,
    prov: &pnex_core::provenance::Provenance,
    note: Option<String>,
    by: &crate::services::secrets::flow::GraphWriter<'_>,
) -> Result<(flows::Model, i64, FlowGraph), FlowWriteError> {
    validate_flow_write(db, org_id, name, graph, device_registry_id).await?;
    let txn = db.begin().await.map_err(|_| FlowWriteError::Db)?;
    let flow = flows::ActiveModel {
        name: Set(name.trim().to_string()),
        key: super::object_keys::value(key),
        status: Set(pnex_core::FLOW_STATUS_DRAFT.to_string()),
        org_id: Set(org_id),
        device_registry_id: Set(device_registry_id),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|_| FlowWriteError::Db)?;
    let mut graph = graph.clone();
    crate::services::secrets::flow::store_graph_secrets(&txn, org_id, flow.id, &mut graph, by)
        .await
        .map_err(FlowWriteError::Secret)?;
    flow_versions::ActiveModel {
        flow_id: Set(flow.id),
        version_number: Set(1),
        graph: Set(serde_json::to_value(&graph).map_err(|_| FlowWriteError::Db)?),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(prov)),
        note: Set(note),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|_| FlowWriteError::Db)?;
    crate::services::secrets::flow::sync_usages(&txn, flow.id)
        .await
        .map_err(FlowWriteError::Secret)?;
    txn.commit().await.map_err(|_| FlowWriteError::Db)?;
    tracing::info!(flow_id = flow.id, org_id, "flow created (v1)");
    Ok((flow, 1, graph))
}

/// Number of a flow's latest version (0 if none — must not
/// happen: creation always sets v1).
async fn latest_version_number<C: sea_orm::ConnectionTrait>(
    db: &C,
    flow_id: i64,
) -> Result<i64, FlowWriteError> {
    Ok(flow_versions::Entity::find()
        .filter(flow_versions::Column::FlowId.eq(flow_id))
        .select_only()
        .column_as(flow_versions::Column::VersionNumber.max(), "latest")
        .into_tuple::<Option<i64>>()
        .one(db)
        .await
        .map_err(|_| FlowWriteError::Db)?
        .flatten()
        .unwrap_or(0))
}

/// Saves a **new version** (append-only) with optimistic
/// concurrency: `expected_version_number` must be the current version.
/// No runtime reload — execution only changes on deploy.
#[allow(clippy::too_many_arguments)]
pub async fn append_version(
    db: &DatabaseConnection,
    flow: &flows::Model,
    expected_version_number: i64,
    graph: &FlowGraph,
    new_name: Option<String>,
    prov: &pnex_core::provenance::Provenance,
    note: Option<String>,
    by: &crate::services::secrets::flow::GraphWriter<'_>,
) -> Result<(flows::Model, i64, FlowGraph), FlowWriteError> {
    append_version_with(
        db,
        flow,
        expected_version_number,
        graph,
        new_name,
        prov,
        note,
        by,
        false,
    )
    .await
}

/// [`append_version`] for a writer that may only change a **stopped** flow
/// (the assistant, D143): the deployed status is re-read inside the write
/// transaction, under the flow's row lock, so a deploy landing between the
/// caller's read and this write is refused ([`FlowWriteError::Deployed`]).
#[allow(clippy::too_many_arguments)]
pub async fn append_version_if_stopped(
    db: &DatabaseConnection,
    flow: &flows::Model,
    expected_version_number: i64,
    graph: &FlowGraph,
    new_name: Option<String>,
    prov: &pnex_core::provenance::Provenance,
    note: Option<String>,
    by: &crate::services::secrets::flow::GraphWriter<'_>,
) -> Result<(flows::Model, i64, FlowGraph), FlowWriteError> {
    append_version_with(
        db,
        flow,
        expected_version_number,
        graph,
        new_name,
        prov,
        note,
        by,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn append_version_with<C: sea_orm::ConnectionTrait + TransactionTrait>(
    db: &C,
    flow: &flows::Model,
    expected_version_number: i64,
    graph: &FlowGraph,
    new_name: Option<String>,
    prov: &pnex_core::provenance::Provenance,
    note: Option<String>,
    by: &crate::services::secrets::flow::GraphWriter<'_>,
    only_if_stopped: bool,
) -> Result<(flows::Model, i64, FlowGraph), FlowWriteError> {
    let name_for_validation = new_name.as_deref().unwrap_or(&flow.name);
    validate_flow_write(
        db,
        flow.org_id,
        name_for_validation,
        graph,
        flow.device_registry_id,
    )
    .await?;
    let txn = db.begin().await.map_err(|_| FlowWriteError::Db)?;
    // Serialize concurrent saves of this flow: a no-op UPDATE takes the
    // parent row lock (Postgres), so the latest version read below is the
    // committed one and two saves can never both pass the optimistic check
    // (the loser gets a 409, never a 500 on the version unique index).
    let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
    flows::Entity::update_many()
        .col_expr(
            flows::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now),
        )
        .filter(flows::Column::Id.eq(flow.id))
        .exec(&txn)
        .await
        .map_err(|_| FlowWriteError::Db)?;
    if only_if_stopped {
        let status = flows::Entity::find_by_id(flow.id)
            .one(&txn)
            .await
            .map_err(|_| FlowWriteError::Db)?
            .map(|f| f.status);
        if status.as_deref() == Some(pnex_core::FLOW_STATUS_DEPLOYED) {
            return Err(FlowWriteError::Deployed);
        }
    }
    let latest = latest_version_number(&txn, flow.id).await?;
    if expected_version_number != latest {
        return Err(FlowWriteError::Conflict {
            expected: expected_version_number,
            current: latest,
        });
    }
    let mut active: flows::ActiveModel = flow.clone().into();
    if let Some(name) = new_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        active.name = Set(name.to_string());
    }
    let flow = active.update(&txn).await.map_err(|_| FlowWriteError::Db)?;
    let mut graph = graph.clone();
    crate::services::secrets::flow::store_graph_secrets(&txn, flow.org_id, flow.id, &mut graph, by)
        .await
        .map_err(FlowWriteError::Secret)?;
    let new_version = flow_versions::ActiveModel {
        flow_id: Set(flow.id),
        version_number: Set(latest + 1),
        graph: Set(serde_json::to_value(&graph).map_err(|_| FlowWriteError::Db)?),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(prov)),
        note: Set(note),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|e| {
        if crate::services::db_lock::is_unique_violation(&e) {
            FlowWriteError::Conflict {
                expected: expected_version_number,
                current: latest + 1,
            }
        } else {
            FlowWriteError::Db
        }
    })?;
    crate::services::secrets::flow::sync_usages(&txn, flow.id)
        .await
        .map_err(FlowWriteError::Secret)?;
    txn.commit().await.map_err(|_| FlowWriteError::Db)?;
    tracing::info!(
        flow_id = flow.id,
        version = new_version.version_number,
        "flow saved (new version)"
    );
    Ok((flow, new_version.version_number, graph))
}
