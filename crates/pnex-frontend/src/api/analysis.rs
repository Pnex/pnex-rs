//! Read-only SQL queries (analysis.md D825–D828).

use pnex_core::analysis::{AnalysisQuery, AnalysisQueryInput, AnalysisQueryRow};
use reqwest::Method;

use super::client;
use super::error::ApiError;

/// `max_age_secs`: reuse the caller's recent run of the same text (live blocks).
pub async fn submit(sql: &str, max_age_secs: Option<u32>) -> Result<AnalysisQuery, ApiError> {
    let body = AnalysisQueryInput {
        sql: sql.to_string(),
        max_age_secs,
    };
    let body = Some(serde_json::to_value(body).unwrap_or_default());
    client::request(Method::POST, "/api/v1/analysis/queries", body).await
}

pub async fn get(id: &str) -> Result<AnalysisQuery, ApiError> {
    client::request(Method::GET, &format!("/api/v1/analysis/queries/{id}"), None).await
}

/// The last 100 queries of the caller, the latest first.
pub async fn history() -> Result<Vec<AnalysisQueryRow>, ApiError> {
    let path = "/api/v1/analysis/queries?limit=100";
    let page: pnex_core::Paginated<AnalysisQueryRow> =
        client::request(Method::GET, path, None).await?;
    Ok(page.results)
}

/// The rows of a result as CSV; `output`: which one of a notebook cell.
pub async fn export(id: &str, output: usize) -> Result<Vec<u8>, ApiError> {
    let path = format!("/api/v1/analysis/queries/{id}/export?output={output}");
    client::request_bytes(Method::GET, &path).await
}
