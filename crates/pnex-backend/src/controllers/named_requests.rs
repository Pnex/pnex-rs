//! Named requests (connectors.md D1160–D1170, pipelines.md D1240): the org's own, saved in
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
    ApiServiceAdd, NamedQuery, NamedRequestCollectionInput, NamedRequestCopy, NamedRequestFolder,
    NamedRequestTest, NamedRequestUpdate, QueryKind, QueryMode,
};
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, PageParams};
use crate::services::named_requests::catalogue::{self, AddError};
use crate::services::named_requests::collections::{self, CollectionError};
use crate::services::named_requests::run::{self, Ask, RunError};
use crate::services::named_requests::tables::{self, Reader};
use crate::services::named_requests::{self, RequestError};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/named-requests", get(list).post(create))
        .add("/named-requests/copy", post(copy))
        .add(
            "/named-request-collections",
            get(collections_list).post(collections_create),
        )
        .add(
            "/named-request-collections/{collection}",
            axum::routing::patch(collections_update).delete(collections_remove),
        )
        .add("/api-services", get(services_list))
        .add(
            "/api-services/{service}",
            post(services_add).delete(services_remove),
        )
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
        list,
        one,
        create,
        copy,
        update,
        set_folder,
        remove,
        versions,
        test,
        calls,
        collections_list,
        collections_create,
        collections_update,
        collections_remove,
        services_list,
        services_add,
        services_remove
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
    Uuid::parse_str(id).map_err(|_| {
        super::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::NAMED_REQUEST_NOT_FOUND,
            "Query not found.",
            None,
        )
    })
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ListQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
    /// Label filter `name` / `name:value` (D218), several comma-separated terms all required.
    label: Option<String>,
    /// Words that must all be in the name, folder, connector, path or description, accents
    /// and case aside.
    search: Option<String>,
    /// Id of a collection: a UUID, or the key of a pack (D1290).
    collection: Option<String>,
}

