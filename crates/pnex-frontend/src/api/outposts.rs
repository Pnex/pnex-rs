//! Outposts of the org and what they read (it-operations.md D1018, D1029, D1325).

use pnex_core::ontology::proposal::ProposalView;
use pnex_core::outposts::{
    OutpostActionCreate, OutpostActionView, OutpostCode, OutpostCreate, OutpostProposalCreate,
    OutpostUpdate, OutpostView,
};
use pnex_core::Paginated;
use reqwest::Method;

use super::client;
use super::error::ApiError;

pub async fn list(limit: i64, offset: i64) -> Result<Paginated<OutpostView>, ApiError> {
    client::request(
        Method::GET,
        &format!("/api/v1/outposts?limit={limit}&offset={offset}"),
        None,
    )
    .await
}

pub async fn get(id: &str) -> Result<OutpostView, ApiError> {
    client::request(Method::GET, &format!("/api/v1/outposts/{id}"), None).await
}

/// Declares the outpost of an environment; its code is given this once.
pub async fn create(input: &OutpostCreate) -> Result<OutpostCode, ApiError> {
    let body = Some(serde_json::to_value(input).unwrap_or_default());
    client::request(Method::POST, "/api/v1/outposts", body).await
}

pub async fn set_keep_rows(id: &str, keep_rows_hours: i32) -> Result<OutpostView, ApiError> {
    let body = serde_json::to_value(OutpostUpdate { keep_rows_hours }).unwrap_or_default();
    client::request(Method::PATCH, &format!("/api/v1/outposts/{id}"), Some(body)).await
}

pub async fn new_code(id: &str) -> Result<OutpostCode, ApiError> {
    client::request(
        Method::POST,
        &format!("/api/v1/outposts/{id}/enrolment-code"),
        None,
    )
    .await
}

pub async fn revoke(id: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        Method::DELETE,
        &format!("/api/v1/outposts/{id}"),
        None,
    )
    .await
    .map(|_| ())
}

pub async fn reads(
    id: &str,
    limit: i64,
    offset: i64,
) -> Result<Paginated<OutpostActionView>, ApiError> {
    client::request(
        Method::GET,
        &format!("/api/v1/outposts/{id}/actions?limit={limit}&offset={offset}"),
        None,
    )
    .await
}

/// Asks for a read of its policy, for a case.
pub async fn ask(id: &str, input: &OutpostActionCreate) -> Result<OutpostActionView, ApiError> {
    client::request(
        Method::POST,
        &format!("/api/v1/outposts/{id}/actions"),
        Some(serde_json::json!(input)),
    )
    .await
}

/// Asks for a read its policy guards: it waits in the proposals inbox.
pub async fn propose(id: &str, input: &OutpostProposalCreate) -> Result<ProposalView, ApiError> {
    client::request(
        Method::POST,
        &format!("/api/v1/outposts/{id}/proposals"),
        Some(serde_json::json!(input)),
    )
    .await
}

/// The latest reads of a case, through every outpost, without their rows.
pub async fn case_reads(case_id: &str) -> Result<Vec<OutpostActionView>, ApiError> {
    let page: Paginated<OutpostActionView> = client::request(
        Method::GET,
        &format!("/api/v1/outpost-actions?case_id={case_id}&limit=100"),
        None,
    )
    .await?;
    Ok(page.results)
}

/// One read with its rows, while they are kept.
pub async fn read(id: &str) -> Result<OutpostActionView, ApiError> {
    client::request(Method::GET, &format!("/api/v1/outpost-actions/{id}"), None).await
}
