//! Tabs of the artifact and the engine of one tab: 1 flow = 1 tab = 1
//! engine, in its own process (`flows.rs`).
//!
//! Why one engine per tab: the vendor loads its array all-or-nothing
//! (`Flow::new(..)?` short-circuits the loading loop), so one invalid tab
//! would reject the whole artifact. `--check` reuses `build_engine` without
//! `start()` for the deploy pre-flight.
//!
//! Semantic delta (accepted, see flow-engine.md §3.3): "global" context,
//! link call and the http-response registry are **intra-flow**.

use std::collections::HashMap;

use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::registry::RegistryHandle;
use serde_json::Value;

/// A tab of the artifact isolated with its nodes — the unit of deployment.
pub struct TabInput {
    /// `pnex_flow_id` of the tab (fallback: `pnexflow{id}` prefix). Tabs
    /// without a resolvable identifier are ignored (warn).
    pub flow_id: i64,
    pub tab_id: String,
    /// Node-RED array of the tab (tab first, then `z` entries).
    pub array: Value,
    /// SHA-256 hex of the canonical array — the reload diff unit.
    pub hash: String,
}

/// Reads + parses the artifact into tabs (**file** failures: read, JSON,
/// non-array root). Also returns the SHA-256 fingerprint of the raw file —
/// the `flow_rev` of runtime.json (process health, never a version).
pub async fn read_tabs(flows_path: &str) -> Result<(Vec<TabInput>, String), String> {
    let raw = tokio::fs::read_to_string(flows_path)
        .await
        .map_err(|e| format!("read: {e}"))?;
    let rev = sha256_hex(raw.as_bytes());
    let value: Value = serde_json::from_str(&raw).map_err(|e| format!("JSON : {e}"))?;
    let tabs = parse_tabs(&value)?;
    Ok((tabs, rev))
}

/// Groups the artifact into tabs — replicates the classification of the vendor
/// deserialiser (`deser.rs`): `type == "tab"` → tab; entries with `z` → nodes/
/// groups of the tab; `comment` ignored; entries without `z` (subflow templates,
/// global config nodes) → **warn + ignored** (never produced by the PNEX
/// projection — an orphan subflow instance will fail its tab, which
/// is the intended isolation). Tabs without a resolvable `pnex_flow_id` are
/// ignored (warn) — the projection always stamps them.
pub fn parse_tabs(root: &Value) -> Result<Vec<TabInput>, String> {
    let entries = root
        .as_array()
        .ok_or_else(|| "the artifact must be an array".to_string())?;

    // Tabs in file order + entry buffers per z (a tab may
    // appear AFTER its nodes — unconditional buffering per z).
    let mut order: Vec<String> = Vec::new();
    let mut tab_entries: HashMap<String, Value> = HashMap::new();
    let mut by_z: HashMap<String, Vec<Value>> = HashMap::new();
    for e in entries {
        let Some(obj) = e.as_object() else {
            return Err("each entry must be an object".to_string());
        };
        let id = obj.get("id").and_then(|v| v.as_str());
        let type_ = obj.get("type").and_then(|v| v.as_str());
        match (id, type_) {
            (Some(id), Some("tab")) => {
                if tab_entries.contains_key(id) {
                    return Err(format!("duplicate tab: {id}"));
                }
                order.push(id.to_string());
                tab_entries.insert(id.to_string(), e.clone());
            }
            (Some(_), Some("comment")) => {} // ignored by the engine too
            (Some(_), Some("subflow")) => {
                log::warn!("subflow template ignored (not supported in the farm): {id:?}");
            }
            (Some(_), Some(t)) if t.starts_with("subflow:") => {
                log::warn!("subflow node ignored: template missing in the farm");
            }
            (Some(_), _) => match obj.get("z").and_then(|v| v.as_str()) {
                Some(z) => by_z.entry(z.to_string()).or_default().push(e.clone()),
                None => log::warn!("global config node ignored: {id:?}"),
            },
            // Entries without id or type: the engine skips them too.
            (None, _) => {}
        }
    }

    let mut tabs = Vec::new();
    for id in order {
        let Some(tab_entry) = tab_entries.get(&id) else {
            continue;
        };
        let flow_id = tab_entry
            .get("pnex_flow_id")
            .and_then(|v| v.as_i64())
            .or_else(|| id.strip_prefix("pnexflow").and_then(|s| s.parse().ok()));
        let Some(flow_id) = flow_id else {
            log::warn!("tab without resolvable pnex_flow_id, ignored: {id}");
            continue;
        };
        let mut array = vec![tab_entry.clone()];
        if let Some(buf) = by_z.remove(&id) {
            array.extend(buf);
        }
        let hash = sha256_hex(
            serde_json::to_string(&array)
                .expect("serialisable")
                .as_bytes(),
        );
        tabs.push(TabInput {
            flow_id,
            tab_id: id,
            array: Value::Array(array),
            hash,
        });
    }
    Ok(tabs)
}

