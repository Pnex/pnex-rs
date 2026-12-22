//! Geo providers and proxy — `/api/v1/geo/*` (geo-layers.md §3.4, phase F).
//! Providers: CRUD owner/admin, list every member (secret = vault
//! reference). Proxy: every member, the browser never calls a provider
//! (L20). Org always from the principal (R1).

use crate::controllers::pagination;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::geo::{GeoProviderInput, RouteProfile};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::services::geo::layers::{self, LayerError};
use crate::services::geo::providers::{self, Author, ProviderError};
use crate::services::geo::proxy::{self, Deps, ProxyError};
use pnex_core::geo::GeoLayerInput;

/// GeoJSON body of a layer creation: national boundaries fit.
const LAYER_BODY_MAX: usize = 32 * 1024 * 1024;

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/geo")
        .add("/providers", get(list).post(create))
        .add("/providers/{id}", put(update).delete(delete))
        .add("/providers/{id}/test", post(test))
        .add("/basemaps", get(basemaps))
        .add("/terrain.pmtiles", get(terrain))
        .add("/geocode", get(geocode))
        .add("/reverse", get(reverse))
        .add("/route", get(route))
        .add(
            "/layers",
            get(layers_list)
                .post(layers_create)
                .layer(axum::extract::DefaultBodyLimit::max(LAYER_BODY_MAX)),
        )
        .add("/layers/{id}", axum::routing::delete(layers_delete))
        .add(
            "/layers/{id}/tiles/{generation}/{z}/{x}/{y}",
            get(layers_tile),
        )
}

/// OpenAPI paths of this controller (merged by `crate::openapi::spec`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(
            list,
            create,
            update,
            delete,
            test,
            basemaps,
            geocode,
            reverse,
            route,
            layers_list,
            layers_create,
            layers_delete,
            layers_tile,
            terrain
        ),
        components(schemas(pnex_core::geo::RouteProfile))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn custom(status: StatusCode, code: &str, msg: &str, args: Option<serde_json::Value>) -> Error {
    Error::CustomError(
        status,
        loco_rs::controller::ErrorDetail {
            error: Some(code.to_string()),
            description: Some(msg.to_string()),
            errors: args.map(|a| serde_json::json!({ "args": a })),
        },
    )
}

fn provider_error(e: ProviderError) -> Result<Response> {
    match e {
        ProviderError::Invalid { field, token } => Ok(super::field_error(field, &token)),
        ProviderError::NotFound => Err(custom(
            StatusCode::NOT_FOUND,
            err_codes::GEO_PROVIDER_NOT_FOUND,
            "Geo provider not found.",
            None,
        )),
        ProviderError::NameTaken => Err(custom(
            StatusCode::CONFLICT,
            err_codes::GEO_PROVIDER_NAME_TAKEN,
            "A geo provider with this name already exists.",
            None,
        )),
        ProviderError::Store(e) => crate::controllers::secrets::store_error(e),
    }
}

pub(crate) fn proxy_error(e: ProxyError) -> Result<Response> {
    match e {
        ProxyError::NotConfigured(cap) => Err(custom(
            StatusCode::CONFLICT,
            err_codes::GEO_NOT_CONFIGURED,
            "No default geo provider is configured for this use.",
            Some(serde_json::json!({ "capability": cap.as_str() })),
        )),
        ProxyError::RateLimited(after) => {
            let secs = after.as_secs().max(1);
            let mut resp = custom(
                StatusCode::TOO_MANY_REQUESTS,
                err_codes::GEO_RATE_LIMITED,
                "Geo provider rate limit reached.",
                Some(serde_json::json!({ "retry_after_s": secs.to_string() })),
            )
            .into_response();
            if let Ok(v) = secs.to_string().parse() {
                resp.headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, v);
            }
            Ok(resp)
        }
        ProxyError::Upstream(detail) => Err(custom(
            StatusCode::BAD_GATEWAY,
            err_codes::GEO_PROVIDER_FAILED,
            &detail,
            None,
        )),
        ProxyError::BadRequest(field) => Ok(super::field_error(field, err_codes::FIELD_INVALID)),
        ProxyError::Store(e) => crate::controllers::secrets::store_error(e),
    }
}

