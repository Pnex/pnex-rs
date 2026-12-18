//! The form of every declarative document (api.md §7): the version of the
//! format, the kind, the name that finds the object, and the state wanted. A
//! kind brings its own `spec`.

use serde::{Deserialize, Serialize};

use crate::named_query::name_ok;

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
