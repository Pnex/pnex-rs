//! `pnex-named-request` (connectors.md D1165, D1235, D1237): the only call of a flow to
//! an outside system. The runtime sends the place of the node and the values of the
//! message; the backend reads the request in the deployed graph and makes the call.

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

use pnex_core::named_query::node::{FlowNamedRequest, FlowNamedResult, OnError};
use pnex_core::ontology::flow::{resolve_value, QueryOutput};

use crate::ontology::{msg_json, path, run_each, run_of, Backend, Common};

const NAME: &str = "pnex-named-request";
/// The backend gives a call 60 s.
const TIMEOUT: Duration = Duration::from_secs(75);

#[derive(Debug, Deserialize)]
struct Config {
    #[serde(default)]
    params: Map<String, Value>,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    output: QueryOutput,
    #[serde(default)]
    on_error: OnError,
}

#[flow_node("pnex-named-request", red_name = "pnex-named-request")]
struct NamedRequestNode {
    base: BaseFlowNodeState,
    config: Config,
    backend: Backend,
}

/// The values of one message. A token that finds nothing gives no value: the request
/// uses its default, or says which one is missing.
fn values(config: &Config, msg: &Value) -> (Map<String, Value>, Option<String>) {
    let now = chrono::Utc::now();
    let today = now.format("%Y-%m-%d").to_string();
    let now = now.to_rfc3339();
    let read = |p: &str| path(msg, p).cloned();
    let value = |v: &Value| resolve_value(v, &today, &now, &read);
    let params = config
        .params
        .iter()
        .map(|(k, v)| (k.clone(), value(v)))
        .filter(|(_, v)| !v.is_null())
        .collect();
    let after = config
        .after
        .as_ref()
        .and_then(|a| value(&json!(a)).as_str().map(str::to_string))
        .filter(|a| !a.is_empty());
    (params, after)
}

impl NamedRequestNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let bad = |e| PnexFlowError::BadFlowsJson(format!("{NAME} : invalid config : {e}"));
        let common = Common::deserialize(&config.rest).map_err(bad)?;
        Ok(Box::new(NamedRequestNode {
            base: base_node,
            config: Config::deserialize(&config.rest).map_err(bad)?,
            backend: Backend::build(NAME, common, "/named-request")?
                .showing("named-request")
                .within(TIMEOUT)?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let m = msg_json(&msg).await;
        let (params, after) = values(&self.config, &m);
        let req = FlowNamedRequest {
            node: self.backend.node_with(run_of(&m)),
            params,
            after,
        };
        let who = format!("{NAME} [{}]", self.name());
        let out = match self
            .backend
            .ask::<FlowNamedResult, _>(self, &who, &req)
            .await
        {
            Ok(out) => out,
            Err(_) if self.config.on_error == OnError::Reject => return Ok(()),
            Err(answer) => {
                {
                    let mut m = msg.write().await;
                    m.set("payload".into(), Variant::Null);
                    m.set("error".into(), Variant::from(answer));
                }
                return self.fan_out_one(Envelope { port: 0, msg }, cancel).await;
            }
        };
        {
            let mut m = msg.write().await;
            // Every field is set each time: a value of the read before would lie.
            for (field, value) in [
                ("statusCode", json!(out.status)),
                ("affected", json!(out.affected)),
                ("truncated", json!(out.truncated)),
                ("next", json!(out.next)),
                ("error", Value::Null),
            ] {
                m.set(field.into(), Variant::from(value));
            }
        }
        if self.config.output == QueryOutput::Array {
            let rows = Variant::from(Value::Array(out.rows));
            msg.write().await.set("payload".into(), rows);
            return self.fan_out_one(Envelope { port: 0, msg }, cancel).await;
        }
        let last = out.rows.len().saturating_sub(1);
        for (i, row) in out.rows.into_iter().enumerate() {
            let one = msg.deep_clone(false).await;
            {
                let mut m = one.write().await;
                m.set("payload".into(), Variant::from(row));
                // One message goes on with the read, not each of them.
                if i != last {
                    m.set("truncated".into(), Variant::from(json!(false)));
                    m.set("next".into(), Variant::Null);
                }
            }
            self.fan_out_one(Envelope { port: 0, msg: one }, cancel.child_token())
                .await?;
        }
        Ok(())
    }
}

run_each!(NamedRequestNode);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_from_the_message_and_an_absent_one_is_left_out() {
        let config: Config = serde_json::from_value(json!({
            "params": {"id": "$msg.payload.id", "fixed": 3, "gone": "$msg.payload.nope",
                       "items": "$msg.payload.items"},
            "after": "$msg.next"
        }))
        .unwrap();
        let msg = json!({"payload": {"id": "a/b", "items": [1, {"x": 2}]}, "next": null});
        let (params, after) = values(&config, &msg);
        assert_eq!(
            Value::Object(params),
            json!({"id": "a/b", "fixed": 3, "items": [1, {"x": 2}]})
        );
        assert_eq!(after, None);
        let (_, after) = values(&config, &json!({"next": "x.y.z"}));
        assert_eq!(after.as_deref(), Some("x.y.z"));
    }
}
