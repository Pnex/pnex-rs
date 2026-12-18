//! Notebooks (notebooks.md D1346–D1349).

use pnex_core::notebook::document::{
    CellRun, CreateNotebook, Notebook, NotebookRow, NotebookVersion, RunCell, UpdateNotebook,
};
use reqwest::Method;

use super::client;
use super::error::ApiError;

const BASE: &str = "/api/v1/notebooks";

fn body(v: &impl serde::Serialize) -> Option<serde_json::Value> {
    Some(serde_json::to_value(v).unwrap_or_default())
}

/// `label`: D218 filter (`name` or `name:value`), empty = all.
pub async fn list(label: &str, search: &str) -> Result<Vec<NotebookRow>, ApiError> {
    let query = client::filter_query(&[("label", Some(label)), ("search", Some(search))]);
    client::request_all(&format!("{BASE}{query}")).await
}

pub async fn get(id: &str) -> Result<Notebook, ApiError> {
    client::request(Method::GET, &format!("{BASE}/{id}"), None).await
}

pub async fn create(document: String) -> Result<Notebook, ApiError> {
    client::request(Method::POST, BASE, body(&CreateNotebook { document })).await
}

pub async fn update(id: &str, expected: i32, document: String) -> Result<Notebook, ApiError> {
    let input = UpdateNotebook {
        expected_version_number: expected,
        document,
    };
    client::request(Method::PUT, &format!("{BASE}/{id}"), body(&input)).await
}

pub async fn delete(id: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(Method::DELETE, &format!("{BASE}/{id}"), None)
        .await
        .map(|_| ())
}

pub async fn versions(id: &str) -> Result<Vec<NotebookVersion>, ApiError> {
    client::request_all(&format!("{BASE}/{id}/versions")).await
}

/// Runs a cell of a document, saved or not.
pub async fn run(document: String, cell: String) -> Result<CellRun, ApiError> {
    let path = format!("{BASE}/run");
    client::request(Method::POST, &path, body(&RunCell { document, cell })).await
}
