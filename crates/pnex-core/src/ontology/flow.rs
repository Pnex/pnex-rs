//! Ontology flow nodes (partners.md D312): `ontology_query`,
//! `object_upsert` and `link_upsert`. Their configs (shared by the editor
//! and the runtime) and the bodies of the internal routes the runtime
//! calls; the backend reads the node config from the *deployed* graph, so
//! a request only carries the values of the message. serde-only, wasm-safe.
//! No `flatten` in the bodies (serde_json `arbitrary_precision`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::aggregate::{check as check_aggregate, AggregateQuery, GroupKey, Metric};
use super::api::{FilterOp, Hop, PropertyFilter, MAX_HOPS, QUERY_LIMIT_MAX};
use super::proposal::Routing;
use super::schema::valid_key;

/// Filter values resolved by the runtime at each message: today's date
/// (`YYYY-MM-DD`, UTC), now (RFC 3339), or `$msg.<path>`.
pub const VALUE_TODAY: &str = "$today";
pub const VALUE_NOW: &str = "$now";
pub const VALUE_MSG_PREFIX: &str = "$msg.";
/// Days around today accepted by `$today-<n>` / `$today+<n>` (crm.md D451).
pub const VALUE_DAYS_MAX: i64 = 3650;
/// `in` value resolved by the server: the codes of a pack setting
/// (`$setting.<pack>.<key>`); an empty setting drops the filter
/// (partners.md D423).
pub const VALUE_SETTING_PREFIX: &str = "$setting.";

/// Writes accepted per org and per minute from the ontology nodes.
pub const WRITES_PER_MINUTE: u32 = 600;

/// One message per row, or one message holding every row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryOutput {
    #[default]
    Each,
    Array,
}

/// `ontology_query`: the objects of one type matching the filters.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OntologyQueryConfig {
    #[serde(default)]
    pub object_type: String,
    #[serde(default)]
    pub filters: Vec<PropertyFilter>,
    /// Key of an object set of the org: only its objects (ontology-evolution.md D1441).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_set: Option<String>,
    /// Property to sort on (title by default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_by: Option<String>,
    #[serde(default)]
    pub descending: bool,
    /// 1–500 (default 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default)]
    pub output: QueryOutput,
    /// Links followed from the selected objects; the rows are the objects
    /// reached (a certification's partners: `accredited_for`, in).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traverse: Vec<Hop>,
    /// Link types joined to each row, both directions, open links only
    /// (partners.md D402).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with_links: Vec<String>,
    /// Each row carries its external ids, system → id (D369).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_external_ids: bool,
    /// The records of one real entity are read as one (ontology-identity.md D1404).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolve_identity: bool,
}

/// `ontology_aggregate`: numbers over the objects of one type matching the
/// filters (viz.md D587). It reads; it never writes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OntologyAggregateConfig {
    #[serde(default)]
    pub object_type: String,
    #[serde(default)]
    pub filters: Vec<PropertyFilter>,
    /// Key of an object set of the org: only its objects (ontology-evolution.md D1441).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_set: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_by: Vec<GroupKey>,
    #[serde(default)]
    pub metrics: Vec<Metric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl OntologyAggregateConfig {
    /// The request, over the filters resolved for one message.
    pub fn request(&self, filters: Vec<PropertyFilter>) -> AggregateQuery {
        AggregateQuery {
            query: super::api::OntologyQuery {
                type_key: Some(self.object_type.clone()),
                object_set: self.object_set.clone(),
                filters,
                ..Default::default()
            },
            group_by: self.group_by.clone(),
            metrics: self.metrics.clone(),
            limit: self.limit,
        }
    }

    /// Save validation: a node just dropped has no metric yet. Existence in
    /// the schema is checked at deploy.
    pub fn check(&self) -> Option<(&'static str, String)> {
        let filters = OntologyQueryConfig {
            object_type: self.object_type.clone(),
            filters: self.filters.clone(),
            object_set: self.object_set.clone(),
            ..Default::default()
        };
        if let Some(problem) = filters.check() {
            return Some(problem);
        }
        if self.metrics.is_empty() {
            return None;
        }
        let (field, _) = check_aggregate(&self.request(self.filters.clone())).err()?;
        Some((
            "ontology_aggregate_invalid",
            format!("invalid aggregate: {field}"),
        ))
    }

    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.object_type.is_empty() || self.metrics.is_empty() {
            return bad("ontology_node_unset", "pick an object type and a metric");
        }
        self.check()
    }
}

