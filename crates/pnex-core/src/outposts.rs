//! Contract between the server and the `pnex-outpost` binary (it-operations.md D1018,
//! D1019, D1325). The server names a request and gives its values: the text of the
//! request lives in the client's policy and never travels.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Asks for the next action of one environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutpostClaim {
    pub environment: String,
    /// SHA-256 of the policy file in force.
    pub policy_digest: String,
    pub outpost_version: String,
}

/// One named read to play.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutpostAction {
    /// A UUID, the same in both journals.
    pub id: String,
    pub environment: String,
    pub name: String,
    pub version: u32,
    #[serde(default)]
    pub params: serde_json::Map<String, Value>,
    /// Who asked, as the server says: `user:<id>`, `agent:<id>@<run>`, `flow:<id>`.
    pub requested_by: String,
    /// The person an agent or a flow acts for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<String>,
    /// The case this read belongs to (D1326).
    pub case_id: String,
    /// The accepted proposal, when the policy wants one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
    /// RFC 3339.
    pub expires_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutpostOutcome {
    Succeeded,
    /// Nothing was sent to the source.
    Refused,
    Failed,
}

/// How an action ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutpostResult {
    pub id: String,
    pub outcome: OutpostOutcome,
    /// Machine code of a refusal or a failure, never the text of the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default)]
    pub rows: Vec<Value>,
    /// Rows are left at the source.
    #[serde(default)]
    pub truncated: bool,
    pub duration_ms: u64,
}
