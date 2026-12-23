//! Branches (ontology-evolution.md D1449): definitions changed together, then merged. Each
//! change is a `branch_change` proposal of the branch, so there is no second system of
//! agreement. A branch carries definitions; a scenario (D1448) carries values.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::proposal::ProposalStatus;
pub use super::scenario::ScenarioStatus as BranchStatus;

/// Days an open branch lives by default.
pub const BRANCH_DAYS: i64 = 31;
/// Changes of one branch at most: each read replays them all.
pub const CHANGES_MAX: usize = 200;

/// What a change of a branch changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BranchChangeKind {
    /// An object type, its actions included: `def` is an `ObjectTypeInput`.
    Type,
    /// A link type: `def` is a `LinkTypeInput`.
    LinkType,
    /// A flow: `def` holds its `graph`, and a `name` to rename it.
    Flow,
    /// An application: `def` is an `AppInput`.
    App,
}

impl BranchChangeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::LinkType => "link_type",
            Self::Flow => "flow",
            Self::App => "app",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Type, Self::LinkType, Self::Flow, Self::App]
            .into_iter()
            .find(|k| k.as_str() == s)
    }

    /// The permission that writes it.
    pub const fn permission(self) -> &'static str {
        match self {
            Self::Type | Self::LinkType => "ontology.schema:write",
            Self::Flow => "flows:write",
            Self::App => "apps:write",
        }
    }
}

/// Create a branch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BranchInput {
    pub name: String,
}

impl BranchInput {
    /// The name, trimmed, or the field and its token.
    pub fn check(&self) -> Result<String, (String, String)> {
        super::scenario::ScenarioInput {
            name: self.name.clone(),
            branch: None,
        }
        .check()
    }
}

/// Change one definition in a branch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BranchChangeInput {
    pub kind: BranchChangeKind,
    /// The type or link type key, the flow id or the application id. A type or a link type
    /// the org does not hold is created.
    pub key: String,
    /// The new definition, as the route that writes it takes it, without `expected_version`.
    pub def: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BranchChange {
    /// The `branch_change` proposal.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub kind: BranchChangeKind,
    pub key: String,
    pub def: Value,
    /// `draft` while the branch is open, then each change is decided alone.
    pub status: ProposalStatus,
    /// The version the change was made on, 0 for a new one.
    pub base_version: i64,
    /// The version now, 0 when there is none.
    pub current_version: i64,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
}

impl BranchChange {
    /// Changed on the main version since: a person keeps one of the two.
    pub fn conflict(&self) -> bool {
        self.current_version != self.base_version
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BranchView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub name: String,
    pub status: BranchStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<i64>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub expires_at: String,
    /// In the order they were made. Empty in a list.
    #[serde(default)]
    pub changes: Vec<BranchChange>,
    pub change_count: i64,
}

/// Which version a change in conflict keeps at the merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// The branch version replaces the main one.
    Branch,
    /// The main version stays; the change is dropped.
    Main,
}

/// Merge a branch whose changes are all accepted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BranchMergeInput {
    /// By change id, for each change in conflict.
    #[serde(default)]
    pub keep: std::collections::BTreeMap<String, Keep>,
}

/// The changes in conflict that `keep` leaves without a choice.
pub fn unresolved(changes: &[BranchChange], keep: &BranchMergeInput) -> Vec<String> {
    changes
        .iter()
        .filter(|c| c.conflict() && !keep.keep.contains_key(&c.id))
        .map(|c| c.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(id: &str, base: i64, current: i64) -> BranchChange {
        BranchChange {
            id: id.into(),
            kind: BranchChangeKind::Type,
            key: "work_order".into(),
            def: Value::Null,
            status: ProposalStatus::Accepted,
            base_version: base,
            current_version: current,
            created_at: String::new(),
        }
    }

    #[test]
    fn a_conflict_waits_for_a_choice() {
        let changes = [change("a", 2, 2), change("b", 2, 3), change("c", 0, 1)];
        let mut keep = BranchMergeInput::default();
        assert_eq!(unresolved(&changes, &keep), ["b", "c"]);
        keep.keep.insert("b".into(), Keep::Main);
        assert_eq!(unresolved(&changes, &keep), ["c"]);
    }
}
