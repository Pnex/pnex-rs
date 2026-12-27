//! Lines between the server and the sandbox of an MCP script (api.md D1527).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// First line the server sends.
#[derive(Debug, Serialize, Deserialize)]
pub struct Start {
    pub script: String,
    /// CPU time the script may use.
    pub cpu_ms: u64,
    /// Bytes it may print.
    pub output_max: usize,
}

/// A line of the sandbox.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Out {
    /// The script waits for an [`Answer`].
    Call { operation: String, args: Value },
    /// The last line.
    End {
        output: String,
        error: Option<String>,
        limit: Option<Limit>,
    },
}

/// What the server answers to a call.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Ok(Value),
    Error(Value),
}

/// Which limit stopped a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    Cpu,
    Output,
    /// Calls to the API.
    Calls,
    /// From the start to the end, answers included.
    Time,
    /// The process went over its memory, or died.
    Memory,
}
