//! Stations (stations.md D1615-D1629): a permanent pod with a graphic app, served by VNC.
//! `stations:read` lists them, `stations:manage` creates one owned by the caller,
//! `stations:delete` deletes any. The view opens
//! for the owner only, over `/ws/stations/{id}/view` (`ws_stations`).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::stations::{name_is_valid, StationCreate, StationCreated, StationView, FLAVORS};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::PageParams;
use crate::services::stations;

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/stations", get(list).post(create))
        .add("/stations/{id}", get(get_one).delete(remove))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ListQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

fn not_found() -> Error {
    super::coded_error(
        StatusCode::NOT_FOUND,
        err_codes::STATION_NOT_FOUND,
        "Station not found",
        None,
    )
}

fn parse_id(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| not_found())
}

/// Where the relay connects: the production host when the deployment sets one
/// (its edge may not forward the scheme), else the address the caller reached.
fn link_url(headers: &HeaderMap) -> String {
    let base = crate::app::prod_host()
        .map(|h| format!("https://{h}"))
        .or_else(|| super::extension::public_base(headers))
        .unwrap_or_default();
    let base = base
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    format!("{base}/ws/stations/link")
}

#[utoipa::path(
    get,
    path = "/api/v1/stations",
    tag = "stations",
    operation_id = "stations_list",
    summary = "List stations",
    description = "Stations of the org, with their owner and whether their relay is online. Needs `stations:read`.",
    params(ListQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<StationView>),
        (status = 403, description = "Missing permission (`access-denied`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let (count, rows) = stations::list(
        &ctx.db,
        org.org.id,
        org.auth.user.id,
        page.limit as u64,
        page.offset as u64,
    )
    .await
    .map_err(super::db_error)?;
    format::json(pnex_core::Paginated {
        count,
        next: page.next_offset(count).map(|o| o.to_string()),
        previous: page.previous_offset().map(|o| o.to_string()),
        results: rows,
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/stations",
    tag = "stations",
    operation_id = "stations_create",
    summary = "Create a station",
    description = "Declares a station owned by the caller and returns the token of its relay, shown once. An admin installs the chart with it (D1624). Any member may declare their own. Needs `stations:manage`.",
    request_body = StationCreate,
    responses(
        (status = 200, body = StationCreated),
        (status = 400, description = "Empty or too long `name`, unknown `flavor`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    headers: HeaderMap,
    Json(body): Json<StationCreate>,
) -> Result<Response> {
    let name = body.name.trim();
    if name.is_empty() {
        return Ok(super::field_error("name", err_codes::FIELD_REQUIRED));
    }
    if !name_is_valid(name) {
        return Ok(super::field_error(
            "name",
            &format!("max_length:{}", pnex_core::stations::NAME_MAX),
        ));
    }
    if !FLAVORS.contains(&body.flavor.as_str()) {
        return Ok(super::field_error("flavor", err_codes::FIELD_INVALID));
    }
    let (station, token) =
        stations::create(&ctx.db, org.org.id, org.auth.user.id, name, &body.flavor)
            .await
            .map_err(super::db_error)?;
    format::json(StationCreated {
        station,
        token,
        link_url: link_url(&headers),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/stations/{id}",
    tag = "stations",
    operation_id = "stations_get",
    summary = "Get a station",
    description = "One station of the org. Needs `stations:read`.",
    params(("id" = String, Path, format = "uuid", description = "Station id")),
    responses(
        (status = 200, body = StationView),
        (status = 403, description = "Missing permission (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "Not in this org (`station-not-found`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn get_one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_id(&id)?;
    let station = stations::get(&ctx.db, org.org.id, org.auth.user.id, id)
        .await
        .map_err(super::db_error)?
        .ok_or_else(not_found)?;
    format::json(station)
}

#[utoipa::path(
    delete,
    path = "/api/v1/stations/{id}",
    tag = "stations",
    operation_id = "stations_delete",
    summary = "Delete a station",
    description = "Deletes the station and revokes its relay token; the relay is cut at its next heartbeat. The pod and its profile volume stay until an admin uninstalls the chart. Needs `stations:delete`.",
    params(("id" = String, Path, format = "uuid", description = "Station id")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "Missing permission (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "Not in this org (`station-not-found`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_id(&id)?;
    if !stations::delete(&ctx.db, org.org.id, id)
        .await
        .map_err(super::db_error)?
    {
        return Err(not_found());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// OpenAPI paths of this controller (merged by `crate::openapi::spec`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(list, create, get_one, remove),
        components(schemas(StationCreate, StationCreated, StationView))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}