/// Link types an `ontology_query` may join to its rows.
pub const WITH_LINKS_MAX: usize = 8;
/// Links of one type joined to one row.
pub const LINKS_PER_ROW_MAX: usize = 200;

/// Prefix of an `object_upsert` key naming the object by its link to
/// `msg.linked_id`: `@linked:<link_type>`.
pub const LINKED_KEY_PREFIX: &str = "@linked:";

/// The link type of an `@linked:<link_type>` key, when well formed.
pub fn linked_type(key: &str) -> Option<&str> {
    key.strip_prefix(LINKED_KEY_PREFIX).filter(|s| valid_key(s))
}

/// `object_upsert`: `msg.payload` = the properties, matched on `key` (a
/// unique property of the type), on `msg.object_id` when `key` = `id`, on
/// `msg.external_id` when `key` = `@external:<system>` (D369), or on the
/// object linked to `msg.linked_id` when `key` = `@linked:<link_type>`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ObjectUpsertConfig {
    #[serde(default)]
    pub object_type: String,
    #[serde(default)]
    pub key: String,
    /// An object already there is left as is (a rule must not reset a
    /// finding a human reviewed): only absent ones are created.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_existing: bool,
    /// The object, or the properties it changes, is a proposal waiting for
    /// a human (proposals.md D375); nothing is written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub propose: bool,
    /// With `propose`: who decides and by when (proposals.md D1063).
    #[serde(default, skip_serializing_if = "Routing::is_empty")]
    pub routing: Routing,
    /// Country (ISO 3166 code) of the national phone numbers of a property
    /// (D1056): `{"phone": "FR"}` stores `06 12 34 56 78` as `+33612345678`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub phone_countries: BTreeMap<String, String>,
}

impl ObjectUpsertConfig {
    /// The message's text values of `phone_countries` properties, given
    /// their country (`{number, country}`, D1056).
    pub fn with_phone_countries(&self, properties: &Map<String, Value>) -> Map<String, Value> {
        let mut out = properties.clone();
        for (key, country) in &self.phone_countries {
            if let Some(Value::String(n)) = out.get(key) {
                let n = n.clone();
                out.insert(
                    key.clone(),
                    serde_json::json!({ "number": n, "country": country }),
                );
            }
        }
        out
    }
}

/// `link_upsert`: opens (or updates the attributes of) the link
/// `msg.payload.source_id` → `msg.payload.target_id`, or closes it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LinkUpsertConfig {
    #[serde(default)]
    pub link_type: String,
    #[serde(default)]
    pub close: bool,
    /// A link of this pair closed before is answered as is, never opened
    /// again: a candidate a human rejected is not proposed twice
    /// (web-presence.md D362).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_closed: bool,
    /// A new link is a proposal waiting for a human (proposals.md D375);
    /// an open link still gets its attributes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub propose: bool,
    /// With `propose`: who decides and by when (proposals.md D1063).
    #[serde(default, skip_serializing_if = "Routing::is_empty")]
    pub routing: Routing,
    /// Numeric attribute that only rises: an open link keeps its attributes
    /// when the message brings a lower value (a weaker candidate never
    /// degrades a confirmed link).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub keep_best: String,
    /// `@external:<system>`: the source is named by
    /// `msg.payload.source_external_id`, its id in that system (D369).
    /// Empty: `msg.payload.source_id`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_key: String,
    /// Same for the target (`msg.payload.target_external_id`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_key: String,
    /// `@external:<system>`: the link itself is named by
    /// `msg.payload.link_external_id`, its id in that system (D369). A link
    /// found between other ends is closed and the new pair takes the
    /// identity (Shan, 2026-12-03). Empty: the link is the pair's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub link_key: String,
}

/// `identity_match` (ontology-identity.md D1405): weighs the clues the type declares between
/// `msg.payload.object_id` and the other objects of the type, and proposes `same_as`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IdentityMatchConfig {
    #[serde(default)]
    pub object_type: String,
    /// A pair with a strong clue and none against is linked at once. Never between two
    /// people, nor when both already stand for several records: a person decides.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    /// Who decides and by when (proposals.md D1063).
    #[serde(default, skip_serializing_if = "Routing::is_empty")]
    pub routing: Routing,
}

