//! Wire types of `/api/v1/ontology/*` (D176–D187), shared by the backend,
//! the UI and the assistant.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{LinkTypeDef, ObjectTypeDef};

/// Maximum hops of a query traversal (D185: the API stays bounded).
pub const MAX_HOPS: usize = 4;

/// Roles of the links between people an introduction path follows (crm.md
/// D338, D441): who knows, recommends, employs or directs whom, and who
/// belongs to a professional group.
pub const INTRODUCTION_LINKS: &[&str] = &[
    super::roles::KNOWS,
    super::roles::RECOMMENDED,
    super::roles::EMPLOYS,
    super::roles::MANAGES,
    super::roles::MEMBER_OF,
];
pub const QUERY_LIMIT_MAX: u64 = 500;
pub const TITLE_MAX: usize = 255;

/// An object type as listed: system types carry version 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectTypeView {
    pub def: ObjectTypeDef,
    pub version: i32,
    #[serde(default)]
    pub pack_key: Option<String>,
    /// Live objects of the type in the org.
    #[serde(default)]
    pub object_count: i64,
    /// The org refuses any breaking change of the type (D1510).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<super::type_plan::TypeLock>,
}

/// Who decides when an agent or a flow makes one declared transition (D563,
/// business-automation.md D1412). Without a rule, one person decides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TransitionRule {
    /// Key of the enum property.
    pub property: String,
    /// The value left; absent: the initial value, at creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub to: String,
    /// Written at once, with the rights of who makes it.
    #[serde(default)]
    pub automatic: bool,
    /// Steps of people, who is told, reminder, takeover and expiry.
    #[serde(default)]
    pub routing: super::proposal::Routing,
    /// The only agent that may make it (business-automation.md D1411); a person still may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub agent_id: Option<String>,
    /// The only flow that may make it; a person still may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<i64>,
}

/// Who reads the objects of a type (D1442): a member whose `attribute` holds the value of
/// `property`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RowPolicyInput {
    /// An enum or a reference of the type, never a free text.
    pub property: String,
    /// Key of an attribute of the members, e.g. `region`.
    pub attribute: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RowPolicyView {
    pub type_key: String,
    pub property: String,
    pub attribute: String,
    /// Objects without a value: only owners and admins read them.
    pub without_value: i64,
    /// Tables of the pipelines that write these objects. The policy does not protect them:
    /// mark them (governance.md D798).
    pub tables: Vec<String>,
}

/// What one member reads of a type under a row policy (D1442), shown to an owner or an admin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RowPolicyReach {
    pub type_key: String,
    /// Live objects of the type the member reads.
    pub visible: i64,
    /// Live objects of the type.
    pub total: i64,
    /// Up to 3 objects the member does not read, by title, as the caller may see them.
    pub hidden: Vec<HiddenObject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HiddenObject {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub title: String,
}

/// What the org set on the processes of one object type, kept outside the type and its pack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransitionRules {
    pub rules: Vec<TransitionRule>,
    /// Property → state → hours; 0 takes the delay of the pack away.
    pub due_hours: BTreeMap<String, BTreeMap<String, u32>>,
    /// Property → state → who is told of an object late there.
    pub remind: BTreeMap<String, BTreeMap<String, super::proposal::Assignee>>,
}

/// Who decides one step of a process: a transition made by an agent or a flow (D563, D1412).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ProcessDecision {
    /// The state left; absent: the initial state, at creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub to: String,
    /// Written at once, with the rights of who makes it.
    #[serde(default)]
    pub automatic: bool,
    /// Steps of people, who is told, reminder, takeover and expiry.
    #[serde(default, skip_serializing_if = "super::proposal::Routing::is_empty")]
    pub routing: super::proposal::Routing,
    /// The only agent that may make it (business-automation.md D1411); a person still may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub agent_id: Option<String>,
    /// The only flow that may make it; a person still may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<i64>,
}

/// The settings of the org for one process (business-automation.md D1481): the process
/// itself, its states and its transitions, is the enum property of an object type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ProcessInput {
    /// `<type>.<property>`, such as `purchase_request.status`.
    pub key: String,
    /// The transitions of agents and flows the org decides of. One not named here waits for
    /// one person.
    #[serde(default)]
    pub decisions: Vec<ProcessDecision>,
    /// State → hours before an object is late there, in place of the delay of the pack; 0:
    /// never late.
    #[serde(default)]
    pub due_hours: BTreeMap<String, u32>,
    /// State → the person, team or role told once of each object late there; a state not
    /// named here tells nobody.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remind: BTreeMap<String, super::proposal::Assignee>,
}

/// Where the objects of a process are now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProcessStatus {
    pub key: String,
    /// Every state, in the order of the type.
    pub states: Vec<ProcessState>,
    /// The objects late for the longest, 50 at most.
    pub late: Vec<LateObject>,
    /// The real process (ontology-evolution.md D1450): every change of state the trace kept, beside
    /// the declared transitions never seen. Most frequent first.
    #[serde(default)]
    pub moves: Vec<ProcessMove>,
}

/// One change of state of a process, declared or seen (D1450).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProcessMove {
    /// The state left; absent: the object was created in `to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The state reached; absent: the value was cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Objects the reader may read that made it; 0: declared, never seen.
    pub count: i64,
    /// Median hours spent in `from` before it; absent at creation or never seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_hours: Option<f64>,
    /// The type declares it.
    pub declared: bool,
}

