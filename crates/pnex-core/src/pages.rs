//! Pages (`docs/architecture/pages.md`, decision #21): collaborative
//! documents. Shared types backend ↔ frontend, and the editor schema
//! allowlist.
//!
//! The content of a page is a Yjs document (yrs on the server, Yjs in the
//! editor bundle `js/doc.js`), bound to ProseMirror by `y-prosemirror`:
//! each ProseMirror node is a `Y.XmlElement` named after the node type,
//! each mark a formatting attribute of a `Y.XmlText`. The server rejects
//! any update whose resulting tree leaves this allowlist (P15: no raw
//! HTML, no unknown block, link schemes allowlisted).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Root `Y.XmlFragment` name used by `y-prosemirror`; the only root type a
/// page may hold.
pub const FRAGMENT: &str = "prosemirror";

/// ProseMirror node types and the attributes each may carry.
pub const NODES: &[(&str, &[&str])] = &[
    ("paragraph", &[]),
    ("heading", &["level"]),
    ("blockquote", &["callout"]),
    ("horizontal_rule", &[]),
    ("code_block", &[]),
    ("hard_break", &[]),
    ("bullet_list", &[]),
    ("ordered_list", &["order"]),
    ("list_item", &["checked"]),
    ("table", &[]),
    ("table_row", &[]),
    ("table_header", &["colspan", "rowspan"]),
    ("table_cell", &["colspan", "rowspan"]),
    (MENTION, &["object", "kind", "label"]),
    (LIVE_BLOCK, &["bid", "source", "sql", "query", "title"]),
];

/// Mention of a page or of any object (P6): `object` is the id of its
/// ontology row, `kind` its type key, `label` its title when it was written.
/// The editor shows the current title, so a rename needs no rewrite.
pub const MENTION: &str = "mention";
/// Kinds of a framed quote (`> [!warning]` in Markdown).
pub const CALLOUTS: &[&str] = &["note", "tip", "important", "warning", "caution"];
/// Widest merge of a table cell, both ways.
pub const CELL_SPAN_MAX: i64 = 50;

/// Is `value` an acceptable value of attribute `key` of a mention?
pub fn mention_attr_ok(key: &str, value: &str) -> bool {
    match key {
        "object" => Uuid::parse_str(value).is_ok(),
        "kind" => {
            (1..=64).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        }
        "label" => value.chars().count() <= MAX_TITLE_CHARS,
        _ => false,
    }
}

/// In-app address of a page: what a link written on existing text points to.
pub fn page_href(id: Uuid) -> String {
    format!("/pages?id={id}")
}

/// The page a link target points to, if it is one of this app's pages.
pub fn page_of_href(href: &str) -> Option<Uuid> {
    let id = href.trim().strip_prefix("/pages?id=")?;
    Uuid::parse_str(id.split(['&', '#']).next()?).ok()
}

/// Address of an object: the link of a mention in Markdown, its type key as link title.
pub fn object_href(id: Uuid) -> String {
    format!("/ontology/object/{id}")
}

/// The object a link target points to, if it is the sheet of one.
pub fn object_of_href(href: &str) -> Option<Uuid> {
    Uuid::parse_str(href.trim().strip_prefix("/ontology/object/")?).ok()
}

/// Pages of the app that show one object: the API path that creates it, the page its id ends.
pub const OBJECT_PAGES: &[(&str, &str)] = &[
    ("/api/v1/cases", "/cases/"),
    ("/api/v1/charts", "/charts?id="),
    ("/api/v1/dashboards", "/dashboards?id="),
    ("/api/v1/detection-rules", "/detection-rules?id="),
    ("/api/v1/docs", "/pages?id="),
    ("/api/v1/flows", "/flows?id="),
    ("/api/v1/functions", "/functions?id="),
    ("/api/v1/lab/projects", "/lab/"),
    ("/api/v1/media", "/media/"),
    ("/api/v1/mt5/terminals", "/mt5-terminals/"),
    ("/api/v1/notebooks", "/notebooks?id="),
    ("/api/v1/ontology/objects", "/ontology/object/"),
    ("/api/v1/ontology/scenarios", "/scenarios?id="),
];