impl IdentityMatchConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        if !self.object_type.is_empty() && !valid_key(&self.object_type) {
            return bad("identity_match_invalid", "invalid object type key");
        }
        self.routing
            .check()
            .and_then(|f| bad("identity_match_invalid", &format!("invalid routing.{f}")))
    }

    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.object_type.is_empty() {
            return bad("ontology_node_unset", "pick an object type");
        }
        self.check()
    }
}

/// `case_detection` (live-monitoring.md D1399): finds the object a series is about and
/// proposes its anomaly to the open cases that hold it, or as a new case.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CaseDetectionConfig {
    #[serde(default)]
    pub object_type: String,
    /// Unique property that `msg.topic` holds, or `@external:<system>`.
    #[serde(default)]
    pub key: String,
    /// Title of the proposal; empty: `Anomaly`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Who decides and by when (proposals.md D1063).
    #[serde(default, skip_serializing_if = "Routing::is_empty")]
    pub routing: Routing,
}

/// Longest label of a detection, in characters.
pub const DETECTION_LABEL_MAX: usize = 80;

impl CaseDetectionConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        let key_ok = |k: &str| k.is_empty() || valid_key(k);
        if !key_ok(&self.object_type)
            || !(key_ok(&self.key) || super::external::external_system(&self.key).is_some())
            || self.label.chars().count() > DETECTION_LABEL_MAX
            || self.label.chars().any(char::is_control)
        {
            return bad("case_detection_invalid", "invalid type, key or label");
        }
        self.routing
            .check()
            .and_then(|f| bad("case_detection_invalid", &format!("invalid routing.{f}")))
    }

    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.object_type.is_empty() || self.key.is_empty() {
            return bad("ontology_node_unset", "pick an object type and its key");
        }
        self.check()
    }
}

/// `POST /internal/flow/ontology/detection`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowDetectionRequest {
    pub node: FlowNodeRef,
    /// What the series is about: the value of the node's key.
    pub entity: String,
    /// Start of the episode, which names it.
    pub since_ms: i64,
    #[serde(default)]
    pub measures: DetectionMeasures,
}

/// What the `anomaly` node said of the sample.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct DetectionMeasures {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lower: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upper: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FlowDetectionAck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// Empty when the episode was proposed before.
    pub proposals: Vec<String>,
    /// The proposal opens a case.
    pub new_case: bool,
}

/// `POST /internal/flow/ontology/match`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowMatchRequest {
    pub node: FlowNodeRef,
    pub object_id: String,
}

/// What became of one other record (ontology-identity.md D1405).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchOutcome {
    /// Waits for a decision, or was accepted by `automatic`.
    Proposed,
    /// A clue against: the open proposal, if any, is withdrawn.
    Contradicted,
    /// The clues that held its open proposal are gone: it is withdrawn.
    Withdrawn,
    /// Judged before: rejected, parted by a person, or said to be different.
    Judged,
    /// Another pair of records of the same two entities already waits for a decision.
    Waiting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchPair {
    pub object_id: String,
    pub outcome: MatchOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
    /// Property or link type of each clue, `name` for close names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strong: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weak: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub against: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MatchReport {
    pub object_id: String,
    pub pairs: Vec<MatchPair>,
}

/// A routing only goes with `propose` and keeps its delays in range (D1063).
fn routing_fault(propose: bool, routing: &Routing) -> Option<String> {
    if routing.is_empty() {
        return None;
    }
    if !propose {
        return Some("routing needs propose".into());
    }
    routing.check().map(|f| format!("invalid routing.{f}"))
}

fn bad(code: &'static str, message: &str) -> Option<(&'static str, String)> {
    Some((code, message.to_string()))
}

