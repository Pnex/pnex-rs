//! Saved ontology queries (ontology-evolution.md D1440, D1441): a filter belongs to its author, who may
//! share it; with a key it is an object set of the org, which other features name.

use serde::{Deserialize, Serialize};

use super::api::OntologyQuery;

pub const NAME_MAX: usize = 120;
pub const DESCRIPTION_MAX: usize = 500;
/// Most people and teams one filter is shared with.
pub const SHARES_MAX: usize = 50;
/// Most filters and sets one person keeps in an org.
pub const PER_AUTHOR_MAX: i64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SetShareKind {
    User,
    Team,
    /// Every member of the org; `ref` is empty.
    Org,
}

/// Who may use a filter, beside its author. It never gives access to an object.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SetShare {
    pub kind: SetShareKind,
    /// User id (as text) or team UUID.
    #[serde(rename = "ref", default)]
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ObjectSetInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Makes it an object set of the org, named by this key; it never changes afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// `limit` and `offset` are not kept.
    pub query: OntologyQuery,
    /// Who may use a filter; a set is open to the whole org.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<SetShare>,
    /// The version read, to change one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<i32>,
}

/// Read model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectSetView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    /// Absent: a filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub name: String,
    pub description: String,
    pub query: OntologyQuery,
    /// Only its author and an admin read who else uses a filter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<SetShare>,
    /// Display name of its author; absent once they left the org.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The caller is its author.
    pub mine: bool,
    /// The caller may change, share and delete it.
    pub editable: bool,
    pub version: i32,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

/// Most objects of one side of a comparison.
pub const COMPARE_MAX: usize = 200_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ComparePart {
    #[default]
    Both,
    OnlyLeft,
    OnlyRight,
}

/// Two queries, and the part of the answer whose objects are listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CompareQuery {
    pub left: OntologyQuery,
    pub right: OntologyQuery,
    #[serde(default)]
    pub part: ComparePart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CompareResult {
    pub both: i64,
    pub only_left: i64,
    pub only_right: i64,
    /// One page of the ids of `part`, in a stable order.
    pub ids: Vec<String>,
}
