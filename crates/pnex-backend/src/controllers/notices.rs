//! In-app notices (notifications.md D1067): the caller's own notices in the selected
//! org. Org and member from the principal (R1).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::notice::NoticeView;
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, PageParams};
use crate::services::notices;

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/notices", get(list))
        .add("/notices/read", post(read_all))
        .add("/notices/{id}/read", post(read))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ListQuery {
    /// `true`: only the unread ones (their count is the bell's number).
    unread: Option<bool>,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/notices",
    tag = "notices",
    operation_id = "notices_list",
    summary = "List my notices",
    description = "The caller's notices in the organization, newest first: a proposal asked of them, its reminder, escalation or expiry. Each carries a kind and its arguments; the app renders the text. Any member, for their own notices only.",
    params(ListQuery),
    responses((status = 200, body = pnex_core::Paginated<NoticeView>)),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let unread = q.unread.unwrap_or(false);
    let (count, rows) = notices::list(
        &ctx.db,
        org.org.id,
        org.auth.user.id,
        unread,
        page.limit,
        page.offset,
    )
    .await
    .map_err(super::db_error)?;
    format::json(pagination::envelope(
        "/api/v1/notices",
        &[],
        page,
        count,
        rows,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/notices/{id}/read",
    tag = "notices",
    operation_id = "notices_read",
    summary = "Mark one of my notices read",
    description = "Marks one of the caller's notices read. Harmless to repeat; an id that is not the caller's changes nothing. Any member.",
    params(("id" = String, Path, format = "uuid", description = "Notice id")),
    responses(
        (status = 204, description = "Read"),
        (status = 400, description = "`id` not a UUID (`invalid-uuid`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn read(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let Ok(id) = Uuid::parse_str(&id) else {
        return Ok(super::field_error(
            "id",
            pnex_core::err_codes::FIELD_INVALID_UUID,
        ));
    };
    notices::read(&ctx.db, org.org.id, org.auth.user.id, Some(id))
        .await
        .map_err(super::db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[utoipa::path(
    post,
    path = "/api/v1/notices/read",
    tag = "notices",
    operation_id = "notices_read_all",
    summary = "Mark all my notices read",
    description = "Marks every unread notice of the caller in the organization read. Any member.",
    responses((status = 204, description = "Read")),
    security(("bearer" = [], "org" = []))
)]
async fn read_all(State(ctx): State<AppContext>, org: OrgContext) -> Result<Response> {
    notices::read(&ctx.db, org.org.id, org.auth.user.id, None)
        .await
        .map_err(super::db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list, read, read_all), components(schemas(NoticeView)))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}
