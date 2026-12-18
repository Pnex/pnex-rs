//! Objects as YAML manifests (api.md §3.5).

use pnex_core::manifest::{ManifestApproval, ManifestLaunch, ManifestText};
use reqwest::Method;

use super::client;
use super::error::ApiError;

/// The manifest of one object, by its id or its name.
pub async fn get(kind: &str, id: &str) -> Result<ManifestText, ApiError> {
    let path = format!(
        "/api/v1/manifests/{kind}/{}",
        crate::auth::pkce::urlencode(id)
    );
    client::request(Method::GET, &path, None).await
}

/// What a machine wants applied, by the id of its proposal.
pub async fn launch(proposal: &str) -> Result<ManifestLaunch, ApiError> {
    let path = format!("/api/v1/manifests/launches/{proposal}");
    client::request(Method::GET, &path, None).await
}

/// Who decides when a service account applies manifests.
pub async fn approval(account: &str) -> Result<ManifestApproval, ApiError> {
    let path = format!("/api/v1/manifests/approvals/{account}");
    client::request(Method::GET, &path, None).await
}

pub async fn set_approval(
    account: &str,
    new: &ManifestApproval,
) -> Result<ManifestApproval, ApiError> {
    let path = format!("/api/v1/manifests/approvals/{account}");
    let body = serde_json::to_value(new).expect("serialisable");
    client::request(Method::PUT, &path, Some(body)).await
}
