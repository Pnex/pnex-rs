//! The hub of kits (hub.md §3.7, §3.8): its catalogue, a kit, installing it, the installs
//! of the org, its taps (D1588), and where a platform admin points the hub.

use pnex_core::kits::{
    HubSource, HubSourceUpdate, KitDetail, KitInstall, KitInstallInput, KitSummary, KitTap,
    KitTapInput, KitTapUpdate,
};
use pnex_core::Paginated;
use reqwest::Method;

use crate::api::client;
use crate::api::error::ApiError;
use crate::api::media::urlencode;

/// `GET /api/v1/kits` of one tap — 503 `kit-hub-off` or `kit-hub-unreachable` when there
/// is no catalogue.
pub async fn list(tap: &str) -> Result<Vec<KitSummary>, ApiError> {
    let path = format!("/api/v1/kits?limit=100&tap={}", urlencode(tap));
    let page: Paginated<KitSummary> = client::request(Method::GET, &path, None).await?;
    Ok(page.results)
}

pub async fn get(name: &str, tap: &str) -> Result<KitDetail, ApiError> {
    let path = format!("/api/v1/kits/{}?tap={}", urlencode(name), urlencode(tap));
    client::request(Method::GET, &path, None).await
}

/// `GET /api/v1/kits/taps` — `hub` first. Reads no tap.
pub async fn taps() -> Result<Vec<KitTap>, ApiError> {
    let page: Paginated<KitTap> =
        client::request(Method::GET, "/api/v1/kits/taps?limit=100", None).await?;
    Ok(page.results)
}

pub async fn add_tap(input: &KitTapInput) -> Result<KitTap, ApiError> {
    let body = serde_json::to_value(input).unwrap_or_default();
    client::request(Method::POST, "/api/v1/kits/taps", Some(body)).await
}

pub async fn change_tap(name: &str, update: &KitTapUpdate) -> Result<KitTap, ApiError> {
    let path = format!("/api/v1/kits/taps/{}", urlencode(name));
    let body = serde_json::to_value(update).unwrap_or_default();
    client::request(Method::PATCH, &path, Some(body)).await
}

pub async fn remove_tap(name: &str) -> Result<(), ApiError> {
    let path = format!("/api/v1/kits/taps/{}", urlencode(name));
    client::request_opt::<serde_json::Value>(Method::DELETE, &path, None)
        .await
        .map(|_| ())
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

/// `POST /api/v1/kits/share` — the ZIP of the folder of a kit (D1590).
pub async fn share(input: &pnex_core::kits::KitShareInput) -> Result<Vec<u8>, ApiError> {
    let body = serde_json::to_value(input).unwrap_or_default();
    client::request_bytes_with(Method::POST, "/api/v1/kits/share", Some(body)).await
}