impl OntologyQueryConfig {
    /// Save validation: keys well formed, limit bounded. Existence in the
    /// schema is checked at deploy.
    pub fn check(&self) -> Option<(&'static str, String)> {
        let key_ok = |k: &str| k.is_empty() || valid_key(k);
        let filter_ok = |k: &str| valid_key(k) || super::external::external_system(k).is_some();
        if !key_ok(&self.object_type)
            || self.filters.iter().any(|f| !filter_ok(&f.key))
            || self.order_by.as_deref().is_some_and(|k| !valid_key(k))
            || self.object_set.as_deref().is_some_and(|k| !valid_key(k))
        {
            return bad("ontology_query_invalid", "invalid type or property key");
        }
        if self
            .filters
            .iter()
            .any(|f| f.op == FilterOp::In && !f.value.is_array() && setting_of(&f.value).is_none())
        {
            return bad(
                "ontology_query_invalid",
                "`in` takes a list of values or a $setting.<pack>.<key>",
            );
        }
        if self.limit.is_some_and(|l| l == 0 || l > QUERY_LIMIT_MAX) {
            return bad("ontology_query_invalid", "limit is 1 to 500");
        }
        if self.traverse.len() > MAX_HOPS
            || self.traverse.iter().any(|h| !valid_key(&h.link_type))
            || self.with_links.len() > WITH_LINKS_MAX
            || self.with_links.iter().any(|l| !valid_key(l))
        {
            return bad(
                "ontology_query_invalid",
                "at most 4 traversal steps and 8 joined link types, with valid keys",
            );
        }
        None
    }

    /// Link types the node names (checked against the schema at deploy).
    pub fn link_types(&self) -> impl Iterator<Item = &String> {
        self.traverse
            .iter()
            .map(|h| &h.link_type)
            .chain(self.with_links.iter())
    }

    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.object_type.is_empty() {
            return bad("ontology_node_unset", "pick an object type");
        }
        self.check()
    }
}

impl ObjectUpsertConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        if let Some(m) = routing_fault(self.propose, &self.routing) {
            return bad("object_upsert_invalid", &m);
        }
        let key_ok = |k: &str| k.is_empty() || k == "id" || valid_key(k);
        let external = super::external::external_system(&self.key).is_some();
        let linked = linked_type(&self.key).is_some();
        if !key_ok(&self.object_type) || !(external || linked || key_ok(&self.key)) {
            return bad("object_upsert_invalid", "invalid type or key");
        }
        // A creation proposal carries no identity nor link: its acceptance
        // would create an object the next run cannot find.
        let country_ok = |c: &String| c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase());
        if self
            .phone_countries
            .iter()
            .any(|(k, c)| !valid_key(k) || !country_ok(c))
        {
            return bad(
                "object_upsert_invalid",
                "phone_countries: a property key and an ISO 3166 code",
            );
        }
        if (external || linked) && self.propose {
            return bad(
                "object_upsert_invalid",
                "an @external or @linked key does not take propose",
            );
        }
        None
    }

    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.object_type.is_empty() || self.key.is_empty() {
            return bad("ontology_node_unset", "pick an object type and its key");
        }
        self.check()
    }
}

impl LinkUpsertConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        if let Some(m) = routing_fault(self.propose, &self.routing) {
            return bad("link_upsert_invalid", &m);
        }
        if !self.link_type.is_empty() && !valid_key(&self.link_type) {
            return bad("link_upsert_invalid", "invalid link type key");
        }
        if !self.keep_best.is_empty() && !valid_key(&self.keep_best) {
            return bad("link_upsert_invalid", "invalid keep_best attribute key");
        }
        let end_ok = |k: &str| k.is_empty() || super::external::external_system(k).is_some();
        if !end_ok(&self.source_key) || !end_ok(&self.target_key) || !end_ok(&self.link_key) {
            return bad(
                "link_upsert_invalid",
                "an end key is empty or @external:<system>",
            );
        }
        if !self.link_key.is_empty() && self.propose {
            return bad(
                "link_upsert_invalid",
                "an @external link key does not take propose",
            );
        }
        None
    }

    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.link_type.is_empty() {
            return bad("ontology_node_unset", "pick a link type");
        }
        self.check()
    }
}

/// Who calls: the deployed node (its config is read from that version).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowNodeRef {
    pub org_id: i64,
    pub flow_id: i64,
    pub version: i64,
    pub node_id: String,
    /// The run of an exposed flow the message belongs to: the node then acts with the
    /// caller's rights (business-automation.md D1422).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The trial of a branch flow in a scenario (ontology-evolution.md D1449): the server
    /// reads the node from the trial and keeps its writes in the scenario.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_id: Option<String>,
}

