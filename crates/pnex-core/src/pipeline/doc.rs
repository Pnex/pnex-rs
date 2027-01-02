//! The pipeline document (pipelines.md D934–D936): closed steps, each
//! reading a working table by name and writing one. The backend parses the
//! YAML into JSON; this module checks it.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::ontology::import::{LinkMap, ObjectMap};

pub const KEY_MAX: usize = 63;
pub const STEPS_MAX: usize = 60;
pub const HOSTS_MAX: usize = 20;
pub const STRING_MAX: usize = 2048;
pub const SQL_MAX_BYTES: usize = 64 * 1024;
pub const COLUMNS_MAX: usize = 200;
pub const AXES_MAX: usize = 4;
pub const VALUES_MAX: usize = 1000;
pub const TESTS_MAX: usize = 20;
pub const AFTER_MAX: usize = 20;
/// Parts of one file at most.
pub const PARTS_MAX: usize = 100;

/// A pipeline as written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Hosts the pipeline may call (D942); every fetched address must carry one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// Addresses held by the org's own objects (`news_source.url`) whose
    /// hosts may be fetched too (D975). Never sent a secret: a vault key
    /// goes to `hosts` only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_hosts: Vec<ObjectsAxis>,
    pub steps: Vec<Step>,
    /// When it runs on its own: one run per this duration (`5m`, `1h`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// Large files (a day of AIS, a year of sales): runs only for an org
    /// whose table quota a platform administrator set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub large: bool,
    /// Pipelines it runs after, besides the tables it reads (D946): keys of
    /// its pack's, or names of the org's for an org's pipeline (D1050).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// `<pack>.<key>` of settings that must hold a value: while one is
    /// empty, a run reads and writes nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<TestCase>,
    /// Runs and items at once, 1 and 1 when absent, bounded by the org's
    /// cap (D1086).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<Concurrency>,
}

/// What a document allows at once (D1086).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Concurrency {
    /// Runs of the pipeline at once.
    #[serde(default = "one")]
    pub runs: u32,
    /// Items one run reads at once.
    #[serde(default = "one")]
    pub items: u32,
}

fn one() -> u32 {
    1
}

impl Default for Concurrency {
    fn default() -> Self {
        Concurrency { runs: 1, items: 1 }
    }
}

/// The most a document may declare; the org's cap bounds it further.
pub const CONCURRENCY_MAX: u32 = 64;

impl Concurrency {
    /// The smaller of each part: a document, an org's lower value, a cap.
    pub fn min(self, other: Concurrency) -> Concurrency {
        Concurrency {
            runs: self.runs.min(other.runs),
            items: self.items.min(other.items),
        }
    }
}

/// One closed step (D936).
// Parsed once per pipeline, a handful per document: boxing buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Enumerate(Enumerate),
    Fetch(Fetch),
    Connector(Connector),
    Browse(Browse),
    Extract(Extract),
    Unpack(Unpack),
    Read(Read),
    Sql(Sql),
    Stream(Stream),
    Call(Call),
    Model(Model),
    Write(Write),
}

/// Rows from settings, periods, objects or a range, crossed (D936).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Enumerate {
    #[serde(rename = "as")]
    pub as_: String,
    /// Crosses the axes with each row of this table (the hours of each day);
    /// an axis may then name the row's columns in its `from` and `to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_each: Option<String>,
    pub cross: Vec<Axis>,
    /// Keep a state per row between runs (D937).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub track: bool,
    /// Rows a run takes at most; the others wait for the next run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_run: Option<u32>,
    /// What a row that wrote nothing means (D937).
    #[serde(default)]
    pub empty: Empty,
    /// `retry`: days before such a row is asked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_days: Option<u32>,
    /// Days before a row already read is read again; absent = read once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again_days: Option<u32>,
    /// The periods axis progress is counted on (`as`); absent: the widest
    /// one (D1087).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
}

impl Enumerate {
    /// Columns its rows hold, as far as the document tells: each axis' own,
    /// its `asked` and `derive` columns and its objects' title and columns.
    pub fn columns(&self) -> Vec<String> {
        let mut out = Vec::new();
        for a in &self.cross {
            out.push(a.as_.clone());
            out.extend(a.asked.iter().flatten().cloned());
            out.extend(a.derive.keys().cloned());
            if let Some(o) = &a.objects {
                out.extend(o.title.iter().chain(&o.columns).cloned());
            }
        }
        out
    }

    /// The periods axis progress and coverage are counted on (D1087): the
    /// one `progress` names, or the widest; `None` without a periods axis.
    pub fn progress_axis(&self) -> Option<&Axis> {
        match &self.progress {
            Some(name) => self
                .cross
                .iter()
                .find(|a| &a.as_ == name && a.periods.is_some()),
            None => self
                .cross
                .iter()
                .filter(|a| a.periods.is_some())
                .max_by_key(|a| a.periods.map(Period::width)),
        }
    }
}

/// One axis: exactly one of `values`, `setting`, `periods`, `objects`, `range`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Axis {
    /// Column name of this axis in the rows.
    #[serde(rename = "as")]
    pub as_: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    /// `<pack>.<key>` of a comma-separated setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periods: Option<Period>,
    /// First period, `YYYY[-MM[-DD[THH]]]`, or relative to the run:
    /// `this_year`, `this_month`, `today`, `-12m`, `-7d`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// `<pack>.<key>` of a setting holding the first period; `from` when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_setting: Option<String>,
    /// Values matching one of these globs are left out (`bis:*`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Keeps the part of each value before this separator
    /// (`VIXCLS:diff:volatility` → `VIXCLS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<String>,
    /// Setting values in upper or lower case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<Case>,
    /// Leaves out the period not finished yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed_only: bool,
    /// End of the periods, excluded: same forms as `from`, or a template of
    /// the row (`{{day_end}}`). Now when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Columns derived from the value by globs, the first that matches
    /// (`scale: [["*JPY", "3"], ["??????", "5"]]`); a value no glob of a
    /// column matches is left out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub derive: BTreeMap<String, Vec<[String; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects: Option<ObjectsAxis>,
    /// Integers from the first to the last, both included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[i64; 2]>,
    /// The values the start of the run gives (a route asking a navigation
    /// for one object, D996), with these other columns of each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    Upper,
    Lower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Year,
    /// Three months from January, April, July or October (`2026-Q4`).
    Quarter,
    Month,
    /// ISO week, from Monday (`2026-W49`).
    Week,
    Day,
    Hour,
}

impl Period {
    /// Rank of its step, the widest last: the widest periods axis is the
    /// progress axis (D1087).
    pub fn width(self) -> u8 {
        match self {
            Period::Hour => 0,
            Period::Day => 1,
            Period::Week => 2,
            Period::Month => 3,
            Period::Quarter => 4,
            Period::Year => 5,
        }
    }
}

/// The values of a property on the org's live objects of a type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObjectsAxis {
    #[serde(rename = "type")]
    pub type_key: String,
    pub property: String,
    /// Only the objects whose property holds one of the values
    /// (`{ status: [active] }`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub only: BTreeMap<String, Vec<String>>,
    /// Only the objects holding an open link of one of these types, either
    /// way (a certifier's network, not every company known).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
    /// Only the objects (with `linked`: linked to one) whose property holds
    /// a code of a setting; an empty setting filters nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codes: Option<CodesFilter>,
    /// Column receiving the object's title besides its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Other properties of the object, each in a column of its name (empty
    /// when the object has none). The axis property should be unique.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
}

/// Codes of a comma-separated setting compared, upper-cased, to a property.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodesFilter {
    /// `<pack>.<key>`.
    pub setting: String,
    pub property: String,
}

impl ObjectsAxis {
    /// How a run's inputs and a test case name these values:
    /// `type.property`, then `?property=value,value` per filter.
    pub fn key(&self) -> String {
        let mut k = format!("{}.{}", self.type_key, self.property);
        for (p, values) in &self.only {
            k.push_str(&format!("?{p}={}", values.join(",")));
        }
        if !self.linked.is_empty() {
            k.push_str(&format!("?linked={}", self.linked.join(",")));
        }
        if let Some(c) = &self.codes {
            k.push_str(&format!("?{}~{}", c.property, c.setting));
        }
        if !self.columns.is_empty() {
            k.push_str(&format!("?columns={}", self.columns.join(",")));
        }
        k
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    #[default]
    Get,
    Post,
}

/// What an empty answer means (D937).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Empty {
    /// Nothing to read there, for good.
    Settled,
    /// Asked again after `retry_days`.
    #[default]
    Retry,
}

/// One HTTP request per row (D936), or one when `for_each` is absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fetch {
    #[serde(rename = "as")]
    pub as_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_each: Option<String>,
    /// Address template.
    pub url: String,
    #[serde(default)]
    pub method: Method,
    /// `post`: column of the row holding the form fields (an object).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form_from: Option<String>,
    /// `post`: column of the row holding a JSON body, sent as
    /// `application/json` (instead of `form_from`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_from: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    /// One call per this duration on the host (D938), `250ms`, `5m`…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    /// Asks page after page, each with its number in a parameter, until an
    /// answer holds no record or the last page allowed. Rows get `page`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<Pages>,
    /// A `404` is an empty answer, not a failure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing_is_empty: bool,
    /// Headers sent, templates of the row and settings (`User-Agent` with
    /// the org's declared contact). Never a secret.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// A key of the org's vault (D942), sent only to the document's hosts.
    /// Only a pipeline shipped in a pack may name one: an org's own document
    /// reaches a secret through a connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<FetchSecret>,
    /// A key of the org's vault holding an http(s) proxy URL the requests go
    /// through (a source blocked in the org's country). Unset in the vault:
    /// direct. Only a shipped pipeline may name one, as `secret`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// Same bytes as the last run: the rest of the pipeline is skipped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_if_unchanged: bool,
    /// Address template of the SHA-256 published next to the file
    /// (`<hex>  <name>`): a file that differs is refused; a missing one is
    /// read unchecked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// The file is these parts joined in order, each named by `{{part}}` in
    /// the address (a tar split in pieces of 2 GB); a missing part after the
    /// first ends it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
}

/// Page numbers of a JSON answer (D936).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pages {
    /// Query parameter holding the page number.
    pub param: String,
    /// Number of the first page (some sources count from 0).
    #[serde(default = "first_page")]
    pub from: u32,
    /// JSON pointer of the records array; empty or absent = the last page.
    pub until: String,
    /// Pages asked at most per row.
    pub max: u32,
    /// Records per page when the parameter is a range of records
    /// (`0-149`, `150-299`…) rather than a page number; a page with fewer
    /// records is the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
}

/// Pages a fetch may ask per row.
pub const PAGES_MAX: u32 = 1000;

fn first_page() -> u32 {
    1
}

/// Where a vault key goes: exactly one of a query parameter or a header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FetchSecret {
    /// Name of the org's vault secret, sent as it is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Or a token the org's user and password get first (OAuth2 password
    /// grant), sent in `header`; it never reaches a working table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Put before the key in the header (`Token`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
}