impl ProcessMove {
    /// Seen changes beside the declared ones: declared and never seen ones are added with
    /// `count` 0, most frequent first.
    pub fn merge(
        seen: Vec<ProcessMove>,
        declared: &[super::schema::Transition],
    ) -> Vec<ProcessMove> {
        let is_declared = |m: &ProcessMove| {
            declared
                .iter()
                .any(|t| t.from == m.from && Some(&t.to) == m.to.as_ref())
        };
        let mut out: Vec<ProcessMove> = seen
            .into_iter()
            .map(|m| ProcessMove {
                declared: is_declared(&m),
                ..m
            })
            .collect();
        for t in declared {
            if !out
                .iter()
                .any(|m| m.from == t.from && m.to.as_ref() == Some(&t.to))
            {
                out.push(ProcessMove {
                    from: t.from.clone(),
                    to: Some(t.to.clone()),
                    declared: true,
                    ..Default::default()
                });
            }
        }
        out.sort_by_key(|n| std::cmp::Reverse(n.count));
        out
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProcessState {
    pub state: String,
    pub count: i64,
    pub late: i64,
    /// The delay in force, of the org or else of the pack; absent: never late.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_hours: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LateObject {
    pub object: ObjectRef,
    pub state: String,
    /// When it entered the state.
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub since: String,
}

/// Create (`expected_version` absent) or new version of an org type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectTypeInput {
    pub def: ObjectTypeDef,
    #[serde(default)]
    pub expected_version: Option<i32>,
    /// What becomes of the stored values the new definition refuses (D1437).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversions: Vec<super::conversion::Conversion>,
    /// Fingerprint of the plan that was read (D1510): asked when the change has an effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectTypeVersionView {
    pub version: i32,
    pub def: ObjectTypeDef,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[serde(flatten)]
    pub provenance: crate::provenance::Provenance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkTypeView {
    pub def: LinkTypeDef,
    pub version: i32,
    #[serde(default)]
    pub pack_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkTypeInput {
    pub def: LinkTypeDef,
    #[serde(default)]
    pub expected_version: Option<i32>,
    /// What becomes of the stored values the new definition refuses (D1437).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversions: Vec<super::conversion::Conversion>,
}

/// Compact reference to an object (link ends, breadcrumbs, search).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectRef {
    pub id: String,
    pub type_key: String,
    pub title: String,
    /// Key of the native row for system types (e.g. a device registry id),
    /// used by the UI to deep-link the specialised page.
    #[serde(default)]
    pub native_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectView {
    pub id: String,
    pub type_key: String,
    pub title: String,
    pub native_id: String,
    pub system: bool,
    pub properties: Map<String, Value>,
    #[serde(default)]
    pub type_version: Option<i32>,
    pub version: i32,
    #[serde(default)]
    pub source_ref: Option<String>,
    pub valid_from: String,
    #[serde(default)]
    pub valid_to: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
    /// Keys hidden from the caller by their classification (crm.md D443);
    /// `title` when the title itself is hidden.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redacted: Vec<String>,
    /// Set once the object's personal data was erased (crm.md D446): a
    /// shell kept for the links and provenance of other objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub erased_at: Option<String>,
    /// Read with `as_of` (markets-research.md D900): `exact` when title
    /// and properties are the ones known at that instant, `unknown` when
    /// the history does not reach it (the current ones are returned).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub properties_as_of: Option<String>,
    /// Where a point of interest is today, on an object read or a query without
    /// `as_of`, for a caller who may read points of interest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<GeoPosition>,
    /// Derived values (ontology-evolution.md D1444), computed with the rights of the reader: every one
    /// on an object read, those asked by `derived` in a query.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub derived: std::collections::BTreeMap<String, super::derived::DerivedValue>,
    /// Composed links on an object read (ontology-evolution.md D1451): the objects each one reaches
    /// through objects the reader sees.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub composed: Vec<ComposedLinks>,
}

/// The objects one composed link reaches from an object (D1451). `direction` is `in`
/// when the object is at its `to_types` end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ComposedLinks {
    pub link_type: String,
    pub direction: Direction,
    pub objects: Vec<ObjectRef>,
    /// More objects than shown (`COMPOSED_MAX`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Objects shown per composed link on an object read.
pub const COMPOSED_MAX: usize = 100;

/// WGS 84, decimal degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GeoPosition {
    pub latitude: f64,
    pub longitude: f64,
}

/// Create or update an object. For a system object only `properties`
/// (the org's extra properties) is writable; its title is the native one.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectInput {
    #[serde(default)]
    pub type_key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
    #[serde(default)]
    pub expected_version: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkView {
    pub id: i64,
    pub link_type: String,
    pub source: ObjectRef,
    pub target: ObjectRef,
    pub attributes: Map<String, Value>,
    pub valid_from: String,
    #[serde(default)]
    pub valid_to: Option<String>,
    #[serde(default)]
    pub source_ref: Option<String>,
    /// `partial` on a read at `as_of` when the state shown was taken over
    /// at the versioning migration: an earlier closing or attribute change
    /// has no known date (markets-research.md D913, Q-BT1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<String>,
    /// A composed link (ontology-evolution.md D1451), computed at read: no stored link
    /// (`id` 0), valid now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub composed: bool,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkInput {
    pub link_type: String,
    pub source_id: String,
    pub target_id: String,
    #[serde(default)]
    pub attributes: Map<String, Value>,
    /// RFC 3339; default now. A link may start in the past (history entry).
    #[serde(default)]
    pub valid_from: Option<String>,
    /// RFC 3339, after `valid_from` and not in the future: the link is
    /// written closed, as history, even while the same pair has an open
    /// link (only open links are unique per pair).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<String>,
}

/// Updating a link: its attributes, replaced whole (open or closed link).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkUpdate {
    #[serde(default)]
    pub attributes: Map<String, Value>,
}

/// Closing a link: `valid_to` RFC 3339, default now.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkClose {
    #[serde(default)]
    pub valid_to: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Out,
    In,
}

/// One traversal step: follow `link_type` links from the current set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Hop {
    pub link_type: String,
    #[serde(default)]
    pub direction: Direction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Eq,
    Ne,
    Lt,
    Lte,
    Gt,
    Gte,
    /// Case-insensitive substring of a text property.
    Contains,
    /// The text property starts with the value, as stored (a normalized
    /// reference, parts-docs.md D961).
    StartsWith,
    Exists,
    /// The property is not set (an object never processed).
    Missing,
    /// One of the values of a list (texts as stored).
    In,
    /// A list property (D1445) holds at least one of the values.
    ContainsAny,
    /// A list property holds every one of the values.
    ContainsAll,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PropertyFilter {
    /// A property key, or `@external:<system>` to match the object's
    /// external id in that system (D369: `eq`, `in`, `exists`, `missing`).
    /// A link type matches the objects linked to the value, either way
    /// (`eq`, `ne`, `in` object ids, `exists`, `missing`).
    pub key: String,
    pub op: FilterOp,
    /// A money property takes `{"amount": 500000, "currency": "EUR"}` or
    /// `"500000 EUR"`: amounts in another currency never match.
    #[serde(default)]
    pub value: Value,
}

