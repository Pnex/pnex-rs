//! Source of the durable flow events (flow-engine.md §3.12, D1294), shared by the trigger
//! nodes. The server keeps the events and the cursor of the node. This loop reads after
//! the cursor, emits each event with a delivery token, and acknowledges once every copy
//! of its message is done. Valkey only says that something waits: a lost wake-up costs
//! 30 s, never an event.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::model::json::RedFlowNodeConfig;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};

use pnex_core::flow::FLOW_TOKEN_HEADER;
use pnex_core::flow_events::{
    wake_channel, FlowEvent, FlowEventsAck, FlowEventsReply, FlowEventsRequest, IN_FLIGHT_MAX,
};
use pnex_core::ontology::flow::FlowNodeRef;

const POLL: Duration = Duration::from_secs(30);
const BACKOFF_MAX_SECS: u64 = 30;
/// Last acknowledgement of a node that stops, under the close timeout of the engine.
const LAST_ACK: Duration = Duration::from_secs(2);

/// Stamped by the deploy projection.
#[derive(Debug, Deserialize)]
struct Stamp {
    #[serde(default)]
    pnex_node_id: String,
    #[serde(default)]
    pnex_flow_id: i64,
    #[serde(default)]
    pnex_version: i64,
    #[serde(default)]
    pnex_org_id: i64,
}

pub(crate) struct DurableSource {
    kind: &'static str,
    node: FlowNodeRef,
    http: reqwest::Client,
    base: String,
    token: String,
    valkey: redis::Client,
}

/// The events handed to the flow and not finished yet.
#[derive(Default)]
struct InFlight {
    positions: Mutex<BTreeSet<i64>>,
    finished: Notify,
}

impl InFlight {
    /// Every event up to here is finished, when the node read up to `read`.
    fn done_up_to(&self, read: i64) -> i64 {
        let positions = self.positions.lock().expect("in flight");
        positions.first().map_or(read, |p| p - 1)
    }

    fn room(&self) -> usize {
        IN_FLIGHT_MAX.saturating_sub(self.positions.lock().expect("in flight").len())
    }

    /// The token of the message of `position`. A node that stops drops its messages
    /// without finishing them: they come back at the next start.
    fn start(self: &Arc<Self>, position: i64, stop: CancellationToken) -> Delivery {
        self.positions.lock().expect("in flight").insert(position);
        let all = self.clone();
        Delivery::new(move || {
            if !stop.is_cancelled() {
                all.positions.lock().expect("in flight").remove(&position);
                all.finished.notify_one();
            }
        })
    }
}

