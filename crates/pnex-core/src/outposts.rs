//! Contract between the server and the `pnex-outpost` binary (it-operations.md D1018,
//! D1019, D1325). The server names a request and gives its values: the text of the
//! request lives in the client's policy and never travels.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::detection::{DetectionFinding, DetectionSource, RunningRule, StreamDetection};
use crate::named_query::{NamedParam, PARAMS_MAX};
use crate::ontology::proposal::Routing;

/// Asks for the next action of one environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostClaim {
    pub environment: String,
    /// SHA-256 of the policy file in force.
    pub policy_digest: String,
    pub outpost_version: String,
    /// What its policy allows, sent until one call succeeds; absent = as announced before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<OutpostRead>>,
    /// The streams its policy follows (live-monitoring.md D1392), sent with `reads`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscriptions: Option<Vec<OutpostSubscription>>,
}

/// A stream an outpost reads at the client and adds up as series: the columns it gives,
/// never where nor how it reads them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostSubscription {
    pub name: String,
    /// What an entity is: one text column each.
    pub by: Vec<String>,
    /// One number column each.
    pub measures: Vec<String>,
    pub step_secs: u32,
    /// Entities of one step at most.
    pub max_entities: u32,
    /// Its policy lets the rules of the org run on the events, at the client
    /// (detection-rules.md D1459).
    #[serde(default)]
    pub detections: bool,
}

/// Series (entities × measures) an org follows at most (Q-SV4).
pub const SERIES_MAX: usize = 10_000;
pub const SUBSCRIPTIONS_MAX: usize = 20;
/// Columns every Table of series starts with: the start of the step, and the identifier
/// that stands for the entity in the metrics.
pub const SERIES_COLUMNS: [&str; 2] = ["at", "series"];

/// A column of a Table of series: written without quotes in SQL.
pub fn series_column_is_valid(name: &str) -> bool {
    name.len() <= NAME_MAX
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !SERIES_COLUMNS.contains(&name)
}

impl OutpostSubscription {
    pub fn is_valid(&self) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        name_is_valid(&self.name)
            && !self.by.is_empty()
            && !self.measures.is_empty()
            && (1..=86_400).contains(&self.step_secs)
            && self.max_entities > 0
            && self.series() <= SERIES_MAX
            && self
                .by
                .iter()
                .chain(&self.measures)
                .all(|c| series_column_is_valid(c) && seen.insert(c))
    }

    pub fn series(&self) -> usize {
        self.measures
            .len()
            .saturating_mul(self.max_entities as usize)
    }
}

/// The rows of one finished step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostSeries {
    /// The subscription.
    pub name: String,
    /// Start of the step, Unix seconds, a multiple of `step_secs`. A step already kept is
    /// kept once: sending it again changes nothing.
    pub at: i64,
    pub rows: Vec<OutpostSeriesRow>,
    /// What the rules found in the same events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<DetectionFinding>,
    /// Fields the rules read that no event carried since the rules last changed. Absent:
    /// no rule ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<Vec<String>>,
    /// What the open chains hold at the end of the step (D1463), given back to start again
    /// from there. Absent: no chain runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub chains: Option<serde_json::Value>,
}

/// The largest state of the chains of a stream, as JSON.
pub const CHAINS_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Asks for the rules of a subscription.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostRulesAsk {
    /// The subscription.
    pub name: String,
    /// The `digest` of those it runs: nothing comes back when they did not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Start of the first step not kept, when the subscription starts: the state of its chains
    /// at that time comes back with the rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
}

/// The rules that are on, for one subscription. None, when the org runs none there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostRules {
    pub digest: String,
    pub source: DetectionSource,
    pub rules: Vec<RunningRule>,
    /// Day of the server, as `2027-03-20`: the exceptions that ended before are not run.
    #[serde(default)]
    pub today: String,
    /// What the open chains held at `before`, when it was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub chains: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostSeriesRow {
    /// In the order of `by`.
    pub entity: Vec<String>,
    /// In the order of `measures`.
    pub values: Vec<Option<f64>>,
}

/// Asks where a subscription starts again, for a stream that keeps no position itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostSeriesStart {
    /// The subscription.
    pub name: String,
    /// Start of the first step, when none was kept yet: a multiple of `step_secs`, Unix
    /// seconds. It is remembered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostSeriesKept {
    /// Start of the first step not kept, Unix seconds. Absent: none was, and none was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_until: Option<i64>,
}

/// A subscription as the org sees it, with the Table that receives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostSubscriptionView {
    #[serde(flatten)]
    pub subscription: OutpostSubscription,
    /// Chosen by a person; nothing comes in before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub dataset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_name: Option<String>,
    /// Fields the rules read that no event of this stream carried: a rule that reads one
    /// may never match.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unseen_fields: Vec<String>,
    /// End of the last step kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub kept_until: Option<String>,
    /// Machine code of what stops it, until a step passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A read an outpost can play, as it announces it (D1334): never the text of the request,
