//! References of a thing (design-system.md D1565): what it uses and what uses it, one
//! shape for every detail page.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Which way a reference points from the thing whose page is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum ReferenceDirection {
    /// The thing cites the other one.
    Uses,
    /// The other one cites the thing.
    UsedBy,
}

/// What the other end of a reference is; it tells the UI where to open it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum ReferenceKind {
    CatalogModel,
    Board,
    FirmwareProject,
    Flow,
    Dashboard,
    Rule,
    AnnotationLayer,
    MapPin,
    Stream,
    Object,
    Environment,
    LlmProvider,
    Skill,
    Prompt,
    Agent,
}

/// One thing at the other end of a reference.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Reference {
    pub direction: ReferenceDirection,
    pub kind: ReferenceKind,
    /// Its id, as its own route takes it (a number or a uuid, as text).
    pub id: String,
    pub name: String,
}

/// Does `value` hold `id` under the key `key`, at any depth? Flow node configs, dashboard
/// sources, rule conditions and annotation targets name a device by `device_id`, an agent
/// by `agent_id`.
pub fn cites(value: &Value, key: &str, id: &str) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(k, v)| {
            (k == key && v.as_str().is_some_and(|s| s.trim() == id)) || cites(v, key, id)
        }),
        Value::Array(items) => items.iter().any(|v| cites(v, key, id)),
        _ => false,
    }
}

/// Does `value` hold the number `id` under the key `key`, at any depth? A flow's function
/// node names its function so (`function_id`).
pub fn cites_number(value: &Value, key: &str, id: i64) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| (k == key && v.as_i64() == Some(id)) || cites_number(v, key, id)),
        Value::Array(items) => items.iter().any(|v| cites_number(v, key, id)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_a_device_id_at_any_depth_and_only_that_key() {
        let graph = json!({ "nodes": [ { "config": { "device_id": " boiler-1 ", "pins": [] } } ] });
        let d = |v: &Value, id: &str| cites(v, "device_id", id);
        assert!(d(&graph, "boiler-1"));
        assert!(!d(&graph, "boiler"));
        // Another key holding the slug is not a reference to the device.
        assert!(!d(&json!({ "label": "boiler-1" }), "boiler-1"));
        assert!(!d(&json!({ "device_id": 7 }), "7"));
        assert!(d(&json!([[{ "w": { "device_id": "a" } }]]), "a"));
        assert!(cites(
            &json!({ "config": { "agent_id": "u1" } }),
            "agent_id",
            "u1"
        ));
    }
}
