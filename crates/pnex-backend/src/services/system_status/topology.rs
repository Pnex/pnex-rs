//! Deployment topology: where this instance runs and which server
//! processes form it (API, flow workers, both) — read from the shared
//! state every process already publishes (device bus presence keys,
//! flow worker heartbeats, the placement controller lease).

use std::collections::BTreeMap;

use loco_rs::app::AppContext;
use pnex_core::ComponentStatus;
use sea_orm::EntityTrait;

use super::{component, text_metric, DEGRADED, NOT_CONFIGURED, OK, PROBE_TIMEOUT};
use crate::models::_entities::flow_leases;
use crate::services::flow::FlowSettings;
use crate::services::flow_cluster::{store, ClusterSettings};
use crate::services::last_cache::ValkeySettings;

/// Node roles, as UI tokens (`system-cluster-<token>`).
const ROLE_API: &str = "api";
const ROLE_FLOWS: &str = "flows";
const ROLE_BOTH: &str = "api_flows";

/// Runtime environment of this process.
fn runtime() -> &'static str {
    if std::env::var_os("KUBERNETES_SERVICE_HOST").is_some() {
        "kubernetes"
    } else if std::path::Path::new("/.dockerenv").exists() {
        "docker"
    } else {
        "host"
    }
}

/// Node name of a bus or lease identity (`<host>:<pid>:<ms>`, `api:<host>:…`).
pub(super) fn node_name(identity: &str) -> &str {
    let identity = identity.strip_prefix("api:").unwrap_or(identity);
    identity.split(':').next().unwrap_or(identity)
}

/// Roles from what each node publishes: every server process says it
/// listens to the device bus, flow workers also heartbeat. When some server process
/// runs no flows, the roles are split (API pods vs dedicated flow workers);
/// otherwise every node does both.
fn roles(servers: &[String], flow_workers: &[String]) -> BTreeMap<String, &'static str> {
    let split = servers.iter().any(|s| !flow_workers.contains(s));
    let mut out = BTreeMap::new();
    for s in servers {
        out.insert(s.clone(), if split { ROLE_API } else { ROLE_BOTH });
    }
    for w in flow_workers {
        out.insert(w.clone(), if split { ROLE_FLOWS } else { ROLE_BOTH });
    }
    out
}

/// Server processes subscribed to the device command bus (D107).
async fn bus_nodes(ctx: &AppContext) -> Option<Vec<String>> {
    let url = ValkeySettings::from_config(&ctx.config).and_then(|s| s.url)?;
    let probe = async {
        let client = redis::Client::open(url.as_str()).ok()?;
        let mut conn = client.get_multiplexed_async_connection().await.ok()?;
        let mut keys = Vec::new();
        let mut cursor = 0u64;
        loop {
            let (next, batch): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(crate::services::device_bus::presence_key("*"))
                .arg("COUNT")
                .arg(500)
                .query_async(&mut conn)
                .await
                .ok()?;
            keys.extend(batch);
            cursor = next;
            if cursor == 0 {
                return Some(keys);
            }
        }
    };
    let keys = tokio::time::timeout(PROBE_TIMEOUT, probe).await.ok()??;
    let prefix = crate::services::device_bus::presence_key("");
    let mut nodes: Vec<String> = keys
        .iter()
        .filter_map(|k| k.strip_prefix(prefix.as_str()))
        .map(|id| node_name(id).to_string())
        .collect();
    nodes.sort();
    nodes.dedup();
    Some(nodes)
}

