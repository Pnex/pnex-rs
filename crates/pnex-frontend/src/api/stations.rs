//! Stations of the org (stations.md D1615-D1629).

use pnex_core::stations::{StationCreate, StationCreated, StationView};
use pnex_core::Paginated;
use reqwest::Method;

use super::client;
use super::error::ApiError;

pub async fn list(limit: i64, offset: i64) -> Result<Paginated<StationView>, ApiError> {
    client::request(
        Method::GET,
        &format!("/api/v1/stations?limit={limit}&offset={offset}"),
        None,
    )
    .await
}

pub async fn get(id: &str) -> Result<StationView, ApiError> {
    client::request(Method::GET, &format!("/api/v1/stations/{id}"), None).await
}

/// Declares a station owned by the caller; the relay token is given this once.
pub async fn create(input: &StationCreate) -> Result<StationCreated, ApiError> {
    let body = Some(serde_json::to_value(input).unwrap_or_default());
    client::request(Method::POST, "/api/v1/stations", body).await
}

pub async fn delete(id: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        Method::DELETE,
        &format!("/api/v1/stations/{id}"),
        None,
    )
    .await
    .map(|_| ())
}

/// `/ws/stations/{id}/view` URL with a fresh one-time ticket; `None` without a session or
/// when the server is unreachable.
pub async fn view_url(id: &str) -> Option<String> {
    let ticket = crate::api::cameras::ws_ticket().await.ok()?;
    let base = crate::api::config::api_base();
    Some(format!(
        "{}/ws/stations/{id}/view?ticket={}",
        crate::api::cameras::ws_base(&base),
        crate::api::media::urlencode(&ticket)
    ))
}
