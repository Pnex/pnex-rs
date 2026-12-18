//! Charts as code (viz.md D1179–D1185).

use pnex_core::chart::{Chart, ChartRead, ChartVersion, CreateChart, UpdateChart};
use pnex_core::named_query::NamedRequestResult;
use reqwest::Method;

use super::client;
use super::error::ApiError;

const BASE: &str = "/api/v1/charts";

fn body(v: &impl serde::Serialize) -> Option<serde_json::Value> {
    Some(serde_json::to_value(v).unwrap_or_default())
}

/// `label`: D218 filter (`name` or `name:value`), empty = all.
pub async fn list(label: &str, search: &str) -> Result<Vec<Chart>, ApiError> {
    let query = client::filter_query(&[("label", Some(label)), ("search", Some(search))]);
    client::request_all(&format!("{BASE}{query}")).await
}

pub async fn create(document: String) -> Result<Chart, ApiError> {
    client::request(Method::POST, BASE, body(&CreateChart { document })).await
}

pub async fn update(id: &str, expected: i32, document: String) -> Result<Chart, ApiError> {
    let input = UpdateChart {
        expected_version_number: expected,
        document,
    };
    client::request(Method::PATCH, &path(id), body(&input)).await
}

pub async fn delete(id: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(Method::DELETE, &path(id), None)
        .await
        .map(|_| ())
}

pub async fn versions(id: &str) -> Result<Vec<ChartVersion>, ApiError> {
    client::request_all(&format!("{}/versions", path(id))).await
}

/// `key`: what a dashboard names, `<key>` or `<pack>/<key>`.
fn path(key: &str) -> String {
    format!("{BASE}/{}", key.replacen('/', ".", 1))
}

pub async fn get(key: &str) -> Result<Chart, ApiError> {
    client::request(Method::GET, &path(key), None).await
}

pub async fn query(key: &str, read: &ChartRead) -> Result<NamedRequestResult, ApiError> {
    client::request(Method::POST, &format!("{}/query", path(key)), body(read)).await
}