/// How a fetch gets its token: a form posted to `url` with the org's
/// vault secrets `user` and `password` (as `username` and `password`, or as
/// `client_id` and `client_secret` for `client_credentials`) and fixed
/// `fields`; the token is the answer's JSON field `field`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenGrant {
    #[serde(default, skip_serializing_if = "GrantKind::is_password")]
    pub kind: GrantKind,
    pub url: String,
    pub user: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
    #[serde(default = "token_field")]
    pub field: String,
}

/// OAuth2 grant of a [`TokenGrant`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum GrantKind {
    #[default]
    Password,
    ClientCredentials,
}

impl GrantKind {
    fn is_password(&self) -> bool {
        *self == GrantKind::Password
    }

    /// Form names of the user and the password secrets.
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            GrantKind::Password => ("username", "password"),
            GrantKind::ClientCredentials => ("client_id", "client_secret"),
        }
    }
}

fn token_field() -> String {
    "access_token".into()
}

/// One read of a connector of the org (D352, D793, D795): a database query,
/// a REST request, or the calls a webhook received. Its working table has
/// one row whose `file` holds the result as CSV, for a `read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Connector {
    #[serde(rename = "as")]
    pub as_: String,
    /// The connector's name on the Connectors tab.
    pub name: String,
    /// Database connectors: one read-only statement.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    /// REST connectors: the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<crate::connectors::rest::RestQuery>,
    /// Git connectors: the repositories whose history is read (D1368). Gives a
    /// row per repository, `repo` and its git bundle; none when no branch moved
    /// since the last run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<crate::connectors::git::GitQuery>,
    /// MongoDB connectors: the collection, its aggregation pipeline and the columns kept
    /// (D1633).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mongodb: Option<crate::connectors::mongo::MongoQuery>,
    /// Elasticsearch and OpenSearch connectors: the index, its search in JSON and the
    /// columns kept (D1635).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elasticsearch: Option<crate::connectors::search::SearchQuery>,
    /// A saved named request of that connector, in place of `query` or `rest` (D1170).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<CitedRequest>,
    /// Read only what is past the last value a run kept (D794).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<crate::connectors::CursorSpec>,
    /// REST and git connectors: one call per this duration (`500ms`, `2s`) on
    /// the connector, for all the pipelines that say it (D938, D1379).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
}

/// The longest wait between two calls of a connector.
pub const CONNECTOR_EVERY_MAX_MS: u64 = 60_000;

/// A saved request that reads, and the values this step gives it (D1170).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CitedRequest {
    /// The id shown on its page: a UUID, or `<pack>.<key>` for a pack's request.
    pub id: String,
    /// The version read. A pack's request follows its pack and has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub params: serde_json::Map<String, serde_json::Value>,
}

/// Navigation actions (agents.md D323) played per row (D936).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Browse {
    #[serde(rename = "as")]
    pub as_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_each: Option<String>,
    /// Host of the site; must be one of the document's `hosts`.
    pub site: String,
    /// `required`: plays on a browser agent of the org (D782).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub steps: Vec<crate::site_recipe::Step>,
    /// `false`: the extracts of the navigation are erased once the run
    /// resumed with them (D995).
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub keep: bool,
    /// Browser endpoint of the org to play on (its name); the org default,
    /// else the platform browser, when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// How long the run files (screenshots, PDFs) are kept, D161 wire
    /// format (`none`, `days:N`, `keep`); 30 days when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captures: Option<String>,
}

/// Rows drawn from the files of a table: exactly one of the kinds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Extract {
    #[serde(rename = "as")]
    pub as_: String,
    pub from: String,
    /// Links of a page: `href` of the elements this selector finds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<String>,
    /// The fields and action of the form this selector finds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<String>,
    /// JSON pointer of an array of records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<String>,
    /// Pattern with named groups; one row per match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,
    /// The readable text of a page, hidden parts left out, in a column
    /// `text`: one row per file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text: bool,
    /// Keeps the rows whose column matches a glob.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub r#where: BTreeMap<String, String>,
    /// Keeps the one row with the highest value of this column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_by: Option<String>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Archive {
    /// From the first bytes.
    #[default]
    Auto,
    Zip,
    Tar,
    Gzip,
    Lzma,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Unpack {
    #[serde(rename = "as")]
    pub as_: String,
    pub from: String,
    #[serde(default)]
    pub format: Archive,
    /// Globs of the entries kept; empty = all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Csv,
    Json,
    Xml,
    /// A web page: its JSON-LD objects (`/ld`), meta tags (`/meta`) and
    /// links (`/links`).
    Html,
    Ical,
    Lines,
    Binary,
    /// A sheet of a spreadsheet (`xlsx`, `xls`, `ods`), read as a CSV.
    Xlsx,
    /// Columns by their name; only those asked are read.
    Parquet,
    /// A git bundle (code-map.md D1368): `records` is one of [`GIT_RECORDS`];
    /// without `columns`, all of them, typed.
    Git,
    /// The source files of a git bundle taken with `contents` (D1369):
    /// `records` is one of [`CODE_RECORDS`]; same rule for `columns`.
    Code,
}

/// What the `git` format reads.
pub const GIT_RECORDS: [&str; 3] = ["commits", "changes", "files"];

/// What the `code` format reads.
pub const CODE_RECORDS: [&str; 7] = [
    "files",
    "symbols",
    "references",
    "links",
    "names",
    "passages",
    "contents",
];

impl Format {
    /// What `records` may name, for a format that has its own list.
    pub fn record_names(self) -> &'static [&'static str] {
        match self {
            Format::Git => &GIT_RECORDS,
            Format::Code => &CODE_RECORDS,
            _ => &[],
        }
    }
}

impl Read {
    /// This read with every column its records give, when it names none.
    pub fn with_record_columns(&self) -> Read {
        let mut r = self.clone();
        if r.columns.is_empty() {
            r.columns = record_columns(r.format, r.records.as_deref().unwrap_or_default());
        }
        r
    }
}

/// The columns of a record of the `git` or `code` format.
fn record_columns(format: Format, records: &str) -> Vec<Column> {
    use ColumnType::{Integer, Json, Text, Timestamp};
    const CODE: [(&str, ColumnType); 6] = [
        ("repo", Text),
        ("branch", Text),
        ("head", Text),
        ("path", Text),
        ("blob", Text),
        ("language", Text),
    ];
    let own: &[(&str, ColumnType)] = match (format, records) {
        (Format::Code, "files") => &[
            ("state", Text),
            ("bytes", Integer),
            ("lines", Integer),
            ("masked", Integer),
        ],
        (Format::Code, "symbols") => &[
            ("kind", Text),
            ("name", Text),
            ("scope", Text),
            ("full_name", Text),
            ("line", Integer),
            ("end_line", Integer),
            ("signature", Text),
        ],
        (Format::Code, "references") => &[
            ("kind", Text),
            ("name", Text),
            ("qualifier", Text),
            ("in_symbol", Text),
            ("line", Integer),
        ],
        (Format::Code, "links") => &[
            ("kind", Text),
            ("name", Text),
            ("in_symbol", Text),
            ("line", Integer),
            ("target", Text),
            ("target_path", Text),
            ("target_line", Integer),
            ("level", Text),
        ],
        (Format::Code, "names") => &[
            ("kind", Text),
            ("role", Text),
            ("name", Text),
            ("written", Text),
            ("in_symbol", Text),
            ("line", Integer),
        ],
        (Format::Code, "passages") => &[
            ("line", Integer),
            ("end_line", Integer),
            ("symbol", Text),
            ("text", Text),
        ],
        (Format::Code, "contents") => &[("text", Text), ("masked", Integer)],
        (Format::Git, "commits") => &[
            ("repo", Text),
            ("sha", Text),
            ("parents", Json),
            ("author", Text),
            ("author_email", Text),
            ("authored_at", Timestamp),
            ("committer", Text),
            ("committed_at", Timestamp),
            ("subject", Text),
            ("message", Text),
            ("co_authors", Json),
            ("tickets", Json),
            ("branches", Json),
        ],
        (Format::Git, "changes") => &[
            ("repo", Text),
            ("sha", Text),
            ("path", Text),
            ("change", Text),
            ("kind", Text),
            ("blob", Text),
            ("previous_path", Text),
            ("previous_blob", Text),
        ],
        (Format::Git, "files") => &[
            ("repo", Text),
            ("branch", Text),
            ("head", Text),
            ("path", Text),
            ("kind", Text),
            ("blob", Text),
        ],
        _ => return Vec::new(),
    };
    let shared = match format {
        Format::Code => &CODE[..],
        _ => &[],
    };
    shared
        .iter()
        .chain(own)
        .map(|(name, kind)| Column {
            name: name.to_string(),
            kind: *kind,
            format: (*kind == Timestamp).then(|| "epoch_s".to_string()),
            optional: true,
            ..Default::default()
        })
        .collect()
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ColumnType {
    #[default]
    Text,
    Integer,
    Decimal,
    Float,
    Bool,
    Date,
    Timestamp,
    /// The value as JSON text (`at: "/"` = the whole record): an import's
    /// mapping reads it as nested fields (`rows: <column>`).
    Json,
}

/// A column of a read: where it is and what it holds (D939).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub name: String,
    /// CSV: header name or 0-based position, or a list of them joined by a
    /// space (a date and a time in two cells); JSON: pointer; XML: path;
    /// binary: byte offset. Absent = `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<serde_json::Value>,
    #[serde(default, rename = "type")]
    pub kind: ColumnType,
    /// chrono format of a date or a timestamp; RFC 3339 when absent;
    /// `epoch_s`, `epoch_ms`, `epoch_us`, or `epoch` (the unit read from the
    /// number of digits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// IANA zone (`America/New_York`) of a time written without an offset,
    /// daylight saving included; a fixed offset (`-05:00`) only when the
    /// source never moves its clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// Decimal places kept, exact (no float).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u32>,
    /// Binary: `u8`…`u64`, `i32`, `f32`, `f64`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    /// Binary: the stored integer divided by 10^`divide`; a number or a
    /// template of the row (`{{scale}}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divide: Option<String>,
    /// Binary timestamp: the instant (RFC 3339, or a template of the row,
    /// `{{hour_start}}`) the stored count of `format` units is added to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// An empty cell is null; refused otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// Cells read as empty, compared without case (`unknown`, `n/a`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub null_if: Vec<String>,
    /// Lowest and highest number kept; outside, the cell is null when the
    /// column is optional, else the row does not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
    /// Cell → value before it is typed (`True: sell`); a cell not listed
    /// takes the value of `"*"` when there is one (empty = no value), else
    /// stays as it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub map: BTreeMap<String, String>,
    /// The same value on every row of a file instead of a cell (`null` = a
    /// null of the type); a text may be a template of the file's row
    /// (`{{instrument}}`).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<serde_json::Value>,
}