fn author(org: &OrgContext) -> Author {
    Author {
        user_id: Some(org.auth.user.id),
        can_write_secrets: org.can("secrets:write"),
    }
}

async fn one(
    ctx: &AppContext,
    org_id: i64,
    row: &crate::models::_entities::geo_providers::Model,
    status: StatusCode,
) -> Result<Response> {
    match providers::views(&ctx.db, org_id, std::slice::from_ref(row)).await {
        Ok(mut views) if !views.is_empty() => {
            Ok((status, format::json(views.remove(0))).into_response())
        }
        Ok(_) => Err(Error::InternalServerError),
        Err(e) => crate::controllers::secrets::store_error(e),
    }
}

/// `GET /api/v1/geo/providers` — every member.
#[utoipa::path(
    get,
    path = "/api/v1/geo/providers",
    tag = "geo",
    operation_id = "geo_providers_list",
    summary = "List the geo providers of the organisation",
    description = "Every geo provider (basemap, geocoding, routing) configured for the org, with the capabilities each is the org default for. Paginated (`limit`/`offset`). The API key is only a vault reference, never its value. Any member.",
    params(PageQuery),
    responses((status = 200, body = pnex_core::Paginated<pnex_core::geo::GeoProvider>)),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let rows = providers::list(&ctx.db, org.org.id)
        .await
        .map_err(crate::controllers::db_error)?;
    match providers::views(&ctx.db, org.org.id, &rows).await {
        Ok(views) => pagination::paged("/api/v1/geo/providers", &[], q.page(), views),
        Err(e) => crate::controllers::secrets::store_error(e),
    }
}

use super::pagination::PageQuery;

