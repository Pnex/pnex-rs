//! `pnex-agent-run-finished` — event source of the ended agent runs (agents.md
//! D713).
//!
//! The server keeps the summary of each ended run (flow-engine.md D1294). This node emits
//! one message per ended run matching its filter (`payload` = `msg.run` = summary,
//! `msg.chain_id`, `topic` = job state).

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
use pnex_core::agent_chains::{AgentRunFinishedConfig, AgentRunFinishedEvent};

const NODE: &str = "pnex-agent-run-finished";

#[derive(Debug, Deserialize)]
struct NodeConfig {
    // No `serde(flatten)`: it breaks numbers under `arbitrary_precision`.
    #[serde(default)]
    agent_id: String,
    #[serde(default)]
    chained_only: bool,
    #[serde(default)]
    recipe_id: String,
    #[serde(default)]
    outcome: String,
}

#[flow_node("pnex-agent-run-finished", red_name = "pnex-agent-run-finished")]
struct AgentRunFinishedNode {
    base: BaseFlowNodeState,
    source: DurableSource,
}

impl NodeConfig {
    fn trigger(&self) -> AgentRunFinishedConfig {
        AgentRunFinishedConfig {
            agent_id: self.agent_id.clone(),
            chained_only: self.chained_only,
            recipe_id: self.recipe_id.clone(),
            outcome: self.outcome.clone(),
        }
    }
}

/// Message body of one ended run.
fn body_of(ev: &AgentRunFinishedEvent) -> VariantObjectMap {
    let run = serde_json::to_value(ev).unwrap_or_default();
    let mut body = VariantObjectMap::new();
    body.insert("payload".to_string(), Variant::from(run.clone()));
    body.insert("run".to_string(), Variant::from(run));
    body.insert("topic".to_string(), Variant::from(ev.state.clone()));
    if let Some(chain) = &ev.chain_id {
        body.insert("chain_id".to_string(), Variant::from(chain.clone()));
    }
    // The end of a run an exposed flow started: a message of that run (D1419).
    if let Some(run) = &ev.flow_run_id {
        body.insert("run_id".to_string(), Variant::from(run.clone()));
    }
    body
}

impl AgentRunFinishedNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let cfg = NodeConfig::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{NODE} : invalid config : {e}")))?;
        if let Some((code, message)) = cfg.trigger().check() {
            return Err(PnexFlowError::BadFlowsJson(format!("{NODE} [{code}] : {message}")).into());
        }
        Ok(Box::new(AgentRunFinishedNode {
            base: base_node,
            source: DurableSource::from_config(NODE, config)?,
        }))
    }
}

#[async_trait]
impl FlowNodeBehavior for AgentRunFinishedNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        self.source
            .run(self.as_ref(), &stop_token, |v| {
                AgentRunFinishedEvent::deserialize(v)
                    .ok()
                    .map(|ev| body_of(&ev))
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_carries_the_run_and_its_chain() {
        let ev = AgentRunFinishedEvent {
            flow_id: None,
            flow_run_id: None,
            run_id: "r1".into(),
            agent_id: Some("a1".into()),
            chain_id: Some("c1".into()),
            subject: None,
            state: "succeeded".into(),
            outcome: Some("succeeded".into()),
            exit_code: Some(0),
            error: None,
            llm_calls: 2,
            outputs: std::collections::BTreeMap::from([("patch".into(), "art1".into())]),
            recipe_id: None,
            extracts: std::collections::BTreeMap::new(),
            texts: std::collections::BTreeMap::from([(
                "questions".into(),
                "Which status code?".into(),
            )]),
            merge_requests: Vec::new(),
            ts_ms: 1,
        };
        let body = body_of(&ev);
        let run = serde_json::to_value(&body["run"]).unwrap();
        assert_eq!(run["outputs"]["patch"], "art1");
        assert_eq!(run["texts"]["questions"], "Which status code?");
        assert_eq!(serde_json::to_value(&body["chain_id"]).unwrap(), "c1");
        assert_eq!(serde_json::to_value(&body["topic"]).unwrap(), "succeeded");
        assert!(!body.contains_key("run_id"));
        let exposed = AgentRunFinishedEvent {
            flow_id: Some(2),
            flow_run_id: Some("f1".into()),
            ..ev
        };
        assert_eq!(
            serde_json::to_value(&body_of(&exposed)["run_id"]).unwrap(),
            "f1"
        );
    }
}
