//! Ontology nodes (partners.md D312): `pnex-ontology-query`,
//! `pnex-object-upsert`, `pnex-link-upsert`, `pnex-check-record`. The runtime has no database
//! access: each node calls `/internal/flow/ontology/{query,upsert,link}`
//! naming itself (org, flow, version, node); the backend reads the node
//! config from the deployed version and writes through the ontology
//! services (same rules as the UI). A refused call drops the message and
//! turns the node status to error with the server's answer, back to ok at
//! the next accepted call.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::context::*;
use pnex_flow_core::runtime::debug_channel::DebugMessage;
use pnex_flow_core::runtime::flow::*;
use pnex_flow_core::runtime::model::json::*;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;

use pnex_core::ontology::api::PropertyFilter;
use pnex_core::ontology::check::{CheckRecordAck, CheckRecordRequest, CheckRun};
use pnex_core::ontology::flow::{
    resolve_value, DetectionMeasures, FlowDetectionAck, FlowDetectionRequest, FlowLinkRequest,
    FlowMatchRequest, FlowNodeRef, FlowOutboxRequest, FlowQueryReply, FlowQueryRequest,
    FlowUpsertAck, FlowUpsertRequest, QueryOutput,
};
use pnex_core::vision::{NodeStatus, NodeStatusLevel, NODE_STATUS_FORMAT};

use pnex_core::flow::FLOW_TOKEN_HEADER;

/// Fields every ontology node carries in the artifact. Explicit fields,
/// no `flatten` (arbitrary_precision).
#[derive(Debug, Deserialize)]
pub(crate) struct Common {
    #[serde(default)]
    pnex_node_id: String,
    #[serde(default)]
    pnex_flow_id: i64,
    #[serde(default)]
    pnex_version: i64,
    #[serde(default)]
    pnex_org_id: i64,
    /// The trial of a branch flow in a scenario (ontology-evolution.md D1449).
    #[serde(default)]
    pnex_trial_id: Option<String>,
}

/// HTTP side shared by the three nodes.
pub(crate) struct Backend {
    pub(crate) node: FlowNodeRef,
    http: reqwest::Client,
    url: String,
    token: String,
    /// Last refusal, shown as the node status.
    last_error: Mutex<Option<String>>,
    /// Family of the status codes: `<family>-ok`, `<family>-refused`.
    shown: &'static str,
}