/// `ontology_outbox_read` and `ontology_outbox_ack` (ontology.md D1061): the outbox
/// consumer the node reads or acknowledges. `limit` is the page size of a read.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OutboxNodeConfig {
    #[serde(default)]
    pub consumer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl OutboxNodeConfig {
    /// Save validation: a node just dropped has no consumer yet.
    pub fn check(&self) -> Option<(&'static str, String)> {
        if self.limit.is_some_and(|l| !(1..=1000).contains(&l)) {
            return bad(crate::err_codes::FIELD_INVALID, "limit: 1 to 1000");
        }
        None
    }

    /// Deploy validation; the consumer's existence is checked by the backend.
    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.consumer.trim().is_empty() {
            return bad(
                crate::err_codes::OUTBOX_NODE_UNSET,
                "pick an outbox consumer",
            );
        }
        self.check()
    }
}

/// `POST /internal/flow/ontology/outbox/{read,ack}`: the node, and for an ack the position
/// applied up to (the `next` of a read).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowOutboxRequest {
    pub node: FlowNodeRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_to: Option<String>,
}

/// `POST /internal/flow/ontology/query`: the filters with their values
/// resolved by the runtime (same keys and operators as the config).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowQueryRequest {
    pub node: FlowNodeRef,
    #[serde(default)]
    pub values: Vec<Value>,
}

/// Reply of `POST /internal/flow/ontology/query`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FlowQueryReply {
    pub count: i64,
    pub rows: Vec<FlowQueryRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowQueryRow {
    pub object: super::api::ObjectView,
    /// Link type → `[{direction, attributes, valid_from, other: {id, type,
    /// title, properties}}]`, for the node's `with_links`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub links: Map<String, Value>,
    /// System → external id, for the node's `with_external_ids` (D369).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub external_ids: std::collections::BTreeMap<String, String>,
    /// The key shared by the records of one entity, for the node's `resolve_identity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

/// `POST /internal/flow/ontology/upsert`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowUpsertRequest {
    pub node: FlowNodeRef,
    /// `msg.object_id` when the node's key is `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// `msg.external_id` when the node's key is `@external:<system>` (D369).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    /// `msg.linked_id` when the node's key is `@linked:<link_type>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub properties: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<i32>,
    /// Confidence of a proposal (0..=100), from `msg.confidence`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// Evidence of a proposal, from `msg.evidence`.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub evidence: Value,
    /// `msg.about`: the object a new one with a personal title is about
    /// (an employer); its name objected there stops the creation (D447).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// `msg.links`, with `propose` only: links from a new object, made when
    /// its proposal is accepted (several readings of one person, each tied
    /// to its meeting).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<FlowNewLink>,
    /// `msg.ai`, set by `llm_text`: the write holds AI text, from this model and skill
    /// version (ontology.md D1066, proposals.md D1136).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<FlowAiMark>,
}

/// AI mark a flow message carries (`msg.ai`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowAiMark {
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<crate::vision_ai::SkillUsed>,
    /// The org prompt version that gave the task (ai-instructions.md D1174).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<crate::vision_ai::SkillUsed>,
}

/// One link a proposed object gets on acceptance: from it to `target_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowNewLink {
    pub link_type: String,
    pub target_id: String,
}

/// `POST /internal/flow/ontology/link`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowLinkRequest {
    pub node: FlowNodeRef,
    /// Empty when the node's `source_key` names the source by
    /// `source_external_id`.
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub target_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_external_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_external_id: Option<String>,
    /// The link's own id in the system of the node's `link_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_external_id: Option<String>,
    #[serde(default)]
    pub attributes: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<String>,
    /// Confidence of a proposal (0..=100), from `msg.payload.confidence`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// Evidence of a proposal (quotes, a model's opinion), from
    /// `msg.payload.evidence`.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub evidence: Value,
    /// The org rule that accepts the proposal without a human
    /// (proposals.md D377), from `msg.payload.accept`; cited as the reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept: Option<String>,
}