/// `POST /api/v1/geo/providers` — owner/admin.
#[utoipa::path(
    post,
    path = "/api/v1/geo/providers",
    tag = "geo",
    operation_id = "geo_providers_create",
    summary = "Create a geo provider",
    description = "Registers a basemap, geocoding or routing provider. A typed `api_key` value is stored in the org vault (owner/admin); `default_for` makes it the org default for those capabilities. Owner or admin only.",
    request_body = pnex_core::geo::GeoProviderInput,
    responses(
        (status = 201, body = pnex_core::geo::GeoProvider),
        (status = 400, description = "`field-invalid`: `errors.fields` maps the field to a token", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-provider-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Json(input): Json<GeoProviderInput>,
) -> Result<Response> {
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    match providers::create(&ctx.db, &ring, org.org.id, author(&org), &input).await {
        Ok(row) => one(&ctx, org.org.id, &row, StatusCode::CREATED).await,
        Err(e) => provider_error(e),
    }
}

/// `PUT /api/v1/geo/providers/{id}` — owner/admin.
#[utoipa::path(
    put,
    path = "/api/v1/geo/providers/{id}",
    tag = "geo",
    operation_id = "geo_providers_update",
    summary = "Replace a geo provider",
    description = "Full replacement of the provider settings; an absent `api_key` keeps the current key. Owner or admin only.",
    params(("id" = String, Path, format = "uuid", description = "Geo provider id")),
    request_body = pnex_core::geo::GeoProviderInput,
    responses(
        (status = 200, body = pnex_core::geo::GeoProvider),
        (status = 400, description = "`field-invalid`: `errors.fields` maps the field to a token", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`geo-provider-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-provider-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
    Json(input): Json<GeoProviderInput>,
) -> Result<Response> {
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    match providers::update(&ctx.db, &ring, org.org.id, author(&org), id, &input).await {
        Ok(row) => one(&ctx, org.org.id, &row, StatusCode::OK).await,
        Err(e) => provider_error(e),
    }
}

/// `DELETE /api/v1/geo/providers/{id}` — owner/admin.
#[utoipa::path(
    delete,
    path = "/api/v1/geo/providers/{id}",
    tag = "geo",
    operation_id = "geo_providers_delete",
    summary = "Delete a geo provider",
    description = "Deletes the provider (and its default assignments). Owner or admin only.",
    params(("id" = String, Path, format = "uuid", description = "Geo provider id")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, description = "`geo-provider-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn delete(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match providers::delete(&ctx.db, org.org.id, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => provider_error(e),
    }
}

/// `POST /api/v1/geo/providers/{id}/test` — owner/admin (L23, L28).
#[utoipa::path(
    post,
    path = "/api/v1/geo/providers/{id}/test",
    tag = "geo",
    operation_id = "geo_providers_test",
    summary = "Test a geo provider",
    description = "Sends one probe request to the provider from the server and returns its latency. No data is stored. Owner or admin only.",
    params(("id" = String, Path, format = "uuid", description = "Geo provider id")),
    responses(
        (status = 200, body = GeoTestResult),
        (status = 404, description = "`geo-provider-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-not-configured`: no default provider for this capability (args.capability)", body = crate::openapi::ErrorDetail),
        (status = 429, description = "`geo-rate-limited`: provider rate limit reached; `Retry-After` header and args.retry_after_s", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`geo-provider-failed`: the provider failed or answered an error", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn test(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let row = match providers::find(&ctx.db, org.org.id, id).await {
        Ok(row) => row,
        Err(e) => return provider_error(e),
    };
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    let deps = Deps {
        db: &ctx.db,
        config: &ctx.config,
        ring: &ring,
    };
    match proxy::test(&deps, &row).await {
        Ok(ms) => format::json(GeoTestResult {
            ok: true,
            latency_ms: ms,
        }),
        Err(e) => proxy_error(e),
    }
}

/// Answer of a successful provider test.
#[derive(serde::Serialize, utoipa::ToSchema)]
struct GeoTestResult {
    ok: bool,
    latency_ms: u64,
}

/// `GET /api/v1/geo/basemaps` — every member; style URLs carry the
/// basemap's browser key.
#[utoipa::path(
    get,
    path = "/api/v1/geo/basemaps",
    tag = "geo",
    operation_id = "geo_basemaps_list",
    summary = "List the basemaps the map can open on",
    description = "MapLibre style URLs of the org basemap providers, paginated (`limit`/`offset`); a basemap key is a browser key already embedded in `style_url`. Any member.",
    params(PageQuery),
    responses((status = 200, body = pnex_core::Paginated<pnex_core::geo::Basemap>)),
    security(("bearer" = [], "org" = []))
)]
async fn basemaps(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    match providers::basemaps(&ctx.db, &ring, org.org.id).await {
        Ok(maps) => pagination::paged("/api/v1/geo/basemaps", &[], q.page(), maps),
        Err(e) => crate::controllers::secrets::store_error(e),
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct GeocodeQuery {
    /// Free-text address or place (1–500 characters).
    q: String,
    /// Maximum hits (default 5, clamped to 1–20).
    #[serde(default = "default_limit")]
    limit: u32,
}

fn default_limit() -> u32 {
    5
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ReverseQuery {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct RouteQuery {
    /// `lat,lon` pairs separated by `;`, 2 to 25 points.
    points: String,
    #[serde(default)]
    #[param(value_type = Option<RouteProfile>)]
    profile: RouteProfile,
}

/// Parses `lat,lon;lat,lon…`; `None` on any malformed pair.
fn parse_points(raw: &str) -> Option<Vec<(f64, f64)>> {
    raw.split(';')
        .map(|pair| {
            let (lat, lon) = pair.split_once(',')?;
            Some((lat.trim().parse().ok()?, lon.trim().parse().ok()?))
        })
        .collect()
}

/// Hits of a geocoding call (computed result, not a stored collection).
#[derive(serde::Serialize, utoipa::ToSchema)]
struct GeocodeHits {
    results: Vec<pnex_core::geo::GeocodeResult>,
}

fn proxied<T: serde::Serialize>(r: std::result::Result<T, ProxyError>) -> Result<Response> {
    match r {
        Ok(v) => format::json(v),
        Err(e) => proxy_error(e),
    }
}

fn proxied_hits(
    r: std::result::Result<Vec<pnex_core::geo::GeocodeResult>, ProxyError>,
) -> Result<Response> {
    proxied(r.map(|results| GeocodeHits { results }))
}

/// `GET /api/v1/geo/geocode?q=&limit=` — every member.
#[utoipa::path(
    get,
    path = "/api/v1/geo/geocode",
    tag = "geo",
    operation_id = "geo_geocode",
    summary = "Geocode an address",
    description = "Forward geocoding through the org default geocoding provider (server-side proxy, cached and rate limited). Returns normalized hits in `results`. Any member.",
    params(GeocodeQuery),
    responses(
        (status = 200, body = GeocodeHits),
        (status = 400, description = "`field-invalid`: empty or too long `q`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-not-configured`: no default provider for this capability (args.capability)", body = crate::openapi::ErrorDetail),
        (status = 429, description = "`geo-rate-limited`: provider rate limit reached; `Retry-After` header and args.retry_after_s", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`geo-provider-failed`: the provider failed or answered an error", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn geocode(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Query(q): Query<GeocodeQuery>,
) -> Result<Response> {
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    let d = Deps {
        db: &ctx.db,
        config: &ctx.config,
        ring: &ring,
    };
    proxied_hits(proxy::geocode(&d, org.org.id, &q.q, q.limit.clamp(1, 20)).await)
}

/// `GET /api/v1/geo/reverse?lat=&lon=` — every member.
#[utoipa::path(
    get,
    path = "/api/v1/geo/reverse",
    tag = "geo",
    operation_id = "geo_reverse",
    summary = "Reverse geocode a point",
    description = "Address of a WGS84 point through the org default reverse-geocoding provider (server-side proxy). Empty `results` means no address. Any member.",
    params(ReverseQuery),
    responses(
        (status = 200, body = GeocodeHits),
        (status = 400, description = "`field-invalid`: coordinates out of range", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-not-configured`: no default provider for this capability (args.capability)", body = crate::openapi::ErrorDetail),
        (status = 429, description = "`geo-rate-limited`: provider rate limit reached; `Retry-After` header and args.retry_after_s", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`geo-provider-failed`: the provider failed or answered an error", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn reverse(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Query(q): Query<ReverseQuery>,
) -> Result<Response> {
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    let d = Deps {
        db: &ctx.db,
        config: &ctx.config,
        ring: &ring,
    };
    proxied_hits(proxy::reverse(&d, org.org.id, q.lat, q.lon).await)
}

/// `GET /api/v1/geo/route?points=lat,lon;lat,lon&profile=` — every member
/// (read-only computation).
#[utoipa::path(
    get,
    path = "/api/v1/geo/route",
    tag = "geo",
    operation_id = "geo_route",
    summary = "Compute a route",
    description = "Route through 2 to 25 points (`points=lat,lon;lat,lon…`) with the org default routing provider (server-side proxy). Read-only computation, nothing stored. Any member.",
    params(RouteQuery),
    responses(
        (status = 200, body = pnex_core::geo::Route),
        (status = 400, description = "`field-invalid`: malformed or out-of-range `points`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-not-configured`: no default provider for this capability (args.capability)", body = crate::openapi::ErrorDetail),
        (status = 429, description = "`geo-rate-limited`: provider rate limit reached; `Retry-After` header and args.retry_after_s", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`geo-provider-failed`: the provider failed or answered an error", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn route(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Query(q): Query<RouteQuery>,
) -> Result<Response> {
    let Some(points) = parse_points(&q.points) else {
        return Ok(super::field_error("points", err_codes::FIELD_INVALID));
    };
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    let d = Deps {
        db: &ctx.db,
        config: &ctx.config,
        ring: &ring,
    };
    proxied(proxy::route(&d, org.org.id, &points, q.profile).await)
}

#[cfg(test)]
mod tests {
    use super::parse_points;

    #[test]
    fn route_points_parse_pairs_and_reject_garbage() {
        assert_eq!(
            parse_points("45.75,4.83; 45.76,4.86"),
            Some(vec![(45.75, 4.83), (45.76, 4.86)])
        );
        assert_eq!(parse_points("45.75"), None);
        assert_eq!(parse_points("a,b;1,2"), None);
    }
}

fn layer_error(e: LayerError) -> Result<Response> {
    match e {
        LayerError::Invalid { field, token } => Ok(super::field_error(field, &token)),
        LayerError::NotFound => Err(custom(
            StatusCode::NOT_FOUND,
            err_codes::GEO_LAYER_NOT_FOUND,
            "Geo layer not found.",
            None,
        )),
        LayerError::NameTaken => Err(custom(
            StatusCode::CONFLICT,
            err_codes::GEO_LAYER_NAME_TAKEN,
            "A geo layer with this name already exists.",
            None,
        )),
        LayerError::Db(e) => Err(crate::controllers::db_error(e)),
    }
}

/// `GET /api/v1/geo/layers` — every member.
#[utoipa::path(
    get,
    path = "/api/v1/geo/layers",
    tag = "geo",
    operation_id = "geo_layers_list",
    summary = "List the geographic layers of the organisation",
    description = "Every vector layer of the org with its generation (part of the tile URL), zoom range, MapLibre style and extent. Paginated (`limit`/`offset`). Any member.",
    params(PageQuery),
    responses((status = 200, body = pnex_core::Paginated<pnex_core::geo::GeoLayer>)),
    security(("bearer" = [], "org" = []))
)]
async fn layers_list(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    match layers::list(&ctx.db, org.org.id).await {
        Ok(rows) => pagination::paged("/api/v1/geo/layers", &[], q.page(), rows),
        Err(e) => layer_error(e),
    }
}

/// `POST /api/v1/geo/layers` — owner/admin.
#[utoipa::path(
    post,
    path = "/api/v1/geo/layers",
    tag = "geo",
    operation_id = "geo_layers_create",
    summary = "Create a geographic layer from GeoJSON",
    description = "Creates a vector layer and its whole content from a GeoJSON FeatureCollection in WGS 84, all features of one geometry family (points, lines or polygons). Geometries are made valid server-side. Owner or admin only.",
    request_body = pnex_core::geo::GeoLayerInput,
    responses(
        (status = 201, body = pnex_core::geo::GeoLayer),
        (status = 400, description = "`field-invalid`: `errors.fields` maps the field to a token (`features`: `invalid`, `empty`, `mixed_geometry`)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-layer-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn layers_create(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Json(input): Json<GeoLayerInput>,
) -> Result<Response> {
    match layers::create(&ctx.db, org.org.id, &input).await {
        Ok(layer) => Ok((StatusCode::CREATED, format::json(layer)).into_response()),
        Err(e) => layer_error(e),
    }
}

/// `DELETE /api/v1/geo/layers/{id}` — owner/admin.
#[utoipa::path(
    delete,
    path = "/api/v1/geo/layers/{id}",
    tag = "geo",
    operation_id = "geo_layers_delete",
    summary = "Delete a geographic layer",
    description = "Deletes the layer and all its features. Owner or admin only.",
    params(("id" = String, Path, format = "uuid", description = "Geo layer id")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, description = "`geo-layer-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn layers_delete(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match layers::delete(&ctx.db, org.org.id, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => layer_error(e),
    }
}

/// `GET /api/v1/geo/layers/{id}/tiles/{generation}/{z}/{x}/{y}` — every
/// member (L6). The generation in the path makes the URL immutable.
#[utoipa::path(
    get,
    path = "/api/v1/geo/layers/{id}/tiles/{generation}/{z}/{x}/{y}",
    tag = "geo",
    operation_id = "geo_layers_tile",
    summary = "One vector tile of a geographic layer",
    description = "Mapbox Vector Tile (source layer `features`, feature attributes = properties) of the XYZ tile. Cached as immutable when `generation` is the current one. Any member.",
    params(
        ("id" = String, Path, format = "uuid", description = "Geo layer id"),
        ("generation" = i64, Path, description = "Layer generation the map was given"),
        ("z" = u8, Path, description = "Zoom"),
        ("x" = u32, Path, description = "Tile column"),
        ("y" = u32, Path, description = "Tile row")
    ),
    responses(
        (status = 200, content_type = "application/vnd.mapbox-vector-tile", body = Vec<u8>),
        (status = 400, description = "`field-invalid`: the tile does not exist (`z`: `invalid`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`geo-layer-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn layers_tile(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Path((id, generation, z, x, y)): Path<(Uuid, i64, u8, u32, u32)>,
) -> Result<Response> {
    if !pnex_core::geo::tile_in_range(z, x, y) {
        return Ok(super::field_error("z", err_codes::FIELD_INVALID));
    }
    let layer = match layers::get(&ctx.db, org.org.id, id).await {
        Ok(layer) => layer,
        Err(e) => return layer_error(e),
    };
    let bytes = match layers::tile(&ctx.db, org.org.id, &layer, z, x, y).await {
        Ok(bytes) => bytes,
        Err(e) => return layer_error(e),
    };
    // An old generation is still answered (current content), never cached.
    let cache = if generation == layer.generation {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-cache"
    };
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/vnd.mapbox-vector-tile",
            ),
            (axum::http::header::CACHE_CONTROL, cache),
        ],
        bytes,
    )
        .into_response())
}

/// `bytes=first-last`, the only form a PMTiles reader sends.
fn byte_range(headers: &axum::http::HeaderMap) -> Option<(u64, u64)> {
    let (first, last) = headers
        .get(axum::http::header::RANGE)?
        .to_str()
        .ok()?
        .strip_prefix("bytes=")?
        .split_once('-')?;
    Some((first.parse().ok()?, last.parse().ok()?))
}

#[utoipa::path(
    get,
    path = "/api/v1/geo/terrain.pmtiles",
    tag = "geo",
    operation_id = "geo_terrain_read",
    summary = "Bytes of the relief archive of the 3D globe",
    description = "The `Range` asked from the PMTiles archive of the organization's default `terrain` provider, read with its credential, which never leaves the server. `Range: bytes=first-last` is required, 8 MiB at most. Any member.",
    params(("Range" = String, Header, description = "`bytes=first-last`")),
    responses(
        (status = 206, content_type = "application/octet-stream", body = Vec<u8>),
        (status = 400, description = "`field-invalid`: `range` missing, open-ended or too large", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`geo-not-configured`: no default relief archive", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`geo-provider-failed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn terrain(
    org: OrgContext,
    State(ctx): State<AppContext>,
    headers: axum::http::HeaderMap,
) -> Result<Response> {
    let Some((first, last)) = byte_range(&headers) else {
        return Ok(super::field_error("range", err_codes::FIELD_INVALID));
    };
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    let deps = Deps {
        db: &ctx.db,
        config: &ctx.config,
        ring: &ring,
    };
    let part = match proxy::terrain(&deps, org.org.id, first, last).await {
        Ok(part) => part,
        Err(e) => return proxy_error(e),
    };
    use axum::http::header;
    let mut resp = (StatusCode::PARTIAL_CONTENT, part.bytes).into_response();
    let sent = [
        (
            header::CONTENT_TYPE,
            Some("application/octet-stream".into()),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, Some("nosniff".into())),
        (header::CACHE_CONTROL, Some("private, max-age=86400".into())),
        // The same address serves every org.
        (header::VARY, Some("X-Org-Id, Authorization".into())),
        (header::CONTENT_RANGE, part.content_range),
        (header::ETAG, part.etag),
    ];
    for (name, value) in sent {
        if let Some(Ok(v)) = value.map(|v: String| v.parse()) {
            resp.headers_mut().insert(name, v);
        }
    }
    Ok(resp)
}
