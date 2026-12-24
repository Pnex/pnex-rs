//! Trial of a flow of a branch in a scenario (ontology-evolution.md D1449): the graph the
//! server runs once. Only the nodes of an allowlist run (ontology reads and writes, pure
//! computation); every other node becomes a debug node that records what reached it.

use super::*;
use serde::{Deserialize, Serialize};

/// Whether a node of this kind runs in a trial. Exhaustive on purpose: a new kind does not
/// compile until it is classified.
pub fn trial_allowed(kind: &FlowNodeKind) -> bool {
    use FlowNodeKind as K;
    match kind {
        K::OntologyQuery { .. }
        | K::OntologyAggregate { .. }
        | K::ObjectUpsert { .. }
        | K::LinkUpsert { .. }
        | K::Calc { .. }
        | K::Value { .. }
        | K::PnexFunction { .. }
        | K::JsonSplit { .. }
        | K::JsonMerge { .. }
        | K::Debug { .. } => true,
        // Sources would fire on their own; the trial has one input, the chosen object.
        K::Inject { .. }
        | K::ActionTrigger { .. }
        | K::OntologyTrigger { .. }
        | K::DatasetTrigger { .. }
        | K::PipelineTrigger { .. }
        | K::TableConsumer { .. }
        | K::ApiIn { .. }
        | K::MailReceived { .. }
        | K::AgentRunFinished { .. }
        | K::ControlSource { .. }
        | K::CameraSource { .. }
        | K::MediaSource { .. }
        | K::OntologyOutboxRead { .. }
        | K::OntologyOutboxAck { .. } => false,
        // Outbound, physical, paid or writing outside the scenario.
        K::DeviceRead { .. }
        | K::DeviceWrite { .. }
        | K::Metric { .. }
        | K::CoolProp { .. }
        | K::PnexNotify { .. }
        | K::NamedRequest { .. }
        | K::OutpostRead { .. }
        | K::Display { .. }
        | K::RegTtHeat { .. }
        | K::RegTtCool { .. }
        | K::RegPid { .. }
        | K::VideoRecord { .. }
        | K::EventLog { .. }
        | K::VisionDetect { .. }
        | K::TextDecide { .. }
        | K::VisionCaption { .. }
        | K::MediaFuse { .. }
        | K::PagePdf { .. }
        | K::PageWrite { .. }
        | K::LlmText { .. }
        | K::VisionTrack { .. }
        | K::VisionZone { .. }
        | K::MemoryWrite { .. }
        | K::MemoryRead { .. }
        | K::PipelineAsk { .. }
        | K::AgentRun { .. }
        | K::ApiOut { .. }
        | K::MailSend { .. }
        | K::CaseDetection { .. }
        | K::IdentityMatch { .. }
        | K::CheckRecord { .. }
        | K::DocumentText { .. }
        | K::GeoGeocode { .. }
        | K::SheetWrite { .. }
        | K::WebSearch { .. }
        | K::OrgResolve { .. }
        | K::WebVisit { .. }
        | K::SiteCrawl { .. }
        | K::TopicClassify { .. }
        | K::RangeUpsert { .. }
        | K::Weather { .. }
        | K::Anomaly { .. }
        | K::Forecast { .. } => false,
    }
}

/// The serde name of a kind (`object_upsert`, `mail_send`…).
pub fn kind_name(kind: &FlowNodeKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(str::to_string))
        .unwrap_or_default()
}

/// A node the trial does not run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrialBlockedNode {
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its kind (`mail_send`…).
    pub kind: String,
}

/// What a person asks to try: flow `flow_id`, as the scenario's branch leaves it, started by
/// its ontology trigger `trigger` on the object `object_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowTrialInput {
    pub flow_id: i64,
    /// The id of the ontology trigger node.
    pub trigger: String,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub object_id: String,
}

/// Where a trial is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum FlowTrialStatus {
    Running,
    Done,
    Failed,
}

/// A trial of a flow in a scenario (ontology-evolution.md D1449). Its writes are the
/// `flow_write` steps of the scenario.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowTrialView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub scenario_id: String,
    pub flow_id: i64,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub object_id: String,
    pub status: FlowTrialStatus,
    /// The nodes the trial did not run.
    pub blocked: Vec<TrialBlockedNode>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
}

