//! Proposals waiting for a human (proposals.md D374).

use pnex_core::ontology::proposal::{
    DecisionKind, ProposalDecision, ProposalKind, ProposalView, RoutingUpdate,
};
use pnex_core::Paginated;

use crate::api::client;
use crate::api::error::ApiError;
use crate::components::crud::pager::PAGE_SIZE;

/// What the inbox lists: optionally about an object, from an origin, of some kinds (all
/// when empty), addressed to the caller (`me`) or also to their teams and roles
/// (`my_teams`).
#[derive(Clone, Copy, Default)]
pub struct Query<'a> {
    pub object_id: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub kinds: &'a [ProposalKind],
    pub assigned: Option<&'a str>,
}

/// `GET /api/v1/proposals`: one page, by status.
pub async fn page(
    status: &str,
    q: Query<'_>,
    page: i64,
) -> Result<Paginated<ProposalView>, ApiError> {
    list(status, q, PAGE_SIZE, page.max(0) * PAGE_SIZE).await
}

/// How many proposals match, without their rows.
pub async fn count(status: &str, q: Query<'_>) -> Result<i64, ApiError> {
    Ok(list(status, q, 1, 0).await?.count)
}

async fn list(
    status: &str,
    q: Query<'_>,
    limit: i64,
    offset: i64,
) -> Result<Paginated<ProposalView>, ApiError> {
    let mut query = q
        .object_id
        .map(|o| format!("&object_id={o}"))
        .unwrap_or_default();
    if let Some(o) = q.origin {
        query.push_str(&format!("&origin={o}"));
    }
    if !q.kinds.is_empty() {
        let k: Vec<&str> = q.kinds.iter().map(|k| k.as_str()).collect();
        query.push_str(&format!("&kind={}", k.join(",")));
    }
    if let Some(a) = q.assigned {
        query.push_str(&format!("&assigned={a}"));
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
    seen: Option<String>,
) -> Result<ProposalView, ApiError> {
    let body = ProposalDecision {
        decision,
        reason,
        values,
        seen,
    };
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/proposals/{id}/decision"),
        Some(serde_json::to_value(body).unwrap_or_default()),
    )
    .await
}

/// `PATCH /api/v1/proposals/{id}/routing`: hand an open proposal to someone else, or
/// move its due date.
pub async fn routing(id: &str, update: &RoutingUpdate) -> Result<ProposalView, ApiError> {
    client::request(
        reqwest::Method::PATCH,
        &format!("/api/v1/proposals/{id}/routing"),
        Some(serde_json::to_value(update).unwrap_or_default()),
    )
    .await
}

/// `GET /api/v1/proposals/{id}/notices` — who was told, by which way (D1068).
pub async fn notices(id: &str) -> Result<Vec<pnex_core::notice::NoticeDelivery>, ApiError> {
    client::request_all(&format!("/api/v1/proposals/{id}/notices")).await
}