/// The page of the object `id` that a write on `path` (`/api/v1/flows/{id}`) answered. `None`
/// for a path below the object: its answer may carry the id of something else.
pub fn written_page(path: &str, id: &str) -> Option<String> {
    let (_, page) = OBJECT_PAGES.iter().find(|(api, _)| {
        path.strip_prefix(api).is_some_and(|rest| {
            rest.is_empty() || (rest.starts_with("/{") && !rest[1..].contains('/'))
        })
    })?;
    Some(format!("{page}{id}"))
}

/// Live block (analysis.md D831): a SQL query or a calculation on objects,
/// computed at display under the reader's rights. All its attributes are strings.
pub const LIVE_BLOCK: &str = "live_block";
/// What a live block computes: `sql` (analysis D825) or `objects` (D579).
pub const LIVE_SOURCES: &[&str] = &["sql", "objects"];
pub const LIVE_TITLE_MAX: usize = 200;
/// Length of the JSON of the calculation on objects.
pub const LIVE_QUERY_MAX: usize = 16 * 1024;

/// Is `value` an acceptable value of attribute `key` of a live block?
pub fn live_attr_ok(key: &str, value: &str) -> bool {
    match key {
        "bid" => {
            (1..=64).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }
        "source" => LIVE_SOURCES.contains(&value),
        "sql" => value.len() <= crate::analysis::SQL_MAX_BYTES,
        "query" => {
            value.is_empty()
                || (value.len() <= LIVE_QUERY_MAX
                    && serde_json::from_str::<crate::ontology::aggregate::AggregateQuery>(value)
                        .is_ok())
        }
        "title" => value.chars().count() <= LIVE_TITLE_MAX,
        _ => false,
    }
}

/// The attributes of a live block, as the editor reports them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveBlock {
    pub bid: String,
    pub source: String,
    pub sql: String,
    pub query: String,
    pub title: String,
}

impl LiveBlock {
    /// The calculation on objects, when the block holds a valid one.
    pub fn aggregate(&self) -> Option<crate::ontology::aggregate::AggregateQuery> {
        (self.source == "objects")
            .then(|| serde_json::from_str(&self.query).ok())
            .flatten()
    }
}

/// ProseMirror mark types (formatting attributes of a `Y.XmlText`).
pub const MARKS: &[&str] = &[
    "em",
    "strong",
    "code",
    "link",
    "strike",
    "underline",
    "highlight",
];

/// Attributes of the `link` mark.
pub const LINK_ATTRS: &[&str] = &["href", "title"];

/// URL schemes a link may use (R11–R13); relative app paths start with `/`.
pub const LINK_SCHEMES: &[&str] = &["http:", "https:", "mailto:"];

/// Largest single update accepted on the websocket (a version restore or
/// a Markdown import of a large page is one update).
pub const MAX_UPDATE_BYTES: usize = 2 * 1024 * 1024;
/// Largest encoded page state accepted (all history included).
pub const MAX_DOC_BYTES: usize = 8 * 1024 * 1024;
/// Title length (column `docs.title`).
pub const MAX_TITLE_CHARS: usize = 255;
/// Named version label length (column `doc_versions.label`).
pub const MAX_VERSION_LABEL_CHARS: usize = 255;

/// Comment body length (P12).
pub const MAX_COMMENT_CHARS: usize = 4000;
/// Encoded anchor (two Yjs relative positions, base64) length.
pub const MAX_ANCHOR_CHARS: usize = 1024;
/// Quoted text kept with a thread (longer selections are cut).
pub const MAX_QUOTE_CHARS: usize = 300;

/// Is `href` an allowed link target?
pub fn link_allowed(href: &str) -> bool {
    let h = href.trim();
    (h.starts_with('/') && !h.starts_with("//"))
        || LINK_SCHEMES
            .iter()
            .any(|s| h.len() > s.len() && h[..s.len()].eq_ignore_ascii_case(s))
}

