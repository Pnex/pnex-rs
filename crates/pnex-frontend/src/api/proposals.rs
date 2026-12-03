//! Proposals waiting for a human (proposals.md D374).

use pnex_core::ontology::proposal::{DecisionKind, ProposalDecision, ProposalKind, ProposalView};
use pnex_core::Paginated;

use crate::api::client;
use crate::api::error::ApiError;
use crate::components::crud::pager::PAGE_SIZE;

/// `GET /api/v1/proposals`: one page, by status, optionally about an object, from an
/// origin, of some kinds (all when empty).
pub async fn page(
    status: &str,
    object_id: Option<&str>,
    origin: Option<&str>,
    kinds: &[ProposalKind],
    page: i64,
) -> Result<Paginated<ProposalView>, ApiError> {
    list(
        status,
        object_id,
        origin,
        kinds,
        PAGE_SIZE,
        page.max(0) * PAGE_SIZE,
    )
    .await
}

/// How many proposals match, without their rows.
pub async fn count(
    status: &str,
    origin: Option<&str>,
    kinds: &[ProposalKind],
) -> Result<i64, ApiError> {
    Ok(list(status, None, origin, kinds, 1, 0).await?.count)
}

async fn list(
    status: &str,
    object_id: Option<&str>,
    origin: Option<&str>,
    kinds: &[ProposalKind],
    limit: i64,
    offset: i64,
) -> Result<Paginated<ProposalView>, ApiError> {
    let mut query = object_id
        .map(|o| format!("&object_id={o}"))
        .unwrap_or_default();
    if let Some(o) = origin {
        query.push_str(&format!("&origin={o}"));
    }
    if !kinds.is_empty() {
        let k: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
        query.push_str(&format!("&kind={}", k.join(",")));
    }
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/proposals?status={status}&limit={limit}&offset={offset}{query}"),
        None,
    )
    .await
}

/// `POST /api/v1/proposals/{id}/decision`: a reason (kept with a
/// rejection), corrected values (accepted instead of the proposed ones).
pub async fn decide(
    id: &str,
    decision: DecisionKind,
    reason: Option<String>,
    values: Option<serde_json::Map<String, serde_json::Value>>,
) -> Result<ProposalView, ApiError> {
    let body = ProposalDecision {
        decision,
        reason,
        values,
    };
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/proposals/{id}/decision"),
        Some(serde_json::to_value(body).unwrap_or_default()),
    )
    .await
}
