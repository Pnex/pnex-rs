//! The form of every declarative document (api.md §7): the version of the
//! format, the kind, the name that finds the object, and the state wanted. A
//! kind brings its own `spec`.

use serde::{Deserialize, Serialize};

use crate::named_query::name_ok;
use crate::ontology::proposal::Routing;

pub const API_VERSION: &str = "pnex.io/v1";

/// `status` is a state read, never written: a document that carries it is refused.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest<S> {
    #[serde(rename = "apiVersion")]
    pub api_version: String,
    pub kind: String,
    pub metadata: Metadata,
    pub spec: S,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    /// Unique by kind in the org, or in its pack.
    pub name: String,
}

/// An object as a manifest, ready to copy (`GET /manifests/{kind}/{name}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ManifestText {
    pub kind: String,
    /// `metadata.name`.
    pub name: String,
    /// The YAML text.
    pub document: String,
}

/// The key of a document made from the name a person typed.
pub fn key_from(name: &str, fallback: &str) -> String {
    let key: String = crate::fold::fold_words(name)
        .join("_")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .skip_while(|c| !c.is_ascii_lowercase())
        .take(64)
        .collect();
    if key.is_empty() {
        fallback.into()
    } else {
        key
    }
}

/// What applying a document does to its object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ManifestAction {
    Create,
    Update,
    /// Nothing to write.
    None,
    /// The service account may not read the object: nobody knows before the decision.
    Unknown,
}

/// One object of a launch, with the fields that change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ManifestChange {
    pub kind: String,
    /// `metadata.name`.
    pub name: String,
    pub action: ManifestAction,
    /// `path: old -> new`, never the value of a secret. Empty when the caller may not
    /// read this kind.
    pub lines: Vec<String>,
}

/// Documents a service account wants applied (D1355).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ManifestApply {
    /// One or more YAML documents, separated by `---`.
    pub document: String,
    /// Why, shown to who decides: a commit, a ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LaunchState {
    /// Every object is already as written: nothing was filed.
    Unchanged,
    /// Waits for a decision.
    Waiting,
    Applied,
    Refused,
    /// Stopped on an object: `result` says what was written before.
    Failed,
    /// Nobody decided in time.
    Expired,
}

/// One launch of `apply` by a machine: accepted or refused as a whole (D1355).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ManifestLaunch {
    pub state: LaunchState,
    /// Its request in the inbox; none when nothing changes.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub proposal_id: Option<String>,
    pub changes: Vec<ManifestChange>,
    /// Fingerprint of the differences: accepting sends it back (`seen`).
    pub digest: String,
    /// One line per object written or found unchanged by the last try.
    pub result: Vec<String>,
    /// Why the last try stopped.
    pub error: Option<String>,
}

/// Who decides when one service account applies manifests (D563, D1355). Without approval
/// steps, one person who may decide.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ManifestApproval {
    /// Applies at once with the roles of the account, secrets included, and records it.
    #[serde(default)]
    pub automatic: bool,
    /// Steps, who is told, reminder, takeover and expiry (7 days by default).
    #[serde(default)]
    pub routing: Routing,
}

impl<S> Manifest<S> {
    /// What is wrong outside the `spec` of a document of this `kind`, as (path, token).
    pub fn envelope_violations(&self, kind: &str) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if self.api_version != API_VERSION {
            out.push(("apiVersion", format!("expected:{API_VERSION}")));
        }
        if self.kind != kind {
            out.push(("kind", format!("expected:{kind}")));
        }
        if !name_ok(&self.metadata.name) {
            out.push(("metadata.name", "invalid".into()));
        }
        out
    }
}
