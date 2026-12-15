//! Named requests (pipelines.md D1160–D1170, D1240): the org's own, saved in
//! versions, and those of its packs. Org from the principal (R1), permissions applied by
//! `OrgContext` (R2). Nothing here shows a connector's address nor its secret (R4).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::named_query::{
    NamedQuery, NamedRequestCopy, NamedRequestFolder, NamedRequestTest, NamedRequestUpdate,
    QueryKind, QueryMode,
};
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, PageParams};
use crate::services::named_requests::run::{self, Ask, RunError};
use crate::services::named_requests::tables::{self, Reader};
use crate::services::named_requests::{self, RequestError};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/named-requests", get(list).post(create))
        .add("/named-requests/copy", post(copy))
        .add("/external-calls", get(calls))
        .add(
            "/named-requests/{request}",
            get(one).put(update).patch(set_folder).delete(remove),
        )
        .add("/named-requests/{request}/versions", get(versions))
        .add("/named-requests/{request}/test", post(test))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(
        list, one, create, copy, update, set_folder, remove, versions, test, calls
    ))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn request_error(e: RequestError) -> Result<Response> {
    Err(match e {
        RequestError::Invalid(wrong) => {
            let mut fields = serde_json::Map::new();
            for w in wrong {
                let (field, token) = w.split_once(' ').unwrap_or((&w, "invalid"));
                fields
                    .entry(field.to_string())
                    .or_insert_with(|| token.into());
            }
            return Ok(super::fields_error(StatusCode::BAD_REQUEST, fields));
        }
        RequestError::NotFound => super::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::NAMED_REQUEST_NOT_FOUND,
            "Query not found.",
            None,
        ),
        RequestError::NameTaken => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NAMED_REQUEST_NAME_TAKEN,
            "A request of the org already has this name.",
            None,
        ),
        RequestError::VersionConflict { current } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NAMED_REQUEST_VERSION_CONFLICT,
            "The request changed since it was read; reload it.",
            Some(serde_json::json!({ "current": current })),
        ),
        RequestError::InUse { name } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NAMED_REQUEST_IN_USE,
            "A deployed flow or a pipeline plays this request.",
            Some(serde_json::json!({ "name": name })),
        ),
        RequestError::Db(e) => {
            tracing::error!(error = %e, "named request database error");
            Error::InternalServerError
        }
    })
}

fn run_error(e: RunError) -> Result<Response> {
    let unprocessable = StatusCode::UNPROCESSABLE_ENTITY;
    Err(match e {
        RunError::Param(name, token) => {
            let field = match name.as_str() {
                "after" => name,
                _ => format!("params.{name}"),
            };
            return Ok(super::field_error(&field, &token));
        }
        RunError::ConnectorMissing(name) => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NAMED_REQUEST_CONNECTOR_MISSING,
            "The org has no connector of this name for this request.",
            Some(serde_json::json!({ "connector": name })),
        ),
        RunError::PageTooLarge => super::coded_error(
            unprocessable,
            err_codes::NAMED_REQUEST_PAGE_TOO_LARGE,
            "One page is past the limits of a request; ask for smaller pages.",
            Some(serde_json::json!({ "rows": run::ROWS_MAX, "bytes": run::BYTES_MAX })),
        ),
        RunError::Refused { code, args } => super::coded_error(
            unprocessable,
            code,
            "The request was refused or got no answer.",
            args,
        ),
    })
}

fn org_request(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).or_else(|_| {
        Err(super::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::NAMED_REQUEST_NOT_FOUND,
            "Query not found.",
            None,
        ))
    })
}