/// Why a graph cannot be tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrialError {
    /// No node `trigger` in the graph, or it is not an ontology trigger.
    NoTrigger,
}

/// The graph of a trial: `trigger`, an ontology trigger, becomes a one-shot inject of
/// `event` (the message the trigger would send); every node out of the allowlist becomes
/// a debug node of the whole message. Wires are kept, so the blocked node still ends its path.
pub fn trial_graph(
    graph: &FlowGraph,
    trigger: &str,
    event: &serde_json::Value,
) -> Result<(FlowGraph, Vec<TrialBlockedNode>), TrialError> {
    let mut g = graph.clone();
    let mut blocked = Vec::new();
    let mut found = false;
    for n in &mut g.nodes {
        if n.id == trigger {
            let FlowNodeKind::OntologyTrigger { .. } = n.kind else {
                return Err(TrialError::NoTrigger);
            };
            found = true;
            n.kind = FlowNodeKind::Inject {
                config: InjectConfig {
                    once_delay_secs: Some(0.1),
                    topic: event
                        .get("event")
                        .and_then(|e| e.as_str())
                        .map(str::to_string),
                    payload: event.clone(),
                    ..Default::default()
                },
            };
            continue;
        }
        if trial_allowed(&n.kind) {
            continue;
        }
        blocked.push(TrialBlockedNode {
            node_id: n.id.clone(),
            name: n.name.clone(),
            kind: kind_name(&n.kind),
        });
        n.kind = FlowNodeKind::Debug {
            config: DebugConfig {
                active: true,
                complete: Some("true".into()),
                console: false,
            },
        };
    }
    match found {
        true => Ok((g, blocked)),
        false => Err(TrialError::NoTrigger),
    }
}

/// Stamps the trial on every entry of a projected `flows.json`: each node then names it in
/// its calls, and the server reads its config from the trial, never from a deploy.
pub fn stamp_trial(entries: &mut serde_json::Value, trial_id: &str) {
    if let Some(list) = entries.as_array_mut() {
        for e in list.iter_mut().filter_map(|e| e.as_object_mut()) {
            e.insert("pnex_trial_id".into(), trial_id.into());
        }
    }
}

#[cfg(test)]
mod trial_tests {
    use super::*;

    fn graph() -> FlowGraph {
        serde_json::from_value(serde_json::json!({ "nodes": [
            { "id": "t", "kind": "ontology_trigger", "config": { "object_type": "order" } },
            { "id": "w", "kind": "object_upsert", "config": { "object_type": "order" } },
            { "id": "m", "kind": "mail_send", "name": "Tell the client" },
        ]}))
        .unwrap()
    }

    #[test]
    fn a_trial_injects_the_object_and_blocks_what_leaves() {
        let ev = serde_json::json!({ "event": "object", "object_id": "o1" });
        let (g, blocked) = trial_graph(&graph(), "t", &ev).unwrap();
        let FlowNodeKind::Inject { config } = &g.nodes[0].kind else {
            panic!("{:?}", g.nodes[0].kind)
        };
        assert_eq!(
            (&config.payload, config.topic.as_deref()),
            (&ev, Some("object"))
        );
        assert!(matches!(g.nodes[1].kind, FlowNodeKind::ObjectUpsert { .. }));
        assert!(matches!(g.nodes[2].kind, FlowNodeKind::Debug { .. }));
        assert_eq!(
            blocked,
            [TrialBlockedNode {
                node_id: "m".into(),
                name: Some("Tell the client".into()),
                kind: "mail_send".into()
            }]
        );
        assert_eq!(trial_graph(&graph(), "w", &ev), Err(TrialError::NoTrigger));
        assert_eq!(trial_graph(&graph(), "x", &ev), Err(TrialError::NoTrigger));
    }

    #[test]
    fn every_entry_names_the_trial() {
        let mut v = serde_json::json!([{ "id": "a" }, { "id": "b" }]);
        stamp_trial(&mut v, "tr1");
        assert_eq!(v[1]["pnex_trial_id"], "tr1");
    }
}