/// its target, its account nor a default value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostRead {
    pub name: String,
    pub version: u32,
    #[serde(default)]
    pub params: Vec<NamedParam>,
    /// Its policy, or a rule of the org, wants an accepted proposal: asked without one,
    /// it is refused.
    #[serde(default)]
    pub approval: bool,
    /// Its policy line says `rows: open`: with the outpost's `llm_rows` on, the AI and the
    /// flows get its rows. Closed by default.
    #[serde(default)]
    pub rows_open: bool,
}

impl OutpostRead {
    /// Bounded: an outpost announces what it wants.
    pub fn is_valid(&self) -> bool {
        let short = |s: &str| s.len() <= ANNOUNCED_TEXT_MAX && !s.contains('\0');
        name_is_valid(&self.name)
            && i32::try_from(self.version).is_ok_and(|v| v > 0)
            && self.params.len() <= PARAMS_MAX
            && self.params.iter().all(|p| {
                short(&p.name)
                    && short(&p.description)
                    && p.default.is_none()
                    && p.values.len() <= ANNOUNCED_VALUES_MAX
                    && p.values.iter().all(|v| short(v))
            })
    }
}

/// The rule of every read without its own.
pub const EVERY_READ: &str = "*";

/// What the org asks before one read leaves (D1345). It only adds to the policy of the
/// outpost: a read whose policy wants an approval always waits for one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OutpostApproval {
    /// Waits for an approval even when the policy lets it go alone.
    #[serde(default)]
    pub required: bool,
    /// Who is told, who approves and in which order, reminder, takeover and expiry
    /// (24 hours by default).
    #[serde(default)]
    pub routing: Routing,
}

/// The rule of one read: its own, or the one of every read.
pub fn approval_of<'a>(
    rules: &'a BTreeMap<String, OutpostApproval>,
    read: &str,
) -> Option<&'a OutpostApproval> {
    rules.get(read).or_else(|| rules.get(EVERY_READ))
}

/// Reads one policy can allow.
pub const READS_MAX: usize = 200;
/// Values of one `choice` parameter.
const ANNOUNCED_VALUES_MAX: usize = 100;
const ANNOUNCED_TEXT_MAX: usize = 500;

/// One named read to play.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OutpostAction {
    /// A UUID, the same in both journals.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub environment: String,
    pub name: String,
    pub version: u32,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = std::collections::BTreeMap<String, Value>))]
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
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub expires_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum OutpostOutcome {
    Succeeded,
    /// Nothing was sent to the source.
    Refused,
    Failed,
}

/// Something a read looked at, and what holds it: a target, a namespace, a pod. The kind is
/// a word of the source. Never an address, an account nor a value of the source (D1490).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostThing {
    /// The same for the same thing in every read of the environment.
    pub id: String,
    pub kind: String,
    pub name: String,
    /// Id of what holds it, given earlier in the list; absent, the environment itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
}

pub const THINGS_MAX: usize = 1000;

/// Bounded texts, and each thing held by an earlier one: no loop.
pub fn things_are_valid(things: &[OutpostThing]) -> bool {
    let text = |s: &str| !s.is_empty() && s.len() <= 512 && !s.contains('\0');
    let mut known = std::collections::HashSet::new();
    things.len() <= THINGS_MAX
        && things.iter().all(|t| {
            let held = t.inside.as_deref().is_none_or(|i| known.contains(i));
            held && text(&t.id) && text(&t.kind) && text(&t.name) && known.insert(t.id.as_str())
        })
}

/// How an action ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostResult {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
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
    /// What the read looked at.
    #[serde(default)]
    pub things: Vec<OutpostThing>,
    pub duration_ms: u64,
}

pub const NAME_MAX: usize = 64;
pub const ENROL_CODE_PREFIX: &str = "pnoutpost_";
pub const KEEP_ROWS_HOURS_DEFAULT: i32 = 24;
pub const KEEP_ROWS_HOURS_MAX: i32 = 720;

fn keep_rows_hours_default() -> i32 {
    KEEP_ROWS_HOURS_DEFAULT
}

/// Declares the outpost of one environment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostCreate {
    /// The `environment` of its policy.
    pub environment: String,
    /// How long the server keeps the rows it reads, 1 to 720 hours.
    #[serde(default = "keep_rows_hours_default")]
    pub keep_rows_hours: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostUpdate {
    /// 1 to 720 hours; a shorter time also applies to the rows already there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_rows_hours: Option<i32>,
    /// Lets the LLM of the organization see the rows of every read, past ones included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_rows: Option<bool>,
    /// The approval rules by read name, `*` for the others; replaces them all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<BTreeMap<String, OutpostApproval>>,
    /// The OpenObserve log stream of the org where the client's collector sends the
    /// outpost's journal (D1325): PneX compares it with its own each hour. Empty: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_stream: Option<String>,
    /// The Table that receives each subscription named here, empty for none; the others
    /// keep theirs. Also needs `datasets:write`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tables: Option<BTreeMap<String, String>>,
    /// The rules on each subscription named here, an empty `table` for none; the others keep
    /// theirs.
    /// Its policy must say `detections: true`. Also needs `detections:write` and
    /// `datasets:write`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detections: Option<BTreeMap<String, StreamDetection>>,
}