/// `GET /api/v1/named-requests`
#[utoipa::path(
    get,
    path = "/api/v1/named-requests",
    tag = "named-requests",
    operation_id = "named_requests_list",
    summary = "List the named requests",
    description = "The requests the org saved and those of its installed packs, on a connector or on the tables of the org (no `connector`), by folder then name (pipelines.md D1160, D1233, D1240). A pack's request has `pack` and no `version`: it follows its pack. Requires `named-requests:run`. Paginated (`limit`/`offset`), filtered by `label` (D218, the requests of the org only) and `search`.",
    params(pagination::LabeledPageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::named_query::NamedRequestView>),
        (status = 400, description = "Invalid `label` filter", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<pagination::LabeledPageQuery>,
) -> Result<Response> {
    let page = q.page();
    let kind = pnex_core::resources::KIND_NAMED_REQUEST;
    let only = match q.uuids(&ctx.db, org.org.id, kind).await {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    let labelled = q.label.as_deref().is_some_and(|l| !l.trim().is_empty());
    let term = q
        .search
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    match named_requests::list(&ctx.db, org.org.id).await {
        Ok(mut all) => {
            all.retain(|r| match (&only, Uuid::parse_str(&r.id)) {
                (Some(only), Ok(id)) => only.contains(&id),
                // A pack's request carries no label of the org.
                (_, Err(_)) => !labelled && r.query.name.to_lowercase().contains(&term),
                (None, Ok(_)) => true,
            });
            let count = all.len() as i64;
            let rows: Vec<_> = all
                .into_iter()
                .skip(page.offset.max(0) as usize)
                .take(page.limit.max(0) as usize)
                .collect();
            format::json(pagination::envelope(
                "/api/v1/named-requests",
                &q.filters(),
                page,
                count,
                rows,
            ))
        }
        Err(e) => request_error(e),
    }
}

/// `POST /api/v1/named-requests`
#[utoipa::path(
    post,
    path = "/api/v1/named-requests",
    tag = "named-requests",
    operation_id = "named_requests_create",
    summary = "Save a named request",
    description = "Saves version 1 of a request: on a connector of the org, a SQL text, an HTTP call or a GraphQL document; without `connector`, a read-only SELECT on the tables of the org, as in `POST /analysis/queries`. Parameters are typed and written `{{name}}`. A value is bound, encoded or typed where it goes, never pasted. Requires `named-requests:write`.",
    request_body = NamedQuery,
    responses(
        (status = 201, body = pnex_core::named_query::NamedRequestView),
        (status = 400, description = "`field-invalid` (`errors.fields`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(query): Json<NamedQuery>,
) -> Result<Response> {
    match named_requests::create(&ctx.db, org.org.id, org.auth.user.id, &query).await {
        Ok(q) => Ok((StatusCode::CREATED, Json(q)).into_response()),
        Err(e) => request_error(e),
    }
}

/// `POST /api/v1/named-requests/copy`
#[utoipa::path(
    post,
    path = "/api/v1/named-requests/copy",
    tag = "named-requests",
    operation_id = "named_requests_copy",
    summary = "Copy a pack's request into the org",
    description = "Makes a request of the org from one of an installed pack, to change it (D1169). The copy no longer follows the pack. Requires `named-requests:write`.",
    request_body = NamedRequestCopy,
    responses(
        (status = 201, body = pnex_core::named_query::NamedRequestView),
        (status = 400, description = "`field-invalid`: the org lacks the connector", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn copy(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<NamedRequestCopy>,
) -> Result<Response> {
    let (user, name) = (org.auth.user.id, input.name.as_deref());
    match named_requests::copy(&ctx.db, org.org.id, user, &input.id, name).await {
        Ok(q) => Ok((StatusCode::CREATED, Json(q)).into_response()),
        Err(e) => request_error(e),
    }
}

/// `GET /api/v1/named-requests/{request}`
#[utoipa::path(
    get,
    path = "/api/v1/named-requests/{request}",
    tag = "named-requests",
    operation_id = "named_requests_get",
    summary = "Get a named request",
    description = "One request with its latest version. Requires `named-requests:run`.",
    params(("request" = String, Path, description = "Request id: a UUID, or `<pack>.<key>`")),
    responses(
        (status = 200, body = pnex_core::named_query::NamedRequestView),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    match named_requests::get(&ctx.db, org.org.id, &id).await {
        Ok(q) => format::json(q),
        Err(e) => request_error(e),
    }
}

/// `PUT /api/v1/named-requests/{request}`
#[utoipa::path(
    put,
    path = "/api/v1/named-requests/{request}",
    tag = "named-requests",
    operation_id = "named_requests_update",
    summary = "Save a new version of a named request",
    description = "Adds a version, on the one that was read (`expected_version`). A deployed flow keeps the version it pinned. A pack's request is not the org's to change: copy it. Requires `named-requests:write`.",
    params(("request" = String, Path, format = "uuid", description = "Request id (UUID)")),
    request_body = NamedRequestUpdate,
    responses(
        (status = 200, body = pnex_core::named_query::NamedRequestView),
        (status = 400, description = "`field-invalid` (`errors.fields`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-name-taken` or `named-request-version-conflict` (args `current`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<NamedRequestUpdate>,
) -> Result<Response> {
    let id = org_request(&id)?;
    let (user, expected) = (org.auth.user.id, input.expected_version);
    match named_requests::update(&ctx.db, org.org.id, user, id, expected, &input.definition).await {
        Ok(q) => format::json(q),
        Err(e) => request_error(e),
    }
}

/// `PATCH /api/v1/named-requests/{request}`
#[utoipa::path(
    patch,
    path = "/api/v1/named-requests/{request}",
    tag = "named-requests",
    operation_id = "named_requests_set_folder",
    summary = "Move a named request to a folder",
    description = "Changes where the lists show the request, `GitLab/v4/CI`, without a new version: no flow changes (D1233). An empty folder is the root. Requires `named-requests:write`.",
    params(("request" = String, Path, format = "uuid", description = "Request id (UUID)")),
    request_body = NamedRequestFolder,
    responses(
        (status = 200, body = pnex_core::named_query::NamedRequestView),
        (status = 400, description = "`field-invalid` on `folder`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn set_folder(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<NamedRequestFolder>,
) -> Result<Response> {
    match named_requests::set_folder(&ctx.db, org.org.id, org_request(&id)?, &input.folder).await {
        Ok(q) => format::json(q),
        Err(e) => request_error(e),
    }
}

/// `DELETE /api/v1/named-requests/{request}`
#[utoipa::path(
    delete,
    path = "/api/v1/named-requests/{request}",
    tag = "named-requests",
    operation_id = "named_requests_delete",
    summary = "Delete a named request",
    description = "Removes a request of the org and its versions. Refused while a deployed flow plays it. Requires `named-requests:delete`.",
    params(("request" = String, Path, format = "uuid", description = "Request id (UUID)")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-in-use` (args `flow`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    match named_requests::delete(&ctx.db, org.org.id, org_request(&id)?).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => request_error(e),
    }
}

/// `GET /api/v1/named-requests/{request}/versions`
#[utoipa::path(
    get,
    path = "/api/v1/named-requests/{request}/versions",
    tag = "named-requests",
    operation_id = "named_requests_versions",
    summary = "List the versions of a named request",
    description = "Every version the org saved, the latest first. Requires `named-requests:run`. Paginated (`limit`/`offset`).",
    params(("request" = String, Path, format = "uuid", description = "Request id (UUID)"), pagination::PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::named_query::NamedRequestVersion>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<pagination::PageQuery>,
) -> Result<Response> {
    let id = org_request(&id)?;
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    match named_requests::versions(&ctx.db, org.org.id, id, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            &format!("/api/v1/named-requests/{id}/versions"),
            &[],
            page,
            count,
            rows,
        )),
        Err(e) => request_error(e),
    }
}

/// `POST /api/v1/named-requests/{request}/test`
#[utoipa::path(
    post,
    path = "/api/v1/named-requests/{request}/test",
    tag = "named-requests",
    operation_id = "named_requests_test",
    summary = "Try a named request",
    description = "Runs a saved request as a flow would, with the same limits (500 rows, 1 MiB), and gives its rows, status and duration (D1166). `truncated` says rows are left; send `next` back as `after`, with the same values, to go on. A SQL write runs in a transaction that is undone. An `http` or `graphql` write leaves for good and needs `confirm`. A request on the tables never has a `next`: past the limits it is refused with `analysis-result-too-large`. Requires `named-requests:run`, `named-requests:write` for a write, `analysis:run` on the tables.",
    params(("request" = String, Path, description = "Request id: a UUID, or `<pack>.<key>`")),
    request_body = NamedRequestTest,
    responses(
        (status = 200, body = pnex_core::named_query::NamedRequestResult),
        (status = 400, description = "`field-invalid` on `params.<name>`, `after` or `confirm`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-connector-missing` (args `connector`)", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`named-request-page-too-large`, a `connector-*` refusal, or on the tables an `analysis-*` refusal or `marking-required`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn test(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<NamedRequestTest>,
) -> Result<Response> {
    let query = match named_requests::at_version(&ctx.db, org.org.id, &id, input.version).await {
        Ok(q) => q,
        Err(e) => return request_error(e),
    };
    if query.mode == QueryMode::Write && !org.can("named-requests:write") {
        return Err(crate::auth::access_denied("named-requests:write"));
    }
    if query.mode == QueryMode::Write && query.kind != QueryKind::Sql && !input.confirm {
        return Ok(super::field_error("confirm", err_codes::FIELD_REQUIRED));
    }
    if query.on_tables() {
        if !org.can("analysis:run") {
            return Err(crate::auth::access_denied("analysis:run"));
        }
        let store = crate::services::datasets::store_of(&ctx.config).ok();
        let hide = super::ontology::redaction(&ctx, &org)
            .await
            .map_err(|_| Error::InternalServerError)?;
        let reader = Reader {
            org_id: org.org.id,
            user: org.auth.user.id,
            hide,
            origin: "ui",
        };
        let after = input.after.as_deref();
        let out = tables::run(
            &ctx.db,
            store.as_ref(),
            reader,
            &query,
            &input.params,
            after,
        )
        .await;
        return match out {
            Ok(out) => format::json(out),
            Err(e) => run_error(e),
        };
    }
    let ring = match crate::controllers::secrets::keyring(&ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    let source = format!("user:{}", org.auth.user.id);
    let ask = Ask {
        source: &source,
        version: input.version,
        to: run::To::Connector,
        params: &input.params,
        after: input.after.as_deref(),
        undo: true,
    };
    match run::run(&ctx.db, &ring, org.org.id, &query, ask).await {
        Ok(out) => format::json(out),
        Err(e) => run_error(e),
    }
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct CallsQuery {
    /// Only the calls that write, or only those that read.
    writes: Option<bool>,
    /// Name of a connector, or host.
    system: Option<String>,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

/// `GET /api/v1/external-calls`
#[utoipa::path(
    get,
    path = "/api/v1/external-calls",
    tag = "named-requests",
    operation_id = "external_calls_list",
    summary = "List the calls to outside systems",
    description = "One line per call that left the org for an outside system, from a flow, a pipeline, a test or a write-back, the latest first, for 90 days (pipelines.md D1238). It never holds a value, a row nor an address. Requires `external-calls:read`. Paginated (`limit`/`offset`).",
    params(CallsQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::external_calls::ExternalCall>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn calls(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<CallsQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let system = q.system.as_deref().filter(|s| !s.is_empty());
    let (count, rows) = crate::services::external_calls::list(
        &ctx.db,
        org.org.id,
        q.writes,
        system,
        page.limit,
        page.offset,
    )
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "outside calls not listed");
        Error::InternalServerError
    })?;
    let writes = q.writes.map(|w| w.to_string());
    let kept: Vec<(String, String)> = [("writes", writes.as_deref()), ("system", system)]
        .into_iter()
        .filter_map(|(k, v)| Some((k.to_string(), v?.to_string())))
        .collect();
    format::json(pagination::envelope(
        "/api/v1/external-calls",
        &kept,
        page,
        count,
        rows,
    ))
}