/// Declarative ontology query (D185): select, then traverse, then page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OntologyQuery {
    /// Key of an object set of the org (ontology-evolution.md D1441): only its objects,
    /// read with the caller's rights. Everything else here narrows it further.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_set: Option<String>,
    /// Start set: objects of this type (all types when absent).
    #[serde(default)]
    pub type_key: Option<String>,
    /// Start set: these object ids.
    #[serde(default)]
    pub ids: Vec<String>,
    /// Case-insensitive title search.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub filters: Vec<PropertyFilter>,
    /// `name` or `name:value`, effective labels (D42); several comma-separated terms all required.
    #[serde(default)]
    pub label: Option<String>,
    /// Descendants of this object in the containment tree.
    #[serde(default)]
    pub within: Option<String>,
    #[serde(default)]
    pub traverse: Vec<Hop>,
    /// Filters on the objects `traverse` reaches; `filters` select where it
    /// starts. Ignored without a traversal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reached: Vec<PropertyFilter>,
    /// RFC 3339: objects and links valid at that instant (default now),
    /// with the title and properties known then (`properties_as_of` on
    /// each row) and without objects whose own `known_at` is later
    /// (markets-research.md D900). `label` and `within` still read the
    /// current labels and containment: refused to a point-in-time key.
    #[serde(default)]
    pub as_of: Option<String>,
    /// Id of a scenario (ontology-evolution.md D1448): the objects as its actions leave
    /// them, with the reader's rights. Never with `as_of` or `valid_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub scenario: Option<String>,
    /// RFC 3339: traversed links valid at that instant in the world (D912),
    /// as known at `as_of` (default `as_of`). Alone: what is known today
    /// about that instant. Objects stay read at `as_of`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub valid_at: Option<String>,
    /// `series` properties whose last value is joined (D185); never with
    /// `as_of` (the last value is the present's).
    #[serde(default)]
    pub latest: Vec<String>,
    #[serde(default)]
    pub include_archived: bool,
    /// Reads the objects joined by `same_as` links as one real entity (D1404):
    /// the start set and every hop also take the other records of each object,
    /// at no hop. `text` and each filter may be met by different records of
    /// one entity. A row is always one record, `identity` says which ones go
    /// together.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolve_identity: bool,
    /// Each row carries its external ids (D369), system → id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_external_ids: bool,
    /// Each row carries its links of these types, either way (8 types at most).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with_links: Vec<String>,
    /// Leaves erased shells out of the start set. Set by the server for a
    /// flow, which can no longer write them: never read from a request.
    #[serde(skip)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub skip_erased: bool,
    /// The objects of every type that implements this interface (D1443). A filter on one of
    /// its fields reads the property each type maps it to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    /// Derived values of `type_key` to compute for each row of the page (D1444).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived: Vec<String>,
    /// Property to sort on (as text; ISO dates sort right); title when
    /// absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_by: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub descending: bool,
    #[serde(default)]
    pub limit: Option<u64>,
    #[serde(default)]
    pub offset: Option<u64>,
}

/// Last value of a `series` property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LatestValue {
    pub value: f64,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct QueryRow {
    pub object: ObjectView,
    /// Joined last values, by property key (absent when no data).
    #[serde(default)]
    pub latest: std::collections::BTreeMap<String, LatestValue>,
    /// System → external id (D369), with `with_external_ids`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub external_ids: std::collections::BTreeMap<String, String>,
    /// Links of the types of `with_links`, at the instant of the query: the
    /// 200 latest at most.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkView>,
    /// The row has more links than `links` shows: read them by object.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub links_truncated: bool,
    /// With `resolve_identity`: the same value on every record of one real
    /// entity; absent when the object is alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct QueryResult {
    pub count: i64,
    /// With `resolve_identity`: how many real entities the `count` records stand for; absent
    /// past 10 000 records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<i64>,
    pub rows: Vec<QueryRow>,
}

/// Local graph of an object (D186): nodes and the links among them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Neighborhood {
    pub nodes: Vec<ObjectRef>,
    pub links: Vec<LinkView>,
    /// Object id → colour token of its coloured status (D339).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub colors: std::collections::BTreeMap<String, String>,
    /// The walk stopped at its cap: more links exist than shown (D589).
    #[serde(default)]
    pub truncated: bool,
}

/// One point of a recomposed series (D181).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SeriesPoint {
    pub t: String,
    pub v: f64,
    /// Device that measured the point (object id).
    pub source: String,
}

/// A binding segment: which device fed the property, and when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SeriesSegment {
    pub device: ObjectRef,
    pub metric: String,
    pub from: String,
    #[serde(default)]
    pub to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SeriesView {
    pub property: String,
    #[serde(default)]
    pub unit: Option<String>,
    pub segments: Vec<SeriesSegment>,
    pub points: Vec<SeriesPoint>,
}

/// One change of an object or a link (D184), from the O2 `object_changes`
/// stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChangeView {
    pub at: String,
    /// `object.create` | `object.update` | `object.archive` | `link.open` |
    /// `link.update` | `link.close`.
    pub action: String,
    pub source_ref: String,
    #[serde(default)]
    pub before: Value,
    #[serde(default)]
    pub after: Value,
}

/// What a feed entry is about (external-apps.md D435).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum FeedKind {
    Object,
    Link,
}

/// What happened to it: `close` = archived object or closed link, `delete`
/// = row removed (its state is gone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum FeedAction {
    Create,
    Update,
    Close,
    Delete,
}

/// One entry of the change feed: the latest change of an object or a link
/// within the page, with its current state (none after a delete).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FeedEntry {
    /// Position of this entry: resume after it with `since`.
    pub cursor: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub at: String,
    pub kind: FeedKind,
    pub action: FeedAction,
    /// Object UUID, or link id.
    pub id: String,
    /// Object type, or link type.
    pub type_key: String,
    /// The columns and property keys an update changed since the previous position
    /// (ontology.md D1061); empty for a create, a close or a delete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<ObjectView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkView>,
}

/// A page of the change feed (`GET /ontology/changes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChangeFeed {
    pub changes: Vec<FeedEntry>,
    /// Cursor to pass as `since` next time (unchanged when nothing is new).
    pub next: String,
    /// More entries are ready now: ask again without waiting.
    pub more: bool,
}

/// The seal of a web proof (D408): its place in the org's chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProofSeal {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub seq: i64,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub captured_at: Option<String>,
    #[serde(default)]
    pub manifest_sha256: Option<String>,
    #[serde(default)]
    pub prev_sha256: Option<String>,
}

/// A piece proving an object (external-apps.md D437): a media reached
/// through evidence link types, with its current file and, for a web
/// proof part, the proof's seal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EvidenceItem {
    /// The media object (`media_asset`).
    pub media: ObjectRef,
    /// Media library id: download with `GET /media/{id}/content`.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub asset_id: String,
    pub kind: String,
    /// Part of a web proof: `screenshot`, `html`, `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<i64>,
    #[serde(default)]
    pub content_type: Option<String>,
    /// Link types followed from the object, in order.
    pub via: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<ProofSeal>,
}

/// The newest position of the change feed (`GET /ontology/changes/head`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FeedHead {
    pub cursor: String,
}

