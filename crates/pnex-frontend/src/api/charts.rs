//! Charts as code (viz.md D1179–D1185).

use pnex_core::chart::{Chart, ChartRead};
use pnex_core::named_query::NamedRequestResult;
use reqwest::Method;

use super::client;
use super::error::ApiError;

const BASE: &str = "/api/v1/charts";

pub async fn list() -> Result<Vec<Chart>, ApiError> {
    client::request_all(BASE).await
}

/// `key`: what a dashboard names, `<key>` or `<pack>/<key>`.
fn path(key: &str) -> String {
    format!("{BASE}/{}", key.replacen('/', ".", 1))
}

pub async fn get(key: &str) -> Result<Chart, ApiError> {
    client::request(Method::GET, &path(key), None).await
}

pub async fn query(key: &str, read: &ChartRead) -> Result<NamedRequestResult, ApiError> {
    let body = serde_json::to_value(read).unwrap_or_default();
    client::request(Method::POST, &format!("{}/query", path(key)), Some(body)).await
}
