//! The flow node `outpost_read` (it-operations.md D1500): a flow asks an outpost for one
//! announced read, in the case of a key. serde-only, wasm32-safe.
//!
//! The runtime is untrusted: the outpost, the read and its version come from the deployed
//! config; a message gives the values, the key and the title of the case.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::named_query::node::OnError;
use crate::named_query::{PARAMS_MAX, TEXT_MAX};
use crate::ontology::flow::FlowNodeRef;
use crate::outposts::name_is_valid;

/// The right of the person who deploys, checked again at each read.
pub const RIGHT: &str = "outposts:run";
/// Longest key of a case.
pub const CASE_KEY_MAX: usize = 255;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutpostReadConfig {
    /// The environment of the outpost, one per organization.
    #[serde(default)]
    pub outpost: String,
    #[serde(default)]
    pub read: String,
    #[serde(default)]
    pub version: u32,
    /// Values by parameter: fixed, or `$msg.<path>`, `$today`, `$now`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
    /// The same key always finds the same case; usually `$msg.<path>`.
    #[serde(default)]
    pub case_key: String,
    /// Title of a case it opens; empty = the key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub case_title: String,
    #[serde(default)]
    pub on_error: OnError,
}

impl OutpostReadConfig {
    /// Save validation, without the database: the outpost and its read are checked at deploy.
    pub fn check(&self) -> Option<(&'static str, String)> {
        if self.outpost.is_empty()
            || self.read.is_empty()
            || self.version == 0
            || self.case_key.trim().is_empty()
        {
            return Some((
                "outpost_read_unset",
                "pick an outpost and one of its reads, and give the key of the case".into(),
            ));
        }
        let scalar = |v: &Value| match v {
            Value::String(s) => s.chars().count() <= TEXT_MAX,
            Value::Number(_) | Value::Bool(_) => true,
            _ => false,
        };
        let ok = name_is_valid(&self.outpost)
            && name_is_valid(&self.read)
            && i32::try_from(self.version).is_ok()
            && self.params.len() <= PARAMS_MAX
            && self.params.values().all(scalar);
        (!ok).then(|| {
            (
                "outpost_read_invalid",
                "outpost and read are names; a value is a text, a number or a boolean".into(),
            )
        })
    }
}

/// `POST /internal/flow/outpost-read`: the node by its place in a deployed flow, and the
/// values of this message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowOutpostRead {
    pub node: FlowNodeRef,
    #[serde(default)]
    pub params: Map<String, Value>,
    #[serde(default)]
    pub case_key: String,
    #[serde(default)]
    pub case_title: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowReadState {
    /// The outpost answered: `row_count` 0 means it found nothing.
    Succeeded,
    /// Filed in the inbox: the flow goes on without waiting.
    WaitingForApproval,
    /// `code` says why; nothing is known of the source.
    #[default]
    NotRead,
}

/// What a message learns of its read (`msg.read`; the rows go to the payload).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowReadReply {
    pub state: FlowReadState,
    /// Why there is no answer; null once it succeeded.
    pub code: Option<String>,
    pub case_id: Option<String>,
    pub read_id: Option<String>,
    pub proposal_id: Option<String>,
    pub row_count: Option<i32>,
    #[serde(default)]
    pub truncated: bool,
    /// The outpost keeps its rows from the AI and the flows, or they are erased.
    #[serde(default)]
    pub rows_withheld: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Value>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_node_names_one_read_and_the_key_of_a_case() {
        let code = |v: Value| {
            serde_json::from_value::<OutpostReadConfig>(v)
                .unwrap()
                .check()
                .map(|c| c.0)
        };
        let good = json!({"outpost": "client-a", "read": "pods", "version": 1,
            "params": {"namespace": "$msg.payload.ns", "limit": 5}, "case_key": "$msg.payload.key"});
        assert_eq!(code(good.clone()), None);
        for unset in ["outpost", "read", "version", "case_key"] {
            let mut v = good.clone();
            v.as_object_mut().unwrap().remove(unset);
            assert_eq!(code(v), Some("outpost_read_unset"), "{unset}");
        }
        // Neither the outpost nor the read comes from a message.
        for (k, v) in [
            ("outpost", json!("$msg.env")),
            ("read", json!("$msg.read")),
            ("params", json!({"a": [1]})),
        ] {
            let mut bad = good.clone();
            bad[k] = v;
            assert_eq!(code(bad), Some("outpost_read_invalid"), "{k}");
        }
    }
}
