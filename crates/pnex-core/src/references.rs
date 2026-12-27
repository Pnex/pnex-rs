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
    Device,
    Function,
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

/// Every string held under the key `key`, at any depth, trimmed and without duplicates.
pub fn strings_under(value: &Value, key: &str) -> Vec<String> {
    fn walk(v: &Value, key: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(map) => map.iter().for_each(|(k, v)| {
                match v
                    .as_str()
                    .map(str::trim)
                    .filter(|s| k == key && !s.is_empty())
                {
                    Some(s) if !out.iter().any(|o| o == s) => out.push(s.to_string()),
                    _ => walk(v, key, out),
                }
            }),
            Value::Array(items) => items.iter().for_each(|v| walk(v, key, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, key, &mut out);
    out
}

/// Every number held under the key `key`, at any depth, without duplicates.
pub fn numbers_under(value: &Value, key: &str) -> Vec<i64> {
    fn walk(v: &Value, key: &str, out: &mut Vec<i64>) {
        match v {
            Value::Object(map) => map.iter().for_each(|(k, v)| match v.as_i64() {
                Some(n) if k == key => {
                    if !out.contains(&n) {
                        out.push(n)
                    }
                }
                _ => walk(v, key, out),
            }),
            Value::Array(items) => items.iter().for_each(|v| walk(v, key, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, key, &mut out);
    out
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