/// A pack (D190) as shipped or exported: YAML on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Pack {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    pub version: String,
    /// Shipped packs this one builds on (their types in its links):
    /// installed first when missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub descriptions: super::Names,
    /// Every state of the objects of its types is kept, so a read at an
    /// earlier instant replays it (markets-research.md D914, D900).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    /// Named constraints (ontology-evolution.md D1446): a property that cites one by
    /// `constraint` takes its kind, normalized form and value texts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<super::PropertyDef>,
    /// What several of its types have in common (D1443).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfaces: Vec<super::interface::InterfaceDef>,
    #[serde(default)]
    pub types: Vec<ObjectTypeDef>,
    #[serde(default)]
    pub link_types: Vec<LinkTypeDef>,
    /// Page models (pages.md P13, cases.md K8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub page_templates: Vec<PageTemplate>,
    /// Optional properties added to a type of a required pack or to a
    /// system type (D306).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extends: Vec<TypeExtension>,
    /// Named trees computed on links (D305).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hierarchies: Vec<Hierarchy>,
    /// Applications created at install when the org has none of that key,
    /// ready to use (app-builder.md D513).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<crate::apps::PackApp>,
    /// Imports created in the org at install (D301), never overwritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imports: Vec<super::import::PackImport>,
    /// Registry functions created at install when the org has none of
    /// that name (D316): the pack's rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<PackFunction>,
    /// Starlark run by the `call` steps of shipped pipelines (D936),
    /// `handle(rows)` → rows: never installed in an org's registry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipeline_functions: Vec<PackFunction>,
    /// Fields a `model` step of its pipelines asks the org's AI provider to
    /// pull out of a document, each value with its quote (D841).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extractors: Vec<crate::extractor::Extractor>,
    /// Connectors of the service the pack covers, without their secret, created at
    /// install when the org has none of that name, never overwritten (connectors.md D1232).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connectors: Vec<crate::connectors::PackConnector>,
    /// Named queries: on the Tables of the org (pipelines.md D948), run under the
    /// caller's rights by `POST /analysis/named/{pack}/{key}`, or on a connector (D1160).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queries: Vec<crate::named_query::NamedQuery>,
    /// Flow models created as drafts at install when the org has none of
    /// that name (D316); never deployed by the install (D123). A function
    /// node names its function by `function_name` (resolved at install).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<PackFlow>,
    /// Internal agents created at install when the org has none of that name
    /// (agents.md D1149), never run by the install. A flow model's `agent_run`
    /// node names its agent by `agent_name` (resolved at install).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<PackAgent>,
    /// Prompts and skills created as drafts at install; a changed text files a proposal
    /// at upgrade (ai-instructions.md D1176). Nothing guides a call before a person
    /// activates it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instructions: Vec<PackInstruction>,
    /// Points the org may set in its own layer (D368): thresholds, weights.
    /// Pack functions read them with `pack_setting("<pack>.<key>", default)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<PackSetting>,
    /// Cause → effect pairs of the causal chain detector
    /// (cases.md D906); each one is also two settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causal_pairs: Vec<crate::rca::PackPair>,
    /// What an upgrade does with the values this version no longer accepts, by
    /// `type:<key>` or `link:<key>` (D1437). Each one leads to the definitions shipped here,
    /// whatever the version installed.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub conversions: std::collections::BTreeMap<String, Vec<super::conversion::Conversion>>,
}

/// A point of a pack the org may set (ontology.md D368).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackSetting {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub descriptions: super::Names,
    pub kind: PackSettingKind,
    /// The pack's value, used while the org sets none.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub default: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Longest value of a text setting, characters, when the pack needs
    /// more than [`PACK_SETTING_TEXT_MAX`] (a list of every ROME code).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_len: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PackSettingKind {
    Number,
    Text,
    Bool,
}

/// Longest text setting, unless the pack sets its own `max_len`.
pub const PACK_SETTING_TEXT_MAX: usize = 2000;
/// Ceiling of a pack's own `max_len`: a setting stays a setting, not a file.
pub const PACK_SETTING_TEXT_CEILING: usize = 20_000;

impl PackSetting {
    /// Machine code of what is wrong with `v` for this setting, if anything.
    pub fn check(&self, v: &Value) -> Option<String> {
        use crate::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH};
        match (self.kind, v) {
            (PackSettingKind::Number, Value::Number(n)) => {
                let n = n.as_f64()?;
                (self.min.is_some_and(|m| n < m) || self.max.is_some_and(|m| n > m))
                    .then(|| FIELD_INVALID.to_string())
            }
            (PackSettingKind::Text, Value::String(s)) => {
                let max = self
                    .max_len
                    .unwrap_or(PACK_SETTING_TEXT_MAX)
                    .min(PACK_SETTING_TEXT_CEILING);
                (s.chars().count() > max).then(|| format!("{FIELD_MAX_LENGTH}:{max}"))
            }
            (PackSettingKind::Bool, Value::Bool(_)) => None,
            _ => Some(FIELD_INVALID.to_string()),
        }
    }
}

/// A setting as the org sees it: the pack's definition and the value in
/// force (the org's, else the pack's default).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackSettingView {
    #[serde(flatten)]
    pub def: PackSetting,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub value: Value,
    /// The org set its own value.
    pub overridden: bool,
}

/// The org's values for some settings of a pack; `null` returns a setting
/// to the pack's default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackSettingsInput {
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackFunction {
    pub name: String,
    pub language: crate::functions::FunctionLanguage,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub code: String,
    /// Declared interface (D497): none = message mode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<crate::functions::FunctionInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<crate::functions::FunctionOutput>,
}

