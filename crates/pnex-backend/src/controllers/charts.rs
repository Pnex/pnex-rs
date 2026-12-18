//! Charts as code (viz.md §3.7, D1179–D1185): the org's own, saved in versions,
//! and those of its packs, read only. Org from the principal (R1), permissions
//! applied by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json};
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::chart::{Chart, ChartRead, ChartVersion, CreateChart, UpdateChart};
use pnex_core::err_codes;
use pnex_core::named_query::{NamedRequestResult, NamedRequestTest};
use pnex_core::provenance::Provenance;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, LabeledPageQuery, PageParams};
use crate::services::charts::{self, ChartError};
use crate::services::mcp::FromMcp;

/// What a chart needs to write its own call on a connector (D1167). A model never
/// does it, whatever the rights of the person it works for.
const WRITE_CALLS: &str = "named-requests:write";

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/charts")
        .add("", get(list).post(create))
        .add("/{chart}", get(one).patch(update).delete(remove))
        .add("/{chart}/query", post(query))
        .add("/{chart}/versions", get(versions))
        .add("/{chart}/versions/{version_number}", get(version))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list, create, one, update, remove, query, versions, version))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn not_found() -> Error {
    super::coded_error(
        StatusCode::NOT_FOUND,
        err_codes::CHART_NOT_FOUND,
        "Chart not found.",
        None,
    )
}

fn chart_error(e: ChartError) -> Result<Response> {
    Err(match e {
        ChartError::Invalid(v) => return Ok(super::violations_error(err_codes::CHART_INVALID, v)),
        ChartError::NotFound => not_found(),
        ChartError::KeyTaken => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::CHART_KEY_TAKEN,
            "A chart of the org already has this key.",
            None,
        ),
        ChartError::VersionConflict { expected, current } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::CHART_VERSION_CONFLICT,
            "The chart changed since it was read; reload it.",
            Some(serde_json::json!({
                "expected": expected.to_string(),
                "current": current.to_string(),
            })),
        ),
        ChartError::ConnectorQuery => crate::auth::access_denied(WRITE_CALLS),
        ChartError::Db(e) => {
            tracing::error!(error = %e, "chart database error");
            Error::InternalServerError
        }
    })
}

/// A chart of the org: a pack's has no version of its own.
fn org_chart(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| not_found())
}