/// Answer of an upsert: the object, and whether it was created. A
/// proposing node answers the object as it stands (none when it would be
/// created) and the proposal (none when the same one was made before).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowUpsertAck {
    pub created: bool,
    #[serde(default)]
    pub object: Option<super::api::ObjectView>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proposed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
    /// Nothing was written: the object would carry a contact point that
    /// objected or was erased (crm.md D610).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opposed: bool,
}

/// The pack setting an `in` value names (`<pack>.<key>`), if it is one.
pub fn setting_of(v: &Value) -> Option<&str> {
    v.as_str()?.strip_prefix(VALUE_SETTING_PREFIX).filter(|k| {
        k.split_once('.')
            .is_some_and(|(a, b)| valid_key(a) && valid_key(b))
    })
}

/// The day offset of `$today-<n>` / `$today+<n>` (crm.md D451).
pub fn days_of(token: &str) -> Option<i64> {
    let rest = token.strip_prefix(VALUE_TODAY)?;
    let (sign, n) = match rest.split_at_checked(1)? {
        ("-", n) => (-1, n),
        ("+", n) => (1, n),
        _ => return None,
    };
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<i64>()
        .ok()
        .filter(|d| *d <= VALUE_DAYS_MAX)
        .map(|d| sign * d)
}

/// `today` (`YYYY-MM-DD`) moved by `days`.
fn shift_date(today: &str, days: i64) -> Option<String> {
    let d = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d").ok()?;
    Some(
        d.checked_add_signed(chrono::Duration::days(days))?
            .format("%Y-%m-%d")
            .to_string(),
    )
}

