//! Scenarios (ontology-evolution.md D1448): a sequence of actions (D1438) read over the real data.
//! Its steps are `draft` proposals; the merge is one `scenario_merge` proposal, so there
//! is no second system of agreement.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::api::ObjectRef;

/// Days an open scenario lives by default.
pub const SCENARIO_DAYS: i64 = 31;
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
    pub action: String,
    pub params: Map<String, Value>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_required_and_bounded() {
        let named = |n: &str| ScenarioInput { name: n.into() }.check();
        assert_eq!(named("  Plan B "), Ok("Plan B".into()));
        assert_eq!(named(" ").unwrap_err().1, "required");
        assert!(named(&"x".repeat(NAME_MAX + 1)).is_err());
        assert_eq!(
            ScenarioStatus::parse("merged"),
            Some(ScenarioStatus::Merged)
        );
    }
}
