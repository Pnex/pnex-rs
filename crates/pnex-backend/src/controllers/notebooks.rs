//! Notebooks (notebooks.md D1346–D1349): documents of cells saved in versions, and the
//! run of one cell. Org from the principal (R1), permissions applied by `OrgContext`
//! (R2); a run reads what its caller may read.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::notebook::document::{
    CellRun, CreateNotebook, Notebook, NotebookRow, NotebookVersion, PutCell, RunCell,
    UpdateNotebook,
};
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, LabeledPageQuery, PageParams};
use crate::services::analysis::AnalysisError;
use crate::services::flow::FlowSettings;
use crate::services::notebooks::{self, Caller, NotebookError, RunError};

const BASE: &str = "/api/v1/notebooks";

pub fn routes() -> Routes {
    Routes::new()
        .prefix(BASE)
        .add("", get(list).post(create))
        .add("/run", post(run))
        .add("/{id}", get(one).put(update).delete(remove))
        .add("/{id}/cells/{name}", put(cell_put).delete(cell_delete))
        .add("/{id}/versions", get(versions))
        .add("/{id}/versions/{version_number}", get(version))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(
        list,
        create,
        one,
        update,
        remove,
        cell_put,
        cell_delete,
        versions,
        version,
        run
    ))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

/// The version a removal was decided on.
#[derive(Debug, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ExpectedVersion {
    expected_version_number: i32,
}

fn answer(saved: std::result::Result<Notebook, NotebookError>) -> Result<Response> {
    match saved {
        Ok(n) => format::json(n),
        Err(e) => notebook_error(e),
    }
}

fn notebook_error(e: NotebookError) -> Result<Response> {
    Err(match e {
        NotebookError::Invalid(v) => {
            return Ok(super::violations_error(err_codes::NOTEBOOK_INVALID, v))
        }
        NotebookError::NotFound => super::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::NOTEBOOK_NOT_FOUND,
            "Notebook or cell not found.",
            None,
        ),
        NotebookError::KeyTaken => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NOTEBOOK_KEY_TAKEN,
            "A notebook of the org already has this key.",
            None,
        ),
        NotebookError::VersionConflict { expected, current } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::NOTEBOOK_VERSION_CONFLICT,
            "The notebook changed since it was read; reload it.",
            Some(serde_json::json!({
                "expected": expected.to_string(),
                "current": current.to_string(),
            })),
        ),
        NotebookError::Db(e) => {
            tracing::error!(error = %e, "notebook database error");
            Error::InternalServerError
        }
    })
}

/// `GET /api/v1/notebooks`
#[utoipa::path(
    get,
    path = "/api/v1/notebooks",
    tag = "notebooks",
    operation_id = "notebooks_list",
    summary = "List the notebooks",
    description = "The notebooks of the org by name, without their document. Requires `notebooks:read`. Paginated (`limit`/`offset`), filtered by `search` (name) and `label`.",
    params(LabeledPageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<NotebookRow>),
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
    let kind = pnex_core::resources::KIND_NOTEBOOK;
    let only = match q.uuids(&ctx.db, org.org.id, kind).await {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    match notebooks::list(&ctx.db, org.org.id, only, page.limit, page.offset).await {
        Ok((count, rows)) => {
            format::json(pagination::envelope(BASE, &q.filters(), page, count, rows))
        }
        Err(e) => notebook_error(e),
    }
}

