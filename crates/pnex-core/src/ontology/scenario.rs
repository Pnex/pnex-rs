//! Scenarios (ontology-evolution.md D1448): a sequence of actions (D1438) read over the real data.
//! Its steps are `draft` proposals; the merge is one `scenario_merge` proposal, so there
//! is no second system of agreement.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::api::ObjectRef;

/// Days an open scenario lives by default.
pub const SCENARIO_DAYS: i64 = 31;
/// Days an org may let an open scenario live at most.
pub const SCENARIO_DAYS_MAX: u32 = 365;
/// Steps of one scenario at most: each read replays them all.
pub const STEPS_MAX: usize = 200;
/// Characters of a name at most.
pub const NAME_MAX: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ScenarioStatus {
    #[default]
    Open,
    /// Waits for the decision on its merge.
    Submitted,
    Merged,
    /// Rejected, thrown away or expired.
    Discarded,
}

impl ScenarioStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Submitted => "submitted",
            Self::Merged => "merged",
            Self::Discarded => "discarded",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Open, Self::Submitted, Self::Merged, Self::Discarded]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

/// Create a scenario.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ScenarioInput {
    pub name: String,
    /// The branch it plays over (D1449): its definitions, its values in the scenario.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub branch: Option<String>,
}

/// Play one action in a scenario.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ScenarioStepInput {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub object_id: String,
    pub action: String,
    #[serde(default)]
    pub params: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScenarioStep {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub object: ObjectRef,
    /// The action played; empty for a write of a flow trial.
    pub action: String,
    pub params: Map<String, Value>,
    /// A write of a flow trial (ontology-evolution.md D1449): the kind of its node
    /// (`object_upsert`, `link_upsert`). `params` then hold the properties it wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_node: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScenarioView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub name: String,
    pub status: ScenarioStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<i64>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub expires_at: String,
    /// The `scenario_merge` proposal, once submitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub proposal_id: Option<String>,
    /// The branch it plays over, merged first (D1449).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub branch_id: Option<String>,
    /// In the order they are played. Empty in a list.
    #[serde(default)]
    pub steps: Vec<ScenarioStep>,
    /// Steps, also in a list.
    pub step_count: i64,
}

impl ScenarioInput {
    /// The name, trimmed, or the field and its token.
    pub fn check(&self) -> Result<String, (String, String)> {
        let name = self.name.trim();
        match name.chars().count() {
            0 => Err(("name".into(), crate::err_codes::FIELD_REQUIRED.into())),
            n if n > NAME_MAX => Err(("name".into(), format!("max_length:{NAME_MAX}"))),
            _ => Ok(name.to_string()),
        }
    }
}

/// One object two scenarios touch, read three ways: the real data, then each scenario.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ComparedObject {
    pub object: ObjectRef,
    pub real: Map<String, Value>,
    pub left: Map<String, Value>,
    pub right: Map<String, Value>,
    /// Properties whose value is not the same in all three, sorted.
    pub differs: Vec<String>,
}

impl ComparedObject {
    pub fn new(
        object: ObjectRef,
        real: Map<String, Value>,
        left: Map<String, Value>,
        right: Map<String, Value>,
    ) -> Self {
        let mut differs: Vec<String> = real
            .keys()
            .chain(left.keys())
            .chain(right.keys())
            .filter(|k| !(real.get(*k) == left.get(*k) && left.get(*k) == right.get(*k)))
            .cloned()
            .collect();
        differs.sort();
        differs.dedup();
        Self {
            object,
            real,
            left,
            right,
            differs,
        }
    }
}

/// `GET /ontology/scenarios/{id}/compare/{other}`: every object either scenario acts on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScenarioComparison {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub left: String,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub right: String,
    pub objects: Vec<ComparedObject>,
}

/// A real object changed since the scenario first acted on it (D1448): its properties as
/// known when that action was played, then now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DriftedObject {
    pub object: ObjectRef,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub played_at: String,
    pub then: Map<String, Value>,
    pub now: Map<String, Value>,
    /// Properties whose value changed, sorted.
    pub differs: Vec<String>,
    /// Whether `then` is the recorded state (D900); false when it is a best guess.
    pub exact: bool,
}

impl DriftedObject {
    pub fn new(
        object: ObjectRef,
        played_at: String,
        then: Map<String, Value>,
        now: Map<String, Value>,
        exact: bool,
    ) -> Self {
        let mut differs: Vec<String> = then
            .keys()
            .chain(now.keys())
            .filter(|k| then.get(*k) != now.get(*k))
            .cloned()
            .collect();
        differs.sort();
        differs.dedup();
        Self {
            object,
            played_at,
            then,
            now,
            differs,
            exact,
        }
    }
}

/// `GET /ontology/scenarios/{id}/gap`: what changed in the real data since the actions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScenarioGap {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub scenario: String,
    pub objects: Vec<DriftedObject>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_drift_names_what_changed() {
        let m = |v: serde_json::Value| v.as_object().cloned().unwrap();
        let d = super::DriftedObject::new(
            super::ObjectRef {
                id: String::new(),
                type_key: String::new(),
                title: String::new(),
                native_id: String::new(),
            },
            String::new(),
            m(serde_json::json!({"a": 1, "b": 2})),
            m(serde_json::json!({"a": 1, "b": 3, "c": 4})),
            true,
        );
        assert_eq!(d.differs, ["b", "c"]);
    }

    #[test]
    fn a_comparison_names_what_differs() {
        use serde_json::json;
        let map = |v: Value| v.as_object().unwrap().clone();
        let o = ObjectRef {
            id: "1".into(),
            type_key: "t".into(),
            title: "T".into(),
            native_id: String::new(),
        };
        let c = ComparedObject::new(
            o,
            map(json!({ "status": "open", "note": "a" })),
            map(json!({ "status": "assigned", "note": "a" })),
            map(json!({ "status": "open", "note": "a", "who": "x" })),
        );
        assert_eq!(c.differs, vec!["status".to_string(), "who".to_string()]);
    }

    use super::*;

    #[test]
    fn a_name_is_required_and_bounded() {
        let named = |n: &str| {
            ScenarioInput {
                name: n.into(),
                branch: None,
            }
            .check()
        };
        assert_eq!(named("  Plan B "), Ok("Plan B".into()));
        assert_eq!(named(" ").unwrap_err().1, "required");
        assert!(named(&"x".repeat(NAME_MAX + 1)).is_err());
        assert_eq!(
            ScenarioStatus::parse("merged"),
            Some(ScenarioStatus::Merged)
        );
    }
}

/// How long an open scenario of the org lives (`GET …/scenarios/duration`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScenarioDuration {
    /// Days in force: the org value, else the default.
    pub days: u32,
    /// The org value, when the org set one.
    #[serde(default)]
    pub org_days: Option<u32>,
    /// The caller may change it.
    #[serde(default)]
    pub editable: bool,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// Who decides the merge of a scenario of the org (`GET …/scenarios/merge-rule`, D1448): no
/// approval step leaves it to a person; a validator agent may read first, then people.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScenarioMergeRule {
    #[serde(default)]
    pub routing: super::proposal::Routing,
    /// The caller may change it.
    #[serde(default)]
    pub editable: bool,
}

/// The days an open scenario lives, 1 to `SCENARIO_DAYS_MAX`; `null` keeps the default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScenarioDurationUpdate {
    #[serde(default)]
    pub days: Option<u32>,
}
