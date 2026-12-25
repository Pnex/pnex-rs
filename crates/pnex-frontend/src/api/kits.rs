//! The hub of kits (hub.md §3.7, §3.8): its catalogue, a kit, installing it, the installs
//! of the org, and where a platform admin points the hub.

use pnex_core::kits::{
    HubSource, HubSourceUpdate, KitDetail, KitInstall, KitInstallInput, KitSummary,
};
use pnex_core::Paginated;
use reqwest::Method;

use crate::api::client;
use crate::api::error::ApiError;
use crate::api::media::urlencode;

/// `GET /api/v1/kits` — 503 `kit-hub-off` or `kit-hub-unreachable` when there is no catalogue.
pub async fn list() -> Result<Vec<KitSummary>, ApiError> {
    let page: Paginated<KitSummary> =
        client::request(Method::GET, "/api/v1/kits?limit=100", None).await?;
    Ok(page.results)
}

pub async fn get(name: &str) -> Result<KitDetail, ApiError> {
    let path = format!("/api/v1/kits/{}", urlencode(name));
    client::request(Method::GET, &path, None).await
}

pub async fn install(name: &str, input: &KitInstallInput) -> Result<KitInstall, ApiError> {
    let path = format!("/api/v1/kits/{}/install", urlencode(name));
    client::request(
        Method::POST,
        &path,
        Some(serde_json::to_value(input).unwrap_or_default()),
    )
    .await
}

/// `GET /api/v1/kits/installs` — needs no hub.
pub async fn installs() -> Result<Vec<KitInstall>, ApiError> {
    let page: Paginated<KitInstall> =
        client::request(Method::GET, "/api/v1/kits/installs?limit=100", None).await?;
    Ok(page.results)
}

/// `GET /api/v1/system/hub` — platform admin.
pub async fn source() -> Result<HubSource, ApiError> {
    client::request(Method::GET, "/api/v1/system/hub", None).await
}

/// `PUT /api/v1/system/hub` — platform admin; no `url` turns the hub off.
pub async fn set_source(update: &HubSourceUpdate) -> Result<HubSource, ApiError> {
    client::request(
        Method::PUT,
        "/api/v1/system/hub",
        Some(serde_json::to_value(update).unwrap_or_default()),
    )
    .await
}
