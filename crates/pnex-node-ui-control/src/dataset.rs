//! `pnex-dataset-trigger`: event source of one dataset (pipelines.md D578).
//!
//! The server keeps `dataset.committed` and `dataset.synced` (flow-engine.md D1294). This
//! node emits one message per event of its dataset. The message names the version, never
//! its rows: a flow reacts to a load, it does not carry it.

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
use pnex_core::pipelines::{DatasetEvent, DatasetTriggerConfig};

const NODE: &str = "pnex-dataset-trigger";

#[derive(Debug, Deserialize)]
struct NodeConfig {
    // No `serde(flatten)`: it breaks numbers under `arbitrary_precision`.
    #[serde(default)]
    dataset: String,
    #[serde(default)]
    on: String,
}

impl NodeConfig {
    fn trigger(&self) -> DatasetTriggerConfig {
        DatasetTriggerConfig {
            dataset: self.dataset.clone(),
            on: self.on.clone(),
        }
    }
}

#[flow_node("pnex-dataset-trigger", red_name = "pnex-dataset-trigger")]
struct DatasetTriggerNode {
    base: BaseFlowNodeState,
    source: DurableSource,
}

/// Message body of one event.
fn body_of(ev: &DatasetEvent) -> VariantObjectMap {
    let mut body = VariantObjectMap::new();
    body.insert(
        "payload".to_string(),
        Variant::from(serde_json::json!({
            "dataset_id": ev.dataset_id,
            "dataset": ev.dataset,
            "reference": ev.reference,
            "counts": ev.counts,
            "changed": ev.changed,
            "ts_ms": ev.ts_ms,
        })),
    );
    body.insert("topic".to_string(), Variant::from(ev.event.clone()));
    body
}

impl DatasetTriggerNode {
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
        Ok(Box::new(DatasetTriggerNode {
            base: base_node,
            source: DurableSource::from_config(NODE, config)?,
        }))
    }
}

#[async_trait]
impl FlowNodeBehavior for DatasetTriggerNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        self.source
            .run(self.as_ref(), &stop_token, |v| {
                DatasetEvent::deserialize(v).ok().map(|ev| body_of(&ev))
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_carries_the_version_and_the_event_as_topic() {
        let ev = DatasetEvent {
            event: pnex_core::pipelines::DATASET_COMMITTED.into(),
            dataset_id: "d1".into(),
            dataset: "clean".into(),
            reference: "t1".into(),
            counts: serde_json::json!({ "rows": 3 }),
            changed: vec![],
            ts_ms: 5,
        };
        let body = body_of(&ev);
        let payload = serde_json::to_value(&body["payload"]).unwrap();
        assert_eq!(payload["dataset"], "clean");
        assert_eq!(payload["counts"]["rows"], 3);
        assert_eq!(
            serde_json::to_value(&body["topic"]).unwrap(),
            "dataset.committed"
        );
    }

    #[test]
    fn config_reads_the_projection() {
        let raw = serde_json::json!({
            "type": "pnex-dataset-trigger",
            "dataset": "clean",
            "on": "synced",
        });
        let cfg = NodeConfig::deserialize(&raw).unwrap();
        assert!(cfg.trigger().check_deployable().is_none());
    }
}
