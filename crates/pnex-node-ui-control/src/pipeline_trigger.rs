//! `pnex-pipeline-trigger`: event source of one pipeline (pipelines.md D1082).
//!
//! The server publishes `pipeline.run_finished`, `pipeline.partition_completed`
//! and `pipeline.caught_up` on `pnex:pl:v1:{org}`. This node subscribes to the org
//! channel and emits one message per event of its pipeline. No replay: a frame
//! missed while the flow is stopped is gone.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::context::*;
use pnex_flow_core::runtime::flow::*;
use pnex_flow_core::runtime::model::json::*;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;

use pnex_core::pipelines::{pipeline_channel, PipelineEvent, PipelineTriggerConfig};

const NODE: &str = "pnex-pipeline-trigger";
const BACKOFF_MAX_SECS: u64 = 30;

#[derive(Debug, Deserialize)]
struct NodeConfig {
    // No `serde(flatten)`: it breaks numbers under `arbitrary_precision`.
    #[serde(default)]
    pipeline: String,
    #[serde(default)]
    on: String,
    /// Stamped by the deploy projection.
    #[serde(default)]
    pnex_org_id: i64,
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
    config: NodeConfig,
    trigger: PipelineTriggerConfig,
    client: redis::Client,
}

/// Message body of one event.
fn body_of(ev: &PipelineEvent) -> BTreeMap<String, Variant> {
    let mut payload = match &ev.payload {
        serde_json::Value::Object(m) => m.clone(),
        _ => serde_json::Map::new(),
    };
    payload.insert("pipeline".into(), ev.pipeline.clone().into());
    payload.insert("ts_ms".into(), ev.ts_ms.into());
    let mut body = BTreeMap::new();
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
        if cfg.pnex_org_id <= 0 {
            return Err(PnexFlowError::BadFlowsJson(format!(
                "{NODE} : pnex_org_id missing from the artifact (redeploy the flow)"
            ))
            .into());
        }
        let url = std::env::var("VALKEY_URL")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| {
                PnexFlowError::InvalidOperation(format!(
                    "{NODE} : VALKEY_URL is not set in the runtime environment"
                ))
            })?;
        let client = redis::Client::open(url.as_str()).map_err(|e| {
            PnexFlowError::InvalidOperation(format!("{NODE} : invalid VALKEY_URL: {e}"))
        })?;
        Ok(Box::new(PipelineTriggerNode {
            base: base_node,
            trigger: cfg.trigger(),
            config: cfg,
            client,
        }))
    }

    /// One subscription session: returns when the connection drops (the caller
    /// reconnects) or the node stops.
    async fn session(&self, stop: &CancellationToken) -> std::result::Result<(), String> {
        let channel = pipeline_channel(self.config.pnex_org_id);
        let mut pubsub = self
            .client
            .get_async_pubsub()
            .await
            .map_err(|e| format!("valkey connect failed: {e}"))?;
        pubsub
            .subscribe(&channel)
            .await
            .map_err(|e| format!("valkey subscribe failed: {e}"))?;
        log::info!("{NODE} [{}] : subscribed to {channel}", self.name());
        let mut stream = pubsub.on_message();
        loop {
            let msg = tokio::select! {
                _ = stop.cancelled() => return Ok(()),
                m = stream.next() => match m {
                    Some(m) => m,
                    None => return Err("valkey subscription closed".into()),
                },
            };
            let Ok(raw) = msg.get_payload::<String>() else {
                continue;
            };
            let Ok(ev) = serde_json::from_str::<PipelineEvent>(&raw) else {
                continue;
            };
            if !self.trigger.matches(&ev) {
                continue;
            }
            let envelope = Envelope {
                port: 0,
                msg: MsgHandle::with_properties(body_of(&ev)),
            };
            if let Err(e) = self.fan_out_one(envelope, stop.child_token()).await {
                log::warn!("{NODE} [{}] : fan-out failed: {e}", self.name());
            }
        }
    }
}

#[async_trait]
impl FlowNodeBehavior for PipelineTriggerNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        let mut backoff = 1u64;
        while !stop_token.is_cancelled() {
            match self.session(&stop_token).await {
                Ok(()) => break,
                Err(e) => {
                    log::warn!("{NODE} [{}] : {e} — retry in {backoff} s", self.name());
                    tokio::select! {
                        _ = stop_token.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                    }
                    backoff = (backoff * 2).min(BACKOFF_MAX_SECS);
                }
            }
        }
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
            "pnex_org_id": 3,
        });
        let cfg = NodeConfig::deserialize(&raw).unwrap();
        assert_eq!(cfg.pnex_org_id, 3);
        assert!(cfg.trigger().check_deployable().is_none());
    }
}
