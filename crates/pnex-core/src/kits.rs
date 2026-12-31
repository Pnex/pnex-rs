//! Kits of the hub as the API gives them (hub.md §3.7, §3.8, D1517–D1520).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A kit of the catalogue (`GET /api/v1/kits`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitSummary {
    pub name: String,
    pub version: String,
    /// `draft`, `deployed` or `verified`.
    pub maturity: String,
    pub sector: Option<String>,
    pub process: Option<String>,
    pub license: Option<String>,
    /// The first line of its README that is not a title.
    pub description: String,
    /// The range of PNeX versions it installs on.
    pub pnex: String,
    /// This server's version is in that range.
    pub fits: bool,
    /// How many manifests it holds: `objects` would clash with the list of `KitDetail`.
    pub object_count: usize,
    /// The commit of the hub it was read from.
    pub commit: String,
    /// The tap it comes from: `hub` for the hub of the platform (D1588).
    pub tap: String,
    pub signature: KitSignature,
}

/// The signature of a kit, checked with the key of its tap (hub.md §3.11, D1589).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum KitSignature {
    /// The tap has a key and the signature matches it: the badge « Verified ».
    Verified,
    /// The tap has no key, or the kit no `kit.sig`.
    Unsigned,
    /// The tap has a key and the signature does not match: the kit does not install.
    Invalid,
}

/// A tap of the org (`GET /api/v1/kits/taps`, D1588).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitTap {
    pub name: String,
    /// The HTTPS address of its Git repository; `null` for `hub` when the platform turned it off.
    pub url: Option<String>,
    /// `hub`, the source of the platform: it is turned off, never removed.
    pub builtin: bool,
    pub enabled: bool,
    /// A token is in the vault for it. Its value is never given.
    pub token_set: bool,
    /// The PEM public key its kits are checked with, if any.
    pub public_key: Option<String>,
}

/// A new tap (`POST /api/v1/kits/taps`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitTapInput {
    /// Lowercase letters, digits and `-`; `hub` and `folder` are taken.
    pub name: String,
    /// HTTPS address of a Git repository that follows the structure of the hub.
    pub url: String,
    /// Kept in the org's vault, sent as the password of the user `git`.
    #[serde(default)]
    pub token: Option<String>,
    /// PEM public key of the tap (cosign, ECDSA P-256).
    #[serde(default)]
    pub public_key: Option<String>,
}

/// A change of a tap (`PATCH /api/v1/kits/taps/{name}`); an absent field is kept. Of `hub`,
/// only `enabled` changes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitTapUpdate {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub remove_token: bool,
    /// A new key; empty removes it.
    #[serde(default)]
    pub public_key: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// The objects to share as a kit (`POST /api/v1/kits/share`, D1590).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitShareInput {
    /// `metadata.name` of the kit: lowercase letters, digits and `-`.
    pub name: String,
    /// Each object by its `kind` and name, as the org shows them.
    pub objects: Vec<KitObject>,
}

/// An object a kit writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitObject {
    pub kind: String,
    pub name: String,
    /// The manifest as the kit holds it, placeholders included: shown before an install
    /// (SEC-160). Only in the detail of a kit, never in an install record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaml: Option<String>,
}

/// What the org binds a slot to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitSlot {
    pub name: String,
    pub kind: String,
    pub description: Option<String>,
    /// The names of the objects of this kind the caller reads.
    pub choices: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitParam {
    pub name: String,
    /// `null` when the param is required.
    pub default: Value,
    /// No default: every install sets it (D1597).
    #[serde(default)]
    pub required: bool,
    pub description: Option<String>,
}

/// A secret the kit reads: it must be in the vault of the org, under its name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitNeed {
    pub secret: String,
    pub description: Option<String>,
    /// The vault of the org holds a secret of this name.
    pub present: bool,
}

/// A pack of the ontology the kit needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitPack {
    pub key: String,
    /// The range it needs.
    pub wanted: String,
    /// The version installed in the org, if any.
    pub installed: Option<String>,
    /// That version is in the range.
    pub fits: bool,
}

/// A kit with what installing it writes and reads (`GET /api/v1/kits/{name}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitDetail {
    #[serde(flatten)]
    pub summary: KitSummary,
    /// Its README, Markdown written by its author.
    pub readme: String,
    pub objects: Vec<KitObject>,
    pub slots: Vec<KitSlot>,
    pub params: Vec<KitParam>,
    pub needs: Vec<KitNeed>,
    pub packs: Vec<KitPack>,
    pub connectors: Vec<String>,
    /// When the org holds an install of the kit: what installing this version again does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<KitUpdate>,
}