/// A prompt or a skill a pack ships (ai-instructions.md D1176).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackInstruction {
    pub name: String,
    #[serde(default)]
    pub kind: crate::ai_instructions::InstructionKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Parameters of a prompt, each used by its text as `{{name}}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<crate::named_query::NamedParam>,
    pub body: String,
}

/// An internal agent a pack ships (agents.md D1149). Its task comes from the
/// `texts` of the flow that runs it; its tools are a closed subset of the assistant's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackAgent {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub role: crate::agents::AgentRole,
    pub tools: Vec<String>,
    /// Names of the texts each run is given (its task).
    #[serde(default)]
    pub inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackFlow {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// A flow graph (`{"nodes": [...]}`).
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub graph: serde_json::Value,
}

/// A tree read on links (D305): at each node, its children are the objects
/// reached by each step in turn. A node with several parents appears under
/// each of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Hierarchy {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    pub steps: Vec<HierarchyStep>,
    /// Steps climbed first (business-relations.md D1263): the tree starts at the top of
    /// what the opened object belongs to, and the object is marked in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub up: Vec<HierarchyStep>,
    /// Link types that hold for an object when one of its ancestors has them: the trade
    /// body of the parent company.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited: Vec<String>,
    /// What the opened object itself is linked to, next to the tree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub around: Vec<HierarchyAround>,
    /// Number properties summed over the tree's nodes, each node once
    /// (crm.md D330: current and potential users).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sums: Vec<String>,
    /// What makes a node of the tree covered; the others are its white
    /// space (D330).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<HierarchyCoverage>,
    /// What the tree's nodes are linked to, counted (D330: contacts by
    /// persona, open signals).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tallies: Vec<HierarchyTally>,
}

/// Counts the distinct objects at the other end of the open links `link`
/// of the tree's nodes, those whose properties match `only`, per value of
/// the property `by` when set.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HierarchyTally {
    pub link: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub only: std::collections::BTreeMap<String, Vec<String>>,
}

/// One count of a [`HierarchyTally`]; no `value` = the whole count (no
/// breakdown, or a breakdown the caller may not read).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TallyCount {
    pub link: String,
    /// The link's name seen from the tree's node.
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub labels: super::Names,
    pub count: u32,
}

/// A node is covered when it has an open link of one of `links` (a contact
/// works there) or one of the `values` of a property (a client site).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HierarchyCoverage {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Property key → values that cover.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub values: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HierarchyStep {
    /// Link type key.
    pub link: String,
    /// Follow the link from its target to its source.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inverse: bool,
}

/// A group of links of the opened object (business-relations.md D1263).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HierarchyAround {
    pub link: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    /// The object is the target of the link. A symmetric link is read from both ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inverse: bool,
    /// The others linked to the same objects by this link, with how many they share: who
    /// answered the same tenders. Computed, never stored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// Attribute compared on each shared object (`result`: won here, lost there).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Where the group stands on the page, next to the tree; none = below it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<AroundSide>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum AroundSide {
    /// What comes before the opened object: its suppliers.
    Before,
    /// What comes after it: its customers.
    After,
}

/// The links of one [`HierarchyAround`], or the objects it finds in common.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AroundGroup {
    pub link: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<AroundSide>,
    /// Attribute the `outcomes` of the peers compare.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// How many there are; the lists below stop at 50.
    pub total: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<SharedPeer>,
}

/// An object linked to the same objects as the opened one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SharedPeer {
    pub object: ObjectRef,
    /// Distinct objects both are linked to.
    pub count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<SharedOutcome>,
}

/// How many shared objects carry this pair of values of the compared attribute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SharedOutcome {
    /// Value on the link of the opened object.
    pub own: String,
    /// Value on the link of the other one.
    pub other: String,
    pub count: u32,
}

/// A link the opened object has, itself or by an ancestor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InheritedLink {
    pub link: String,
    pub object: ObjectRef,
    /// The ancestor that has the link; none = the opened object itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<ObjectRef>,
}

/// A node of a computed hierarchy, flat in depth-first order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HierarchyNode {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub type_key: String,
    pub title: String,
    pub depth: u32,
    /// Link type that leads here from the parent (empty for the root).
    pub link: String,
    /// Titles of the other parents this node also appears under.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_under: Vec<String>,
    /// The opened object, in a tree that starts above it (D1263).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub current: bool,
    /// Its values of coloured properties (D339).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<NodeMark>,
    /// Not covered, when the hierarchy declares a coverage (D330).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub white_space: bool,
}

/// A value of a coloured enum property (crm.md D339).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeMark {
    pub property: String,
    pub value: String,
    /// One of the palette tokens (`green`, `amber`…).
    pub color: String,
    /// Label of the value by language (D370), empty = the value itself.
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub labels: super::Names,
}

/// How many distinct nodes of the tree hold a coloured value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MarkCount {
    pub property: String,
    pub value: String,
    pub color: String,
    /// Label of the value by language (D370), empty = the value itself.
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub labels: super::Names,
    pub count: u32,
}

/// A summed number property over the tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PropertyTotal {
    pub property: String,
    pub total: f64,
}

/// `GET /ontology/objects/{id}/hierarchy`: the hierarchies of the installed
/// packs, and the tree of the one asked (the first by default).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HierarchyView {
    pub hierarchies: Vec<Hierarchy>,
    /// Key of the hierarchy computed; empty when none is installed.
    pub key: String,
    pub nodes: Vec<HierarchyNode>,
    /// The depth or node cap cut the tree.
    pub truncated: bool,
    /// Coverage of the tree, computed at read time, never stored (D330).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counts: Vec<MarkCount>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub totals: Vec<PropertyTotal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tallies: Vec<TallyCount>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited: Vec<InheritedLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub around: Vec<AroundGroup>,
    /// Distinct nodes not covered (`white_space` on each of them).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_coverage: bool,
    #[serde(default)]
    pub white_space: u32,
}

/// Properties and actions a pack adds to a type it does not own (D306;
/// actions: pipelines.md D999, a flow of the pack handles them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TypeExtension {
    #[serde(rename = "type")]
    pub type_key: String,
    pub properties: Vec<super::PropertyDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<super::ActionDef>,
}

/// A page model shipped by a pack. `body` is a Markdown subset: `#`–`###`
/// headings, `-` and `1.` list items, paragraphs (no inline marks).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PageTemplate {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub descriptions: super::Names,
    /// Markdown in English; `bodies` holds the other languages (`fr`…) with
    /// the same placeholders (D370).
    pub body: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub bodies: super::Names,
    /// Object type the template is filled from (`page_render`
    /// placeholders, crm.md D340); none = a blank page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Link type from the page (`doc`) to that object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// `POST /ontology/objects/{id}/pages`: a page from a template, filled from
/// the object.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectPageInput {
    /// Key of a page template whose subject is the object's type.
    pub template: String,
    /// Default: the template's name and the object's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Language of the enum value labels written in the page (`fr-FR`…);
    /// default English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

/// Objects to purge from an archived case (cases.md K16).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CasePurgeInput {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CasePurged {
    pub purged: usize,
}

/// New page of a case, optionally from a template of an installed pack.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CasePageInput {
    pub title: String,
    #[serde(default)]
    pub template: Option<String>,
    /// Language of the template's text (`fr-FR`…); default English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

/// A pack the server offers, and whether the org installed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackView {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub names: super::Names,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub descriptions: super::Names,
    #[serde(default)]
    pub installed_version: Option<String>,
    /// Settings of an installed pack (D368), empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<PackSettingView>,
    /// Functions, flows and imports of an installed pack the org edited
    /// since the pack wrote them: an upgrade keeps the org's version (D368,
    /// partners.md D424).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<String>,
    /// For each import of `kept`, what differs from the pack's version:
    /// `source`, `source_url`, `mapping.<key>`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub differs: std::collections::BTreeMap<String, Vec<String>>,
    /// How each causal pair of the pack fared in the org's cases (D911).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causal_stats: Vec<crate::rca::PairStats>,
    /// Properties (`<type>.<key>`) this install no longer ships that still
    /// hold values: they stay as the org's own (D368). Install answer only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired: Vec<String>,
    /// Type and link type keys of the pack the org holds as its own (or
    /// another pack's): installing it is refused until they go (D1159).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    /// Properties (`<type>.<key>`) whose stored values the pack's version would make wrong
    /// without saying what becomes of them: upgrading is refused (D1437).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breaking: Vec<super::conversion::Breaking>,
    /// Locked types the pack's version would break: upgrading is refused until the lock is
    /// removed (D1510).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<super::type_plan::LockedType>,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// `POST /ontology/packs/{key}/take`: the pack's version of functions,
/// flows and imports the org edited (names from `PackView.kept`); an
/// import keeps its mode, schedule and pages.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackTakeInput {
    pub names: Vec<String>,
}