/// Files → typed rows, by a format reader (D939).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Read {
    #[serde(rename = "as")]
    pub as_: String,
    pub from: String,
    pub format: Format,
    /// Glob of the entry read, when `from` holds several files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// CSV: whether the first line names the columns.
    #[serde(default)]
    pub header: Header,
    /// Spreadsheet: the sheet's name, or its position from 1; the first
    /// sheet when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<char>,
    /// `utf-8` or `latin1`; guessed when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// JSON pointer or XML path of the records. In JSON a `*` segment walks
    /// every value of an object or element of an array
    /// (`/facts/*/*/units/*/*`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<String>,
    /// JSON: names of the keys the `*` segments walk through, in order; a
    /// column reads one by its name (`at: concept`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    /// JSON: `records` is an object of arrays of one length, a record per
    /// position (`{"form": [..], "date": [..]}`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub columnar: bool,
    /// HTML: selector of the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// Binary: bytes of one record, and `big` or `little`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endian: Option<String>,
    /// Empty = every column as text, named as found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<Column>,
    /// Keeps the rows whose column (by its name above) matches one of the
    /// globs, before it is typed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub r#where: BTreeMap<String, Vec<String>>,
    /// A row that does not read is left out instead of failing the file
    /// (a position "not available" in a feed of millions).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_invalid: bool,
    /// CSV: `false` when quotes are plain characters (raw tab-separated
    /// exports), every line then splits on the delimiter alone.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub quoted: bool,
}

fn yes() -> bool {
    true
}

/// A field written `null` is `Some(Null)`, an absent one `None`.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(d).map(Some)
}

/// Whether the first CSV line names the columns: `true`, `false`, or `auto`
/// (a line whose typed cells do not read as their type).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Header {
    #[default]
    Yes,
    No,
    Auto,
}

impl Serialize for Header {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Header::Yes => s.serialize_bool(true),
            Header::No => s.serialize_bool(false),
            Header::Auto => s.serialize_str("auto"),
        }
    }
}

impl schemars::JsonSchema for Header {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Header".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "anyOf": [{ "type": "boolean" }, { "const": "auto" }] })
    }
}

impl<'de> Deserialize<'de> for Header {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::Bool(true) => Ok(Header::Yes),
            serde_json::Value::Bool(false) => Ok(Header::No),
            serde_json::Value::String(s) if s == "auto" => Ok(Header::Auto),
            _ => Err(serde::de::Error::custom("header: true, false or auto")),
        }
    }
}

/// A DataFusion query on working tables and tables of the org (D572).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sql {
    #[serde(rename = "as")]
    pub as_: String,
    /// SQL name → table of the org, besides the working tables.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, String>,
    /// SQL name of `tables` → its columns: a table the org does not hold
    /// yet reads as empty with them (text). Without it, a missing table
    /// makes the query give no row.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<String, Vec<String>>,
    pub sql: String,
}

/// A query that never ends, on the rows written to tables of the org (D1607). The
/// document holds it and one `write`, nothing else: it is started and stopped, not run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    #[serde(rename = "as")]
    pub as_: String,
    /// SQL name → table of the org it follows.
    pub tables: BTreeMap<String, StreamTable>,
    /// How late a row may come: a window closes that long after its end.
    #[serde(default = "stream_late")]
    pub late: String,
    /// One `SELECT`, with the windows `tumble`, `hop` and `session`.
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StreamTable {
    pub table: String,
    /// Column holding the time of a row.
    pub time: String,
}

fn stream_late() -> String {
    "10s".into()
}

/// Longest wait for a late row: the state holds every window still open.
pub const STREAM_LATE_MAX_MS: u64 = 3_600_000;
pub const STREAM_TABLES_MAX: usize = 4;

/// A Starlark or Luau function of the org or the pack, the last resort (D940).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Call {
    #[serde(rename = "as")]
    pub as_: String,
    pub from: String,
    pub function: String,
}

/// Asks the org's AI provider for the fields of a pack extractor in a text
/// column (markets-research.md D841): one row per item kept, its values and
/// quotes as JSON (`values`, `evidence`), the row's other columns kept. A
/// value whose quote is not in the text is dropped. Runs on the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Model {
    #[serde(rename = "as")]
    pub as_: String,
    pub from: String,
    /// `<name>` of the pack's `extractors`, or `<pack>/<name>`.
    pub extractor: String,
    /// Column holding the text (`text` by default).
    #[serde(default = "text_column")]
    pub text: String,
    /// Documents read at most per org and per UTC day (D845); the others
    /// wait for the next day.
    #[serde(default = "model_daily_max")]
    pub daily_max: u32,
}

fn text_column() -> String {
    "text".into()
}

fn model_daily_max() -> u32 {
    50
}

/// Where the rows end (D941): exactly one target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Write {
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<TableTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects: Option<ObjectsTarget>,
    /// Time ranges of the org (D182), upserted by `external_id`: columns
    /// `external_id`, `label`, `planned_start`, `planned_end`, `category`,
    /// `source_url`, `description`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ranges: Option<RangesTarget>,
    /// Proposals to validate (D371), never a direct write. Columns:
    /// `type_key`, `key_property`, `key` (the object, found by that
    /// property's value), `title`, `values` and `evidence` (JSON objects);
    /// a link also `link_type`, `to_type`, `to_property`, `to_key`. A row
    /// with `kind = object_create` proposes a new object instead, linked on
    /// acceptance when it names a link (D843).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposals: Option<ProposalsTarget>,
    /// Documents of the org (media), indexed by the document search, each
    /// found again by its `source_url` and linked to an object. Columns:
    /// `text`, `name`, `source_url`, and the object: `type_key`,
    /// `key_property`, `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaTarget>,
    /// Rows asked again of this same pipeline once the run ends, as a route
    /// asks them (the next query of a search, the next page of a list):
    /// the columns of its `asked` axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<AskTarget>,
    /// Detection rules of the org, from Sigma files (detection-rules.md D1471), each off
    /// when it is new. Columns of `records: contents`: `repo`, `branch`, `path`, `text`,
    /// `masked`. The rows are every rule wanted of the repository: one that is missing is
    /// gone from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detections: Option<DetectionsTarget>,
}

/// The detection rules of the org as a write target; nothing to set yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DetectionsTarget {}

/// Rows asked again of the pipeline; nothing to set yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskTarget {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaTarget {
    /// Link type from the object to the document.
    pub link_type: String,
    /// Where the documents come from (provenance, D281): `sec_edgar`.
    pub source: String,
    /// Property of the object that gets the document's id once kept (a
    /// text a flow has yet to read, D538).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<String>,
    /// Days the document is kept, then purged (captured texts, D333).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_days: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalsTarget {
    /// Who proposes (`markets.gleif`), shown with each proposal.
    pub origin: String,
    /// 0 to 100; a row's `confidence` column wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// The org's time ranges as a write target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RangesTarget {
    /// Prefix of the `external_id` of a calendar each run reads whole: a coming range the
    /// source no longer names is deleted. Nothing is when the run brings no coming range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdraw: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TableTarget {
    pub name: String,
    /// `replace`: each write is the whole table (the table an import syncs);
    /// `append` by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
    /// Column holding the repository of a row, with `replace` and one `git` step: a run
    /// takes only the repositories that moved and keeps the rows of the others. Every
    /// write then needs `by` or `key`, and no row may depend on two repositories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Columns naming a row: a row whose key the table already holds, or
    /// repeated in the run, is left out (a feed read again from its newest
    /// rows). Append only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key: Vec<String>,
    /// Blocking checks of the rows about to be written, as a transform's
    /// (D576): one that fails writes nothing. `max_drop_pct` needs `replace`.
    #[serde(default, skip_serializing_if = "crate::pipelines::Checks::is_empty")]
    pub checks: crate::pipelines::Checks,
    /// Days a replaced version stays readable through `as_of`, from 1 to
    /// 3650, as a transform's `retain_days`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_days: Option<u16>,
    /// Columns its compacted files are sorted by (D1125), set on the Table
    /// when it has none and holds every one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compact_sort: Vec<String>,
    /// The rows of every tracked row of a run go in one transaction at its end
    /// (D1333): a table keeps a bounded number of versions, and a run of many
    /// small files would push the older ones out within hours.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_per_run: bool,
}

/// The ontology sync (D577) of the D301 mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObjectsTarget {
    pub objects: Vec<ObjectMap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkMap>,
    /// `snapshot` closes the objects absent from the rows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub snapshot: bool,
    /// The rows are also dated values of an object written (D541).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observations: Option<crate::markets::ObservationTarget>,
    /// The column holding each record as JSON: its object, or each object
    /// of its array, is read as a record beside the row's other columns.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub json_column: String,
    /// The rows are the run member's own connections on this network
    /// (crm.md D999): also written into each team org where the member
    /// shares them, with a `knows` link from the member's person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<String>,
}

/// A replay test (D945): recorded answers, and what must come out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestCase {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Settings of the run, `<pack>.<key>` → value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, String>,
    /// Values of the org's live objects, `<type>.<property>` → values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub objects: BTreeMap<String, Vec<String>>,
    /// Same key → value → the axis' title and other columns.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
    /// Rows the start of the run gives to its `asked` axis.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<BTreeMap<String, String>>,
    /// Today's date of the run, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<String>,
    /// Table of the org → CSV fixture of the pack, read by `sql` steps (text
    /// columns); a table not listed is one the org does not hold.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, String>,
    /// Address → fixture file of the pack; an address not listed answers 404.
    /// Required when the document reads the network.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub given: BTreeMap<String, String>,
    /// Working table → what it holds.
    pub expect: BTreeMap<String, Expect>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    /// Rows that must be found, by some of their columns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contains: Vec<BTreeMap<String, serde_json::Value>>,
}

/// A problem of a document: where, and a machine token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Violation {
    pub path: String,
    pub token: String,
}

impl Step {
    pub fn name(&self) -> &'static str {
        match self {
            Step::Enumerate(_) => "enumerate",
            Step::Fetch(_) => "fetch",
            Step::Connector(_) => "connector",
            Step::Browse(_) => "browse",
            Step::Extract(_) => "extract",
            Step::Unpack(_) => "unpack",
            Step::Read(_) => "read",
            Step::Sql(_) => "sql",
            Step::Stream(_) => "stream",
            Step::Call(_) => "call",
            Step::Model(_) => "model",
            Step::Write(_) => "write",
        }
    }

    /// The working table it writes; `None` for `write`.
    pub fn output(&self) -> Option<&str> {
        Some(match self {
            Step::Enumerate(s) => &s.as_,
            Step::Fetch(s) => &s.as_,
            Step::Connector(s) => &s.as_,
            Step::Browse(s) => &s.as_,
            Step::Extract(s) => &s.as_,
            Step::Unpack(s) => &s.as_,
            Step::Read(s) => &s.as_,
            Step::Sql(s) => &s.as_,
            Step::Stream(s) => &s.as_,
            Step::Call(s) => &s.as_,
            Step::Model(s) => &s.as_,
            Step::Write(_) => return None,
        })
    }

    /// The working tables it reads by name (a `sql` names them in its text).
    pub fn inputs(&self) -> Vec<&str> {
        match self {
            Step::Enumerate(s) => s.for_each.as_deref().into_iter().collect(),
            Step::Sql(_) | Step::Stream(_) | Step::Connector(_) => Vec::new(),
            Step::Fetch(s) => s.for_each.as_deref().into_iter().collect(),
            Step::Browse(s) => s.for_each.as_deref().into_iter().collect(),
            Step::Extract(s) => vec![&s.from],
            Step::Unpack(s) => vec![&s.from],
            Step::Read(s) => vec![&s.from],
            Step::Call(s) => vec![&s.from],
            Step::Model(s) => vec![&s.from],
            Step::Write(s) => vec![&s.from],
        }
    }

    /// Whether the server runs it (it needs the network, the vault or the
    /// ontology); the worker runs the others (D943).
    pub fn on_server(&self) -> bool {
        matches!(
            self,
            Step::Enumerate(_)
                | Step::Fetch(_)
                | Step::Connector(_)
                | Step::Browse(_)
                | Step::Model(_)
                | Step::Write(_)
        )
    }
}

