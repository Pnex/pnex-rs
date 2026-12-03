//! In-app notices (notifications.md D1067): what a member is told in one org, shown
//! by the bell. A notice carries a kind and its arguments; the UI renders the text
//! (`notice-<kind>`), never the server.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One notice as the bell lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NoticeView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    /// What happened, e.g. `proposal_request`: the UI's text key is `notice-<kind>`.
    pub kind: String,
    /// The values the text shows (a title, a date); data, never markup.
    pub args: Map<String, Value>,
    /// The app page it opens, e.g. `/proposals`.
    #[serde(default)]
    pub link: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub read_at: Option<String>,
}