/// What installing a kit again does, with the choices of its last install (hub.md D1537).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitUpdate {
    /// The version installed.
    pub installed: String,
    /// The slot bindings of the install.
    pub binds: std::collections::BTreeMap<String, String>,
    /// The params of the install.
    pub sets: std::collections::BTreeMap<String, Value>,
    /// Slots of this version that the install did not bind: no change is shown before they are.
    pub unbound: Vec<String>,
    pub objects: Vec<KitChange>,
    /// Why no change is shown, such as a bound object deleted since the install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One object of an update.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitChange {
    pub kind: String,
    pub name: String,
    pub action: KitChangeAction,
    /// One line per field that changes. No line holds the value of a secret.
    pub lines: Vec<String>,
    /// The org changed this object since the install: the update writes over that change.
    pub conflict: bool,
}

/// What an update does of one object. `left`: the installed version wrote it and this one does
/// not; an update deletes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum KitChangeAction {
    Create,
    Update,
    Unchanged,
    Left,
}

/// Where the server reads the hub (`GET /api/v1/system/hub`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HubSource {
    /// The HTTPS address of its Git repository; `null`: the hub is off.
    pub url: Option<String>,
    /// Set on the System page; `false`: the deployment default (`PNEX_HUB_URL`).
    pub set: bool,
    /// A token is in the platform's vault for it. Its value is never given.
    pub token_set: bool,
    /// The PEM public key its kits are checked with, if any (D1587).
    pub public_key: Option<String>,
}

/// A new source of the hub (`PUT /api/v1/system/hub`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HubSourceUpdate {
    /// HTTPS address of a Git repository; `null` or empty turns the hub off.
    #[serde(default)]
    pub url: Option<String>,
    /// A new token, kept in the platform's vault; absent keeps the one held.
    #[serde(default)]
    pub token: Option<String>,
    /// Removes the token held.
    #[serde(default)]
    pub remove_token: bool,
    /// A new PEM public key; empty removes it; absent keeps it.
    #[serde(default)]
    pub public_key: Option<String>,
}

/// Installing a kit of the hub (`POST /api/v1/kits/{name}/install`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitInstallInput {
    /// The commit of the hub the person read the kit from: a newer one is refused.
    pub commit: String,
    /// The tap of the kit; absent: `hub`.
    #[serde(default)]
    pub tap: Option<String>,
    /// Each slot and the name of an object of the org.
    #[serde(default)]
    pub binds: std::collections::BTreeMap<String, String>,
    /// Params set; the others keep their default.
    #[serde(default)]
    pub sets: std::collections::BTreeMap<String, Value>,
}

/// A kit sent as its files by `pnex kit install`, to try or to install (D1599).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitFolderInput {
    /// `kit.yaml`, `README.md` and `objects/…`, each path relative to the folder of the kit.
    pub files: Vec<KitFile>,
    /// Each slot and the name of an object of the org; a slot not given keeps the
    /// binding of the last install of the kit from a folder.
    #[serde(default)]
    pub binds: std::collections::BTreeMap<String, String>,
    /// Params set; a param not given keeps the value of the last install, else its default.
    #[serde(default)]
    pub sets: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitFile {
    pub path: String,
    pub text: String,
}

/// What installing a kit from a folder does in the org, before it is written (D1599).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitFolderPlan {
    pub kit: String,
    pub version: String,
    /// What the install records as its commit: the digest of the files.
    pub digest: String,
    /// The version of the last install from a folder, if any.
    pub installed: Option<String>,
    /// The bindings and params the install uses.
    pub binds: std::collections::BTreeMap<String, String>,
    pub sets: std::collections::BTreeMap<String, Value>,
    /// `conflict`: the org changed the object since the last install wrote it.
    pub objects: Vec<KitChange>,
}

/// One install of a kit, and what it wrote: the `origin` of those objects (D1518).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KitInstall {
    pub id: i64,
    pub kit: String,
    pub version: String,
    /// The address of the hub it came from.
    pub source: String,
    /// The tap it came from.
    pub tap: String,
    pub commit: String,
    pub installed_by: Option<i64>,
    pub installed_by_name: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub installed_at: String,
    pub objects: Vec<KitObject>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // The detail flattens its summary: a key of both would be written twice.
    #[test]
    fn a_kit_detail_reads_back() {
        let d = KitDetail {
            summary: KitSummary {
                name: "pump-watch".into(),
                version: "0.2.0".into(),
                maturity: "draft".into(),
                sector: None,
                process: None,
                license: None,
                description: String::new(),
                pnex: ">=0.4".into(),
                fits: true,
                object_count: 1,
                commit: "c".into(),
                tap: "hub".into(),
                signature: KitSignature::Unsigned,
            },
            readme: String::new(),
            objects: vec![KitObject {
                kind: "Rule".into(),
                name: "Pump silent".into(),
                yaml: None,
            }],
            slots: vec![],
            params: vec![],
            needs: vec![],
            packs: vec![],
            connectors: vec![],
            update: None,
        };
        let back: KitDetail = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(back, d);
    }
}