/// Allowed attributes of node `name`, `None` for an unknown node.
pub fn node_attrs(name: &str) -> Option<&'static [&'static str]> {
    NODES.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn page_links_and_mentions_are_recognized() {
        let id = Uuid::from_u128(7);
        assert_eq!(object_of_href(&object_href(id)), Some(id));
        assert_eq!(object_of_href(&page_href(id)), None);
        assert_eq!(page_of_href(&page_href(id)), Some(id));
        assert_eq!(page_of_href(&format!("/pages?id={id}&x=1")), Some(id));
        assert_eq!(page_of_href(&format!("https://x.io/pages?id={id}")), None);
        assert_eq!(page_of_href("/pages?id="), None);
        assert!(mention_attr_ok("object", &id.to_string()));
        assert!(!mention_attr_ok("object", "javascript:1"));
        assert!(mention_attr_ok("kind", "work_order") && !mention_attr_ok("kind", "a b"));
        assert!(!mention_attr_ok("label", &"x".repeat(MAX_TITLE_CHARS + 1)));
        assert!(!mention_attr_ok("onclick", "x"));
    }

    #[test]
    fn live_block_attributes_are_bounded() {
        assert!(live_attr_ok("bid", "3f2a-91"));
        assert!(!live_attr_ok("bid", "<b>"));
        assert!(live_attr_ok("source", "sql") && !live_attr_ok("source", "html"));
        assert!(live_attr_ok("query", ""));
        assert!(live_attr_ok(
            "query",
            r#"{"metrics":[{"key":"value","op":"count"}]}"#
        ));
        assert!(!live_attr_ok("query", "{not json"));
        assert!(!live_attr_ok("title", &"x".repeat(LIVE_TITLE_MAX + 1)));
        assert!(!live_attr_ok("onclick", "x"));
    }
}

/// One page in a list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocSummary {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "uuid"))]
    pub id: Uuid,
    pub title: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// `POST /api/v1/docs`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateDoc {
    pub title: String,
    /// Key of a page template of an installed pack (O43); absent = blank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Markdown the page starts with (titles, lists, tables, code), as the
    /// editor's import does; exclusive with `template`. Up to 256 KiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    /// Language of the template's text (`fr-FR`…); default English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

/// `PATCH /api/v1/docs/{id}` (rename; the content goes through the
/// websocket).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PatchDoc {
    pub title: String,
}

/// One named version (P5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocVersionSummary {
    pub version_number: i64,
    pub label: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    /// Flow that wrote it (`page_write`, D209).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<i64>,
    #[serde(flatten)]
    pub provenance: crate::provenance::Provenance,
}

/// `POST /api/v1/docs/{id}/versions`: freezes the current content.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateDocVersion {
    pub label: String,
}

/// `GET /api/v1/docs/{id}/versions/{n}`: frozen Yjs state (v1 encoding,
/// base64), opened read-only by the editor for viewing, diff and restore.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocVersionState {
    pub version_number: i64,
    pub label: String,
    pub state_b64: String,
}

/// `GET /api/v1/docs/{id}/text`: the live page as markdown, for a reader
/// that cannot open the Yjs state (an app, the SDK, an MCP client).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocText {
    pub title: String,
    /// Latest named version; `None` before the first one.
    pub version_number: Option<i64>,
    pub markdown: String,
}

/// Text around a link or a mention: `before`, the text itself, `after`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocSnippet {
    pub before: String,
    pub highlight: String,
    pub after: String,
}

/// A page that links to another one, or names it without a link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocReference {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "uuid"))]
    pub id: Uuid,
    pub title: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
    /// Each place, in reading order (at most [`MAX_REFERENCE_SNIPPETS`]).
    pub snippets: Vec<DocSnippet>,
}

/// `POST /api/v1/docs/{id}/unlinked-mentions`: the page whose text gets the links.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkMentions {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "uuid"))]
    pub page_id: Uuid,
}

/// Answer of [`LinkMentions`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkedMentions {
    /// Places turned into links; 0 when the text changed meanwhile.
    pub linked: usize,
}