/// Resolves the runtime value tokens of a filter value; `msg` reads a
/// path of the message (`None` = absent).
pub fn resolve_value(
    v: &Value,
    today: &str,
    now: &str,
    msg: &dyn Fn(&str) -> Option<Value>,
) -> Value {
    match v {
        Value::String(s) if s == VALUE_TODAY => Value::String(today.to_string()),
        Value::String(s) if days_of(s).is_some() => {
            shift_date(today, days_of(s).unwrap_or(0)).map_or(Value::Null, Value::String)
        }
        Value::String(s) if s == VALUE_NOW => Value::String(now.to_string()),
        Value::String(s) if s.starts_with(VALUE_MSG_PREFIX) => {
            msg(&s[VALUE_MSG_PREFIX.len()..]).unwrap_or(Value::Null)
        }
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|x| resolve_value(x, today, now, msg))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod aggregate_node_tests {
    use super::*;
    use crate::ontology::aggregate::MetricOp;

    #[test]
    fn a_dropped_node_saves_but_does_not_deploy() {
        let mut c = OntologyAggregateConfig::default();
        assert_eq!(c.check(), None);
        assert_eq!(c.check_deployable().unwrap().0, "ontology_node_unset");
        c.object_type = "article".into();
        c.metrics = vec![Metric {
            key: "n".into(),
            op: Some(MetricOp::Count),
            property: None,
            weight: None,
            filter: None,
            ratio: vec![],
            percent: false,
        }];
        assert_eq!(c.check_deployable(), None);
        c.limit = Some(0);
        assert_eq!(c.check().unwrap().0, "ontology_aggregate_invalid");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn today_offsets_resolve() {
        let none = |_: &str| None;
        let r = |v: &str| resolve_value(&json!(v), "2026-03-01", "", &none);
        assert_eq!(r("$today-14"), json!("2026-02-15"));
        assert_eq!(r("$today+1"), json!("2026-03-02"));
        assert_eq!(r("$today-0"), json!("2026-03-01"));
        // Not a token: kept as text.
        assert_eq!(r("$today-"), json!("$today-"));
        assert_eq!(r("$today-1d"), json!("$today-1d"));
        assert_eq!(r("$today*2"), json!("$today*2"));
        assert_eq!(days_of("$today-3651"), None);
        assert_eq!(days_of("$today+3650"), Some(3650));
    }

    #[test]
    fn a_routing_goes_with_propose_and_valid_delays() {
        let routed: ObjectUpsertConfig = serde_json::from_value(json!({
            "object_type": "finding", "key": "id", "propose": true,
            "routing": {"assignee": {"kind": "role", "ref": "admin"}, "due_in_s": 3600}
        }))
        .unwrap();
        assert!(routed.check().is_none());
        let unproposed = ObjectUpsertConfig {
            propose: false,
            ..routed.clone()
        };
        assert!(unproposed.check().is_some());
        let mut late = routed.clone();
        late.routing.expires_in_s = Some(60);
        assert_eq!(late.check().unwrap().0, "object_upsert_invalid");
        let link: LinkUpsertConfig = serde_json::from_value(json!({
            "link_type": "web_site", "routing": {"due_in_s": 60}
        }))
        .unwrap();
        assert!(link.check().is_some());
    }

    #[test]
    fn configs_are_checked() {
        let q: OntologyQueryConfig = serde_json::from_value(json!({
            "object_type": "procedure",
            "filters": [{"key": "next_due", "op": "lte", "value": "$today"},
                        {"key": "state", "op": "in", "value": ["open"]}],
            "limit": 200
        }))
        .unwrap();
        assert!(q.check_deployable().is_none());
        let bad_in: OntologyQueryConfig = serde_json::from_value(json!({
            "object_type": "x", "filters": [{"key": "state", "op": "in", "value": "open"}]
        }))
        .unwrap();
        assert!(bad_in.check().is_some());
        assert_eq!(
            OntologyQueryConfig::default().check_deployable().unwrap().0,
            "ontology_node_unset"
        );
        let u = ObjectUpsertConfig {
            object_type: "finding".into(),
            key: "id".into(),
            skip_existing: false,
            propose: false,
            routing: Default::default(),
            phone_countries: Default::default(),
        };
        let ext_filter: OntologyQueryConfig = serde_json::from_value(json!({
            "object_type": "x", "filters": [{"key": "@external:erp", "op": "eq", "value": "42"}]
        }))
        .unwrap();
        assert!(ext_filter.check().is_none());
        assert!(u.check_deployable().is_none());
        let ext = |key: &str, propose| ObjectUpsertConfig {
            object_type: "finding".into(),
            key: key.into(),
            skip_existing: false,
            propose,
            routing: Default::default(),
            phone_countries: Default::default(),
        };
        assert!(ext("@external:erp", false).check_deployable().is_none());
        assert!(ext("@external:Erp", false).check().is_some());
        assert!(ext("@external:erp", true).check().is_some());
        assert!(ext("@linked:works_at", false).check_deployable().is_none());
        assert!(ext("@linked:Bad", false).check().is_some());
        // D1056: a national number of a listed property goes with its country.
        let mut phone = u.clone();
        phone.phone_countries.insert("phone".into(), "FR".into());
        assert!(phone.check().is_none());
        let props = json!({"phone": "06 12 34 56 78", "name": "x"});
        let out = phone.with_phone_countries(props.as_object().unwrap());
        assert_eq!(
            out["phone"],
            json!({"number": "06 12 34 56 78", "country": "FR"})
        );
        assert_eq!(out["name"], json!("x"));
        phone.phone_countries.insert("phone".into(), "fr".into());
        assert!(phone.check().is_some());
        assert!(ext("@linked:works_at", true).check().is_some());
        assert!(LinkUpsertConfig {
            link_type: "Bad".into(),
            ..Default::default()
        }
        .check()
        .is_some());
        let ends = |source_key: &str| LinkUpsertConfig {
            link_type: "works_at".into(),
            source_key: source_key.into(),
            ..Default::default()
        };
        assert!(ends("@external:erp").check().is_none());
        assert!(ends("id").check().is_some());
        let named = |link_key: &str, propose: bool| LinkUpsertConfig {
            link_type: "works_at".into(),
            link_key: link_key.into(),
            propose,
            ..Default::default()
        };
        assert!(named("@external:erp", false).check().is_none());
        assert!(named("@external:erp", true).check().is_some());
        assert!(named("erp", false).check().is_some());
    }

    #[test]
    fn values_resolve_from_the_message() {
        let msg = |p: &str| (p == "payload.siren").then(|| json!("123456789"));
        let v = resolve_value(
            &json!(["$today", "$msg.payload.siren", 3]),
            "2026-10-19",
            "t",
            &msg,
        );
        assert_eq!(v, json!(["2026-10-19", "123456789", 3]));
        assert_eq!(
            resolve_value(&json!("$msg.nope"), "", "", &msg),
            Value::Null
        );
    }
}
