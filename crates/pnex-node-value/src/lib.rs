//! `pnex-value` node — replaces `msg.payload` with a fixed JSON value.
//!
//! The node is a **transformer**, not an autonomous source: the trigger stays
//! upstream (inject). The config + structural check come from
//! `pnex_core` (single source of truth — what the editor flags is exactly
//! what fails at deploy).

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

/// Anti-stripping anchor: without a reference to the crate the linker may
/// drop the `inventory` submissions (same guard as the runtime binary calls).
pub fn registered() {}

#[derive(Debug, Deserialize)]
struct ValueNodeConfig {
    #[serde(flatten)]
    config: pnex_core::ValueConfig,
}

#[flow_node("pnex-value", red_name = "pnex-value")]
struct PnexValueNode {
    base: BaseFlowNodeState,
    config: ValueNodeConfig,
}

impl PnexValueNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let cfg = ValueNodeConfig::deserialize(&config.rest).map_err(|e| {
            PnexFlowError::BadFlowsJson(format!("pnex-value : invalid config : {e}"))
        })?;
        // Same rule as the save validation (pnex_core::ValueConfig::check):
        // a config the editor flags must fail loud at deploy, never silently
        // emit a null payload or an inverted range.
        if let Some((code, message)) = cfg.config.check() {
            return Err(
                PnexFlowError::BadFlowsJson(format!("pnex-value [{code}] : {message}")).into(),
            );
        }
        Ok(Box::new(PnexValueNode {
            base: base_node,
            config: cfg,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let json = self.config.config.value.clone();
        let payload: Variant = serde_json::from_value(json).map_err(|e| {
            PnexFlowError::InvalidOperation(format!("pnex-value : non-convertible payload : {e}"))
        })?;
        {
            let mut m = msg.write().await;
            m.set("payload".to_string(), payload);
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

#[async_trait]
impl FlowNodeBehavior for PnexValueNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let cancel = stop_token.child_token();
            with_uow(
                self.as_ref(),
                cancel.child_token(),
                |node: &PnexValueNode, msg: MsgHandle| async move {
                    match node.execute(msg.clone(), cancel.child_token()).await {
                        Ok(()) => Ok(()),
                        Err(e) => {
                            log::warn!("pnex-value [{}] : message rejected : {e}", node.name());
                            Err(e)
                        }
                    }
                },
            )
            .await;
        }
    }
}