/// `GET /api/v1/charts`
#[utoipa::path(
    get,
    path = "/api/v1/charts",
    tag = "charts",
    operation_id = "charts_list",
    summary = "List the charts",
    description = "The charts the org saved and those of its installed packs, by name, each with its YAML document (viz.md D1179). A pack's chart has `pack` and no version: it is read only and follows its pack. Requires `viz:read`. Paginated (`limit`/`offset`), filtered by `search` (name) and `label` (the charts of the org only).",
    params(LabeledPageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<Chart>),
        (status = 400, description = "Invalid `label` filter", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<LabeledPageQuery>,
) -> Result<Response> {
    let page = q.page();
    let filters = q.filters();
    let term = pnex_core::fold::fold(q.search.as_deref().unwrap_or_default().trim());
    // The name of a pack's chart is in no table: the search runs below.
    let labels = LabeledPageQuery { search: None, ..q };
    let kind = pnex_core::resources::KIND_CHART;
    let only = match labels.uuids(&ctx.db, org.org.id, kind).await {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    let mut all = match charts::list(&ctx.db, org.org.id).await {
        Ok(all) => all,
        Err(e) => return chart_error(e),
    };
    all.retain(|c| {
        let labelled = only
            .as_ref()
            .is_none_or(|ids| Uuid::parse_str(&c.id).is_ok_and(|id| ids.contains(&id)));
        labelled
            && std::iter::once(&c.name)
                .chain(c.names.values())
                .any(|n| pnex_core::fold::fold(n).contains(&term))
    });
    let count = all.len() as i64;
    let rows: Vec<Chart> = all
        .into_iter()
        .skip(page.offset.max(0) as usize)
        .take(page.limit.max(0) as usize)
        .collect();
    format::json(pagination::envelope(
        "/api/v1/charts",
        &filters,
        page,
        count,
        rows,
    ))
}

/// `POST /api/v1/charts`
#[utoipa::path(
    post,
    path = "/api/v1/charts",
    tag = "charts",
    operation_id = "charts_create",
    summary = "Create a chart",
    description = "Saves version 1 of a chart from its YAML manifest (`apiVersion: pnex.io/v1`, `kind: Chart`, `metadata.name`, `spec`). `spec` says the rows to read (`data`) and one renderer, `echarts` or `perspective`. A document never carries rows, a URL nor an image. Requires `viz:write`, and `named-requests:write` when the document writes its own query on a connector. A document sent through MCP never writes such a query: it names a saved request.",
    request_body = CreateChart,
    responses(
        (status = 201, body = Chart),
        (status = 400, description = "`chart-invalid` (`errors.violations`: `path`, `token`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`chart-key-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    mcp: Option<Extension<FromMcp>>,
    Json(input): Json<CreateChart>,
) -> Result<Response> {
    let by = Provenance::manual(org.auth.user.id);
    let calls = mcp.is_none() && org.can(WRITE_CALLS);
    match charts::create(&ctx.db, org.org.id, &by, &input.document, calls).await {
        Ok(c) => Ok((StatusCode::CREATED, Json(c)).into_response()),
        Err(e) => chart_error(e),
    }
}

/// `GET /api/v1/charts/{chart}`
#[utoipa::path(
    get,
    path = "/api/v1/charts/{chart}",
    tag = "charts",
    operation_id = "charts_get",
    summary = "Get a chart",
    description = "One chart with the document of its current version. Requires `viz:read`.",
    params(("chart" = String, Path, description = "Chart id: a UUID, the key of an org's chart, or `<pack>.<key>`")),
    responses(
        (status = 200, body = Chart),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`chart-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    match charts::get(&ctx.db, org.org.id, &id).await {
        Ok(c) => format::json(c),
        Err(e) => chart_error(e),
    }
}

/// `PATCH /api/v1/charts/{chart}`
#[utoipa::path(
    patch,
    path = "/api/v1/charts/{chart}",
    tag = "charts",
    operation_id = "charts_update",
    summary = "Save a new version of a chart",
    description = "Adds a version, on the one that was read (`expected_version_number`). Every dashboard that shows the chart follows it. `metadata.name`, the `key` of the chart, cannot change. A pack's chart cannot be changed. Requires `viz:write`, and `named-requests:write` when the document writes its own query on a connector. A document sent through MCP never writes such a query: it names a saved request.",
    params(("chart" = String, Path, format = "uuid", description = "Chart id (UUID)")),
    request_body = UpdateChart,
    responses(
        (status = 200, body = Chart),
        (status = 400, description = "`chart-invalid` (`errors.violations`: `path`, `token`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`chart-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`chart-version-conflict` (args `expected`, `current`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    mcp: Option<Extension<FromMcp>>,
    Json(input): Json<UpdateChart>,
) -> Result<Response> {
    let id = org_chart(&id)?;
    let by = Provenance::manual(org.auth.user.id);
    let calls = mcp.is_none() && org.can(WRITE_CALLS);
    let (expected, text) = (input.expected_version_number, &input.document);
    match charts::update(&ctx.db, org.org.id, &by, id, expected, text, calls).await {
        Ok(c) => format::json(c),
        Err(e) => chart_error(e),
    }
}

/// `DELETE /api/v1/charts/{chart}`
#[utoipa::path(
    delete,
    path = "/api/v1/charts/{chart}",
    tag = "charts",
    operation_id = "charts_delete",
    summary = "Delete a chart",
    description = "Removes a chart of the org and its versions. Requires `viz:delete`.",
    params(("chart" = String, Path, format = "uuid", description = "Chart id (UUID)")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`chart-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    match charts::delete(&ctx.db, org.org.id, org_chart(&id)?).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => chart_error(e),
    }
}

/// `GET /api/v1/charts/{chart}/versions`
#[utoipa::path(
    get,
    path = "/api/v1/charts/{chart}/versions",
    tag = "charts",
    operation_id = "charts_versions",
    summary = "List the versions of a chart",
    description = "Every version the org saved, the latest first. Requires `viz:read`. Paginated (`limit`/`offset`).",
    params(("chart" = String, Path, format = "uuid", description = "Chart id (UUID)"), pagination::PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<ChartVersion>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`chart-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<LabeledPageQuery>,
) -> Result<Response> {
    let id = org_chart(&id)?;
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    match charts::versions(&ctx.db, org.org.id, id, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            &format!("/api/v1/charts/{id}/versions"),
            &[],
            page,
            count,
            rows,
        )),
        Err(e) => chart_error(e),
    }
}

/// `GET /api/v1/charts/{chart}/versions/{version_number}`
#[utoipa::path(
    get,
    path = "/api/v1/charts/{chart}/versions/{version_number}",
    tag = "charts",
    operation_id = "charts_version_get",
    summary = "Get one version of a chart",
    description = "The document of one version, as it was written. Requires `viz:read`.",
    params(
        ("chart" = String, Path, format = "uuid", description = "Chart id (UUID)"),
        ("version_number" = i32, Path, description = "Version number")
    ),
    responses(
        (status = 200, body = ChartVersion),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`chart-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn version(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, number)): Path<(String, i32)>,
) -> Result<Response> {
    match charts::version(&ctx.db, org.org.id, org_chart(&id)?, number).await {
        Ok(v) => format::json(v),
        Err(e) => chart_error(e),
    }
}

/// `POST /api/v1/charts/{chart}/query`
#[utoipa::path(
    post,
    path = "/api/v1/charts/{chart}/query",
    tag = "charts",
    operation_id = "charts_query",
    summary = "Read the rows of a chart",
    description = "Runs the query of the chart under the rights and the markings of the caller, with the limits of a named request (500 rows, 1 MiB), and gives its rows (viz.md D1182). `filters` gives the value of each `$name` its parameters cite; an absent one leaves the default of the query. Requires `viz:read`, plus `analysis:run` for a query on the tables or `named-requests:run` for one on a connector.",
    params(("chart" = String, Path, description = "Chart id: a UUID, the key of an org's chart, or `<pack>.<key>`")),
    request_body = ChartRead,
    responses(
        (status = 200, body = NamedRequestResult),
        (status = 400, description = "`chart-invalid` (the query it names is gone or no longer reads), or `field-invalid` on `params.<name>`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`chart-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-connector-missing` (args `connector`)", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`named-request-page-too-large`, a `connector-*` refusal, or on the tables an `analysis-*` refusal or `marking-required`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn query(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<ChartRead>,
) -> Result<Response> {
    let (query, params) = match charts::query(&ctx.db, org.org.id, &id, &input.filters).await {
        Ok(found) => found,
        Err(e) => return chart_error(e),
    };
    // `play` asks `analysis:run` itself for a query on the tables.
    if !query.on_tables() && !org.can("named-requests:run") {
        return Err(crate::auth::access_denied("named-requests:run"));
    }
    let ask = NamedRequestTest {
        params,
        ..Default::default()
    };
    super::named_requests::play(&ctx, &org, &query, &format!("chart:{id}"), &ask).await
}