impl Backend {
    pub(crate) fn build(name: &str, c: Common, path: &str) -> Result<Self> {
        if c.pnex_org_id <= 0 || c.pnex_flow_id <= 0 {
            return Err(PnexFlowError::BadFlowsJson(format!(
                "{name} : pnex_org_id / pnex_flow_id missing from the artifact (redeploy the flow)"
            ))
            .into());
        }
        let base = std::env::var("PNEX_FLOW_ONTOLOGY_URL").map_err(|_| {
            PnexFlowError::InvalidOperation(format!(
                "{name} : PNEX_FLOW_ONTOLOGY_URL is not set in the runtime environment"
            ))
        })?;
        let token = std::env::var("PNEX_FLOW_WRITE_TOKEN").map_err(|_| {
            PnexFlowError::InvalidOperation(format!(
                "{name} : PNEX_FLOW_WRITE_TOKEN is not set in the runtime environment"
            ))
        })?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| PnexFlowError::InvalidOperation(format!("{name} : http client: {e}")))?;
        Ok(Self {
            node: FlowNodeRef {
                org_id: c.pnex_org_id,
                flow_id: c.pnex_flow_id,
                version: c.pnex_version,
                node_id: c.pnex_node_id,
                run_id: None,
                trial_id: c.pnex_trial_id,
            },
            http,
            // `/x` is a sibling route of `/internal/flow/ontology` (D416).
            url: match path.strip_prefix('/') {
                Some(p) => format!(
                    "{}/{p}",
                    base.trim_end_matches('/').trim_end_matches("/ontology")
                ),
                None => format!("{}/{path}", base.trim_end_matches('/')),
            },
            token,
            last_error: Mutex::new(None),
            shown: "ontology",
        })
    }

    /// The reference for one message: with its run, in an exposed flow the backend acts
    /// with the rights of the caller of that run (business-automation.md D1422).
    pub(crate) fn node_with(&self, run_id: Option<String>) -> FlowNodeRef {
        FlowNodeRef {
            run_id,
            ..self.node.clone()
        }
    }

    pub(crate) fn showing(mut self, family: &'static str) -> Self {
        self.shown = family;
        self
    }

    pub(crate) fn within(mut self, timeout: Duration) -> Result<Self> {
        self.http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| PnexFlowError::InvalidOperation(format!("http client: {e}")))?;
        Ok(self)
    }

    /// POSTs `body`; `None` when refused or unreachable, the reason then
    /// shown as the status of `node`.
    async fn call<T: serde::de::DeserializeOwned, N: FlowNodeBehavior>(
        &self,
        node: &N,
        who: &str,
        body: &impl serde::Serialize,
    ) -> Option<T> {
        self.ask(node, who, body).await.ok()
    }

    /// As [`Self::call`], with the server's answer when it refused (`{code, args}`).
    pub(crate) async fn ask<T: serde::de::DeserializeOwned, N: FlowNodeBehavior>(
        &self,
        node: &N,
        who: &str,
        body: &impl serde::Serialize,
    ) -> std::result::Result<T, Value> {
        let unavailable = || serde_json::json!({ "code": "unavailable" });
        let res = self
            .http
            .post(&self.url)
            .header(FLOW_TOKEN_HEADER, &self.token)
            .header(
                pnex_core::FLOW_WORKER_HEADER,
                pnex_core::flow_worker_fence().unwrap_or_default(),
            )
            .json(body)
            .send()
            .await;
        let out = match res {
            Ok(r) if r.status().is_success() => r
                .json::<T>()
                .await
                .map_err(|e| (format!("unreadable answer: {e}"), unavailable())),
            Ok(r) => {
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                let answer = serde_json::from_str(&text).unwrap_or_else(|_| unavailable());
                Err((format!("refused ({status}): {text}"), answer))
            }
            Err(e) => Err((format!("call failed: {e}"), unavailable())),
        };
        if let Err((e, _)) = &out {
            log::warn!("{who} : {e}");
        }
        self.report(node, out.as_ref().err().map(|(e, _)| e.clone()));
        out.map_err(|(_, answer)| answer)
    }

    /// Publishes the node status when the outcome changes (D103 school).
    fn report<N: FlowNodeBehavior>(&self, node: &N, error: Option<String>) {
        {
            let mut last = self.last_error.lock().expect("ontology node status");
            if *last == error {
                return;
            }
            *last = error.clone();
        }
        let Some(engine) = node.engine() else {
            return;
        };
        let status = match error {
            Some(e) => NodeStatus::new(NodeStatusLevel::Error, &format!("{}-refused", self.shown))
                .detail(e),
            None => NodeStatus::new(NodeStatusLevel::Ok, &format!("{}-ok", self.shown)),
        };
        let name = node.name();
        engine.debug_channel().send(DebugMessage {
            id: self.node.node_id.clone(),
            name: (!name.is_empty()).then(|| name.to_string()),
            msg: serde_json::to_value(status).unwrap_or(Value::Null),
            property: Some("payload".into()),
            format: Some(NODE_STATUS_FORMAT.into()),
            path: node
                .flow()
                .map(|f| f.get_path())
                .unwrap_or_else(|| "global".to_string()),
            topic: None,
            timestamp: Some(chrono::Utc::now().timestamp_millis()),
            msgid: None,
        });
    }
}

fn to_json(v: Option<&Variant>) -> Value {
    v.map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

/// `msg.run_id`: the run of an exposed flow the message belongs to.
pub(crate) fn run_of(msg: &Value) -> Option<String> {
    msg.get("run_id")?.as_str().map(str::to_string)
}

/// The whole message as JSON (for `$msg.<path>` values).
pub(crate) async fn msg_json(msg: &MsgHandle) -> Value {
    let m = msg.read().await;
    serde_json::to_value(&*m).unwrap_or(Value::Null)
}

pub(crate) fn path<'a>(v: &'a Value, p: &str) -> Option<&'a Value> {
    p.split('.').try_fold(v, |cur, seg| match cur {
        Value::Object(o) => o.get(seg),
        Value::Array(a) => a.get(seg.parse::<usize>().ok()?),
        _ => None,
    })
}