impl DurableSource {
    pub(crate) fn from_config(kind: &'static str, config: &RedFlowNodeConfig) -> Result<Self> {
        let s = Stamp::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{kind} : invalid config : {e}")))?;
        if s.pnex_org_id <= 0 || s.pnex_flow_id <= 0 {
            return Err(PnexFlowError::BadFlowsJson(format!(
                "{kind} : pnex_org_id / pnex_flow_id missing from the artifact (redeploy the flow)"
            ))
            .into());
        }
        let env = |k: &str| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| {
                    PnexFlowError::InvalidOperation(format!(
                        "{kind} : {k} is not set in the runtime environment"
                    ))
                })
        };
        let invalid = |e: String| PnexFlowError::InvalidOperation(format!("{kind} : {e}"));
        Ok(Self {
            kind,
            node: FlowNodeRef {
                org_id: s.pnex_org_id,
                flow_id: s.pnex_flow_id,
                version: s.pnex_version,
                node_id: s.pnex_node_id,
                run_id: None,
                trial_id: None,
            },
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(|e| invalid(format!("http client: {e}")))?,
            base: env("PNEX_FLOW_EVENTS_URL")?
                .trim_end_matches('/')
                .to_string(),
            token: env("PNEX_FLOW_WRITE_TOKEN")?,
            valkey: redis::Client::open(env("VALKEY_URL")?)
                .map_err(|e| invalid(format!("invalid VALKEY_URL: {e}")))?,
        })
    }

    pub(crate) fn node(&self) -> &FlowNodeRef {
        &self.node
    }

    /// What a node that stops still says, under the close timeout of the engine.
    pub(crate) async fn last_word(&self, path: &str, body: &impl Serialize) {
        let sent = self.post::<serde_json::Value>(path, body);
        let _ = tokio::time::timeout(LAST_ACK, sent).await;
    }

    pub(crate) async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> std::result::Result<T, String> {
        let res = self
            .http
            .post(format!("{}/{path}", self.base))
            .header(FLOW_TOKEN_HEADER, &self.token)
            .header(
                pnex_core::FLOW_WORKER_HEADER,
                pnex_core::flow_worker_fence().unwrap_or_default(),
            )
            .json(body)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("events {path} refused: {e}"))?;
        res.json()
            .await
            .map_err(|e| format!("events {path}: unreadable answer: {e}"))
    }

    async fn ack(&self, up_to: i64) -> std::result::Result<(), String> {
        let req = FlowEventsAck {
            node: self.node.clone(),
            up_to,
        };
        self.post::<serde_json::Value>("ack", &req).await.map(drop)
    }

    /// Turns each wake-up of the org into a notice, and reconnects on its own.
    async fn listen(valkey: redis::Client, org_id: i64, wake: Arc<Notify>) {
        let mut backoff = 1u64;
        loop {
            if let Ok(mut pubsub) = valkey.get_async_pubsub().await {
                if pubsub.subscribe(wake_channel(org_id)).await.is_ok() {
                    backoff = 1;
                    // Something may have come while nobody listened.
                    wake.notify_one();
                    let mut frames = pubsub.on_message();
                    while frames.next().await.is_some() {
                        wake.notify_one();
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(BACKOFF_MAX_SECS);
        }
    }

    /// Emits the events of the node until it stops. `body_of` makes the message of one
    /// event; an event it cannot read is finished at once.
    pub(crate) async fn run<N: FlowNodeBehavior>(
        &self,
        node: &N,
        stop: &CancellationToken,
        body_of: impl Fn(&serde_json::Value) -> Option<VariantObjectMap>,
    ) {
        let wake = Arc::new(Notify::new());
        let listener = tokio::spawn(Self::listen(
            self.valkey.clone(),
            self.node.org_id,
            wake.clone(),
        ));
        let in_flight = Arc::new(InFlight::default());
        // Position read so far; `None` until the server gave the cursor.
        let mut read: Option<i64> = None;
        let mut acked = 0i64;
        let mut backoff = 1u64;
        while !stop.is_cancelled() {
            let step = async {
                if let Some(read) = read {
                    let done = in_flight.done_up_to(read);
                    if done > acked {
                        self.ack(done).await?;
                        acked = done;
                    }
                }
                let limit = in_flight.room();
                if limit == 0 {
                    return Ok(None);
                }
                let req = FlowEventsRequest {
                    node: self.node.clone(),
                    after: read,
                    limit,
                };
                self.post::<FlowEventsReply>("read", &req).await.map(Some)
            };
            let step = tokio::select! {
                _ = stop.cancelled() => break,
                s = step => s,
            };
            let mut again = false;
            match step {
                Ok(Some(reply)) => {
                    backoff = 1;
                    if let Some(position) = reply.skipped {
                        node.publish_node_log(
                            "ERROR",
                            format!("event {position} skipped: the runtime stopped too many times before its end"),
                        );
                    }
                    again = reply.more && read != Some(reply.next);
                    for FlowEvent { position, payload } in reply.events {
                        let Some(body) = body_of(&payload) else {
                            log::warn!(
                                "{} [{}] : unreadable event {position}",
                                self.kind,
                                node.name()
                            );
                            continue;
                        };
                        let msg = MsgHandle::with_properties(body);
                        msg.write()
                            .await
                            .set_delivery(in_flight.start(position, stop.clone()));
                        let sent = node.fan_out_one(Envelope { port: 0, msg }, stop.child_token());
                        if let Err(e) = sent.await {
                            log::warn!("{} [{}] : fan-out failed: {e}", self.kind, node.name());
                        }
                    }
                    read = Some(reply.next);
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!(
                        "{} [{}] : {e} — retry in {backoff} s",
                        self.kind,
                        node.name()
                    );
                    tokio::select! {
                        _ = stop.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                    }
                    backoff = (backoff * 2).min(BACKOFF_MAX_SECS);
                    continue;
                }
            }
            if again {
                continue;
            }
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = wake.notified() => {}
                _ = in_flight.finished.notified() => {}
                _ = tokio::time::sleep(POLL) => {}
            }
        }
        listener.abort();
        if let Some(done) = read.map(|r| in_flight.done_up_to(r)).filter(|d| *d > acked) {
            let _ = tokio::time::timeout(LAST_ACK, self.ack(done)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_waits_for_the_oldest_unfinished_event() {
        let all = Arc::new(InFlight::default());
        let stop = CancellationToken::new();
        let (a, b) = (all.start(4, stop.clone()), all.start(9, stop.clone()));
        assert_eq!(all.done_up_to(12), 3);
        drop(b);
        assert_eq!(all.done_up_to(12), 3);
        drop(a);
        assert_eq!(all.done_up_to(12), 12);
        // A stop drops the waiting messages: none of them is finished.
        let c = all.start(15, stop.clone());
        stop.cancel();
        drop(c);
        assert_eq!(all.done_up_to(20), 14);
    }
}
