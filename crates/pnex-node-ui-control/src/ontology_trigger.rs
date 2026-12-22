//! `pnex-ontology-trigger`: event source of one object type
//! (operational-platform.md D998, pipelines.md D999).
//!
//! The server keeps the object, link and decided-proposal events (flow-engine.md D1294).
//! This node emits one message per event it matches. The message names the object, never
//! its values: the flow reads them back.

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::context::*;
use pnex_flow_core::runtime::flow::*;
use pnex_flow_core::runtime::model::json::*;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;

use crate::durable::DurableSource;
use pnex_core::ontology::trigger::{OntologyEvent, OntologyTriggerConfig};

const NODE: &str = "pnex-ontology-trigger";

#[derive(Debug, Deserialize)]
struct NodeConfig {
    // No `serde(flatten)`: it breaks numbers under `arbitrary_precision`.
    #[serde(default)]
    object_type: String,
    #[serde(default)]
    on: Vec<String>,
    #[serde(default)]
    properties: Vec<String>,
    #[serde(default)]
    states: Vec<String>,
    #[serde(default)]
    include_pipelines: bool,
    #[serde(default)]
    link_types: Vec<String>,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    skip_own: bool,
}

impl NodeConfig {
    fn trigger(&self) -> OntologyTriggerConfig {
        OntologyTriggerConfig {
            object_type: self.object_type.clone(),
            on: self.on.clone(),
            properties: self.properties.clone(),
            states: self.states.clone(),
            include_pipelines: self.include_pipelines,
            link_types: self.link_types.clone(),
            origin: self.origin.clone(),
            skip_own: self.skip_own,
        }
    }
}

#[flow_node("pnex-ontology-trigger", red_name = "pnex-ontology-trigger")]
struct OntologyTriggerNode {
    base: BaseFlowNodeState,
    source: DurableSource,
}

/// Message body of one event.
fn body_of(ev: &OntologyEvent) -> VariantObjectMap {
    let mut body = VariantObjectMap::new();
    body.insert(
        "payload".to_string(),
        Variant::from(serde_json::to_value(ev).unwrap_or_default()),
    );
    body.insert("topic".to_string(), Variant::from(ev.event.clone()));
    body
}

impl OntologyTriggerNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let cfg = NodeConfig::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{NODE} : invalid config : {e}")))?;
        if let Some((code, message)) = cfg.trigger().check_deployable() {
            return Err(PnexFlowError::BadFlowsJson(format!("{NODE} [{code}] : {message}")).into());
        }
        Ok(Box::new(OntologyTriggerNode {
            base: base_node,
            source: DurableSource::from_config(NODE, config)?,
        }))
    }
}

#[async_trait]
impl FlowNodeBehavior for OntologyTriggerNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        self.source
            .run(self.as_ref(), &stop_token, |v| {
                OntologyEvent::deserialize(v).ok().map(|ev| body_of(&ev))
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_carries_the_event_and_its_kind_as_topic() {
        let ev = OntologyEvent {
            event: "object".into(),
            action: "object.update".into(),
            object_id: "o1".into(),
            object_type: "person".into(),
            changed: vec!["city".into()],
            entered: Default::default(),
            implements: Default::default(),
            link_type: String::new(),
            other_id: String::new(),
            origin: String::new(),
            proposal_id: String::new(),
            source_ref: "manual:1".into(),
            ts_ms: 5,
        };
        let body = body_of(&ev);
        let payload = serde_json::to_value(&body["payload"]).unwrap();
        assert_eq!(payload["object_id"], "o1");
        assert_eq!(payload["changed"][0], "city");
        assert_eq!(serde_json::to_value(&body["topic"]).unwrap(), "object");
    }

    #[test]
    fn config_reads_the_projection() {
        let raw = serde_json::json!({
            "type": "pnex-ontology-trigger",
            "object_type": "person",
            "on": ["object", "proposal"],
            "skip_own": true,
        });
        let cfg = NodeConfig::deserialize(&raw).unwrap();
        assert!(cfg.trigger().check_deployable().is_none());
    }
}
