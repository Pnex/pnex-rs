//! `pnex-outpost-read` (it-operations.md D1500): asks an outpost for one announced read.
//! The runtime sends the place of the node and the values of the message; the backend reads
//! the outpost and the read in the deployed graph, finds the case and waits for the answer.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::context::*;
use pnex_flow_core::runtime::flow::*;
use pnex_flow_core::runtime::model::json::*;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;

use pnex_core::named_query::node::OnError;
use pnex_core::ontology::flow::resolve_value;
use pnex_core::outpost_read::{FlowOutpostRead, FlowReadReply};

use crate::ontology::{msg_json, path, run_each, Backend, Common};

const NAME: &str = "pnex-outpost-read";
/// The backend waits 90 s for the outpost.
const TIMEOUT: Duration = Duration::from_secs(105);

#[derive(Debug, Deserialize)]
struct Config {
    #[serde(default)]
    params: Map<String, Value>,
    #[serde(default)]
    case_key: String,
    #[serde(default)]
    case_title: String,
    #[serde(default)]
    on_error: OnError,
}

#[flow_node("pnex-outpost-read", red_name = "pnex-outpost-read")]
struct OutpostReadNode {
    base: BaseFlowNodeState,
    config: Config,
    backend: Backend,
}

/// The values of one message: a token that finds nothing gives no value, so the outpost
/// uses its default or says which one is missing.
fn asked(config: &Config, msg: &Value) -> (Map<String, Value>, String, String) {
    let now = chrono::Utc::now();
    let today = now.format("%Y-%m-%d").to_string();
    let now = now.to_rfc3339();
    let read = |p: &str| path(msg, p).cloned();
    let value = |v: &Value| resolve_value(v, &today, &now, &read);
    let text = |t: &str| match value(&json!(t)) {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let params = config
        .params
        .iter()
        .map(|(k, v)| (k.clone(), value(v)))
        .filter(|(_, v)| !v.is_null())
        .collect();
    (params, text(&config.case_key), text(&config.case_title))
}

impl OutpostReadNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let bad = |e| PnexFlowError::BadFlowsJson(format!("{NAME} : invalid config : {e}"));
        let common = Common::deserialize(&config.rest).map_err(bad)?;
        Ok(Box::new(OutpostReadNode {
            base: base_node,
            config: Config::deserialize(&config.rest).map_err(bad)?,
            backend: Backend::build(NAME, common, "/outpost-read")?
                .showing("outpost-read")
                .within(TIMEOUT)?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let (params, case_key, case_title) = asked(&self.config, &msg_json(&msg).await);
        let req = FlowOutpostRead {
            node: self.backend.node.clone(),
            params,
            case_key,
            case_title,
        };
        let who = format!("{NAME} [{}]", self.name());
        let mut reply = match self.backend.ask::<FlowReadReply, _>(self, &who, &req).await {
            Ok(r) => r,
            Err(_) if self.config.on_error == OnError::Reject => return Ok(()),
            Err(answer) => {
                let mut r = FlowReadReply::deserialize(&answer["read"]).unwrap_or_default();
                r.code = r
                    .code
                    .or_else(|| answer["code"].as_str().map(str::to_string));
                r
            }
        };
        {
            let rows = reply.rows.take().map_or(Value::Null, Value::Array);
            // Set each time: a value of the read before would lie.
            let error = match &reply.code {
                Some(code) => json!({ "code": code }),
                None => Value::Null,
            };
            let mut m = msg.write().await;
            m.set("payload".into(), Variant::from(rows));
            m.set("read".into(), Variant::from(json!(reply)));
            m.set("error".into(), Variant::from(error));
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

run_each!(OutpostReadNode);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_of_the_case_comes_from_the_message() {
        let config: Config = serde_json::from_value(json!({
            "params": {"ns": "$msg.payload.ns", "gone": "$msg.payload.nope"},
            "case_key": "$msg.payload.id", "case_title": "$msg.payload.title"
        }))
        .unwrap();
        let (params, key, title) = asked(&config, &json!({"payload": {"ns": "a", "id": 12}}));
        assert_eq!(Value::Object(params), json!({"ns": "a"}));
        assert_eq!((key.as_str(), title.as_str()), ("12", ""));
    }
}