/// Builds a tab's engine **without starting it** — shared by the process of
/// a flow and the `--check` mode (deploy pre-flight).
/// A type outside the allowlist (SEC-1) loads as the inert `unknown` node
/// with a warn line, instead of the upstream wait that never starts the tab.
pub(crate) fn build_engine(reg: &RegistryHandle, tab: &TabInput) -> Result<Engine, String> {
    let cfg = config::Config::builder()
        .set_override("runtime.engine.missing_types", "placeholder")
        .and_then(|b| b.build())
        .map_err(|e| e.to_string())?;
    Engine::with_json(reg, tab.array.clone(), Some(cfg)).map_err(|e| e.to_string())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn two_tab_artifact() -> Value {
        json!([
            { "id": "pnexflow1", "type": "tab", "label": "f1", "pnex_flow_id": 1 },
            { "id": "pnexflow1_n1", "z": "pnexflow1", "type": "inject", "payload": "1" },
            { "id": "pnexflow2", "type": "tab", "label": "f2", "pnex_flow_id": 2 },
            { "id": "pnexflow2_n1", "z": "pnexflow2", "type": "debug" },
            { "id": "global_conf", "type": "mqtt-broker", "name": "b" },
            { "type": "malformed" }
        ])
    }

    #[test]
    fn parse_tabs_groups_by_z_and_ignores_orphans() {
        let tabs = parse_tabs(&two_tab_artifact()).expect("tabs");
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].flow_id, 1);
        assert_eq!(tabs[0].tab_id, "pnexflow1");
        // tab first + its node.
        let arr = tabs[0].array.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["type"], "tab");
        assert_eq!(arr[1]["id"], "pnexflow1_n1");
        // deterministic hash.
        assert_eq!(tabs[0].hash, tabs[0].hash);
        assert_ne!(tabs[0].hash, tabs[1].hash);
    }

    #[test]
    fn parse_tabs_ignores_tabs_without_flow_id() {
        let artifact = json!([
            { "id": "pnexflow1", "type": "tab", "pnex_flow_id": 1 },
            { "id": "sans-id", "type": "tab", "label": "étranger" },
        ]);
        let tabs = parse_tabs(&artifact).expect("tabs");
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].flow_id, 1);
    }

    #[test]
    fn non_array_root_is_a_file_error() {
        assert!(parse_tabs(&json!({})).is_err());
    }

    #[test]
    fn per_tab_hash_changes_with_the_content() {
        let a = parse_tabs(&two_tab_artifact()).unwrap();
        let mut b_artifact = two_tab_artifact();
        b_artifact[1]["payload"] = json!("autre");
        let b = parse_tabs(&b_artifact).unwrap();
        assert_ne!(a[0].hash, b[0].hash);
        assert_eq!(a[1].hash, b[1].hash);
    }
}
