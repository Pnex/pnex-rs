//! `pnex-pipeline-trigger`: event source of one pipeline (pipeline-observation.md D1082).
//!
//! The server keeps `pipeline.run_finished`, `pipeline.partition_completed` and
//! `pipeline.caught_up` (flow-engine.md D1294). This node emits one message per event of
//! its pipeline.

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
use pnex_core::pipelines::{PipelineEvent, PipelineTriggerConfig};

const NODE: &str = "pnex-pipeline-trigger";

#[derive(Debug, Deserialize)]
struct NodeConfig {
    // No `serde(flatten)`: it breaks numbers under `arbitrary_precision`.
    #[serde(default)]
    pipeline: String,
    #[serde(default)]
    on: String,
}

impl NodeConfig {
    fn trigger(&self) -> PipelineTriggerConfig {
        PipelineTriggerConfig {
            pipeline: self.pipeline.clone(),
            on: self.on.clone(),
        }
    }
}

#[flow_node("pnex-pipeline-trigger", red_name = "pnex-pipeline-trigger")]
struct PipelineTriggerNode {
    base: BaseFlowNodeState,
    source: DurableSource,
}

/// Message body of one event.
fn body_of(ev: &PipelineEvent) -> VariantObjectMap {
    let mut payload = match &ev.payload {
        serde_json::Value::Object(m) => m.clone(),
        _ => serde_json::Map::new(),
    };
    payload.insert("pipeline".into(), ev.pipeline.clone().into());
    payload.insert("ts_ms".into(), ev.ts_ms.into());
    let mut body = VariantObjectMap::new();
    body.insert(
        "payload".to_string(),
        Variant::from(serde_json::Value::Object(payload)),
    );
    body.insert("topic".to_string(), Variant::from(ev.event.clone()));
    body
}

impl PipelineTriggerNode {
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
        Ok(Box::new(PipelineTriggerNode {
            base: base_node,
            source: DurableSource::from_config(NODE, config)?,
        }))
    }
}

#[async_trait]
impl FlowNodeBehavior for PipelineTriggerNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        self.source
            .run(self.as_ref(), &stop_token, |v| {
                PipelineEvent::deserialize(v).ok().map(|ev| body_of(&ev))
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_carries_the_event_as_topic_and_names_the_pipeline() {
        let ev = PipelineEvent {
            event: pnex_core::pipelines::PIPELINE_CAUGHT_UP.into(),
            pipeline: "markets/histdata_m1".into(),
            payload: serde_json::json!({ "rows": 3 }),
            ts_ms: 5,
        };
        let body = body_of(&ev);
        let payload = serde_json::to_value(&body["payload"]).unwrap();
        assert_eq!(payload["pipeline"], "markets/histdata_m1");
        assert_eq!(payload["rows"], 3);
        assert_eq!(
            serde_json::to_value(&body["topic"]).unwrap(),
            "pipeline.caught_up"
        );
    }

    #[test]
    fn config_reads_the_projection() {
        let raw = serde_json::json!({
            "type": "pnex-pipeline-trigger",
            "pipeline": "markets/histdata_m1",
            "on": "run_finished",
        });
        let cfg = NodeConfig::deserialize(&raw).unwrap();
        assert!(cfg.trigger().check_deployable().is_none());
    }
}
