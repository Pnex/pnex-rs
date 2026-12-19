//! Durable flow events (flow-engine.md §3.12, D1294): what the server keeps for the
//! trigger nodes, and what a node asks to read and acknowledge them. Valkey carries
//! only the wake-up of an org.

use serde::{Deserialize, Serialize};

use crate::ontology::flow::FlowNodeRef;

/// Events a trigger holds unfinished, at most (requirement 39).
pub const IN_FLIGHT_MAX: usize = 100;

/// Valkey pub/sub channel that wakes the triggers of an org. Its frame is empty.
pub fn wake_channel(org_id: i64) -> String {
    format!("pnex:flowev:v1:{org_id}")
}

/// `POST /internal/flow/events/read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowEventsRequest {
    pub node: FlowNodeRef,
    /// Last position the node read; `None` when it starts, to resume at its cursor.
    #[serde(default)]
    pub after: Option<i64>,
    /// Events it can take now, `IN_FLIGHT_MAX` at most.
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowEvent {
    pub position: i64,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowEventsReply {
    pub events: Vec<FlowEvent>,
    /// Last position looked at, matching or not: the `after` of the next read.
    pub next: i64,
    /// More events may wait after `next`.
    pub more: bool,
    /// Position of an event given up at this start: it was unfinished at too many stops.
    #[serde(default)]
    pub skipped: Option<i64>,
}

/// `POST /internal/flow/events/ack`: every event up to `up_to` is finished.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowEventsAck {
    pub node: FlowNodeRef,
    pub up_to: i64,
}

/// `POST /internal/flow/events/table-page`: a `table_consumer` node takes the next rows
/// of its Table (pipelines.md D1241).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TablePageRequest {
    pub node: FlowNodeRef,
    /// The page the flow finished since the last call.
    #[serde(default)]
    pub finished: Option<i64>,
    /// First call of the node since its runtime started.
    #[serde(default)]
    pub start: bool,
    /// The node stops: it only says what is finished.
    #[serde(default)]
    pub last: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TablePageReply {
    /// None when the flow read everything, or `error`.
    pub page: Option<TablePage>,
    /// Writes of the Table not finished yet.
    #[serde(default)]
    pub behind: u64,
    /// Why no page comes, as a code shown on the node.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TablePage {
    pub id: i64,
    /// `table.rows` or `table.reset`.
    pub topic: String,
    pub rows: Vec<serde_json::Value>,
}