/// `GET /api/v1/named-requests`
#[utoipa::path(
    get,
    path = "/api/v1/named-requests",
    tag = "named-requests",
    operation_id = "named_requests_list",
    summary = "List the named requests",
    description = "The requests the org saved and those of its installed packs, on a connector or on the tables of the org (no `connector`), by folder then name (connectors.md D1160, D1233, pipelines.md D1240). A pack's request has `pack` and no `version`: it follows its pack. `flows` counts the flows whose latest version plays it. Requires `named-requests:run`. Paginated (`limit`/`offset`), filtered by `collection` (D1290), `label` (D218, the requests of the org only) and `search`.",
    params(ListQuery),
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
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let labels = pagination::LabeledPageQuery {
        limit: q.limit.clone(),
        offset: q.offset.clone(),
        label: q.label.clone(),
        search: None,
    };
    let page = labels.page();
    let kind = pnex_core::resources::KIND_NAMED_REQUEST;
    let only = match labels.uuids(&ctx.db, org.org.id, kind).await {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    let term = q.search.as_deref().unwrap_or_default();
    let collection = q.collection.as_deref().filter(|c| !c.is_empty());
    match named_requests::list(&ctx.db, org.org.id).await {
        Ok(mut all) => {
            all.retain(|r| {
                let labelled = match (&only, Uuid::parse_str(&r.id)) {
                    (Some(only), Ok(id)) => only.contains(&id),
                    // A pack's request carries no label of the org.
                    (Some(_), Err(_)) => false,
                    (None, _) => true,
                };
                labelled && collection.is_none_or(|c| r.query.collection == c) && r.matches(term)
            });
            let count = all.len() as i64;
            let rows: Vec<_> = all
                .into_iter()
                .skip(page.offset.max(0) as usize)
                .take(page.limit.max(0) as usize)
                .collect();
            let mut kept = labels.filters();
            for (k, v) in [("search", q.search.as_deref()), ("collection", collection)] {
                if let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) {
                    kept.push((k.to_string(), v.to_string()));
                }
            }
            format::json(pagination::envelope(
                "/api/v1/named-requests",
                &kept,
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
    let into = input.collection.as_deref();
    match named_requests::copy(&ctx.db, org.org.id, user, &input.id, name, into).await {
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
    Query(q): Query<pagination::LabeledPageQuery>,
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
    let mut query = match named_requests::at_version(&ctx.db, org.org.id, &id, input.version).await
    {
        Ok(q) => q,
        Err(e) => return request_error(e),
    };
    // Another instance of the same system (D1291); never a question on the Tables.
    if let Some(c) = input.connector.clone() {
        if query.on_tables() || c.trim().is_empty() {
            return Ok(super::field_error("connector", err_codes::FIELD_INVALID));
        }
        query.connector = c;
    }
    if query.mode == QueryMode::Write && !org.can("named-requests:write") {
        return Err(crate::auth::access_denied("named-requests:write"));
    }
    if query.mode == QueryMode::Write && query.kind != QueryKind::Sql && !input.confirm {
        return Ok(super::field_error("confirm", err_codes::FIELD_REQUIRED));
    }
    play(&ctx, &org, &query, &id, &input).await
}

/// Runs `query` as the person who asks, for the test of a request or a chart.
pub(super) async fn play(
    ctx: &AppContext,
    org: &OrgContext,
    query: &NamedQuery,
    id: &str,
    input: &NamedRequestTest,
) -> Result<Response> {
    if query.on_tables() {
        if !org.can("analysis:run") {
            return Err(crate::auth::access_denied("analysis:run"));
        }
        let store = crate::services::datasets::store_of(&ctx.config).ok();
        let hide = super::ontology::redaction(ctx, org)
            .await
            .map_err(|_| Error::InternalServerError)?;
        let reader = Reader {
            org_id: org.org.id,
            user: org.auth.user.id,
            hide,
            origin: "ui",
        };
        let after = input.after.as_deref();
        let out = tables::run(&ctx.db, store.as_ref(), reader, query, &input.params, after).await;
        return match out {
            Ok(out) => format::json(out),
            Err(e) => run_error(e),
        };
    }
    let ring = match crate::controllers::secrets::keyring(ctx) {
        Ok(ring) => ring,
        Err(e) => return crate::controllers::secrets::store_error(e),
    };
    let source = format!("user:{}", org.auth.user.id);
    let ask = Ask {
        source: &source,
        request_id: id,
        version: input.version,
        to: run::To::Connector,
        params: &input.params,
        after: input.after.as_deref(),
        undo: true,
    };
    match run::run(&ctx.db, &ring, org.org.id, query, ask).await {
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
    /// Who called: `flow:<id>`, `pipeline:<key>`, `user:<id>`, `write_back:<consumer>`.
    source: Option<String>,
    /// Id of a collection: a UUID, or the key of a pack.
    collection: Option<String>,
    /// Id of a named request.
    request: Option<String>,
    /// `true`: the calls that failed; `false`: those that ended well.
    failed: Option<bool>,
    /// Calls at or after this instant.
    #[param(value_type = Option<String>, format = DateTime)]
    from: Option<chrono::DateTime<chrono::Utc>>,
    /// Calls before this instant.
    #[param(value_type = Option<String>, format = DateTime)]
    to: Option<chrono::DateTime<chrono::Utc>>,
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
    description = "One line per call that left the org for an outside system, from a flow, a pipeline, a test or a write-back, the latest first, for 90 days (connectors.md D1238). It never holds a value, a row nor an address. Filtered by period, caller, connector, collection, request, read or write and result (D1293). Requires `external-calls:read`. Paginated (`limit`/`offset`).",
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
    let text = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let filter = crate::services::external_calls::Filter {
        writes: q.writes,
        system: text(&q.system),
        source: text(&q.source),
        collection: text(&q.collection),
        request_id: text(&q.request),
        failed: q.failed,
        from: q.from,
        to: q.to,
    };
    let (count, rows) = crate::services::external_calls::list(
        &ctx.db,
        org.org.id,
        &filter,
        page.limit,
        page.offset,
    )
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "outside calls not listed");
        Error::InternalServerError
    })?;
    let (writes, failed) = (
        q.writes.map(|w| w.to_string()),
        q.failed.map(|f| f.to_string()),
    );
    let (from, to) = (q.from.map(|t| t.to_rfc3339()), q.to.map(|t| t.to_rfc3339()));
    let kept: Vec<(String, String)> = [
        ("writes", writes.as_deref()),
        ("system", filter.system.as_deref()),
        ("source", filter.source.as_deref()),
        ("collection", filter.collection.as_deref()),
        ("request", filter.request_id.as_deref()),
        ("failed", failed.as_deref()),
        ("from", from.as_deref()),
        ("to", to.as_deref()),
    ]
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

fn collection_error(e: CollectionError) -> Result<Response> {
    Err(match e {
        CollectionError::Invalid(wrong) => {
            let mut fields = serde_json::Map::new();
            for w in wrong {
                let (field, token) = w.split_once(' ').unwrap_or((&w, "invalid"));
                fields
                    .entry(field.to_string())
                    .or_insert_with(|| token.into());
            }
            return Ok(super::fields_error(StatusCode::BAD_REQUEST, fields));
        }
        CollectionError::NotFound => collection_missing(),
        CollectionError::NameTaken => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NAMED_REQUEST_COLLECTION_NAME_TAKEN,
            "Another collection of the org has this name.",
            None,
        ),
        CollectionError::NotEmpty {
            requests,
            connectors,
        } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NAMED_REQUEST_COLLECTION_NOT_EMPTY,
            "The collection still holds requests or serves connectors.",
            Some(serde_json::json!({ "requests": requests, "connectors": connectors })),
        ),
        CollectionError::Db(e) => {
            tracing::error!(error = %e, "named request collection database error");
            Error::InternalServerError
        }
    })
}

/// `GET /api/v1/named-request-collections`
#[utoipa::path(
    get,
    path = "/api/v1/named-request-collections",
    tag = "named-requests",
    operation_id = "named_request_collections_list",
    summary = "List the collections of named requests",
    description = "The collections of the org, empty ones included, then one per installed pack that ships requests (connectors.md D1290). Each says how many requests it holds, the connectors that serve it and the flows that play it. Requires `named-requests:run`. Paginated (`limit`/`offset`), filtered by `search` on the name.",
    params(pagination::LabeledPageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::named_query::NamedRequestCollection>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn collections_list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<pagination::LabeledPageQuery>,
) -> Result<Response> {
    let page = q.page();
    let term = pnex_core::fold::fold(q.search.as_deref().unwrap_or_default().trim());
    match collections::list(&ctx.db, org.org.id).await {
        Ok(mut all) => {
            all.retain(|c| {
                c.names
                    .values()
                    .chain([&c.name])
                    .any(|n| pnex_core::fold::fold(n).contains(&term))
            });
            let count = all.len() as i64;
            let rows: Vec<_> = all
                .into_iter()
                .skip(page.offset.max(0) as usize)
                .take(page.limit.max(0) as usize)
                .collect();
            format::json(pagination::envelope(
                "/api/v1/named-request-collections",
                &q.filters(),
                page,
                count,
                rows,
            ))
        }
        Err(e) => request_error(e),
    }
}

/// `POST /api/v1/named-request-collections`
#[utoipa::path(
    post,
    path = "/api/v1/named-request-collections",
    tag = "named-requests",
    operation_id = "named_request_collections_create",
    summary = "Create a collection of named requests",
    description = "Makes an empty collection of the org (D1290). Requires `named-requests:write`.",
    request_body = NamedRequestCollectionInput,
    responses(
        (status = 201, body = pnex_core::named_query::NamedRequestCollection),
        (status = 400, description = "`field-invalid`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-collection-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn collections_create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<NamedRequestCollectionInput>,
) -> Result<Response> {
    match collections::create(&ctx.db, org.org.id, org.auth.user.id, &input).await {
        Ok(c) => Ok((StatusCode::CREATED, Json(c)).into_response()),
        Err(e) => collection_error(e),
    }
}

fn collection_missing() -> Error {
    super::coded_error(
        StatusCode::NOT_FOUND,
        err_codes::NAMED_REQUEST_COLLECTION_NOT_FOUND,
        "Collection not found.",
        None,
    )
}

/// A pack's collection follows its pack: only the org's change.
fn collection_id(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| collection_missing())
}

/// `PATCH /api/v1/named-request-collections/{collection}`
#[utoipa::path(
    patch,
    path = "/api/v1/named-request-collections/{collection}",
    tag = "named-requests",
    operation_id = "named_request_collections_update",
    summary = "Rename a collection of named requests",
    description = "Changes the name and the description of a collection of the org. Its requests keep their versions, so no flow changes (D1290). A pack's collection cannot change. Requires `named-requests:write`.",
    params(("collection" = String, Path, description = "Collection id (UUID)", format = "uuid"), crate::services::item_revision::Expected),
    request_body = NamedRequestCollectionInput,
    responses(
        (status = 200, body = pnex_core::named_query::NamedRequestCollection),
        (status = 400, description = "`field-invalid`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-collection-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-collection-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn collections_update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(expected): Query<crate::services::item_revision::Expected>,
    Json(input): Json<NamedRequestCollectionInput>,
) -> Result<Response> {
    let held = expected
        .hold(&ctx.db, &format!("request-collection:{id}"))
        .await?;
    let id = collection_id(&id)?;
    match collections::one(&ctx.db, org.org.id, id).await {
        Ok(now) => held.check(&now.revision)?,
        Err(e) => return collection_error(e),
    }
    match collections::update(&ctx.db, org.org.id, id, &input).await {
        Ok(c) => format::json(c),
        Err(e) => collection_error(e),
    }
}

/// `DELETE /api/v1/named-request-collections/{collection}`
#[utoipa::path(
    delete,
    path = "/api/v1/named-request-collections/{collection}",
    tag = "named-requests",
    operation_id = "named_request_collections_delete",
    summary = "Delete an empty collection of named requests",
    description = "Deletes a collection of the org that holds no request and serves no connector (D1290). Requires `named-requests:delete`.",
    params(("collection" = String, Path, description = "Collection id (UUID)", format = "uuid")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-collection-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-collection-not-empty`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn collections_remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = collection_id(&id)?;
    match collections::delete(&ctx.db, org.org.id, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => collection_error(e),
    }
}

/// `GET /api/v1/api-services`
#[utoipa::path(
    get,
    path = "/api/v1/api-services",
    tag = "named-requests",
    operation_id = "api_services_list",
    summary = "List the APIs of the catalogue",
    description = "The APIs whose named requests the server ships, written from their OpenAPI documents, by name (connector-catalog.md D1324). None was tried on the real service. `added` says the org uses it. An empty `host` means each org has its own server. Requires `named-requests:run`. Paginated (`limit`/`offset`), filtered by `search` on the name and the host.",
    params(pagination::LabeledPageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::named_query::ApiService>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn services_list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<pagination::LabeledPageQuery>,
) -> Result<Response> {
    let page = q.page();
    let term = pnex_core::fold::fold(q.search.as_deref().unwrap_or_default().trim());
    let mut all = match catalogue::list(&ctx.db, org.org.id).await {
        Ok(all) => all,
        Err(e) => return request_error(e.into()),
    };
    all.retain(|s| pnex_core::fold::fold(&s.name).contains(&term) || s.host.contains(&term));
    let count = all.len() as i64;
    let rows: Vec<_> = all
        .into_iter()
        .skip(page.offset.max(0) as usize)
        .take(page.limit.max(0) as usize)
        .collect();
    format::json(pagination::envelope(
        "/api/v1/api-services",
        &q.filters(),
        page,
        count,
        rows,
    ))
}

/// `POST /api/v1/api-services/{service}`
#[utoipa::path(
    post,
    path = "/api/v1/api-services/{service}",
    tag = "named-requests",
    operation_id = "api_services_add",
    summary = "Add an API of the catalogue",
    description = "Gives the org the requests of an API, read only, in the collection `api.<key>`, and makes its connector without a secret (connector-catalog.md D1324). A connector of that name is kept as it is. `host` is required when the API names none, `username` when it signs in with a user or an OAuth2 client. Adding it twice changes nothing. Requires `connectors:write`.",
    params(("service" = String, Path, description = "Key of the API")),
    request_body = ApiServiceAdd,
    responses(
        (status = 201, body = pnex_core::named_query::NamedRequestCollection),
        (status = 400, description = "`field-invalid` on `host` or `username`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-collection-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn services_add(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(input): Json<ApiServiceAdd>,
) -> Result<Response> {
    let (org_id, user) = (org.org.id, org.auth.user.id);
    let id = match catalogue::add(&ctx.db, org_id, user, &key, &input).await {
        Ok(id) => id,
        Err(AddError::Connector(e)) => return super::connectors::connector_error(e),
        Err(AddError::Request(RequestError::NotFound)) => return Err(collection_missing()),
        Err(AddError::Request(e)) => return request_error(e),
    };
    match collections::list(&ctx.db, org_id).await {
        Ok(all) => match all.into_iter().find(|c| c.id == id) {
            Some(c) => Ok((StatusCode::CREATED, Json(c)).into_response()),
            None => Err(collection_missing()),
        },
        Err(e) => request_error(e),
    }
}

/// `DELETE /api/v1/api-services/{service}`
#[utoipa::path(
    delete,
    path = "/api/v1/api-services/{service}",
    tag = "named-requests",
    operation_id = "api_services_remove",
    summary = "Take an API of the catalogue away",
    description = "Removes the requests of the API from the org. Its connector stays, with its secret. Refused while a deployed flow or a pipeline plays one. Requires `named-requests:delete`.",
    params(("service" = String, Path, description = "Key of the API")),
    responses(
        (status = 204, description = "Removed"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`named-request-collection-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`named-request-in-use` (args `name`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn services_remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    match catalogue::remove(&ctx.db, org.org.id, &key).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(RequestError::NotFound) => Err(collection_missing()),
        Err(e) => request_error(e),
    }
}
