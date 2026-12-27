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

/// Where an org sends the e-mail of personal notices (proposals.md D1063): one of its
/// `smtp` channels, or the platform's system mail when `None`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NoticeSettings {
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>, format = "uuid"))]
    pub channel_id: Option<uuid::Uuid>,
}

/// The text of one notice kind sent outside the app: the org's own, or the default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NoticeTemplate {
    /// The notice kind, e.g. `proposal_request`.
    pub purpose: String,
    #[serde(default)]
    pub subject: Option<String>,
    pub body: String,
    /// `true` when the org edited it; `false` = the default, in the asked language.
    pub overridden: bool,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// An org's text for one notice kind (minijinja: `title`, `due`, `link`, `org`; `count` and
/// `state` for `process_late`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NoticeTemplateInput {
    #[serde(default)]
    pub subject: Option<String>,
    pub body: String,
}

/// One delivery of a notice about a subject (a proposal), for its panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NoticeDelivery {
    /// The notice kind, e.g. `proposal_reminder`.
    pub kind: String,
    /// `app` (the bell), `email` (a member's e-mail) or `team` (a team's channel).
    pub via: String,
    /// The member's or team's name.
    pub recipient: String,
    /// `app`: `unread` | `read`. Otherwise `pending` | `sent` | `failed` | `off`; the
    /// cause of a failure is in the delivery journal, never here.
    pub state: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    /// When it was read (`app`) or sent.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub done_at: Option<String>,
}
