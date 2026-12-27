//! `GET /api/v1/devices/{id}/references` (design-system.md D1565).

use super::*;
use crate::services::references::{of_device, Reader};

/// What a device uses and what uses it, each kind only for who may read it.
#[utoipa::path(
    get,
    path = "/api/v1/devices/{id}/references",
    tag = "devices",
    operation_id = "devices_references_list",
    summary = "List the references of a device",
    description = "What the device uses (catalog model, board, firmware project) and what uses it (deployed flows, dashboards, rules, annotation layers, map pins, streams, objects fed by its sensors), uses first, then by kind and name, paginated (`limit`/`offset`). A kind the caller may not read is left out, and so is an object they may not see. Any member.",
    params(("id" = i64, Path, description = "Device registry id"), pagination::PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::references::Reference>),
        (status = 404, body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn references(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Query(q): Query<pagination::PageQuery>,
) -> Result<Response> {
    let Some(device) = find_device(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let can = |p: &str| org.can(p);
    let reader = Reader {
        user_id: org.auth.user.id,
        can: &can,
    };
    let all = of_device(&ctx.db, &device, &reader)
        .await
        .map_err(|_| Error::InternalServerError)?;
    pagination::paged(
        &format!("/api/v1/devices/{id}/references"),
        &[],
        q.page(),
        all,
    )
}