// shortcut: queue workers (firmware builds, stitch) publish no presence and
// are not listed; add a heartbeat to them when this card needs them.
pub(super) async fn probe(ctx: &AppContext) -> ComponentStatus {
    let mut out = component("topology", OK);
    out.metrics.push(text_metric("cluster_runtime", runtime()));
    // Sweeps run on one pod whether or not the flow engine does.
    let leases = live_leases(&ctx.db).await;
    for l in &leases {
        let mut m = text_metric("cluster_lease", lease_text(l, chrono::Utc::now()));
        m.label = Some(l.name.clone());
        out.metrics.push(m);
    }
    if !FlowSettings::from_config(&ctx.config).enabled {
        out.status = NOT_CONFIGURED;
        out.detail = Some("flow engine disabled (settings.flow.enabled = false)".into());
        return out;
    }
    let ttl = ClusterSettings::from_config(&ctx.config).worker_ttl_ms;
    let flow_workers: Vec<String> = store::workers(&ctx.db)
        .await
        .unwrap_or_default()
        .iter()
        .filter(|w| store::is_alive(w, ttl))
        .map(|w| node_name(&w.id).to_string())
        .collect();
    let servers = bus_nodes(ctx).await.unwrap_or_default();
    let nodes = roles(&servers, &flow_workers);
    out.metrics.push(text_metric(
        "cluster_mode",
        if nodes.len() > 1 {
            "clustered"
        } else {
            "single"
        },
    ));
    let controller = flow_leases::Entity::find_by_id("flow-placement".to_string())
        .one(&ctx.db)
        .await
        .ok()
        .flatten()
        .filter(|l| l.expires_at > chrono::Utc::now())
        .map(|l| node_name(&l.holder).to_string());
    if let Some(name) = &controller {
        out.metrics
            .push(text_metric("cluster_controller", name.clone()));
    }
    for (name, role) in &nodes {
        let mut m = text_metric("cluster_node", *role);
        m.label = Some(name.clone());
        out.metrics.push(m);
    }
    if flow_workers.is_empty() {
        out.status = DEGRADED;
        out.detail = Some("no live flow worker: deployed flows are not running".into());
    } else if controller.is_none() {
        out.status = DEGRADED;
        out.detail = Some("no placement controller holds the lease".into());
    } else if let Some(l) = other_version(&leases, &crate::app::app_version()) {
        out.status = DEGRADED;
        out.detail = Some(format!(
            "{} runs on another version: {}",
            l.name, l.holder_version
        ));
    }
    out
}

/// Leases in force, by name. Errors read as none: the database probe reports them.
async fn live_leases(db: &sea_orm::DatabaseConnection) -> Vec<flow_leases::Model> {
    use sea_orm::{ColumnTrait, QueryFilter, QueryOrder};
    flow_leases::Entity::find()
        .filter(flow_leases::Column::ExpiresAt.gt(chrono::Utc::now()))
        .order_by_asc(flow_leases::Column::Name)
        .all(db)
        .await
        .unwrap_or_default()
}

/// `pod · version · age`: technical text, shown as is.
fn lease_text(l: &flow_leases::Model, now: chrono::DateTime<chrono::Utc>) -> String {
    let secs = (now - l.taken_at.with_timezone(&chrono::Utc))
        .num_seconds()
        .max(0);
    let age = match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    };
    format!("{} · {} · {age}", node_name(&l.holder), l.holder_version)
}

/// A lease held by a pod of another version: a partial rollout left a sweep behind.
/// Rows written before the version existed say nothing.
fn other_version<'a>(
    leases: &'a [flow_leases::Model],
    mine: &str,
) -> Option<&'a flow_leases::Model> {
    leases
        .iter()
        .find(|l| !l.holder_version.is_empty() && l.holder_version != mine)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn lease(name: &str, holder: &str, version: &str, age_secs: i64) -> flow_leases::Model {
        let now = chrono::Utc::now();
        flow_leases::Model {
            name: name.into(),
            holder: holder.into(),
            expires_at: (now + chrono::Duration::seconds(60)).into(),
            holder_version: version.into(),
            taken_at: (now - chrono::Duration::seconds(age_secs)).into(),
        }
    }

    #[test]
    fn a_lease_names_its_pod_version_and_age() {
        let l = lease(
            "task:object-imports",
            "pnex-api-x:1:1792",
            "0.3.0 (abc)",
            7200,
        );
        assert_eq!(
            lease_text(&l, chrono::Utc::now()),
            "pnex-api-x · 0.3.0 (abc) · 2h"
        );
    }

    #[test]
    fn only_another_known_version_is_reported() {
        let same = lease("a", "p", "1", 0);
        let unknown = lease("b", "p", "", 0);
        let old = lease("c", "p", "0", 0);
        assert!(other_version(&[same.clone(), unknown.clone()], "1").is_none());
        assert_eq!(
            other_version(&[same, unknown, old], "1").map(|l| l.name.as_str()),
            Some("c")
        );
    }

    #[test]
    fn node_name_strips_process_suffix() {
        assert_eq!(node_name("pnex-api-x:1:1792"), "pnex-api-x");
        assert_eq!(node_name("api:pnex-api-x:1792"), "pnex-api-x");
        assert_eq!(node_name("solo"), "solo");
    }

    #[test]
    fn roles_split_or_embedded() {
        // Every server runs flows: embedded topology.
        let r = roles(&names(&["a", "b"]), &names(&["a", "b"]));
        assert!(r.values().all(|role| *role == ROLE_BOTH));
        // API-only pods next to dedicated flow workers.
        let r = roles(&names(&["a", "w"]), &names(&["w"]));
        assert_eq!(r["a"], ROLE_API);
        assert_eq!(r["w"], ROLE_FLOWS);
        // A worker missing from the bus (Valkey hiccup) is still listed.
        let r = roles(&names(&["a"]), &names(&["w"]));
        assert_eq!(r.len(), 2);
    }
}