/// Opening a case: from scratch, or from a dated alert (cases.md
/// K20): its first event is then the alert, with the flow that raised it
/// and the flow's neighbours attached as context.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseOpenInput {
    pub title: String,
    #[serde(default)]
    pub from: Option<CaseFrom>,
    /// Opens it as a sub-case of this case (cases.md GS16).
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub parent_id: Option<String>,
}

/// A sub-case, as its parent's workspace lists it (GS16).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseChild {
    pub case: ObjectRef,
    /// Members of the sub-case (its events and what they involve, its
    /// undated pieces).
    pub members: usize,
    /// Those members that are members of the parent too.
    pub shared: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseFrom {
    /// `notification` | `event`.
    pub kind: String,
    /// RFC 3339 instant of the alert.
    pub at: String,
    /// Flow that raised it.
    #[serde(default)]
    pub flow_id: Option<i64>,
}

/// An object attached to an event of the case, with its role (K21).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseAttachment {
    /// The `involves` link, to change its role or close it.
    pub link_id: i64,
    pub object: ObjectRef,
    pub role: String,
    #[serde(default)]
    pub detail: Option<String>,
}

/// An event of the case and what it involves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseEvent {
    pub event: ObjectView,
    pub attachments: Vec<CaseAttachment>,
}

/// The case as the workspace shows it (K22): its events, oldest first,
/// with their attachments, and its undated pieces. Members are derived.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseWorkspace {
    pub case: ObjectView,
    pub events: Vec<CaseEvent>,
    pub undated: Vec<ObjectRef>,
    /// Areas held by members (`geo_area` values, K29), for the map.
    #[serde(default)]
    pub zones: Vec<CaseZone>,
    /// Members with a place on the map: a `geo_point` value, else the centre
    /// of their area, else the POI's coordinates.
    #[serde(default)]
    pub places: Vec<CasePlace>,
    /// Enclosing cases, nearest first (GS16).
    #[serde(default)]
    pub parents: Vec<ObjectRef>,
    /// Sub-cases (GS16).
    #[serde(default)]
    pub children: Vec<CaseChild>,
    /// Watch checks feeding the case (partners.md D430).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CaseCheck>,
    /// Containment among members (D42, cases.md D1131): member id → id of
    /// its parent, when the parent is a member too.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub contained: std::collections::BTreeMap<String, String>,
}

/// One watch check of a case (D430): its worst latest result over the
/// subjects and scopes of the case, its rules, when it last ran and changed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseCheck {
    /// Machine code of the check (`quali_watch.network`).
    pub check: String,
    /// `ok` | `unknown` | `finding`.
    pub result: String,
    pub rules: Vec<super::check::CheckRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub changed_at: Option<String>,
    /// Runs since the result last changed.
    pub runs_since_change: i64,
    /// `flow:<id>@<version>` or `import:<name>` of the last run.
    pub source_ref: String,
}

/// A located member of a case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CasePlace {
    pub object: ObjectRef,
    pub lon: f64,
    pub lat: f64,
}

/// An area of a case member.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseZone {
    pub object: ObjectRef,
    /// The `geo_area` value: a circle or a GeoJSON polygon.
    pub area: Value,
}

/// New event of a case with its first attachments, in one transaction.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseEventInput {
    pub title: String,
    /// `fuzzy_time` value (`from`, `to`, `precision`).
    pub occurred: Value,
    #[serde(default)]
    pub origin: Option<String>,
    /// What is established, and from where. 4000 characters at most.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub attach: Vec<CaseAttachInput>,
}

/// Attach an object to an event of the case (`event_id`), or put it among
/// the undated pieces (no `event_id`). The role defaults by object type.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseAttachInput {
    #[serde(default)]
    pub event_id: Option<String>,
    pub object_id: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

/// Detach an object from an event (`event_id`: it stays in the case, undated
/// if nothing else dates it), or remove it from the case (no `event_id`; for
/// an event, its pieces stay in the case).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseDetachInput {
    #[serde(default)]
    pub event_id: Option<String>,
    pub object_id: String,
}

/// A track file to import onto a case member (K26): GPX or CSV text. A dry
/// run only previews; times without offset need `time_zone` (IANA name).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrackImportInput {
    pub object_id: String,
    pub file_name: String,
    /// `gpx` | `csv`.
    pub format: String,
    pub content: String,
    #[serde(default)]
    pub time_zone: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

/// An imported track, kept as case evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrackImport {
    pub id: String,
    pub object: ObjectRef,
    pub file_name: String,
    pub format: String,
    pub sha256: String,
    #[serde(default)]
    pub time_zone: Option<String>,
    pub points: usize,
    pub rejected: usize,
    pub t_start: String,
    pub t_end: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub imported_at: String,
}

/// What an import reads (or read): clean points, rejected rows with their
/// reason (the first ones), the span, and the import once written.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrackImportPreview {
    pub points: usize,
    pub rejected_count: usize,
    pub rejected: Vec<crate::track::Rejected>,
    #[serde(default)]
    pub t_start: Option<String>,
    #[serde(default)]
    pub t_end: Option<String>,
    /// Some times carry no offset: a time zone is required.
    pub needs_time_zone: bool,
    pub sha256: String,
    #[serde(default)]
    pub import: Option<TrackImport>,
}

/// Detection request (K30): RFC 3339 bounds, defaulting like signals.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectQuery {
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

/// Outcome of a detection run: proposals new to this case (a rejected one is
/// never proposed again), and whether the position history was readable.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseDetected {
    pub from: String,
    pub to: String,
    pub available: bool,
    pub truncated: bool,
    pub inserted: usize,
}

/// A detection proposed to the case (K30): retained (it became `event_id`),
/// rejected (kept, never proposed again) or still proposed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseProposal {
    pub id: String,
    pub kind: DetectionKind,
    /// `<kind>@<version>`.
    pub detector: String,
    /// Effective thresholds of the run.
    pub params: Value,
    pub t_start: String,
    #[serde(default)]
    pub t_end: Option<String>,
    /// Members concerned, in fingerprint order.
    pub refs: Vec<ObjectRef>,
    /// Where (`at: [lon, lat]`) and measures (`min_distance_m`).
    pub payload: Value,
    pub status: CaseProposalStatus,
    #[serde(default)]
    pub reject_reason: Option<String>,
    #[serde(default)]
    pub event_id: Option<String>,
}

/// What a case detector found (the name of its detector, without version).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DetectionKind {
    #[default]
    CoPresence,
    Stop,
    SignalLoss,
    Zone,
    CausalChain,
    /// A prediction market bet before the news (markets pack, D924).
    EarlyBet,
    /// A trading account entering ahead of moves or around releases (markets pack, D930).
    EntryTiming,
    /// A series out of its usual range, from a flow (live-monitoring.md D1399).
    SeriesAnomaly,
}