/// A table of the org, named as its Table page shows it (`Cleaned sales`).
pub fn valid_table(s: &str) -> bool {
    !s.trim().is_empty()
        && s.trim() == s
        && s.chars().count() <= crate::datasets::NAME_MAX
        && !s.chars().any(char::is_control)
}

/// A working table, column or SQL name: a letter or `_`, then letters,
/// digits and `_`.
/// A column name: as [`valid_name`], capitals allowed, so that a table keeps
/// the names of its source (`Numero_Fiche`) and a file loaded by hand maps the
/// same.
pub fn valid_column(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= KEY_MAX
        && c.next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn valid_name(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= KEY_MAX
        && c.next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && c.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn valid_setting(s: &str) -> bool {
    s.split_once('.')
        .is_some_and(|(a, b)| valid_name(a) && valid_name(b))
}

/// Host of an address template whose host is written out; `None` when the
/// host comes from a value (`{{url}}`) or the address is not http(s).
pub fn literal_host(template: &str) -> Option<String> {
    let rest = template
        .strip_prefix("https://")
        .or_else(|| template.strip_prefix("http://"))?;
    let host: String = rest
        .chars()
        .take_while(|c| !matches!(c, '/' | ':' | '?' | '#'))
        .collect();
    (!host.is_empty() && !host.contains("{{")).then(|| host.to_ascii_lowercase())
}

/// Whether a duration (`250ms`, `30s`, `5m`, `1h`) is well formed; its value in ms.
pub fn duration_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit())?);
    let n: u64 = n.parse().ok()?;
    Some(match unit {
        "ms" => n,
        "s" => n.checked_mul(1000)?,
        "m" => n.checked_mul(60_000)?,
        "h" => n.checked_mul(3_600_000)?,
        _ => return None,
    })
}

impl Document {
    /// Its query, when it is a continuous pipeline (D1607).
    pub fn stream(&self) -> Option<&Stream> {
        self.steps.iter().find_map(|s| match s {
            Step::Stream(q) => Some(q),
            _ => None,
        })
    }

    /// A continuous pipeline is its query and one keyed append: Arroyo gives a window
    /// again after a restart, and the key leaves the repeat out.
    fn stream_fits(&self) -> bool {
        let [Step::Stream(q), Step::Write(w)] = self.steps.as_slice() else {
            return false;
        };
        let Some(t) = &w.table else { return false };
        *t == TableTarget {
            name: t.name.clone(),
            key: t.key.clone(),
            retain_days: t.retain_days,
            compact_sort: t.compact_sort.clone(),
            ..TableTarget::default()
        } && !t.key.is_empty()
            && q.tables.values().all(|s| s.table != t.name)
            && self.hosts.is_empty()
            && self.object_hosts.is_empty()
            && self.schedule.is_none()
            && self.after.is_empty()
            && self.requires.is_empty()
            && self.concurrency.is_none()
            && self.tests.is_empty()
    }

    /// Whether a write replaces a Table: a read cut in slices would keep
    /// only the last one (D1090).
    pub fn replaces(&self) -> bool {
        self.steps.iter().any(|s| match s {
            Step::Write(w) => w.table.as_ref().is_some_and(|t| t.replace),
            _ => false,
        })
    }

    /// Whether its git step takes only the repositories that moved (D1379).
    pub fn by_repository(&self) -> bool {
        let by = |s: &Step| matches!(s, Step::Write(w) if w.table.as_ref().is_some_and(|t| t.by.is_some()));
        self.steps.iter().any(by)
    }

    /// Whether the rows of the repositories that did not move can be left out of a run:
    /// one source, a git one, and Tables that keep what they hold of the others.
    fn split_by_repository(&self) -> bool {
        let mut sources = 0;
        self.steps.iter().all(|s| match s {
            Step::Connector(c) => {
                sources += 1;
                c.git.is_some()
            }
            Step::Fetch(_) | Step::Browse(_) | Step::Enumerate(_) => false,
            Step::Write(w) => w
                .table
                .as_ref()
                .is_some_and(|t| t.by.is_some() || !t.key.is_empty()),
            _ => true,
        }) && sources == 1
    }