pub const MAX_REFERENCE_SNIPPETS: usize = 5;

/// One comment (P12). A thread root has `parent_id = None` and carries the
/// anchor; replies point to their root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DocComment {
    pub id: i64,
    pub parent_id: Option<i64>,
    /// Opaque anchor written by the editor (Yjs relative positions).
    pub anchor: Option<String>,
    pub quote: Option<String>,
    pub body: String,
    /// Display name of the author, if still known.
    pub author: Option<String>,
    /// The caller wrote it (may edit and delete it).
    pub mine: bool,
    pub resolved: bool,
    /// Named version current when the comment was posted.
    pub version_number: Option<i64>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// `POST /api/v1/docs/{id}/comments`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateDocComment {
    pub body: String,
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub anchor: Option<String>,
    #[serde(default)]
    pub quote: Option<String>,
}

/// `PATCH /api/v1/docs/{id}/comments/{cid}`: new body (author only) and/or
/// resolved state (thread roots).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PatchDocComment {
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub resolved: Option<bool>,
}

/// How a `page_write` node writes (D209).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageWriteMode {
    /// A new page per message, titled from the template.
    #[default]
    NewPage,
    /// Appended at the end of one existing page.
    Append,
}

/// Config of the `page_write` flow node (vision.md D209).
/// Templates (`title`, `version_label`) accept `{date}`, `{time}`,
/// `{week}` (UTC at write time).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageWriteConfig {
    #[serde(default)]
    pub mode: PageWriteMode,
    /// Title of each new page (`new_page`).
    #[serde(default)]
    pub title: String,
    /// The page appended to (`append`).
    #[serde(default)]
    pub page_id: String,
    /// Dotted path of the Markdown inside `msg.payload`.
    #[serde(default = "default_text_field")]
    pub text_field: String,
    /// Label of the named version created after each write.
    #[serde(default = "default_version_label")]
    pub version_label: String,
}

fn default_text_field() -> String {
    "text".into()
}

fn default_version_label() -> String {
    "{date}".into()
}

impl Default for PageWriteConfig {
    fn default() -> Self {
        Self {
            mode: PageWriteMode::NewPage,
            title: String::new(),
            page_id: String::new(),
            text_field: default_text_field(),
            version_label: default_version_label(),
        }
    }
}

impl PageWriteConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        match self.mode {
            PageWriteMode::NewPage => {
                let n = self.title.trim().chars().count();
                if n == 0 || n > MAX_TITLE_CHARS {
                    return Some((
                        "page_write_title_invalid",
                        format!("write a title of 1 to {MAX_TITLE_CHARS} characters"),
                    ));
                }
            }
            PageWriteMode::Append => {
                if Uuid::parse_str(self.page_id.trim()).is_err() {
                    return Some(("page_write_page_missing", "pick a page".into()));
                }
            }
        }
        let path_ok = !self.text_field.trim().is_empty()
            && self.text_field.len() <= 128
            && self
                .text_field
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        let label_n = self.version_label.trim().chars().count();
        if !path_ok || label_n == 0 || label_n > MAX_VERSION_LABEL_CHARS {
            return Some((
                "page_write_options_invalid",
                "text path made of letters, digits, _ - . and a version label of 1 to 255 characters".into(),
            ));
        }
        None
    }
}

/// Which version a `page_pdf` node renders (D209).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PagePdfSource {
    /// `payload.page_id` + `payload.version` (what `page_write` emits).
    #[default]
    Message,
    /// The latest version of `page_id` allowed to leave (approved, or
    /// without AI text) not yet exported by this node.
    LatestSendable,
}

/// Config of the `page_pdf` flow node (D209, D210).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PagePdfConfig {
    #[serde(default)]
    pub source: PagePdfSource,
    /// The page (`latest_sendable`).
    #[serde(default)]
    pub page_id: String,
    /// An AI version waits for a person's approval (D210); off = sent with
    /// a "not reviewed" notice.
    #[serde(default = "default_true")]
    pub require_approval: bool,
    /// Language of the PDF words (`fr`, else English).
    #[serde(default)]
    pub language: String,
}