impl DetectionKind {
    /// Wire name, also the detector name without its version.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CoPresence => "co_presence",
            Self::Stop => "stop",
            Self::SignalLoss => "signal_loss",
            Self::Zone => "zone",
            Self::CausalChain => "causal_chain",
            Self::EarlyBet => "early_bet",
            Self::EntryTiming => "entry_timing",
            Self::SeriesAnomaly => "series_anomaly",
        }
    }
}

/// Where a case proposal stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CaseProposalStatus {
    #[default]
    Proposed,
    Retained,
    Rejected,
}

/// Retaining a proposal: the title of the event, written by the UI in the
/// user's language.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProposalRetain {
    pub title: String,
}

/// Rejecting a proposal, with an optional reason (K45).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProposalReject {
    #[serde(default)]
    pub reason: Option<String>,
}

/// Signals request (K30): RFC 3339 bounds, defaulting to the span of the
/// case events, then to the last 30 days.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct SignalsQuery {
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

/// What a raw signal is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CaseSignalKind {
    #[default]
    LinkOpen,
    LinkClose,
    Change,
    Range,
    Notification,
    Occurred,
}

impl CaseSignalKind {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LinkOpen => "link_open",
            Self::LinkClose => "link_close",
            Self::Change => "change",
            Self::Range => "range",
            Self::Notification => "notification",
            Self::Occurred => "occurred",
        }
    }
}

/// One raw signal around the case members, computed on read; retaining it
/// makes an event. `lane` is the member it concerns.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignalItem {
    pub at: String,
    pub kind: CaseSignalKind,
    pub lane: String,
    #[serde(default)]
    pub link: Option<LinkView>,
    #[serde(default)]
    pub change: Option<ChangeView>,
    /// A named interval scoped on a member (D182).
    #[serde(default)]
    pub range: Option<crate::time_range::TimeRange>,
    /// A notification sent by a member flow (D86 journal).
    #[serde(default)]
    pub notification: Option<crate::notify::NotifyDelivery>,
    /// `occurred`: a `fuzzy_time` property of a member, at its precision;
    /// `title` is the member's title.
    #[serde(default)]
    pub fuzzy: Option<Value>,
    #[serde(default)]
    pub title: Option<String>,
}

/// Raw signals of a case over a window, oldest first.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseSignals {
    pub from: String,
    pub to: String,
    pub items: Vec<SignalItem>,
    /// False when the change journal (O2) could not be read.
    pub changes_available: bool,
    /// True when a source hit its cap: narrow the window.
    pub truncated: bool,
}

/// A claim as the hypotheses board shows it (cases.md K8).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BoardClaim {
    pub claim: ObjectRef,
    #[serde(default)]
    pub status: Option<String>,
    /// Open `sourced_by` links of the claim.
    pub sources: usize,
    /// Why it is corroborated below two origins (K7), when written.
    #[serde(default)]
    pub justification: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BoardHypothesis {
    pub hypothesis: ObjectRef,
    #[serde(default)]
    pub status: Option<String>,
    pub supports: Vec<BoardClaim>,
    pub contradicts: Vec<BoardClaim>,
}

/// Hypotheses with the claims for and against them, plus the member claims
/// that need attention: no source, or contradicted by another claim. No
/// score: the human concludes (K8).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseBoard {
    pub hypotheses: Vec<BoardHypothesis>,
    pub unsourced: Vec<BoardClaim>,
    pub contradicted: Vec<BoardClaim>,
}

/// Tracks request (cases.md K27): an RFC 3339 window, the
/// duration one timeline pixel stands for (drives the generalisation), and
/// the gap beyond which two observations are a signal loss.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema, utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct CaseTracksQuery {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub resolution_ms: Option<i64>,
    #[serde(default)]
    pub signal_gap_s: Option<i64>,
}

/// Track of one case member. Each segment is gap-free; each point is
/// `[lon, lat, alt|null, dt_ms]` with `dt_ms` relative to `t0_ms`, so the
/// map keeps its precision in float32 (kepler.gl school).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseTrack {
    pub object: ObjectRef,
    pub t0_ms: i64,
    pub segments: Vec<Vec<(f64, f64, Option<f64>, i64)>>,
    /// Points read before generalisation.
    pub raw_points: usize,
}

/// Tracks of the case members over a window. `available` = false when the
/// position history cannot be read (O2 absent or never provisioned).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseTracks {
    pub from: String,
    pub to: String,
    pub available: bool,
    pub truncated: bool,
    pub tracks: Vec<CaseTrack>,
}

/// Integrity line of a `piece` member (K12).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PieceEntry {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub captured_at: Option<String>,
}

/// A whole case in one document (K33, schema `pnex.case/1`): its events
/// with their attachments, its undated pieces, the hypotheses board and the
/// pieces manifest, as they are now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseExport {
    pub schema: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub exported_at: String,
    pub workspace: CaseWorkspace,
    pub board: CaseBoard,
    pub pieces: Vec<PieceEntry>,
    /// Members of type `person`: the UI warns before handing it out (K16).
    pub persons: usize,
}

/// Shortest chain of links between two objects, ends included.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectPath {
    pub path: Vec<ObjectRef>,
    /// The search stopped at its cap: a shorter path may exist (D589).
    #[serde(default)]
    pub truncated: bool,
}

/// Objects reachable from an object through open links (impact analysis).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectImpact {
    pub objects: Vec<ObjectRef>,
    /// The walk stopped at its cap: the list is incomplete (D589).
    #[serde(default)]
    pub truncated: bool,
}

/// Expansion of a node of the case graph (K31). Without `pick`: the
/// neighbours counted by link type and object type; with it: those
/// neighbours and their links. `exclude` = nodes already shown.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExpandInput {
    pub object_id: String,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub pick: Option<Vec<ExpandFacet>>,
}

/// Neighbours of one link type and one object type.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExpandFacet {
    pub link_type: String,
    pub type_key: String,
    #[serde(default)]
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExpandResult {
    pub facets: Vec<ExpandFacet>,
    pub nodes: Vec<ObjectRef>,
    pub links: Vec<LinkView>,
    /// More neighbours than returned.
    pub truncated: bool,
}

/// Positions of the case graph's nodes, in layout coordinates, as the team
/// arranged them by hand (K31). Empty = the automatic layout.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseLayout {
    pub positions: std::collections::BTreeMap<String, (f64, f64)>,
    /// Display choices of the Story view, shared by the team (cases.md D1134).
    #[serde(default)]
    pub story: StoryLayout,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// Display choices of the Story view of a case (cases.md D1130–D1134).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StoryLayout {
    /// Threads only, no bundles.
    #[serde(default)]
    pub flat: bool,
    /// Ids of the bundles drawn closed, as one line.
    #[serde(default)]
    pub closed: Vec<String>,
    /// Member id → id of the bundle it runs in when several hold it at once.
    #[serde(default)]
    pub pins: std::collections::BTreeMap<String, String>,
    /// Type keys left out of the open bundles.
    #[serde(default)]
    pub hidden: Vec<String>,
}