/// `POST /api/v1/notebooks`
#[utoipa::path(
    post,
    path = "/api/v1/notebooks",
    tag = "notebooks",
    operation_id = "notebooks_create",
    summary = "Create a notebook",
    description = "Saves version 1 of a notebook from its manifest, in YAML or JSON (`apiVersion: pnex.io/v1`, `kind: Notebook`, `metadata.name`, `spec.name`, `spec.cells`). A cell has a `name`, unique in the notebook, and a `type`: `sql` and `starlark` (`code`), `chart` (`chart`, the key of a saved chart) or `text` (`text`, Markdown). A document never carries a result. Nothing runs. Requires `notebooks:write`.",
    request_body = CreateNotebook,
    responses(
        (status = 201, body = Notebook),
        (status = 400, description = "`notebook-invalid` (`errors.violations`: `path`, `token`, `line` of a text that does not read)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`notebook-key-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<CreateNotebook>,
) -> Result<Response> {
    match notebooks::create(&ctx.db, org.org.id, org.auth.user.id, &input.document).await {
        Ok(n) => Ok((StatusCode::CREATED, Json(n)).into_response()),
        Err(e) => notebook_error(e),
    }
}

/// `GET /api/v1/notebooks/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/notebooks/{id}",
    tag = "notebooks",
    operation_id = "notebooks_get",
    summary = "Get a notebook",
    description = "One notebook with the document of its current version, as it was written, and its cells in order. Requires `notebooks:read`.",
    params(("id" = String, Path, format = "uuid", description = "Notebook id (UUID)")),
    responses(
        (status = 200, body = Notebook),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    answer(notebooks::get(&ctx.db, org.org.id, id).await)
}

/// `PUT /api/v1/notebooks/{id}`
#[utoipa::path(
    put,
    path = "/api/v1/notebooks/{id}",
    tag = "notebooks",
    operation_id = "notebooks_update",
    summary = "Save a new version of a notebook",
    description = "Adds a version with the whole document, on the one that was read (`expected_version_number`). `metadata.name`, the `key` of the notebook, cannot change. Requires `notebooks:write`.",
    params(("id" = String, Path, format = "uuid", description = "Notebook id (UUID)")),
    request_body = UpdateNotebook,
    responses(
        (status = 200, body = Notebook),
        (status = 400, description = "`notebook-invalid` (`errors.violations`: `path`, `token`, `line` of a text that does not read)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`notebook-version-conflict` (args `expected`, `current`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Json(input): Json<UpdateNotebook>,
) -> Result<Response> {
    let (user, expected) = (org.auth.user.id, input.expected_version_number);
    answer(notebooks::update(&ctx.db, org.org.id, user, id, expected, &input.document).await)
}

/// `DELETE /api/v1/notebooks/{id}`
#[utoipa::path(
    delete,
    path = "/api/v1/notebooks/{id}",
    tag = "notebooks",
    operation_id = "notebooks_delete",
    summary = "Delete a notebook",
    description = "Removes a notebook and its versions. Requires `notebooks:delete`.",
    params(("id" = String, Path, format = "uuid", description = "Notebook id (UUID)")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match notebooks::delete(&ctx.db, org.org.id, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => notebook_error(e),
    }
}

/// `PUT /api/v1/notebooks/{id}/cells/{name}`
#[utoipa::path(
    put,
    path = "/api/v1/notebooks/{id}/cells/{name}",
    tag = "notebooks",
    operation_id = "notebooks_cell_put",
    summary = "Add, change, move or rename one cell",
    description = "Adds a version where `cell` takes the place of the cell `name`, or is added when the notebook has none. `position`, from 0, moves it; another `name` in `cell` renames it. The document is written again as YAML: a comment outside the code of a cell is lost, save the whole document to keep it. Requires `notebooks:write`.",
    params(("id" = String, Path, format = "uuid", description = "Notebook id (UUID)"), ("name" = String, Path, description = "Name of the cell")),
    request_body = PutCell,
    responses(
        (status = 200, body = Notebook),
        (status = 400, description = "`notebook-invalid` (`errors.violations`: `path`, `token`, `line` of a text that does not read)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`notebook-version-conflict` (args `expected`, `current`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn cell_put(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, name)): Path<(Uuid, String)>,
    Json(input): Json<PutCell>,
) -> Result<Response> {
    answer(notebooks::put(&ctx.db, org.org.id, org.auth.user.id, id, &name, input).await)
}

/// `DELETE /api/v1/notebooks/{id}/cells/{name}`
#[utoipa::path(
    delete,
    path = "/api/v1/notebooks/{id}/cells/{name}",
    tag = "notebooks",
    operation_id = "notebooks_cell_delete",
    summary = "Remove one cell",
    description = "Adds a version without the cell `name`; the earlier versions keep it. The document is written again as YAML. Requires `notebooks:delete`.",
    params(("id" = String, Path, format = "uuid", description = "Notebook id (UUID)"), ("name" = String, Path, description = "Name of the cell"), ExpectedVersion),
    responses(
        (status = 200, body = Notebook),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`notebook-version-conflict` (args `expected`, `current`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn cell_delete(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, name)): Path<(Uuid, String)>,
    Query(q): Query<ExpectedVersion>,
) -> Result<Response> {
    let (user, expected) = (org.auth.user.id, q.expected_version_number);
    answer(notebooks::remove_cell(&ctx.db, org.org.id, user, id, &name, expected).await)
}

/// `GET /api/v1/notebooks/{id}/versions`
#[utoipa::path(
    get,
    path = "/api/v1/notebooks/{id}/versions",
    tag = "notebooks",
    operation_id = "notebooks_versions",
    summary = "List the versions of a notebook",
    description = "Every version, the latest first. Requires `notebooks:read`. Paginated (`limit`/`offset`).",
    params(("id" = String, Path, format = "uuid", description = "Notebook id (UUID)"), pagination::PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<NotebookVersion>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Query(q): Query<LabeledPageQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    match notebooks::versions(&ctx.db, org.org.id, id, page.limit, page.offset).await {
        Ok((count, rows)) => {
            let path = format!("{BASE}/{id}/versions");
            format::json(pagination::envelope(&path, &[], page, count, rows))
        }
        Err(e) => notebook_error(e),
    }
}

/// `GET /api/v1/notebooks/{id}/versions/{version_number}`
#[utoipa::path(
    get,
    path = "/api/v1/notebooks/{id}/versions/{version_number}",
    tag = "notebooks",
    operation_id = "notebooks_version_get",
    summary = "Get one version of a notebook",
    description = "The document of one version, as it was written. Requires `notebooks:read`.",
    params(("id" = String, Path, format = "uuid", description = "Notebook id (UUID)"), ("version_number" = i32, Path, description = "Version number")),
    responses(
        (status = 200, body = NotebookVersion),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn version(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, number)): Path<(Uuid, i32)>,
) -> Result<Response> {
    match notebooks::version(&ctx.db, org.org.id, id, number).await {
        Ok(v) => format::json(v),
        Err(e) => notebook_error(e),
    }
}

/// `POST /api/v1/notebooks/run`
#[utoipa::path(
    post,
    path = "/api/v1/notebooks/run",
    tag = "notebooks",
    operation_id = "notebooks_run",
    summary = "Run one cell of a notebook",
    description = "Runs the `sql` or `starlark` cell named `cell` of `document`, saved or not, under the caller's own rights and markings. The code of a `starlark` cell runs in a sandbox without file nor network, after the `starlark` cells above it; it builds plans and never sees a row. An error of the code is a 200 with `error`, and nothing is computed. `query` is the queued calculation: read its results in `outputs` (`columns` and `rows` for a `sql` cell) with `GET /analysis/queries/{id}`, under the same limits as `POST /analysis/queries`. A table read at `as_of` (a date is the end of that day in UTC) keeps the version it had then. Writes no table and no object. Requires `analysis:run`.",
    request_body = RunCell,
    responses(
        (status = 200, body = CellRun),
        (status = 400, description = "`notebook-invalid` (`errors.violations`), also for a `chart` or `text` cell, or `field-invalid` on `sql`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`notebook-not-found`: no such cell", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`analysis-busy`", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`analysis-too-many-objects` (args `type`, `max`), `notebook-plan-invalid` (args `reason`) or `dataset-version-purged` (args `table`, `as_of`)", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`analysis-unavailable`, `functions-runtime-disabled`, `flow-runtime` (args `detail`) or server busy", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn run(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<RunCell>,
) -> Result<Response> {
    let settings = FlowSettings::from_config(&ctx.config);
    let Ok(store) = crate::services::datasets::store_of(&ctx.config) else {
        return super::analysis::analysis_error(AnalysisError::Coded(
            err_codes::ANALYSIS_UNAVAILABLE,
            serde_json::Value::Null,
        ));
    };
    let caller = Caller {
        org_id: org.org.id,
        user: org.auth.user.id,
        hide: super::ontology::redaction(&ctx, &org)
            .await
            .map_err(|_| Error::InternalServerError)?,
    };
    let (text, cell) = (&input.document, &input.cell);
    match notebooks::run(&ctx.db, &store, &settings, caller, text, cell).await {
        Ok(r) => format::json(r),
        Err(RunError::Document(e)) => notebook_error(e),
        Err(RunError::Query(e)) => super::analysis::analysis_error(e),
        Err(RunError::Sandbox(detail)) => Err(super::functions::flow_runtime_503(&detail)),
        Err(RunError::Disabled) => Err(super::functions::runtime_disabled()),
        Err(RunError::Full(e)) => Err(e),
    }
}
