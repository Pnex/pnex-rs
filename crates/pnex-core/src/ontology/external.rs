//! External identity (ontology-identity.md D369): the id an object or a link carries
//! in an outside system, kept in the core table `external_ids`, never in a
//! pack property.

use serde::{Deserialize, Serialize};

use super::schema::valid_key;

/// Prefix of an upsert or import key naming an object by its identity in
/// an outside system: `@external:<system>`.
pub const EXTERNAL_KEY_PREFIX: &str = "@external:";
pub const EXTERNAL_ID_MAX: usize = 255;
pub const VERSION_MAX: usize = 128;

/// The system of an `@external:<system>` key, when well formed.
pub fn external_system(key: &str) -> Option<&str> {
    key.strip_prefix(EXTERNAL_KEY_PREFIX)
        .filter(|s| valid_key(s))
}

/// The trimmed external id, when it is 1 to 255 characters without control
/// characters.
pub fn external_id_of(raw: &str) -> Option<String> {
    let t = raw.trim();
    let n = t.chars().count();
    ((1..=EXTERNAL_ID_MAX).contains(&n) && !t.chars().any(char::is_control)).then(|| t.to_string())
}

/// Which way the data flows between PneX and the outside system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    In,
    Out,
    Both,
}

impl Direction {
    pub fn wire(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
            Self::Both => "both",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "in" => Some(Self::In),
            "out" => Some(Self::Out),
            "both" => Some(Self::Both),
            _ => None,
        }
    }
}

/// `PUT …/external-ids/{system}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ExternalIdInput {
    /// Id in the outside system (1 to 255 characters, trimmed).
    pub external_id: String,
    /// Etag or revision in the outside system (128 characters at most).
    #[serde(default)]
    pub version: Option<String>,
    pub direction: Direction,
    /// When set, the stored `version` must be this one (409 otherwise): a
    /// sync never overwrites a newer version it did not read.
    #[serde(default)]
    pub expected_version: Option<String>,
}

/// One identity of an object (`object_id`) or a link (`link_id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExternalIdView {
    pub system: String,
    pub external_id: String,
    #[serde(default)]
    pub version: Option<String>,
    pub direction: Direction,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub object_id: Option<String>,
    #[serde(default)]
    pub link_id: Option<i64>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub synced_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_ids_are_checked() {
        assert_eq!(external_system("@external:erp"), Some("erp"));
        assert_eq!(external_system("@external:Erp"), None);
        assert_eq!(external_system("@external:"), None);
        assert_eq!(external_system("erp"), None);
        assert_eq!(external_id_of("  42 ").as_deref(), Some("42"));
        assert_eq!(external_id_of("   "), None);
        assert_eq!(external_id_of("a\nb"), None);
        assert_eq!(external_id_of(&"x".repeat(256)), None);
        assert!(external_id_of(&"é".repeat(255)).is_some());
    }
}
