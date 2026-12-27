//! `GET /api/v1/flows/{id}/references` (design-system.md D1565).

use super::*;
use crate::controllers::pagination::PageQuery;
use crate::services::references::{of_flow, Reader};

/// What a flow uses and what uses it, each kind only for who may read it.
#[utoipa::path(
    get,
    path = "/api/v1/flows/{id}/references",
    tag = "flows",
    operation_id = "flows_references_list",
    summary = "List the references of a flow",
    description = "What the last saved version of the flow uses (devices, functions, agents, and its attached device) and what uses it (dashboards whose layout cites it by `flow_id`), uses first, then by kind and name, paginated (`limit`/`offset`). A kind the caller may not read is left out. Any member who reads flows.",
    params(("id" = i64, Path, description = "Flow id"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::references::Reference>),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn references(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let Some(flow) = find_flow(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let can = |p: &str| org.can(p);
    let reader = Reader {
        user_id: org.auth.user.id,
        can: &can,
    };
    let all = of_flow(&ctx.db, org.org.id, &flow, &reader)
        .await
        .map_err(|_| Error::InternalServerError)?;
    pagination::paged(
        &format!("/api/v1/flows/{id}/references"),
        &[],
        q.page(),
        all,
    )
}
