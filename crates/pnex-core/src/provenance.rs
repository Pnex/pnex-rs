//! Provenance, AI mark and review of a version (ontology.md D1066).

use serde::{Deserialize, Serialize};

/// Who wrote a version, whether an LLM wrote it, and who reviewed it.
/// The server sets it from the principal, never from the request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Provenance {
    /// D184 form: `manual:<user>`, `assistant:<user>`,
    /// `flow:<id>@<version>:<node>`, `import:<job>`, `pack:<key>@<version>`,
    /// or `unknown` for a version written before D1066.
    pub source_ref: String,
    /// An LLM wrote this version.
    #[serde(default)]
    pub ai_generated: bool,
    /// The model that wrote it, when `ai_generated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_model: Option<String>,
    /// User id of the reviewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub approved_at: Option<String>,
}

impl Provenance {
    /// A person wrote it in the UI or the API.
    pub fn manual(user_id: i64) -> Self {
        Self {
            source_ref: format!("manual:{user_id}"),
            ..Self::default()
        }
    }

    /// The in-app assistant wrote it for `user_id`, with `model`.
    pub fn assistant(user_id: i64, model: Option<String>) -> Self {
        Self {
            source_ref: format!("assistant:{user_id}"),
            ai_generated: true,
            ai_model: model,
            ..Self::default()
        }
    }

    /// Any other writer (flow node, import, pack), without AI mark.
    pub fn source(source_ref: impl Into<String>) -> Self {
        Self {
            source_ref: source_ref.into(),
            ..Self::default()
        }
    }

    /// The person behind the write, when one is named.
    pub fn user_id(&self) -> Option<i64> {
        user_of(&self.source_ref)
    }

    /// An AI version that nobody reviewed yet: it does not deploy, activate
    /// or publish.
    pub fn needs_review(&self) -> bool {
        self.ai_generated && self.approved_at.is_none()
    }
}

/// The user of a `manual:<user>` or `assistant:<user>` source.
pub fn user_of(source_ref: &str) -> Option<i64> {
    let (kind, rest) = source_ref.split_once(':')?;
    match kind {
        "manual" | "assistant" => rest.parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_of_reads_manual_and_assistant_only() {
        assert_eq!(user_of("manual:7"), Some(7));
        assert_eq!(user_of("assistant:9"), Some(9));
        assert_eq!(user_of("flow:1@2:n"), None);
        assert_eq!(user_of("unknown"), None);
        assert_eq!(user_of("manual:x"), None);
    }

    #[test]
    fn only_an_unreviewed_ai_version_needs_review() {
        assert!(!Provenance::manual(1).needs_review());
        let mut p = Provenance::assistant(1, Some("m".into()));
        assert!(p.needs_review());
        p.approved_at = Some("2026-12-03T00:00:00Z".into());
        assert!(!p.needs_review());
    }
}