/// A log stream name: letters, digits and `_`, 64 at most.
pub fn journal_stream_is_valid(name: &str) -> bool {
    name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Asks for a read whose policy wants an approval: it waits in the proposals inbox.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostProposalCreate {
    pub read: OutpostActionCreate,
    /// Why, for the person who decides; at most 500 characters.
    pub reason: String,
}

/// The code is shown once and works once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostCode {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub outpost_id: String,
    pub code: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub expires_at: String,
    /// `server.url` of its policy: the entry that asks for a client certificate.
    pub server_url: String,
    /// Authority of that entry, PEM; absent when the server has none of its own.
    pub server_ca_pem: Option<String>,
}

impl OutpostView {
    /// The AI and the flows see the rows of this read: the org and the policy both open them.
    pub fn rows_open(&self, read: &str, version: i32) -> bool {
        self.llm_rows
            && self.reads.iter().any(|r| {
                r.name == read && i64::from(r.version) == i64::from(version) && r.rows_open
            })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub environment: String,
    pub keep_rows_hours: i32,
    /// The LLM of the organization may see the rows (D1337).
    #[serde(default)]
    pub llm_rows: bool,
    /// The approval rules by read name, `*` for the others (D1345).
    #[serde(default)]
    pub approvals: BTreeMap<String, OutpostApproval>,
    /// Where PneX reads the outpost's own journal, if anywhere (D1325).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_stream: Option<String>,
    /// Seen within the last two minutes.
    pub online: bool,
    /// SHA-256 of the policy it announced last.
    pub policy_digest: Option<String>,
    pub outpost_version: Option<String>,
    /// The reads its policy allows, as it announced them last. `approval` counts the rules
    /// of the org.
    pub reads: Vec<OutpostRead>,
    /// The streams its policy follows, as it announced them last.
    #[serde(default)]
    pub subscriptions: Vec<OutpostSubscriptionView>,
    /// The Table of each of these subscriptions, empty for none, as an update writes it.
    #[serde(default)]
    pub tables: BTreeMap<String, String>,
    /// The rules on each of these subscriptions, as an update writes them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub detections: BTreeMap<String, StreamDetection>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub last_seen_at: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
}

/// First contact of an outpost: its key stays with it, only the request travels.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostEnrol {
    pub environment: String,
    pub code: String,
    /// Certificate signing request, PEM.
    pub csr_pem: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostRenew {
    /// Certificate signing request, PEM.
    pub csr_pem: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostCertificate {
    pub cert_pem: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub expires_at: String,
}

/// Asks an outpost to play one read of its policy, for a case.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OutpostActionCreate {
    pub name: String,
    pub version: u32,
    /// Values of the parameters: text, number or boolean.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = std::collections::BTreeMap<String, Value>))]
    pub params: serde_json::Map<String, Value>,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub case_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum OutpostActionState {
    Queued,
    /// Given to the outpost, never given twice.
    Claimed,
    Succeeded,
    Refused,
    Failed,
    /// No outpost took it in time.
    Expired,
    /// Taken, and no result came back: the journal of the outpost tells.
    Lost,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutpostActionView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub outpost_id: String,
    pub environment: String,
    pub name: String,
    pub version: i32,
    #[cfg_attr(feature = "openapi", schema(value_type = std::collections::BTreeMap<String, Value>))]
    pub params: serde_json::Map<String, Value>,
    pub requested_by: String,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub case_id: String,
    /// The proposal a person accepted for it, when its policy wants one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub proposal_id: Option<String>,
    pub state: OutpostActionState,
    /// Machine code of a refusal or a failure.
    pub code: Option<String>,
    /// Number of rows read, kept once the rows are gone.
    pub row_count: Option<i32>,
    pub truncated: bool,
    /// The rows, only when one action is read; `null` before the end and once erased.
    pub rows: Option<Vec<Value>>,
    /// What it looked at, kept once the rows are gone.
    #[serde(default)]
    pub things: Vec<OutpostThing>,
    pub duration_ms: Option<i64>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub finished_at: Option<String>,
}

/// Form of an environment and of the name of a read, the same on both sides.
pub fn name_is_valid(s: &str) -> bool {
    s.len() <= NAME_MAX
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}