/// Filter values with the runtime tokens resolved for this message.
fn values_for(filters: &[PropertyFilter], msg: &Value) -> Vec<Value> {
    let now = chrono::Utc::now();
    let today = now.format("%Y-%m-%d").to_string();
    let now = now.to_rfc3339();
    let read = |p: &str| path(msg, p).cloned();
    filters
        .iter()
        .map(|f| resolve_value(&f.value, &today, &now, &read))
        .collect()
}

// ───────────────────────────── ontology-query ─────────────────────────────

#[derive(Debug, Deserialize)]
struct QueryConfig {
    #[serde(default)]
    filters: Vec<PropertyFilter>,
    #[serde(default)]
    output: QueryOutput,
}

#[flow_node("pnex-ontology-query", red_name = "pnex-ontology-query")]
struct OntologyQueryNode {
    base: BaseFlowNodeState,
    config: QueryConfig,
    backend: Backend,
}

impl OntologyQueryNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let name = "pnex-ontology-query";
        let cfg = QueryConfig::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        let common = Common::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        Ok(Box::new(OntologyQueryNode {
            base: base_node,
            config: cfg,
            backend: Backend::build(name, common, "query")?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let m = msg_json(&msg).await;
        let req = FlowQueryRequest {
            node: self.backend.node_with(run_of(&m)),
            values: values_for(&self.config.filters, &m),
        };
        let who = format!("pnex-ontology-query [{}]", self.name());
        let Some(result) = self
            .backend
            .call::<FlowQueryReply, _>(self, &who, &req)
            .await
        else {
            return Ok(());
        };
        // The day the query ran, for the functions downstream (no clock in
        // Starlark).
        let now = chrono::Utc::now();
        let (today, now) = (now.format("%Y-%m-%d").to_string(), now.to_rfc3339());
        let objects: Vec<Value> = result
            .rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.object.id, "type": r.object.type_key, "title": r.object.title,
                    "version": r.object.version, "properties": r.object.properties,
                    "links": r.links, "external_ids": r.external_ids, "identity": r.identity,
                })
            })
            .collect();
        match self.config.output {
            QueryOutput::Array => {
                {
                    let mut m = msg.write().await;
                    m.set("payload".into(), Variant::from(Value::Array(objects)));
                    m.set("count".into(), Variant::from(result.count));
                    m.set("today".into(), Variant::from(today.clone()));
                    m.set("now".into(), Variant::from(now.clone()));
                }
                self.fan_out_one(Envelope { port: 0, msg }, cancel).await
            }
            QueryOutput::Each => {
                for o in objects {
                    let out = msg.deep_clone(false).await;
                    {
                        let mut m = out.write().await;
                        m.set("payload".into(), Variant::from(o["properties"].clone()));
                        m.set("today".into(), Variant::from(today.clone()));
                        m.set("now".into(), Variant::from(now.clone()));
                        m.set("links".into(), Variant::from(o["links"].clone()));
                        m.set(
                            "object".into(),
                            Variant::from(serde_json::json!({
                                "id": o["id"], "type": o["type"], "title": o["title"], "version": o["version"],
                                "external_ids": o["external_ids"], "identity": o["identity"],
                            })),
                        );
                    }
                    self.fan_out_one(Envelope { port: 0, msg: out }, cancel.child_token())
                        .await?;
                }
                Ok(())
            }
        }
    }
}

// ─────────────────────────── ontology-aggregate ───────────────────────────

#[derive(Debug, Deserialize)]
struct AggregateConfig {
    #[serde(default)]
    filters: Vec<PropertyFilter>,
}