    /// Empty when the document can run.
    pub fn violations(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        let mut bad = |path: String, token: &str| {
            out.push(Violation {
                path,
                token: token.into(),
            })
        };
        if !valid_name(&self.key) {
            bad("key".into(), "invalid");
        }
        if self.name.chars().count() > 255 {
            bad("name".into(), "max_length:255");
        }
        if self.hosts.len() > HOSTS_MAX {
            bad("hosts".into(), &format!("max_items:{HOSTS_MAX}"));
        }
        for (i, h) in self.hosts.iter().enumerate() {
            if crate::site_recipe::site_host(h).is_none() || h.contains('/') {
                bad(format!("hosts.{i}"), "invalid");
            }
        }
        // A pack's key, or the name of an org's pipeline (D1050).
        if self.after.len() > AFTER_MAX || self.after.iter().any(|a| !valid_table(a)) {
            bad("after".into(), "invalid");
        }
        if self.requires.len() > 8
            || self.requires.iter().any(|k| {
                k.split_once('.')
                    .is_none_or(|(p, n)| !valid_name(p) || !valid_name(n))
            })
        {
            bad("requires".into(), "invalid");
        }
        if self.object_hosts.len() > 2
            || self.object_hosts.iter().any(|o| {
                !valid_name(&o.type_key)
                    || !valid_name(&o.property)
                    || o.only.len() > 4
                    || o.only.iter().any(|(p, v)| !valid_name(p) || v.is_empty())
                    || !o.linked.is_empty()
                    || o.codes.is_some()
                    || o.title.is_some()
                    || !o.columns.is_empty()
            })
        {
            bad("object_hosts".into(), "invalid");
        }
        if let Some(c) = self.concurrency {
            for (part, n) in [("runs", c.runs), ("items", c.items)] {
                if !(1..=CONCURRENCY_MAX).contains(&n) {
                    bad(
                        format!("concurrency.{part}"),
                        &format!("range:1..{CONCURRENCY_MAX}"),
                    );
                }
            }
            // Both read in order: two runs would read the same rows (D1086).
            let ordered =
                self.replaces() || self.steps.iter().any(|s| matches!(s, Step::Connector(_)));
            if c.runs > 1 && ordered {
                bad("concurrency.runs".into(), "concurrency_conflict");
            }
        }
        if self.steps.is_empty() {
            bad("steps".into(), "required");
        }
        if self.steps.len() > STEPS_MAX {
            bad("steps".into(), &format!("max_items:{STEPS_MAX}"));
        }
        if self.stream().is_some() && !self.stream_fits() {
            bad("steps".into(), "stream_alone");
        }
        if self.by_repository() && !self.split_by_repository() {
            for (i, step) in self.steps.iter().enumerate() {
                if matches!(step, Step::Write(w) if w.table.as_ref().is_some_and(|t| t.by.is_some()))
                {
                    bad(format!("steps.{i}.write.table.by"), "invalid");
                }
            }
        }
        // A navigation alone keeps its extracts in its journal (a site rule, PE5.5).
        if !self
            .steps
            .iter()
            .any(|s| matches!(s, Step::Write(_) | Step::Browse(_)))
        {
            bad("steps".into(), "write_required");
        }
        let hosts: HashSet<String> = self
            .hosts
            .iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .collect();
        let mut seen: HashSet<&str> = HashSet::new();
        for (i, step) in self.steps.iter().enumerate() {
            let at = format!("steps.{i}.{}", step.name());
            for input in step.inputs() {
                if !seen.contains(input) {
                    bad(format!("{at}.from"), &format!("unknown_table:{input}"));
                }
            }
            if let Some(o) = step.output() {
                if !valid_name(o) {
                    bad(format!("{at}.as"), "invalid");
                } else if !seen.insert(o) {
                    bad(format!("{at}.as"), "duplicate");
                }
            }
            // shortcut: one tracked enumeration, first, drives the rows of a run;
            // lift it when a source needs two levels of state.
            if matches!(step, Step::Enumerate(e) if e.track) && i != 0 {
                bad(format!("{at}.track"), "first_step_only");
            }
            step_violations(step, &at, &hosts, &mut bad);
            // Right after a tracked enumeration, on its rows: a paused run
            // keeps one row and a step number (D995).
            if let Step::Browse(b) = step {
                let after_rows = matches!(
                    self.steps.first(),
                    Some(Step::Enumerate(e)) if e.track && b.for_each.as_deref() == Some(e.as_.as_str())
                );
                if i != 1 || !after_rows {
                    bad(at.clone(), "browse_position");
                }
                if let Some(Step::Enumerate(e)) = self.steps.first() {
                    for v in crate::site_recipe::check_steps(&b.steps, &e.columns()) {
                        bad(format!("{at}.{}", v.path), &v.token);
                    }
                }
            }
            // Rows asked again must be rows a start can ask.
            if matches!(step, Step::Write(w) if w.ask.is_some()) {
                let asked = matches!(
                    self.steps.first(),
                    Some(Step::Enumerate(e)) if e.track && e.cross.iter().any(|a| a.asked.is_some())
                );
                if !asked {
                    bad(format!("{at}.ask"), "ask_without_asked");
                }
            }
            if let Step::Fetch(f) = step {
                let part_ok =
                    |p: &String| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric());
                if !f.parts.is_empty()
                    && (f.parts.len() > PARTS_MAX
                        || f.method != Method::Get
                        || f.pages.is_some()
                        || f.checksum_url.is_some()
                        || f.skip_if_unchanged
                        || !f.parts.iter().all(part_ok)
                        || !crate::pipeline::template::names(&f.url)
                            .iter()
                            .any(|n| n == "part"))
                {
                    bad(format!("{at}.parts"), "invalid");
                }
            }
        }
        if self.tests.len() > TESTS_MAX {
            bad("tests".into(), &format!("max_items:{TESTS_MAX}"));
        }
        let networked = self
            .steps
            .iter()
            .any(|s| matches!(s, Step::Fetch(_) | Step::Browse(_)));
        for (i, t) in self.tests.iter().enumerate() {
            if networked && t.given.is_empty() {
                bad(format!("tests.{i}.given"), "required");
            }
            for name in t.expect.keys() {
                if !seen.contains(name.as_str()) {
                    bad(
                        format!("tests.{i}.expect"),
                        &format!("unknown_table:{name}"),
                    );
                }
            }
            if t.today
                .as_deref()
                .is_some_and(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_err())
            {
                bad(format!("tests.{i}.today"), "invalid");
            }
        }
        out
    }

    /// What an org may not write in its own pipeline (D934): a share into
    /// another org (R1), pack settings, rows
    /// asked again of a pack pipeline, and a
    /// schedule or order of its own (the pipeline's schedule route does
    /// both). Its tests' recorded answers are inline and stay small.
    pub fn org_violations(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        let mut bad = |path: String, token: &str| {
            out.push(Violation {
                path,
                token: token.into(),
            })
        };
        if self.schedule.is_some() {
            bad("schedule".into(), "org_unsupported");
        }
        for (i, s) in self.steps.iter().enumerate() {
            match s {
                Step::Write(w) if w.objects.as_ref().is_some_and(|o| o.share.is_some()) => {
                    bad(format!("steps.{i}.objects.share"), "org_unsupported")
                }
                Step::Write(w) if w.ask.is_some() => {
                    bad(format!("steps.{i}.ask"), "org_unsupported")
                }
                _ => {}
            }
        }
        let inline: usize = self
            .tests
            .iter()
            .flat_map(|t| t.given.values().chain(t.tables.values()))
            .map(String::len)
            .sum();
        if inline > ORG_FIXTURES_MAX_BYTES {
            bad(
                "tests".into(),
                &format!("max_bytes:{ORG_FIXTURES_MAX_BYTES}"),
            );
        }
        out
    }

    /// The axis whose values the start of a run gives (D996), if any.
    pub fn asked_axis(&self) -> Option<&Axis> {
        self.steps.iter().find_map(|s| match s {
            Step::Enumerate(e) => e.cross.iter().find(|a| a.asked.is_some()),
            _ => None,
        })
    }

    /// Rights a member needs to run it: its run reads and writes tables, and
    /// each other write target needs the right of its own route (R2).
    pub fn rights(&self) -> Vec<&'static str> {
        let mut out = vec!["datasets:read", "datasets:write"];
        if self.steps.iter().any(|s| matches!(s, Step::Connector(_))) {
            out.push("connectors:use");
        }
        // A navigation plays in the starter's browser agent, like a site rule (D782).
        if self.steps.iter().any(|s| matches!(s, Step::Browse(_))) {
            out.push("browse:use");
        }
        for s in &self.steps {
            let Step::Write(w) = s else { continue };
            for (set, right) in [
                (w.objects.is_some(), "ontology:write"),
                (w.time_ranges.is_some(), "time-ranges:write"),
                (w.proposals.is_some(), "proposals:file"),
                (w.media.is_some(), "media:write"),
                (w.detections.is_some(), "detections:write"),
            ] {
                if set && !out.contains(&right) {
                    out.push(right);
                }
            }
        }
        out
    }

    /// Tables of the org its `sql` and `stream` steps read.
    pub fn table_reads(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .steps
            .iter()
            .flat_map(|s| match s {
                Step::Sql(q) => q.tables.values().map(String::as_str).collect(),
                Step::Stream(q) => q.tables.values().map(|t| t.table.as_str()).collect(),
                _ => Vec::new(),
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// It brings detection rules to the org (detection-rules.md D1471).
    pub fn writes_detections(&self) -> bool {
        let writes = |s: &Step| matches!(s, Step::Write(w) if w.detections.is_some());
        self.steps.iter().any(writes)
    }

    /// Tables of the org its `write` steps write.
    pub fn table_writes(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .steps
            .iter()
            .filter_map(|s| match s {
                Step::Write(w) => w.table.as_ref().map(|t| t.name.as_str()),
                _ => None,
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// What a document reads and writes, for the lineage (D1089): each list
/// sorted, without repeats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocEdges {
    pub table_reads: Vec<String>,
    pub table_writes: Vec<String>,
    pub hosts: Vec<String>,
    /// Names of the connectors its `connector` steps read.
    pub connectors: Vec<String>,
    /// Object types an enumeration reads.
    pub type_reads: Vec<String>,
    /// Object types a `write: objects` step writes.
    pub type_writes: Vec<String>,
}

impl Document {
    pub fn edges(&self) -> DocEdges {
        fn sorted(mut v: Vec<String>) -> Vec<String> {
            v.sort_unstable();
            v.dedup();
            v
        }
        let mut e = DocEdges {
            table_reads: self.table_reads().into_iter().map(str::to_string).collect(),
            table_writes: self
                .table_writes()
                .into_iter()
                .map(str::to_string)
                .collect(),
            hosts: sorted(self.hosts.clone()),
            ..Default::default()
        };
        for step in &self.steps {
            match step {
                Step::Connector(c) => e.connectors.push(c.name.clone()),
                Step::Enumerate(en) => e.type_reads.extend(
                    en.cross
                        .iter()
                        .filter_map(|a| a.objects.as_ref())
                        .map(|o| o.type_key.clone()),
                ),
                Step::Write(w) => {
                    if let Some(o) = &w.objects {
                        e.type_writes
                            .extend(o.objects.iter().map(|m| m.type_key.clone()));
                    }
                }
                _ => {}
            }
        }
        e.connectors = sorted(e.connectors);
        e.type_reads = sorted(e.type_reads);
        e.type_writes = sorted(e.type_writes);
        e
    }
}

/// Recorded answers and tables an org's pipeline holds inline, in all.
pub const ORG_FIXTURES_MAX_BYTES: usize = 64 * 1024;

fn long(s: &str) -> bool {
    s.len() > STRING_MAX
}

fn step_violations(
    step: &Step,
    at: &str,
    hosts: &HashSet<String>,
    bad: &mut impl FnMut(String, &str),
) {
    match step {
        Step::Enumerate(e) => {
            if e.cross.is_empty() {
                bad(format!("{at}.cross"), "required");
            }
            if e.progress.is_some() && e.progress_axis().is_none() {
                bad(format!("{at}.progress"), "periods_only");
            }
            if e.cross.len() > AXES_MAX {
                bad(format!("{at}.cross"), &format!("max_items:{AXES_MAX}"));
            }
            if e.per_run == Some(0) {
                bad(format!("{at}.per_run"), "invalid");
            }
            if (e.per_run.is_some() || e.retry_days.is_some() || e.again_days.is_some()) && !e.track
            {
                bad(format!("{at}.track"), "required");
            }
            if e.again_days == Some(0) {
                bad(format!("{at}.again_days"), "invalid");
            }
            if e.retry_days.is_some() && e.empty == Empty::Settled {
                bad(format!("{at}.retry_days"), "retry_only");
            }
            let mut names = HashSet::new();
            for (j, a) in e.cross.iter().enumerate() {
                let p = format!("{at}.cross.{j}");
                if !valid_name(&a.as_) || !names.insert(a.as_.as_str()) {
                    bad(format!("{p}.as"), "invalid");
                }
                let kinds = [
                    !a.values.is_empty(),
                    a.setting.is_some(),
                    a.periods.is_some(),
                    a.objects.is_some(),
                    a.range.is_some(),
                    a.asked.is_some(),
                ];
                if kinds.iter().filter(|k| **k).count() != 1 {
                    bad(
                        p.clone(),
                        "one_of:values,setting,periods,objects,range,asked",
                    );
                }
                if a.asked.as_ref().is_some_and(|cols| {
                    cols.len() > AXES_MAX || cols.iter().any(|c| !valid_name(c) || *c == a.as_)
                }) {
                    bad(format!("{p}.asked"), "invalid");
                }
                if a.values.len() > VALUES_MAX || a.values.iter().any(|v| long(v)) {
                    bad(format!("{p}.values"), &format!("max_items:{VALUES_MAX}"));
                }
                for s in [&a.setting, &a.from_setting].into_iter().flatten() {
                    if !valid_setting(s) {
                        bad(format!("{p}.setting"), "invalid");
                    }
                }
                if let Some(per) = a.periods {
                    if a.from.is_none() && a.from_setting.is_none() {
                        bad(format!("{p}.from"), "required");
                    }
                    if a.from.as_deref().is_some_and(|f| {
                        !f.contains("{{")
                            && super::periods::parse_start_at(
                                per,
                                f,
                                chrono::NaiveDateTime::default(),
                            )
                            .is_none()
                    }) {
                        bad(format!("{p}.from"), "invalid");
                    }
                } else if a.from.is_some() || a.from_setting.is_some() || a.closed_only {
                    bad(format!("{p}.from"), "periods_only");
                }
                if let Some(o) = &a.objects {
                    if !valid_name(&o.type_key)
                        || !valid_name(&o.property)
                        || o.only.len() > 4
                        || o.only.iter().any(|(p, v)| !valid_name(p) || v.is_empty())
                        || o.linked.len() > 8
                        || o.linked.iter().any(|l| !valid_name(l))
                        || o.codes
                            .as_ref()
                            .is_some_and(|c| !valid_name(&c.property) || !c.setting.contains('.'))
                        || o.title.as_ref().is_some_and(|t| !valid_name(t))
                        || o.columns.len() > 8
                        || o.columns.iter().any(|c| !valid_name(c))
                    {
                        bad(format!("{p}.objects"), "invalid");
                    }
                }
                if a.derive.keys().any(|k| !valid_name(k))
                    || a.derive
                        .values()
                        .any(|rules| rules.is_empty() || rules.len() > 500)
                {
                    bad(format!("{p}.derive"), "invalid");
                }
                if a.to.is_some() && a.periods.is_none() {
                    bad(format!("{p}.to"), "periods_only");
                }
                if a.range
                    .is_some_and(|[lo, hi]| lo > hi || hi - lo >= 100_000)
                {
                    bad(format!("{p}.range"), "invalid");
                }
            }
        }
        Step::Fetch(f) => {
            if f.url.trim().is_empty() || long(&f.url) {
                bad(format!("{at}.url"), "required");
            }
            match literal_host(&f.url) {
                Some(h) if !hosts.contains(&h) => {
                    bad(format!("{at}.url"), &format!("host_not_declared:{h}"))
                }
                None if !f.url.starts_with("{{") => bad(format!("{at}.url"), "invalid"),
                _ => {}
            }
            if (f.method == Method::Post) != (f.form_from.is_some() || f.json_from.is_some())
                || (f.form_from.is_some() && f.json_from.is_some())
            {
                bad(format!("{at}.form_from"), "post_only");
            }
            if f.pages.as_ref().is_some_and(|p| {
                p.param.is_empty()
                    || !p.until.starts_with('/')
                    || p.max == 0
                    || p.max > PAGES_MAX
                    || p.from > 1
                    || p.size.is_some_and(|n| n == 0 || n > 10_000)
                    || f.method != Method::Get
            }) {
                bad(format!("{at}.pages"), "invalid");
            }
            if f.every.as_deref().is_some_and(|e| duration_ms(e).is_none()) {
                bad(format!("{at}.every"), "invalid");
            }
            if let Some(h) = f.checksum_url.as_deref().and_then(literal_host) {
                if !hosts.contains(&h) {
                    bad(
                        format!("{at}.checksum_url"),
                        &format!("host_not_declared:{h}"),
                    );
                }
            }
            if f.headers
                .keys()
                .any(|h| h.is_empty() || h.len() > 100 || h.eq_ignore_ascii_case("authorization"))
            {
                bad(format!("{at}.headers"), "invalid");
            }
            if let Some(s) = &f.secret {
                if s.param.is_some() == s.header.is_some() {
                    bad(format!("{at}.secret"), "one_of:param,header");
                }
                if s.name.trim().is_empty() == s.token.is_none() {
                    bad(format!("{at}.secret"), "one_of:name,token");
                }
                if let Some(t) = &s.token {
                    // The names the vault secrets fill are not fixed fields.
                    let (u, p) = t.kind.names();
                    let reserved = |k: &String| k == u || k == p;
                    if s.header.is_none()
                        || !t.url.starts_with("https://")
                        || literal_host(&t.url).is_none_or(|h| !hosts.contains(&h))
                        || t.user.trim().is_empty()
                        || t.password.trim().is_empty()
                        || t.fields.len() > 10
                        || t.fields.keys().any(reserved)
                        || t.field.is_empty()
                    {
                        bad(format!("{at}.secret.token"), "invalid");
                    }
                }
            }
            if f.proxy.as_ref().is_some_and(|p| !valid_name(p)) {
                bad(format!("{at}.proxy"), "invalid");
            }
            if f.max_bytes == Some(0) {
                bad(format!("{at}.max_bytes"), "invalid");
            }
        }
        Step::Browse(b) => {
            match crate::site_recipe::site_host(&b.site) {
                Some(h) if hosts.contains(&h) || hosts.contains(&format!("www.{h}")) => {}
                _ => bad(format!("{at}.site"), "host_not_declared"),
            }
            // The other hosts are those a navigation may take a PDF from.
            if hosts.len() > crate::site_recipe::ALLOW_HOSTS_MAX + 1 {
                bad(
                    "hosts".into(),
                    &format!("max_items:{}", crate::site_recipe::ALLOW_HOSTS_MAX + 1),
                );
            }
            if b.steps.is_empty() || b.steps.len() > crate::site_recipe::STEPS_MAX {
                bad(format!("{at}.steps"), "invalid");
            }
            if b.session
                .as_deref()
                .is_some_and(|s| s != crate::site_recipe::SESSION_REQUIRED)
            {
                bad(format!("{at}.session"), "invalid");
            }
            if b.browser
                .as_deref()
                .is_some_and(|n| n.trim().is_empty() || n.len() > crate::site_recipe::NAME_MAX)
            {
                bad(format!("{at}.browser"), "invalid");
            }
            if b.captures
                .as_deref()
                .is_some_and(|c| crate::media_ingest::AudioRetention::from_wire(c).is_none())
            {
                bad(format!("{at}.captures"), "invalid");
            }
        }
        Step::Extract(e) => {
            let kinds = [&e.links, &e.form, &e.json, &e.regex];
            if kinds.iter().filter(|k| k.is_some()).count() + usize::from(e.text) != 1 {
                bad(at.to_string(), "one_of:links,form,json,regex,text");
            }
            if kinds.iter().flat_map(|k| k.as_deref()).any(long) {
                bad(at.to_string(), &format!("max_length:{STRING_MAX}"));
            }
            if e.regex.as_deref().is_some_and(|r| !r.contains("(?P<")) {
                bad(format!("{at}.regex"), "named_group_required");
            }
            if e.r#where
                .keys()
                .chain(e.latest_by.iter())
                .any(|c| !valid_column(c))
            {
                bad(format!("{at}.where"), "invalid");
            }
        }
        Step::Unpack(u) => {
            if u.entries.len() > 32 || u.entries.iter().any(|g| g.trim().is_empty() || long(g)) {
                bad(format!("{at}.entries"), "invalid");
            }
        }
        Step::Read(r) => {
            if r.columns.len() > COLUMNS_MAX {
                bad(format!("{at}.columns"), &format!("max_items:{COLUMNS_MAX}"));
            }
            let mut names = HashSet::new();
            for (j, c) in r.columns.iter().enumerate() {
                if !valid_column(&c.name) || !names.insert(c.name.as_str()) {
                    bad(format!("{at}.columns.{j}.name"), "invalid");
                }
                if c.scale.is_some() != (c.kind == ColumnType::Decimal) {
                    let token = if c.scale.is_some() {
                        "decimal_only"
                    } else {
                        "required"
                    };
                    bad(format!("{at}.columns.{j}.scale"), token);
                }
                if c.scale.is_some_and(|s| s > 18) {
                    bad(format!("{at}.columns.{j}.scale"), "invalid");
                }
                if c.binary.is_some() && r.format != Format::Binary {
                    bad(format!("{at}.columns.{j}.binary"), "binary_only");
                }
            }
            let names: HashSet<&str> = r.columns.iter().map(|c| c.name.as_str()).collect();
            for (k, globs) in &r.r#where {
                if !names.contains(k.as_str()) || globs.is_empty() || globs.len() > VALUES_MAX {
                    bad(format!("{at}.where.{k}"), "invalid");
                }
            }
            for (j, c) in r.columns.iter().enumerate() {
                if c.range
                    .is_some_and(|[lo, hi]| lo.partial_cmp(&hi).is_none_or(|o| o.is_gt()))
                    || (c.range.is_some()
                        && !matches!(
                            c.kind,
                            ColumnType::Integer | ColumnType::Decimal | ColumnType::Float
                        ))
                {
                    bad(format!("{at}.columns.{j}.range"), "invalid");
                }
            }
            if r.format == Format::Binary {
                if r.record_size.is_none_or(|n| n == 0 || n > 4096) {
                    bad(format!("{at}.record_size"), "required");
                }
                if r.columns.is_empty()
                    || r.columns
                        .iter()
                        .any(|c| c.binary.is_none() && c.value.is_none())
                {
                    bad(format!("{at}.columns"), "binary_type_required");
                }
                if !matches!(r.endian.as_deref(), None | Some("big") | Some("little")) {
                    bad(format!("{at}.endian"), "invalid");
                }
            }
            let names = r.format.record_names();
            let known = |k: &str| names.contains(&k);
            if !names.is_empty() && !r.records.as_deref().is_some_and(known) {
                bad(
                    format!("{at}.records"),
                    &format!("one_of:{}", names.join(",")),
                );
            }
            if !matches!(r.encoding.as_deref(), None | Some("utf-8") | Some("latin1")) {
                bad(format!("{at}.encoding"), "invalid");
            }
        }
        Step::Sql(s) => {
            if s.sql.trim().is_empty() {
                bad(format!("{at}.sql"), "required");
            }
            if s.sql.len() > SQL_MAX_BYTES {
                bad(format!("{at}.sql"), &format!("max_bytes:{SQL_MAX_BYTES}"));
            }
            if s.tables.keys().any(|k| !valid_name(k)) || s.tables.values().any(|t| !valid_table(t))
            {
                bad(format!("{at}.tables"), "invalid");
            }
            if s.columns.iter().any(|(k, cols)| {
                !s.tables.contains_key(k) || cols.is_empty() || cols.iter().any(|c| !valid_name(c))
            }) {
                bad(format!("{at}.columns"), "invalid");
            }
        }
        Step::Stream(s) => {
            if s.sql.trim().is_empty() {
                bad(format!("{at}.sql"), "required");
            }
            if s.sql.len() > SQL_MAX_BYTES {
                bad(format!("{at}.sql"), &format!("max_bytes:{SQL_MAX_BYTES}"));
            }
            if s.tables.is_empty() {
                bad(format!("{at}.tables"), "required");
            }
            if s.tables.len() > STREAM_TABLES_MAX {
                bad(
                    format!("{at}.tables"),
                    &format!("max_items:{STREAM_TABLES_MAX}"),
                );
            }
            if s.tables
                .iter()
                .any(|(k, t)| !valid_name(k) || !valid_table(&t.table) || !valid_column(&t.time))
            {
                bad(format!("{at}.tables"), "invalid");
            }
            if duration_ms(&s.late).is_none_or(|ms| ms > STREAM_LATE_MAX_MS) {
                bad(format!("{at}.late"), "invalid");
            }
        }
        Step::Connector(c) => {
            if c.name.trim().is_empty() || c.name.chars().count() > crate::connectors::NAME_MAX {
                bad(format!("{at}.name"), "required");
            }
            if c.query.len() > crate::connectors::QUERY_MAX_BYTES {
                bad(
                    format!("{at}.query"),
                    &format!("max_bytes:{}", crate::connectors::QUERY_MAX_BYTES),
                );
            }
            let written = !c.query.trim().is_empty();
            let documents = c.mongodb.is_some() || c.elasticsearch.is_some();
            let reads = [
                c.rest.is_some(),
                c.request.is_some(),
                c.git.is_some(),
                c.mongodb.is_some(),
                c.elasticsearch.is_some(),
            ];
            if written as usize + reads.iter().filter(|r| **r).count() > 1 {
                bad(
                    at.to_string(),
                    "one_of:query,rest,request,git,mongodb,elasticsearch",
                );
            }
            if let Some(e) = &c.every {
                let ms = duration_ms(e).filter(|ms| (1..=CONNECTOR_EVERY_MAX_MS).contains(ms));
                if ms.is_none() || written || documents {
                    bad(format!("{at}.every"), "invalid");
                }
            }
            if let Some(field) = c.git.as_ref().and_then(|g| g.check()) {
                bad(format!("{at}.git.{field}"), "invalid");
            }
            if let Some(r) = &c.request {
                // An org's request changes under its id: its version is always said.
                if r.id.trim().is_empty() {
                    bad(format!("{at}.request.id"), "required");
                } else if uuid::Uuid::parse_str(&r.id).is_ok() != r.version.is_some() {
                    bad(format!("{at}.request.version"), "invalid");
                }
            }
            if c.rest.as_ref().is_some_and(|r| r.check().is_some()) {
                bad(format!("{at}.rest"), "invalid");
            }
            if let Some(m) = &c.mongodb {
                if let Some((field, token)) = m.step_check(c.cursor.as_ref()) {
                    bad(format!("{at}.mongodb.{field}"), &token);
                }
            }
            if let Some(s) = &c.elasticsearch {
                if let Some((field, token)) = s.step_check(c.cursor.as_ref()) {
                    bad(format!("{at}.elasticsearch.{field}"), &token);
                }
            }
            // A cited request is checked with its cursor when it is read.
            if let Some(cur) = (c.cursor.as_ref()).filter(|_| c.request.is_none() && !documents) {
                if (c.query.trim().is_empty() && c.rest.is_none())
                    || cur.check(c.rest.is_none(), &c.query).is_some()
                {
                    bad(format!("{at}.cursor"), "invalid");
                }
            }
        }
        Step::Call(c) => {
            if c.function.trim().is_empty() || c.function.len() > 255 {
                bad(format!("{at}.function"), "required");
            }
        }
        Step::Model(m) => {
            if m.extractor.trim().is_empty() || m.extractor.len() > 255 {
                bad(format!("{at}.extractor"), "required");
            }
            if !valid_name(&m.text) {
                bad(format!("{at}.text"), "invalid");
            }
        }
        Step::Write(w) => {
            if [
                w.table.is_some(),
                w.objects.is_some(),
                w.time_ranges.is_some(),
                w.proposals.is_some(),
                w.media.is_some(),
                w.ask.is_some(),
                w.detections.is_some(),
            ]
            .iter()
            .filter(|t| **t)
            .count()
                != 1
            {
                bad(
                    at.to_string(),
                    "one_of:table,objects,time_ranges,proposals,media,ask,detections",
                );
            }
            if let Some(p) = w.time_ranges.as_ref().and_then(|t| t.withdraw.as_ref()) {
                if p.trim().is_empty() || p.len() > 100 {
                    bad(format!("{at}.time_ranges.withdraw"), "invalid");
                }
            }
            if let Some(m) = &w.media {
                if !valid_name(&m.link_type) || !valid_name(&m.source) {
                    bad(format!("{at}.media"), "invalid");
                }
            }
            if let Some(p) = &w.proposals {
                let ok = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
                if p.origin.is_empty() || p.origin.len() > 100 || !p.origin.chars().all(ok) {
                    bad(format!("{at}.proposals.origin"), "invalid");
                }
                if p.confidence.is_some_and(|c| !(0.0..=100.0).contains(&c)) {
                    bad(format!("{at}.proposals.confidence"), "invalid");
                }
            }
            if let Some(t) = &w.table {
                if !valid_table(&t.name) {
                    bad(format!("{at}.table.name"), "invalid");
                }
                if (t.replace && !t.key.is_empty())
                    || t.key.len() > 8
                    || t.key.iter().any(|k| !valid_name(k))
                {
                    bad(format!("{at}.table.key"), "invalid");
                }
                if t.by.as_ref().is_some_and(|b| !t.replace || !valid_name(b)) {
                    bad(format!("{at}.table.by"), "invalid");
                }
                t.checks.violations(&format!("{at}.table.checks"), bad);
                if !t.replace && t.checks.max_drop_pct.is_some() {
                    bad(format!("{at}.table.checks.max_drop_pct"), "invalid");
                }
                if t.retain_days
                    .is_some_and(|d| d == 0 || d > crate::pipelines::RETAIN_DAYS_MAX)
                {
                    bad(format!("{at}.table.retain_days"), "invalid");
                }
                let sort = &t.compact_sort;
                if sort.len() > crate::datasets::COMPACT_SORT_MAX
                    || sort
                        .iter()
                        .enumerate()
                        .any(|(i, c)| c.is_empty() || sort[..i].contains(c))
                {
                    bad(format!("{at}.table.compact_sort"), "invalid");
                }
                // A key is looked up in the table, which does not hold the run's
                // rows yet.
                if t.once_per_run && (t.replace || !t.key.is_empty()) {
                    bad(format!("{at}.table.once_per_run"), "invalid");
                }
            }
            // Dated values only (D541): they go to objects already there.
            if w.objects
                .as_ref()
                .is_some_and(|o| o.objects.is_empty() && o.observations.is_none())
            {
                bad(format!("{at}.objects"), "required");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc(steps: serde_json::Value) -> Document {
        serde_json::from_value(json!({
            "key": "minute_bars",
            "hosts": ["data.example.io"],
            "steps": steps,
        }))
        .unwrap()
    }

    fn tokens(d: &Document) -> Vec<String> {
        d.violations()
            .into_iter()
            .map(|v| format!("{} {}", v.path, v.token))
            .collect()
    }

    #[test]
    fn a_continuous_pipeline_is_one_query_and_one_keyed_append() {
        let of = |stream: serde_json::Value, write: serde_json::Value| -> Document {
            serde_json::from_value(json!({
                "key": "live", "steps": [{"stream": stream}, {"write": write}]
            }))
            .unwrap()
        };
        let query = json!({
            "as": "r", "tables": {"m": {"table": "Measures", "time": "at"}},
            "sql": "SELECT count(*) AS n FROM m"
        });
        let write = json!({"from": "r", "table": {"name": "Result", "key": ["at"]}});
        let good = of(query.clone(), write.clone());
        assert_eq!(tokens(&good), Vec::<String>::new());
        assert_eq!(good.stream().unwrap().late, "10s");
        assert_eq!(good.table_reads(), ["Measures"]);

        for table in [
            json!({"name": "Result"}),
            json!({"name": "Result", "key": ["at"], "once_per_run": true}),
            // Its own result would feed it without end.
            json!({"name": "Measures", "key": ["at"]}),
        ] {
            let d = of(query.clone(), json!({"from": "r", "table": table}));
            assert!(tokens(&d).contains(&"steps stream_alone".to_string()));
        }
        let mut late = query.clone();
        late["late"] = json!("2h");
        assert_eq!(
            tokens(&of(late, write.clone())),
            ["steps.0.stream.late invalid"]
        );
        let mut scheduled = good;
        scheduled.schedule = Some("1h".into());
        assert_eq!(tokens(&scheduled), ["steps stream_alone"]);
    }

    #[test]
    fn edges_name_what_a_document_reads_and_writes() {
        let d = doc(json!([
            {"enumerate": {"as": "c", "cross": [{"as": "company", "objects": {"type": "company", "property": "siren"}}]}},
            {"connector": {"as": "raw", "name": "erp", "query": "SELECT 1"}},
            {"sql": {"as": "q", "sql": "SELECT * FROM a", "tables": {"a": "orders"}}},
            {"write": {"from": "q", "table": {"name": "orders_clean"}}},
            {"write": {"from": "q", "objects": {"objects": [{"as": "o", "type": "order", "key": "ref"}]}}},
        ]));
        let e = d.edges();
        assert_eq!(e.hosts, ["data.example.io"]);
        assert_eq!(e.connectors, ["erp"]);
        assert_eq!(
            (e.table_reads, e.table_writes),
            (vec!["orders".to_string()], vec!["orders_clean".to_string()])
        );
        assert_eq!(
            (e.type_reads, e.type_writes),
            (vec!["company".to_string()], vec!["order".to_string()])
        );
    }

    #[test]
    fn json_posts_record_ranges_and_client_credentials() {
        let fetch = |extra: serde_json::Value| {
            let mut f = json!({"as": "a", "url": "https://data.example.io/x"});
            f.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            doc(json!([{"fetch": f}]))
        };
        // Only the fetch is looked at: a document without a write is besides.
        let tokens = |d: &Document| -> Vec<String> {
            tokens(d)
                .into_iter()
                .filter(|t| t != "steps write_required")
                .collect()
        };
        let grant = |kind: &str, fields: serde_json::Value| {
            json!({"header": "Authorization", "token": {"kind": kind,
                "url": "https://data.example.io/token", "user": "id", "password": "secret",
                "fields": fields}})
        };
        let ok = fetch(json!({"method": "post", "json_from": "body",
            "secret": grant("client_credentials", json!({"grant_type": "client_credentials"}))}));
        assert_eq!(tokens(&ok), Vec::<String>::new());
        let both = fetch(json!({"method": "post", "json_from": "b", "form_from": "f"}));
        assert_eq!(tokens(&both), ["steps.0.fetch.form_from post_only"]);
        let get_body = fetch(json!({"json_from": "b"}));
        assert_eq!(tokens(&get_body), ["steps.0.fetch.form_from post_only"]);
        let range =
            fetch(json!({"pages": {"param": "range", "until": "/r", "max": 3, "size": 150}}));
        assert_eq!(tokens(&range), Vec::<String>::new());
        let zero = fetch(json!({"pages": {"param": "range", "until": "/r", "max": 3, "size": 0}}));
        assert_eq!(tokens(&zero), ["steps.0.fetch.pages invalid"]);
        // The vault fills client_id under client_credentials, a field may not.
        let clash =
            fetch(json!({"secret": grant("client_credentials", json!({"client_id": "x"}))}));
        assert_eq!(tokens(&clash), ["steps.0.fetch.secret.token invalid"]);
        let fixed = fetch(json!({"secret": grant("password", json!({"client_id": "x"}))}));
        assert_eq!(tokens(&fixed), Vec::<String>::new());
        assert_eq!(
            GrantKind::ClientCredentials.names(),
            ("client_id", "client_secret")
        );
    }

    #[test]
    fn a_form_source_by_pair_and_year_is_valid() {
        let d = doc(json!([
            {"enumerate": {"as": "parts", "track": true, "empty": "retry", "retry_days": 7, "cross": [
                {"as": "pair", "setting": "markets.pairs"},
                {"as": "year", "periods": "year", "from": "2000", "closed_only": true}]}},
            {"fetch": {"as": "page", "for_each": "parts", "url": "https://data.example.io/{{pair}}/{{year}}", "every": "5m"}},
            {"extract": {"as": "form", "from": "page", "form": "#file_down"}},
            {"fetch": {"as": "zip", "for_each": "form", "method": "post", "url": "https://data.example.io/get", "form_from": "fields"}},
            {"unpack": {"as": "csv", "from": "zip", "entries": ["*.csv"]}},
            {"read": {"as": "bars", "from": "csv", "format": "csv", "header": false, "delimiter": ";",
                "columns": [{"name": "ts", "at": 0, "type": "timestamp", "format": "%Y%m%d %H%M%S", "timezone": "America/New_York"},
                            {"name": "open", "at": 1, "type": "decimal", "scale": 8}]}},
            {"write": {"from": "bars", "table": {"name": "ohlcv_1m"}}}
        ]));
        assert_eq!(tokens(&d), Vec::<String>::new());
    }

    #[test]
    fn hosts_tables_and_targets_are_checked() {
        let d = doc(json!([
            {"fetch": {"as": "page", "for_each": "nowhere", "url": "https://other.example.io/x"}},
            {"read": {"as": "page", "from": "page", "format": "csv"}},
            {"write": {"from": "page"}}
        ]));
        let t = tokens(&d);
        assert!(
            t.contains(&"steps.0.fetch.from unknown_table:nowhere".into()),
            "{t:?}"
        );
        assert!(t.contains(&"steps.0.fetch.url host_not_declared:other.example.io".into()));
        assert!(t.contains(&"steps.1.read.as duplicate".into()));
        assert!(t.contains(
            &"steps.2.write one_of:table,objects,time_ranges,proposals,media,ask,detections".into()
        ));
    }

    #[test]
    fn table_checks_and_retention_are_checked_as_a_transform_s() {
        let write = |table: serde_json::Value| {
            doc(json!([
                {"sql": {"as": "rows", "sql": "SELECT 1 AS n"}},
                {"write": {"from": "rows", "table": table}}
            ]))
        };
        let ok = write(
            json!({"name": "t", "replace": true, "retain_days": 30, "checks": {
            "min_rows": 1, "max_rows": 10, "unique": ["n"], "max_empty_pct": {"n": 0},
            "max_drop_pct": 20, "same_columns": true}}),
        );
        assert_eq!(tokens(&ok), Vec::<String>::new());
        let bad = write(json!({"name": "t", "retain_days": 0, "checks": {
            "min_rows": 5, "max_rows": 1, "max_empty_pct": {"n": 101}, "max_drop_pct": 10}}));
        let t = tokens(&bad);
        for want in [
            "steps.1.write.table.checks.min_rows invalid",
            "steps.1.write.table.checks.max_empty_pct.n invalid",
            // A drop compares a whole table: an append is no whole table.
            "steps.1.write.table.checks.max_drop_pct invalid",
            "steps.1.write.table.retain_days invalid",
        ] {
            assert!(t.contains(&want.to_string()), "{want}: {t:?}");
        }
        let keyed = write(json!({"name": "t", "key": ["a"], "once_per_run": true}));
        assert_eq!(tokens(&keyed), ["steps.1.write.table.once_per_run invalid"]);
        let far = write(json!({"name": "t", "retain_days": 3651}));
        assert_eq!(tokens(&far), ["steps.1.write.table.retain_days invalid"]);
    }

    #[test]
    fn a_pipeline_without_write_or_with_a_bad_axis_is_refused() {
        let d = doc(json!([
            {"enumerate": {"as": "p", "cross": [{"as": "x", "values": ["a"], "range": [1, 2]}]}}
        ]));
        let t = tokens(&d);
        assert!(t.contains(&"steps write_required".into()), "{t:?}");
        assert!(t.contains(
            &"steps.0.enumerate.cross.0 one_of:values,setting,periods,objects,range,asked".into()
        ));
    }

    #[test]
    fn a_file_in_parts_names_each_in_its_address() {
        let fetch = |url: &str, extra: serde_json::Value| {
            let mut f = json!({"as": "f", "url": url, "parts": ["a", "b"]});
            f.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            tokens(&doc(json!([
                {"fetch": f},
                {"read": {"as": "r", "from": "f", "format": "json", "columns": [{"name": "x"}]}},
                {"write": {"from": "r", "table": {"name": "t"}}}
            ])))
        };
        let named = "https://data.example.io/x.a{{part}}";
        assert_eq!(fetch(named, json!({})), Vec::<String>::new());
        let refused = ["steps.0.fetch.parts invalid"];
        assert_eq!(fetch("https://data.example.io/x", json!({})), refused);
        // An unchanged part would pass for the end of the file.
        assert_eq!(fetch(named, json!({"skip_if_unchanged": true})), refused);
    }

    #[test]
    fn post_needs_a_form_and_decimals_a_scale() {
        let d = doc(json!([
            {"fetch": {"as": "b", "url": "https://data.example.io/x", "method": "post"}},
            {"read": {"as": "r", "from": "b", "format": "csv", "columns": [{"name": "p", "type": "decimal"}]}},
            {"write": {"from": "r", "table": {"name": "t"}}}
        ]));
        let t = tokens(&d);
        assert!(
            t.contains(&"steps.0.fetch.form_from post_only".into()),
            "{t:?}"
        );
        assert!(t.contains(&"steps.1.read.columns.0.scale required".into()));
    }

    #[test]
    fn durations_and_hosts_are_read() {
        assert_eq!(duration_ms("250ms"), Some(250));
        assert_eq!(duration_ms("5m"), Some(300_000));
        assert_eq!(duration_ms("5"), None);
        assert_eq!(
            literal_host("https://Data.Example.io/a/{{b}}"),
            Some("data.example.io".into())
        );
        assert_eq!(literal_host("{{url}}"), None);
        assert_eq!(literal_host("https://{{host}}/a"), None);
    }

    #[test]
    fn an_org_pipeline_keeps_to_its_org_and_says_what_it_needs() {
        let mut d = doc(json!([
            {"sql": {"as": "rows", "tables": {"s": "Cleaned sales"}, "sql": "SELECT * FROM s"}},
            {"write": {"from": "rows", "table": {"name": "Sales by region", "replace": true}}},
            {"write": {"from": "rows", "objects": {"share": "linkedin", "objects": [
                {"as": "p", "type": "person", "key": "id", "properties": {"id": "id"}}]}}}
        ]));
        assert_eq!(
            tokens(&d),
            Vec::<String>::new(),
            "a Table keeps its UI name"
        );
        assert_eq!(d.table_reads(), ["Cleaned sales"]);
        assert_eq!(d.table_writes(), ["Sales by region"]);
        assert_eq!(
            d.rights(),
            ["datasets:read", "datasets:write", "ontology:write"]
        );
        d.schedule = Some("1h".into());
        d.requires = vec!["pack.key".into()];
        d.tests = vec![serde_json::from_value(json!({
            "given": {"https://data.example.io/a": "x".repeat(ORG_FIXTURES_MAX_BYTES)},
            "tables": {"Cleaned sales": "a\n1"},
            "expect": {}
        }))
        .unwrap()];
        let org: Vec<String> = d
            .org_violations()
            .into_iter()
            .map(|v| format!("{} {}", v.path, v.token))
            .collect();
        assert_eq!(
            org,
            [
                "schedule org_unsupported",
                "steps.2.objects.share org_unsupported",
                "tests max_bytes:65536",
            ]
        );
        assert!(!valid_table(" padded") && !valid_table("") && !valid_table("a\nb"));

        // Q-PE2: a navigation is the org's, under the right of a site rule.
        let b = doc(json!([
            {"enumerate": {"as": "p", "track": true, "cross": [{"as": "url", "objects": {"type": "person", "property": "url"}}]}},
            {"browse": {"as": "page", "for_each": "p", "site": "www.example.org", "steps": [{"open": "{{url}}"}]}},
            {"write": {"from": "page", "table": {"name": "Pages", "replace": false}}}
        ]));
        assert!(b.org_violations().is_empty());
        assert!(b.rights().contains(&"browse:use"));
    }

    #[test]
    fn a_browse_step_names_its_browser_and_keeps_its_captures() {
        let browse = |extra: serde_json::Value| {
            let mut b = json!({"as": "page", "for_each": "p", "site": "data.example.io",
                "steps": [{"open": "/"}]});
            b.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            doc(json!([
                {"enumerate": {"as": "p", "track": true, "cross": [{"as": "q", "asked": []}]}},
                {"browse": b},
                {"write": {"from": "page", "table": {"name": "Pages"}}}
            ]))
        };
        let ok = browse(json!({"browser": "office", "captures": "days:7"}));
        assert_eq!(tokens(&ok), Vec::<String>::new());
        let bad = browse(json!({"browser": " ", "captures": "days:x"}));
        assert_eq!(
            tokens(&bad),
            [
                "steps.1.browse.browser invalid",
                "steps.1.browse.captures invalid"
            ]
        );
    }

    #[test]
    fn a_connector_step_reads_one_connector() {
        let ok = doc(json!([
            {"connector": {"as": "raw", "name": "erp", "query": "SELECT * FROM t WHERE u > {{cursor}}",
                "cursor": {"column": "u", "start": "0"}}},
            {"read": {"as": "rows", "from": "raw", "format": "csv"}},
            {"write": {"from": "rows", "table": {"name": "Erp"}}}
        ]));
        assert_eq!(tokens(&ok), Vec::<String>::new());
        assert!(ok.org_violations().is_empty());
        assert!(ok.rights().contains(&"connectors:use"));
        let bad = doc(json!([
            {"connector": {"as": "raw", "name": " ", "query": "SELECT 1",
                "cursor": {"column": "u", "start": "0"}}},
            {"write": {"from": "raw", "table": {"name": "Erp"}}}
        ]));
        assert_eq!(
            tokens(&bad),
            [
                "steps.0.connector.name required",
                "steps.0.connector.cursor invalid"
            ]
        );
    }

    /// D1379: rows left out of a run are kept only where nothing else needs them.
    #[test]
    fn a_table_kept_by_repository_has_one_git_source() {
        let refused =
            |source: serde_json::Value, table: serde_json::Value, other: serde_json::Value| {
                let mut c = json!({"as": "raw", "name": "forge"});
                c.as_object_mut()
                    .unwrap()
                    .extend(source.as_object().unwrap().clone());
                let doc: Document = serde_json::from_value(json!({"key": "a", "steps": [
                    {"connector": c},
                    {"read": {"as": "rows", "from": "raw", "format": "git", "records": "commits"}},
                    {"write": {"from": "rows", "table": table}},
                    {"write": {"from": "rows", "table": other}},
                ]}))
                .unwrap();
                doc.violations()
                    .iter()
                    .any(|v| v.path == "steps.2.write.table.by")
            };
        let git = json!({"git": {"repositories": ["shop/api"]}});
        let by = json!({"name": "a", "replace": true, "by": "repo"});
        let keyed = json!({"name": "b", "key": ["repo", "sha"]});
        assert!(!refused(git.clone(), by.clone(), keyed.clone()));
        assert!(refused(
            json!({"rest": {"path": "/x"}}),
            by.clone(),
            keyed.clone()
        ));
        assert!(refused(
            git.clone(),
            by,
            json!({"name": "b", "replace": true})
        ));
        assert!(refused(git, json!({"name": "a", "by": "repo"}), keyed));
    }

    #[test]
    fn a_git_connector_names_its_repositories_and_a_git_read_its_records() {
        let of = |git: serde_json::Value, records: &str| {
            tokens(&doc(json!([
                {"connector": {"as": "raw", "name": "forge", "git": git}},
                {"read": {"as": "rows", "from": "raw", "format": "git", "records": records}},
                {"write": {"from": "rows", "table": {"name": "Commits", "replace": true}}}
            ])))
        };
        let one = json!({"repositories": ["shop/api.git"]});
        for records in GIT_RECORDS {
            assert_eq!(of(one.clone(), records), Vec::<String>::new());
        }
        for format in [Format::Git, Format::Code] {
            for records in format.record_names() {
                assert!(!record_columns(format, records).is_empty(), "{records}");
            }
        }
        assert_eq!(
            of(one, "lines"),
            ["steps.1.read.records one_of:commits,changes,files"]
        );
        for (every, want) in [
            ("2s", vec![]),
            ("0s", vec!["steps.0.connector.every invalid"]),
            ("2m", vec!["steps.0.connector.every invalid"]),
            (
                "99999999999999999h",
                vec!["steps.0.connector.every invalid"],
            ),
        ] {
            let d = doc(json!([
                {"connector": {"as": "raw", "name": "forge", "rest": {"path": "/x"}, "every": every}},
                {"read": {"as": "rows", "from": "raw", "format": "csv"}},
                {"write": {"from": "rows", "table": {"name": "Commits", "replace": true}}}
            ]));
            assert_eq!(tokens(&d), want, "{every}");
        }
        assert_eq!(
            of(json!({"repositories": ["../x"]}), "files"),
            ["steps.0.connector.git.repositories invalid"]
        );
    }

    /// D1086: in-order reads take one run at a time; parts stay in range.
    #[test]
    fn concurrency_needs_one_run_for_ordered_reads() {
        let doc = |extra: &str, write: &str| -> Document {
            serde_json::from_value(
                serde_json::from_str::<serde_json::Value>(&format!(
                    r#"{{"key": "t", "hosts": ["x.example.org"], {extra}
                    "steps": [{{"fetch": {{"as": "page", "url": "https://x.example.org/a"}}}},
                              {{"write": {{"from": "page", "table": {write}}}}}]}}"#
                ))
                .unwrap(),
            )
            .unwrap()
        };
        let tokens = |d: &Document| {
            d.violations()
                .into_iter()
                .filter(|v| v.path.starts_with("concurrency"))
                .map(|v| format!("{} {}", v.path, v.token))
                .collect::<Vec<_>>()
        };
        let append = r#"{"name": "t", "replace": false}"#;
        let replace = r#"{"name": "t", "replace": true}"#;
        assert!(tokens(&doc(r#""concurrency": {"runs": 4, "items": 8},"#, append)).is_empty());
        assert_eq!(
            tokens(&doc(r#""concurrency": {"runs": 2},"#, replace)),
            ["concurrency.runs concurrency_conflict"]
        );
        assert!(tokens(&doc(r#""concurrency": {"items": 8},"#, replace)).is_empty());
        assert_eq!(
            tokens(&doc(r#""concurrency": {"runs": 0, "items": 65},"#, append)),
            [
                "concurrency.runs range:1..64",
                "concurrency.items range:1..64"
            ]
        );
    }
}
