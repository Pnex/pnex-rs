//! `pnex-table-consumer`: the rows written to one Table, page by page (pipelines.md D1241).
//!
//! The server keeps the cursor and reads the files. This node holds one page at a time: it
//! asks for the next one when every copy of the message is done.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::context::*;
use pnex_flow_core::runtime::debug_channel::DebugMessage;
use pnex_flow_core::runtime::flow::*;
use pnex_flow_core::runtime::model::json::*;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;

use crate::durable::DurableSource;
use pnex_core::flow_events::{TablePage, TablePageReply, TablePageRequest};
use pnex_core::pipelines::TableConsumerConfig;
use pnex_core::vision::{NodeStatus, NodeStatusLevel, NODE_STATUS_FORMAT};

const NODE: &str = "pnex-table-consumer";
/// Between two questions when nothing waits, and between two statuses: the server drops a
/// status after 60 s.
const POLL: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
struct NodeConfig {
    // No `serde(flatten)`: it breaks numbers under `arbitrary_precision`.
    #[serde(default)]
    dataset: String,
    #[serde(default)]
    from: String,
    #[serde(default)]
    pnex_node_id: String,
}

#[flow_node("pnex-table-consumer", red_name = "pnex-table-consumer")]
struct TableConsumerNode {
    base: BaseFlowNodeState,
    canvas_id: String,
    source: DurableSource,
}

fn body_of(page: TablePage) -> VariantObjectMap {
    let mut body = VariantObjectMap::new();
    body.insert(
        "payload".to_string(),
        Variant::from(serde_json::Value::from(page.rows)),
    );
    body.insert("topic".to_string(), Variant::from(page.topic));
    body
}

/// What the canvas shows after an answer of the server.
fn status_of(answer: &std::result::Result<TablePageReply, String>) -> NodeStatus {
    match answer {
        Ok(TablePageReply {
            error: Some(code), ..
        }) => NodeStatus::new(NodeStatusLevel::Error, code),
        Ok(reply) => {
            NodeStatus::new(NodeStatusLevel::Ok, "table-reading").stat("behind", reply.behind)
        }
        Err(e) => NodeStatus::new(NodeStatusLevel::Error, "table-unreachable").detail(e),
    }
}

impl TableConsumerNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let cfg = NodeConfig::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{NODE} : invalid config : {e}")))?;
        let table = TableConsumerConfig {
            dataset: cfg.dataset,
            from: cfg.from,
        };
        if let Some((code, message)) = table.check_deployable() {
            return Err(PnexFlowError::BadFlowsJson(format!("{NODE} [{code}] : {message}")).into());
        }
        Ok(Box::new(TableConsumerNode {
            base: base_node,
            canvas_id: cfg.pnex_node_id,
            source: DurableSource::from_config(NODE, config)?,
        }))
    }

    fn publish(&self, status: &NodeStatus) {
        let Some(engine) = self.engine() else {
            return;
        };
        let name = self.name();
        engine.debug_channel().send(DebugMessage {
            id: self.canvas_id.clone(),
            name: (!name.is_empty()).then(|| name.to_string()),
            msg: serde_json::to_value(status).unwrap_or_default(),
            property: Some("payload".into()),
            format: Some(NODE_STATUS_FORMAT.into()),
            path: self
                .flow()
                .map(|f| f.get_path())
                .unwrap_or_else(|| "global".to_string()),
            topic: None,
            timestamp: Some(chrono::Utc::now().timestamp_millis()),
            msgid: None,
        });
    }

    /// Sends a page in the flow and waits until it is finished. `false`: the node stops.
    async fn hand_out(
        &self,
        page: TablePage,
        status: &NodeStatus,
        stop: &CancellationToken,
    ) -> bool {
        let done = Arc::new(Notify::new());
        let token = {
            let (done, stop) = (done.clone(), stop.clone());
            // A node that stops drops its messages without finishing them.
            Delivery::new(move || {
                if !stop.is_cancelled() {
                    done.notify_one();
                }
            })
        };
        let msg = MsgHandle::with_properties(body_of(page));
        msg.write().await.set_delivery(token);
        let sent = self.fan_out_one(Envelope { port: 0, msg }, stop.child_token());
        if let Err(e) = sent.await {
            log::warn!("{NODE} [{}] : fan-out failed: {e}", self.name());
        }
        loop {
            tokio::select! {
                _ = stop.cancelled() => return false,
                _ = done.notified() => return true,
                _ = tokio::time::sleep(POLL) => self.publish(status),
            }
        }
    }
}

#[async_trait]
impl FlowNodeBehavior for TableConsumerNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        let mut ask = TablePageRequest {
            node: self.source.node().clone(),
            finished: None,
            start: true,
            last: false,
        };
        while !stop.is_cancelled() {
            let answer = tokio::select! {
                _ = stop.cancelled() => break,
                a = self.source.post::<TablePageReply>("table-page", &ask) => a,
            };
            let status = status_of(&answer);
            self.publish(&status);
            match answer {
                Ok(reply) => {
                    ask.start = false;
                    ask.finished = None;
                    if let Some(page) = reply.page {
                        let id = page.id;
                        if self.hand_out(page, &status, &stop).await {
                            ask.finished = Some(id);
                        }
                        continue;
                    }
                }
                Err(e) => log::warn!("{NODE} [{}] : {e}", self.name()),
            }
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(POLL) => {}
            }
        }
        if ask.finished.is_some() {
            ask.last = true;
            self.source.last_word("table-page", &ask).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_is_an_array_of_rows_under_its_topic() {
        let body = body_of(TablePage {
            id: 1,
            topic: "table.rows".into(),
            rows: vec![json!({ "host": "a", "n": 3 })],
        });
        let payload = serde_json::to_value(&body["payload"]).unwrap();
        assert_eq!(payload, json!([{ "host": "a", "n": 3 }]));
        assert_eq!(serde_json::to_value(&body["topic"]).unwrap(), "table.rows");
    }

    #[test]
    fn the_status_shows_the_lag_or_why_it_stopped() {
        let reading = status_of(&Ok(TablePageReply {
            behind: 4,
            ..Default::default()
        }));
        assert_eq!(reading.stats["behind"], 4);
        let stopped = status_of(&Ok(TablePageReply {
            error: Some("table-cursor-purged".into()),
            ..Default::default()
        }));
        assert_eq!(
            (stopped.level, stopped.code.as_str()),
            (NodeStatusLevel::Error, "table-cursor-purged")
        );
    }
}
