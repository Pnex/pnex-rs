//! Objects as YAML manifests (api.md §3.5).

use pnex_core::manifest::ManifestText;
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
