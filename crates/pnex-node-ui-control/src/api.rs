//! `pnex-api-in` and `pnex-api-out` (business-automation.md D1417): an exposed flow.
//!
//! The backend keeps each call as a run and hands it to `api_in` as a durable event
//! (flow-engine.md D1294): the message carries the mapped values and `msg.run_id`. A run
//! that waited for a person comes back the same way, with `msg.decision`.
//! `api_out` sends the answer of the run of its message.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::context::*;
use pnex_flow_core::runtime::flow::*;
use pnex_flow_core::runtime::model::json::*;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;

use pnex_core::flow_api::{ApiCallEvent, ApiOutConfig, FlowApiOut};

use crate::durable::DurableSource;
use crate::ontology::{msg_json, run_each, run_of, Backend, Common};

const IN: &str = "pnex-api-in";
const OUT: &str = "pnex-api-out";

#[flow_node("pnex-api-in", red_name = "pnex-api-in")]
struct ApiInNode {
    base: BaseFlowNodeState,
    source: DurableSource,
}

/// Message body of one call.
fn body_of(ev: &ApiCallEvent) -> VariantObjectMap {
    let mut body = VariantObjectMap::new();
    body.insert(
        "payload".to_string(),
        Variant::from(Value::Object(ev.input.clone())),
    );
    body.insert("run_id".to_string(), Variant::from(ev.run_id.clone()));
    body.insert("topic".to_string(), Variant::from("api"));
    if let Some(d) = &ev.decision {
        body.insert("decision".to_string(), Variant::from(d.clone()));
    }
    body
}

impl ApiInNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        Ok(Box::new(ApiInNode {
            base: base_node,
            source: DurableSource::from_config(IN, config)?,
        }))
    }
}

#[async_trait]
impl FlowNodeBehavior for ApiInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        self.source
            .run(self.as_ref(), &stop_token, |v| {
                ApiCallEvent::deserialize(v).ok().map(|ev| body_of(&ev))
            })
            .await;
    }
}

#[flow_node("pnex-api-out", red_name = "pnex-api-out")]
struct ApiOutNode {
    base: BaseFlowNodeState,
    config: ApiOutConfig,
    backend: Backend,
}

impl ApiOutNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let bad = |e| PnexFlowError::BadFlowsJson(format!("{OUT} : invalid config : {e}"));
        let common = Common::deserialize(&config.rest).map_err(bad)?;
        Ok(Box::new(ApiOutNode {
            base: base_node,
            config: ApiOutConfig::deserialize(&config.rest).map_err(bad)?,
            backend: Backend::build(OUT, common, "/api-out")?
                .showing("api-out")
                .within(Duration::from_secs(20))?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let m = msg_json(&msg).await;
        let req = FlowApiOut {
            node: self.backend.node_with(run_of(&m)),
            body: self.config.answer(&m),
        };
        let who = format!("{OUT} [{}]", self.name());
        // A refusal is shown as the node status; the message goes on either way.
        let _ = self.backend.ask::<Value, _>(self, &who, &req).await;
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

run_each!(ApiOutNode);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_gives_its_values_and_its_run() {
        let ev = ApiCallEvent {
            run_id: "r1".into(),
            flow_id: 2,
            node_id: "in".into(),
            input: serde_json::json!({"customer_id": "c1"})
                .as_object()
                .cloned()
                .unwrap(),
            decision: None,
        };
        let body = body_of(&ev);
        let payload = serde_json::to_value(&body["payload"]).unwrap();
        assert_eq!(payload["customer_id"], "c1");
        assert_eq!(serde_json::to_value(&body["run_id"]).unwrap(), "r1");
        assert!(!body.contains_key("decision"));
        let back = ApiCallEvent {
            decision: Some(serde_json::json!({"status": "accepted"})),
            ..ev
        };
        let decision = serde_json::to_value(&body_of(&back)["decision"]).unwrap();
        assert_eq!(decision["status"], "accepted");
    }
}
