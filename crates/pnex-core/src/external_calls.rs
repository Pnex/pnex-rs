//! The journal of the calls to outside systems (connectors.md D1238).

use serde::{Deserialize, Serialize};

/// One call that left for an outside system. No value, no row and no address: the host
/// and the name of the request say enough (R4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExternalCall {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub at: String,
    /// `flow:<id>@<version>:<node>`, `pipeline:<key>`, `user:<id>` or
    /// `write_back:<consumer>`.
    pub source: String,
    /// Name of the flow or of the person, when they still exist.
    pub source_name: Option<String>,
    /// Name of the connector, or host of an address written in a flow.
    pub system: String,
    /// Name of the request, the step or the operation.
    pub request: String,
    /// Id of the named request played, empty for one written in a node or a step.
    #[serde(default)]
    pub request_id: String,
    /// Collection of that request (D1290), empty without one.
    #[serde(default)]
    pub collection: String,
    pub version: Option<i32>,
    /// It may change something at the other end.
    pub writes: bool,
    /// `sql` or the HTTP method.
    pub method: String,
    pub status: Option<i32>,
    /// Machine code of the failure. Absent with no duration: the call was cut.
    pub error: Option<String>,
    pub rows: Option<i64>,
    pub duration_ms: Option<i64>,
}