/// Why tracks were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReadPurpose {
    Tracks,
    Detect,
    Snapshot,
}

/// A logged read of persons' tracks (K38): who, for what (`tracks`,
/// `detect`, `snapshot`), which objects (`gone` = purged since), which window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseRead {
    pub at: String,
    pub who: Option<String>,
    pub purpose: ReadPurpose,
    pub objects: Vec<ObjectRef>,
    #[serde(default)]
    pub gone: usize,
    pub from: String,
    pub to: String,
}

/// A case re-created from an export (K33), in the same org: its events and
/// their attachments; attachments and pieces whose object is gone (or lives
/// in another org) are listed, not re-created.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseImported {
    pub case: ObjectRef,
    pub events: usize,
    pub missing: Vec<ObjectRef>,
}

/// What a frozen state holds (K33): the export of the case, its reviewed
/// detections and its tracks over the derived window, generalised.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseSnapshotContent {
    pub export: CaseExport,
    /// Retained or rejected proposals (pending ones are not a state).
    pub proposals: Vec<CaseProposal>,
    pub tracks: Option<CaseTracks>,
    /// Tracks left out: over the size cap.
    #[serde(default)]
    pub tracks_omitted: bool,
}

impl CaseSnapshotContent {
    /// Canonical bytes: object keys sorted at every level, no whitespace.
    // shortcut: keys sort by UTF-8 bytes and numbers print as serde_json
    // does, not the RFC 8785 forms; equal for our ASCII keys, and the
    // fingerprint stays reproducible since the same code reads it back.
    pub fn canonical(&self) -> String {
        fn sorted(v: serde_json::Value) -> serde_json::Value {
            use serde_json::Value as V;
            match v {
                V::Object(m) => {
                    let mut kv: Vec<_> = m.into_iter().collect();
                    kv.sort_by(|a, b| a.0.cmp(&b.0));
                    V::Object(kv.into_iter().map(|(k, v)| (k, sorted(v))).collect())
                }
                V::Array(a) => V::Array(a.into_iter().map(sorted).collect()),
                v => v,
            }
        }
        serde_json::to_string(&sorted(serde_json::to_value(self).unwrap_or_default()))
            .unwrap_or_default()
    }
}

/// A frozen state of a case: never modified, fingerprinted.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseSnapshot {
    pub seq: i32,
    pub label: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub taken_at: String,
    /// Display name of who froze it, if still known.
    pub taken_by: Option<String>,
    /// SHA-256 of `content`'s bytes.
    pub sha256: String,
    pub size_bytes: usize,
}

/// `POST /cases/{id}/snapshots`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseSnapshotInput {
    #[serde(default)]
    pub label: Option<String>,
}

/// A frozen state with its content: the canonical JSON of a
/// [`CaseSnapshotContent`], byte for byte what was fingerprinted.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseSnapshotFull {
    pub snapshot: CaseSnapshot,
    pub content: String,
}

/// A dated value of an object, as known at the moment asked
/// (markets-research.md D541).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObservationView {
    pub metric: String,
    /// Empty when the source gives none.
    pub unit: String,
    #[cfg_attr(feature = "openapi", schema(format = "date"))]
    pub period_start: String,
    #[cfg_attr(feature = "openapi", schema(format = "date"))]
    pub period_end: String,
    /// When this value became known: end of its publication day, or the
    /// moment it was stored when the source gives no date.
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub known_at: String,
    pub value: f64,
    /// The filing that published it, or the import run that read it.
    pub source_ref: String,
    /// Publication date lost: read when the source was first imported.
    pub backfilled: bool,
}

#[cfg(test)]
mod pack_setting_tests {
    use super::*;

    fn text(max_len: Option<usize>) -> PackSetting {
        PackSetting {
            key: "codes".into(),
            name: "Codes".into(),
            names: Default::default(),
            description: String::new(),
            descriptions: Default::default(),
            kind: PackSettingKind::Text,
            default: Value::String(String::new()),
            min: None,
            max: None,
            max_len,
        }
    }

    #[test]
    fn a_pack_may_allow_longer_text_up_to_the_ceiling() {
        let long = Value::String("N4101,".repeat(1_911));
        assert_eq!(text(None).check(&long).as_deref(), Some("max_length:2000"));
        assert_eq!(text(Some(12_000)).check(&long), None);
        let huge = Value::String("x".repeat(30_000));
        assert_eq!(
            text(Some(50_000)).check(&huge).as_deref(),
            Some("max_length:20000")
        );
    }
}

/// A named reader of the org's changes (ontology.md D1061): the object and link types it
/// follows, and the cursor the server keeps for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutboxConsumer {
    /// Its name, e.g. `erp`: lowercase letters, digits, `-` and `_`.
    pub key: String,
    /// Object types it follows.
    #[serde(default)]
    pub object_types: Vec<String>,
    /// Link types it follows.
    #[serde(default)]
    pub link_types: Vec<String>,
    /// The last position it acknowledged (`0` = nothing yet).
    pub cursor: String,
    /// Changes waiting after the cursor, counted up to 10000.
    #[serde(default)]
    pub pending: i64,
    /// What the server writes to an outside tool once a proposal on a mapped type is
    /// accepted (ontology.md D1069); absent = the consumer only reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_back: Option<super::write_back::WriteBack>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// Declares or changes a consumer: the types it follows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutboxConsumerInput {
    /// Required on `POST`, ignored on `PUT` (the path names it).
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub object_types: Vec<String>,
    #[serde(default)]
    pub link_types: Vec<String>,
    /// Absent = none; setting one needs `connectors:use` too (D1069).
    #[serde(default)]
    pub write_back: Option<super::write_back::WriteBack>,
}

/// The changes after a consumer's cursor (`GET /ontology/outbox/{consumer}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutboxPage {
    pub changes: Vec<FeedEntry>,
    /// Position to acknowledge once these changes are applied.
    pub next: String,
    /// More changes are ready now.
    pub more: bool,
    /// Changes were purged before the consumer read them: this page starts a full copy
    /// from the beginning.
    pub resync: bool,
}

/// `POST /ontology/outbox/{consumer}/ack`: the position applied up to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OutboxAck {
    pub up_to: String,
}

/// Objects whose main image is asked (cases.md D1511), at most [`PICTURES_MAX`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PicturesQuery {
    pub ids: Vec<String>,
}

/// Objects asked at most by one [`PicturesQuery`]: a case graph draws 2 000 nodes.
pub const PICTURES_MAX: usize = 2_000;

/// The main image of an object: the media drawn in its place in a case graph.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectPicture {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub object_id: String,
    /// The media in the library: its content is `/api/v1/media/{media_id}/content`.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub media_id: String,
}