fn default_true() -> bool {
    true
}

impl Default for PagePdfConfig {
    fn default() -> Self {
        Self {
            source: PagePdfSource::Message,
            page_id: String::new(),
            require_approval: true,
            language: String::new(),
        }
    }
}

impl PagePdfConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        if self.source == PagePdfSource::LatestSendable
            && Uuid::parse_str(self.page_id.trim()).is_err()
        {
            return Some(("page_pdf_page_missing", "pick a page".into()));
        }
        if self.language.len() > 16
            || !self
                .language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Some((
                "page_pdf_options_invalid",
                "language as a short code (fr, en)".into(),
            ));
        }
        None
    }
}

/// `POST /internal/flow/page-pdf` (D209).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PagePdfRequest {
    /// The deployed node: with its flow, what "already exported" means.
    pub node: crate::ontology::flow::FlowNodeRef,
    pub source: PagePdfSource,
    pub page_id: String,
    /// The version (`message` source).
    #[serde(default)]
    pub version: Option<i64>,
    pub require_approval: bool,
    #[serde(default)]
    pub language: String,
}

/// What `page_pdf` got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PagePdfStatus {
    /// The PDF is in the media library.
    Ready,
    /// An AI version waits for a person's approval in Pages.
    NeedsApproval,
    /// `latest_sendable`: nothing new since the last export.
    NothingNew,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PagePdfResponse {
    pub status: PagePdfStatus,
    pub page_id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub title: String,
    /// Media asset of the PDF (`ready`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

/// Largest Markdown a flow writes in one message, chars.
pub const MAX_FLOW_MARKDOWN: usize = 100_000;

/// `POST /internal/flow/page-write` (D209): the deployed node that writes
/// (its source, D1066) and what it writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageWriteRequest {
    pub node: crate::ontology::flow::FlowNodeRef,
    #[serde(flatten)]
    pub page: PageWrite,
}

/// Text written into a page, with a named version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageWrite {
    pub mode: PageWriteMode,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub page_id: String,
    pub markdown: String,
    pub version_label: String,
    /// The Markdown holds AI-generated text (`payload.ai_generated`).
    #[serde(default)]
    pub ai_generated: bool,
    /// The model that wrote it (`payload.model`).
    #[serde(default)]
    pub ai_model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageWriteResponse {
    pub page_id: String,
    pub title: String,
    /// Number of the named version created.
    pub version: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_pdf_check() {
        let mut c = PagePdfConfig::default();
        assert!(c.require_approval && c.check().is_none());
        c.source = PagePdfSource::LatestSendable;
        assert_eq!(c.check().unwrap().0, "page_pdf_page_missing");
        c.page_id = "00000000-0000-0000-0000-000000000001".into();
        assert!(c.check().is_none());
    }

    #[test]
    fn page_write_check() {
        let mut c = PageWriteConfig::default();
        assert_eq!(c.check().unwrap().0, "page_write_title_invalid");
        c.title = "Weekly report {date}".into();
        assert!(c.check().is_none());
        c.mode = PageWriteMode::Append;
        assert_eq!(c.check().unwrap().0, "page_write_page_missing");
        c.page_id = "00000000-0000-0000-0000-000000000001".into();
        c.text_field = String::new();
        assert_eq!(c.check().unwrap().0, "page_write_options_invalid");
    }

    #[test]
    fn links_are_allowlisted() {
        for ok in ["https://pnex.io", "HTTP://x", "mailto:a@b.c", "/devices/3"] {
            assert!(link_allowed(ok), "{ok}");
        }
        for ko in [
            "javascript:alert(1)",
            "data:text/html,x",
            "//evil.io",
            "https:",
            "vbscript:x",
            "",
        ] {
            assert!(!link_allowed(ko), "{ko}");
        }
    }

    #[test]
    fn node_lookup() {
        assert_eq!(node_attrs("heading"), Some(&["level"][..]));
        assert_eq!(node_attrs("iframe"), None);
    }
}