#[flow_node("pnex-ontology-aggregate", red_name = "pnex-ontology-aggregate")]
struct OntologyAggregateNode {
    base: BaseFlowNodeState,
    config: AggregateConfig,
    backend: Backend,
}

impl OntologyAggregateNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let name = "pnex-ontology-aggregate";
        let cfg = AggregateConfig::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        let common = Common::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        Ok(Box::new(OntologyAggregateNode {
            base: base_node,
            config: cfg,
            backend: Backend::build(name, common, "aggregate")?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let m = msg_json(&msg).await;
        let req = FlowQueryRequest {
            node: self.backend.node_with(run_of(&m)),
            values: values_for(&self.config.filters, &m),
        };
        let who = format!("pnex-ontology-aggregate [{}]", self.name());
        let Some(result) = self.backend.call::<Value, _>(self, &who, &req).await else {
            return Ok(());
        };
        let now = chrono::Utc::now();
        {
            let mut m = msg.write().await;
            m.set("payload".into(), Variant::from(result));
            m.set(
                "today".into(),
                Variant::from(now.format("%Y-%m-%d").to_string()),
            );
            m.set("now".into(), Variant::from(now.to_rfc3339()));
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

// ─────────────────────────────── outbox ───────────────────────────────

fn outbox_backend(config: &RedFlowNodeConfig, name: &str, path: &str) -> Result<Backend> {
    let common = Common::deserialize(&config.rest)
        .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
    Backend::build(name, common, path)
}

/// Reads the next page of an outbox consumer (ontology.md D1061): msg.payload = the page,
/// msg.outbox = {next} for the ack node down the wire.
#[flow_node("pnex-outbox-read", red_name = "pnex-outbox-read")]
struct OutboxReadNode {
    base: BaseFlowNodeState,
    backend: Backend,
}

impl OutboxReadNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        Ok(Box::new(OutboxReadNode {
            base: base_node,
            backend: outbox_backend(config, "pnex-outbox-read", "outbox/read")?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let req = FlowOutboxRequest {
            node: self.backend.node.clone(),
            up_to: None,
        };
        let who = format!("pnex-outbox-read [{}]", self.name());
        let Some(page) = self.backend.call::<Value, _>(self, &who, &req).await else {
            return Ok(());
        };
        let next = page.get("next").cloned().unwrap_or(Value::Null);
        {
            let mut m = msg.write().await;
            m.set("payload".into(), Variant::from(page));
            m.set(
                "outbox".into(),
                Variant::from(serde_json::json!({ "next": next })),
            );
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

/// Acknowledges an outbox consumer up to msg.outbox.next, else msg.payload.next.
#[flow_node("pnex-outbox-ack", red_name = "pnex-outbox-ack")]
struct OutboxAckNode {
    base: BaseFlowNodeState,
    backend: Backend,
}

impl OutboxAckNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        Ok(Box::new(OutboxAckNode {
            base: base_node,
            backend: outbox_backend(config, "pnex-outbox-ack", "outbox/ack")?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let m = msg_json(&msg).await;
        let up_to = outbox_next(&m);
        let who = format!("pnex-outbox-ack [{}]", self.name());
        let Some(up_to) = up_to else {
            log::warn!("{who} : no msg.outbox.next nor msg.payload.next");
            self.backend.report(
                self,
                Some("no msg.outbox.next: wire it after the outbox read node".into()),
            );
            return Ok(());
        };
        let req = FlowOutboxRequest {
            node: self.backend.node.clone(),
            up_to: Some(up_to),
        };
        let Some(consumer) = self.backend.call::<Value, _>(self, &who, &req).await else {
            return Ok(());
        };
        {
            let mut out = m
                .get("outbox")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some(o) = out.as_object_mut() {
                o.insert(
                    "cursor".into(),
                    consumer.get("cursor").cloned().unwrap_or(Value::Null),
                );
            }
            msg.write().await.set("outbox".into(), Variant::from(out));
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

/// The position to acknowledge: msg.outbox.next, else msg.payload.next.
fn outbox_next(m: &Value) -> Option<String> {
    path(m, "outbox.next")
        .or_else(|| path(m, "payload.next"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

// ───────────────────────────── object-upsert ─────────────────────────────

#[flow_node("pnex-object-upsert", red_name = "pnex-object-upsert")]
struct ObjectUpsertNode {
    base: BaseFlowNodeState,
    backend: Backend,
}

impl ObjectUpsertNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let name = "pnex-object-upsert";
        let common = Common::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        Ok(Box::new(ObjectUpsertNode {
            base: base_node,
            backend: Backend::build(name, common, "upsert")?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let req = {
            let m = msg.read().await;
            let Value::Object(properties) = to_json(m.get("payload")) else {
                log::warn!(
                    "pnex-object-upsert [{}] : message dropped — payload is not an object of properties",
                    self.name()
                );
                return Ok(());
            };
            let object = to_json(m.get("object"));
            FlowUpsertRequest {
                node: self
                    .backend
                    .node_with(to_json(m.get("run_id")).as_str().map(str::to_string)),
                object_id: to_json(m.get("object_id"))
                    .as_str()
                    .or_else(|| object.get("id").and_then(Value::as_str))
                    .map(str::to_string),
                // An outside id is often a number: read it as text.
                external_id: text_of(&to_json(m.get("external_id"))),
                linked_id: to_json(m.get("linked_id")).as_str().map(str::to_string),
                title: to_json(m.get("title")).as_str().map(str::to_string),
                properties,
                expected_version: to_json(m.get("expected_version"))
                    .as_i64()
                    .map(|v| v as i32),
                confidence: to_json(m.get("confidence")).as_f64(),
                evidence: to_json(m.get("evidence")),
                about: to_json(m.get("about")).as_str().map(str::to_string),
                links: match to_json(m.get("links")) {
                    // A map is the links ontology_query read ({} without with_links): nothing to write.
                    Value::Null | Value::Object(_) => Vec::new(),
                    v => match serde_json::from_value(v) {
                        Ok(l) => l,
                        Err(_) => {
                            log::warn!(
                                "pnex-object-upsert [{}] : message dropped — links is not a list of {{link_type, target_id}}",
                                self.name()
                            );
                            return Ok(());
                        }
                    },
                },
                // A malformed mark is dropped, never the write: the text is still worth keeping.
                ai: serde_json::from_value(to_json(m.get("ai"))).ok(),
            }
        };
        let who = format!("pnex-object-upsert [{}]", self.name());
        let Some(ack) = self
            .backend
            .call::<FlowUpsertAck, _>(self, &who, &req)
            .await
        else {
            return Ok(());
        };
        {
            let mut m = msg.write().await;
            m.set(
                "object".into(),
                Variant::from(serde_json::to_value(&ack.object).unwrap_or(Value::Null)),
            );
            m.set("created".into(), Variant::from(ack.created));
            m.set("proposed".into(), Variant::from(ack.proposed));
            m.set("opposed".into(), Variant::from(ack.opposed));
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

// ───────────────────────────── check-record ─────────────────────────────

/// Records a watch check run (partners.md D426); `msg.check` = the
/// server's answer.
#[flow_node("pnex-check-record", red_name = "pnex-check-record")]
struct CheckRecordNode {
    base: BaseFlowNodeState,
    backend: Backend,
}

impl CheckRecordNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let name = "pnex-check-record";
        let common = Common::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        Ok(Box::new(CheckRecordNode {
            base: base_node,
            backend: Backend::build(name, common, "check")?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let payload = to_json(msg.read().await.get("payload"));
        let Ok(run) = serde_json::from_value::<CheckRun>(payload) else {
            log::warn!(
                "pnex-check-record [{}] : message dropped — payload is not a check run (check, subject_id, rules)",
                self.name()
            );
            return Ok(());
        };
        let req = CheckRecordRequest {
            node: self.backend.node.clone(),
            run,
        };
        let who = format!("pnex-check-record [{}]", self.name());
        let Some(ack) = self
            .backend
            .call::<CheckRecordAck, _>(self, &who, &req)
            .await
        else {
            return Ok(());
        };
        msg.write().await.set(
            "check".into(),
            Variant::from(serde_json::to_value(&ack).unwrap_or(Value::Null)),
        );
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

// ───────────────────────────── office ─────────────────────────────

/// `msg.payload` = the server's answer (text of a document, workbook
/// written, position of a place): `pnex-document-text`, `pnex-sheet-write`
/// (D416, D420), `pnex-geo-geocode`.
macro_rules! payload_node {
    ($t:ident, $name:literal, $path:literal, $req:expr) => {
        #[flow_node($name, red_name = $name)]
        struct $t {
            base: BaseFlowNodeState,
            backend: Backend,
        }

        impl $t {
            fn build(
                _flow: &Flow,
                base_node: BaseFlowNodeState,
                config: &RedFlowNodeConfig,
                _options: Option<&config::Config>,
            ) -> Result<Box<dyn FlowNodeBehavior>> {
                let common = Common::deserialize(&config.rest).map_err(|e| {
                    PnexFlowError::BadFlowsJson(format!("{} : invalid config : {e}", $name))
                })?;
                Ok(Box::new($t {
                    base: base_node,
                    backend: Backend::build($name, common, $path)?,
                }))
            }

            async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
                let payload = to_json(msg.read().await.get("payload"));
                let Some(req) = ($req)(self.backend.node.clone(), payload) else {
                    log::warn!(
                        "{} [{}] : message dropped — unexpected payload",
                        $name,
                        self.name()
                    );
                    return Ok(());
                };
                let who = format!("{} [{}]", $name, self.name());
                let Some(reply) = self.backend.call::<Value, _>(self, &who, &req).await else {
                    return Ok(());
                };
                msg.write()
                    .await
                    .set("payload".into(), Variant::from(reply));
                self.fan_out_one(Envelope { port: 0, msg }, cancel).await
            }
        }
    };
}

payload_node!(
    DocumentTextNode,
    "pnex-document-text",
    "/document-text",
    |node, p: Value| {
        p.get("media_id")
            .and_then(Value::as_str)
            .map(|m| pnex_core::office::DocumentTextRequest {
                node,
                media_id: m.to_string(),
            })
    }
);

payload_node!(
    GeoGeocodeNode,
    "pnex-geo-geocode",
    "/geocode",
    |node, p: Value| {
        p.as_str()
            .or_else(|| p.get("query").and_then(Value::as_str))
            .map(|q| pnex_core::geo::GeocodeNodeRequest {
                node,
                query: q.to_string(),
            })
    }
);

payload_node!(
    SheetWriteNode,
    "pnex-sheet-write",
    "/sheet-write",
    |node, p: Value| {
        serde_json::from_value::<pnex_core::office::Workbook>(p)
            .ok()
            .map(|workbook| pnex_core::office::SheetWriteRequest { node, workbook })
    }
);

payload_node!(
    IdentityMatchNode,
    "pnex-identity-match",
    "/ontology/match",
    |node, p: Value| {
        p.get("object_id")
            .and_then(Value::as_str)
            .map(|id| FlowMatchRequest {
                node,
                object_id: id.to_string(),
            })
    }
);

// ──────────────────────────── case-detection ───────────────────────────

#[flow_node("pnex-case-detection", red_name = "pnex-case-detection")]
struct CaseDetectionNode {
    base: BaseFlowNodeState,
    backend: Backend,
    /// Start of the episode already told, per topic, while it lasts.
    told: Mutex<std::collections::HashMap<String, i64>>,
}

/// What the node asks for a message of `anomaly`: `Err` names the topic whose episode is
/// over, `None` is no such message.
fn detection_request(
    node: FlowNodeRef,
    topic: &Value,
    payload: &Value,
) -> Option<std::result::Result<FlowDetectionRequest, String>> {
    let entity = text_of(topic).filter(|t| !t.trim().is_empty())?;
    if !payload.get("anomaly")?.as_bool()? {
        return Some(Err(entity));
    }
    Some(Ok(FlowDetectionRequest {
        node,
        entity,
        since_ms: payload.get("since")?.as_f64()? as i64,
        measures: DetectionMeasures::deserialize(payload).unwrap_or_default(),
    }))
}

impl CaseDetectionNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let name = "pnex-case-detection";
        let common = Common::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        Ok(Box::new(CaseDetectionNode {
            base: base_node,
            backend: Backend::build(name, common, "detection")?,
            told: Mutex::default(),
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let (topic, payload) = {
            let m = msg.read().await;
            (to_json(m.get("topic")), to_json(m.get("payload")))
        };
        let req = match detection_request(self.backend.node.clone(), &topic, &payload) {
            Some(Ok(req)) => req,
            Some(Err(over)) => {
                self.told.lock().expect("episodes told").remove(&over);
                return Ok(());
            }
            None => {
                log::warn!(
                    "pnex-case-detection [{}] : message dropped — needs msg.topic and what port 0 of an anomaly node gives",
                    self.name()
                );
                return Ok(());
            }
        };
        if self.told.lock().expect("episodes told").get(&req.entity) == Some(&req.since_ms) {
            return Ok(());
        }
        let who = format!("pnex-case-detection [{}]", self.name());
        // Refused or unreachable: the next sample of the episode tries again.
        let Some(ack) = self
            .backend
            .call::<FlowDetectionAck, _>(self, &who, &req)
            .await
        else {
            return Ok(());
        };
        self.told
            .lock()
            .expect("episodes told")
            .insert(req.entity, req.since_ms);
        let ack = serde_json::to_value(ack).unwrap_or_default();
        msg.write()
            .await
            .set("detection".into(), Variant::from(ack));
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

// ───────────────────────────── link-upsert ─────────────────────────────

#[flow_node("pnex-link-upsert", red_name = "pnex-link-upsert")]
struct LinkUpsertNode {
    base: BaseFlowNodeState,
    backend: Backend,
}

impl LinkUpsertNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let name = "pnex-link-upsert";
        let common = Common::deserialize(&config.rest)
            .map_err(|e| PnexFlowError::BadFlowsJson(format!("{name} : invalid config : {e}")))?;
        Ok(Box::new(LinkUpsertNode {
            base: base_node,
            backend: Backend::build(name, common, "link")?,
        }))
    }

    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        let (payload, run_id) = {
            let m = msg.read().await;
            (to_json(m.get("payload")), to_json(m.get("run_id")))
        };
        let node = self.backend.node_with(run_id.as_str().map(str::to_string));
        let Some(req) = link_request(node, &payload) else {
            log::warn!(
                "pnex-link-upsert [{}] : message dropped — payload needs source_id (or source_external_id) and target_id (or target_external_id)",
                self.name()
            );
            return Ok(());
        };
        let who = format!("pnex-link-upsert [{}]", self.name());
        let Some(link) = self.backend.call::<Value, _>(self, &who, &req).await else {
            return Ok(());
        };
        msg.write().await.set("link".into(), Variant::from(link));
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

/// A text or a number, as text (an outside id is often a number).
fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Each end by its object id or, for a node keyed by an external id
/// (D369), by `source_external_id` / `target_external_id`.
fn link_request(node: FlowNodeRef, p: &Value) -> Option<FlowLinkRequest> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let ext = |k: &str| p.get(k).and_then(text_of);
    let (source_external_id, target_external_id) =
        (ext("source_external_id"), ext("target_external_id"));
    let source_id = s("source_id").unwrap_or_default();
    let target_id = s("target_id").unwrap_or_default();
    if (source_id.is_empty() && source_external_id.is_none())
        || (target_id.is_empty() && target_external_id.is_none())
    {
        return None;
    }
    Some(FlowLinkRequest {
        node,
        source_id,
        target_id,
        source_external_id,
        target_external_id,
        link_external_id: ext("link_external_id"),
        attributes: p
            .get("attributes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        valid_from: s("valid_from"),
        confidence: p.get("confidence").and_then(Value::as_f64),
        evidence: p.get("evidence").cloned().unwrap_or_default(),
        accept: s("accept").filter(|r| !r.trim().is_empty()),
    })
}

macro_rules! run_each {
    ($t:ty) => {
        #[async_trait]
        impl FlowNodeBehavior for $t {
            fn get_base(&self) -> &BaseFlowNodeState {
                &self.base
            }

            async fn run(self: Arc<Self>, stop_token: CancellationToken) {
                while !stop_token.is_cancelled() {
                    let cancel = stop_token.child_token();
                    with_uow(
                        self.as_ref(),
                        cancel.child_token(),
                        |node: &$t, msg: MsgHandle| async move {
                            node.execute(msg, cancel.child_token()).await
                        },
                    )
                    .await;
                }
            }
        }
    };
}

pub(crate) use run_each;

run_each!(OntologyQueryNode);
run_each!(OntologyAggregateNode);
run_each!(OutboxReadNode);
run_each!(OutboxAckNode);
run_each!(ObjectUpsertNode);
run_each!(LinkUpsertNode);
run_each!(CheckRecordNode);
run_each!(DocumentTextNode);
run_each!(GeoGeocodeNode);
run_each!(SheetWriteNode);
run_each!(IdentityMatchNode);
run_each!(CaseDetectionNode);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_ack_reads_outbox_next_before_payload_next() {
        let both = json!({"outbox": {"next": "7.2"}, "payload": {"next": "9.9"}});
        assert_eq!(outbox_next(&both).as_deref(), Some("7.2"));
        let payload = json!({"payload": {"next": "9.9"}});
        assert_eq!(outbox_next(&payload).as_deref(), Some("9.9"));
        assert_eq!(outbox_next(&json!({"payload": "replaced"})), None);
    }

    #[test]
    fn filter_values_resolve_per_message() {
        let filters: Vec<PropertyFilter> = serde_json::from_value(json!([
            {"key": "next_due", "op": "lte", "value": "$today"},
            {"key": "siren", "op": "eq", "value": "$msg.payload.siren"},
            {"key": "state", "op": "in", "value": ["open"]}
        ]))
        .unwrap();
        let v = values_for(&filters, &json!({"payload": {"siren": "123456789"}}));
        assert_eq!(v[0].as_str().unwrap().len(), 10);
        assert_eq!(v[1], json!("123456789"));
        assert_eq!(v[2], json!(["open"]));
    }

    #[test]
    fn a_detection_starts_and_ends_with_its_episode() {
        let node = FlowNodeRef {
            org_id: 1,
            flow_id: 2,
            version: 3,
            node_id: "n".into(),
            run_id: None,
            trial_id: None,
        };
        let ask = |topic: Value, payload: Value| detection_request(node.clone(), &topic, &payload);
        let r = ask(
            json!("acc-7"),
            json!({"anomaly": true, "since": 1_700_000_000_000.0, "value": 9, "lower": null, "method": "robust_z"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (r.entity.as_str(), r.since_ms),
            ("acc-7", 1_700_000_000_000)
        );
        assert_eq!((r.measures.value, r.measures.lower), (Some(9.0), None));
        let over = ask(json!("acc-7"), json!({"anomaly": false}));
        assert_eq!(over.unwrap().unwrap_err(), "acc-7");
        assert!(ask(json!(""), json!({"anomaly": false})).is_none());
        assert!(ask(json!("a"), json!(true)).is_none());
    }

    #[test]
    fn link_needs_both_ends() {
        let node = FlowNodeRef {
            org_id: 1,
            flow_id: 2,
            version: 3,
            node_id: "n".into(),
            run_id: None,
            trial_id: None,
        };
        let r = link_request(
            node.clone(),
            &json!({"source_id": "a", "target_id": "b", "attributes": {"role": "x"}}),
        )
        .unwrap();
        assert_eq!(r.attributes["role"], json!("x"));
        assert!(link_request(node.clone(), &json!({"source_id": "a"})).is_none());
        let r = link_request(
            node,
            &json!({"source_external_id": 42, "target_id": "b", "link_external_id": "L-7"}),
        )
        .unwrap();
        assert_eq!(r.source_external_id.as_deref(), Some("42"));
        assert_eq!(r.link_external_id.as_deref(), Some("L-7"));
    }
}
