//! Processes (business-automation.md D1480–D1482): the settings of the org for the states
//! of an object type, and where its objects are. Org from the principal (R1), permissions
//! applied by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Json;
use loco_rs::prelude::*;
use pnex_core::ontology::api::{ProcessInput, ProcessStatus};
use pnex_core::ontology::schema::Performer;

use crate::auth::OrgContext;
use crate::controllers::ontology::{onto_error, redaction, reply};
use crate::controllers::pagination::{self, PageQuery};
use crate::services::ontology::processes;

const PATH: &str = "/api/v1/ontology/processes";

pub fn routes() -> Routes {
    Routes::new()
        .prefix(PATH)
        .add("", get(list).post(create))
        .add("/{key}", get(one).put(update).delete(remove))
        .add("/{key}/status", get(status))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list, create, one, update, remove, status))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

/// A machine would give itself the right to decide.
fn person(org: &OrgContext) -> Result<()> {
    match org.performer {
        Some(Performer::Human) => Ok(()),
        _ => Err(crate::auth::access_denied("ontology.schema:write")),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/processes",
    tag = "ontology",
    operation_id = "ontology_processes_list",
    summary = "List the settings of the processes",
    description = "The processes the organization set something on, by key. A process is an enum property that declares transitions; one that is not listed follows its pack: one person decides what agents and flows do. Permission: ontology.schema:read.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<ProcessInput>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    match processes::list(&ctx.db, org.org.id).await {
        Ok(rows) => pagination::paged(PATH, &[], q.page(), rows),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/processes",
    tag = "ontology",
    operation_id = "ontology_processes_create",
    summary = "Set who decides and the delays of a process",
    description = "First settings of the process `<type>.<property>`, kept outside the type: a new version of its pack does not change them. `decisions`: `automatic` writes at once with the rights of who makes the change; otherwise it becomes a proposal, with the approval steps of `routing`, or decided by one person without any. Each names a transition declared `by` an agent or a flow that asks for no approval of its own. `due_hours`: hours before an object is late in a state. Org owner or admin only, and a person: a machine is refused. Permission: ontology.schema:write.",
    request_body = ProcessInput,
    responses(
        (status = 201, body = ProcessInput),
        (status = 400, description = "`key`: no such process; `decisions.<n>`: no such transition, or named twice; `due_hours.<state>`: no such state, or too long; `routing.<field>`: unknown member, team or role, or an impossible delay", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-already-exists`: it has settings", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<ProcessInput>,
) -> Result<Response> {
    person(&org)?;
    match processes::save(&ctx.db, org.org.id, org.auth.user.id, &input, true).await {
        Ok(v) => Ok((StatusCode::CREATED, Json(v)).into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/processes/{key}",
    tag = "ontology",
    operation_id = "ontology_processes_get",
    summary = "Read the settings of a process",
    description = "What the organization set on one process. Permission: ontology.schema:read.",
    params(("key" = String, Path, description = "`<type>.<property>`")),
    responses(
        (status = 200, body = ProcessInput),
        (status = 404, description = "`ontology-not-found`, also when nothing is set", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    reply(processes::get(&ctx.db, org.org.id, &key).await)
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/processes/{key}",
    tag = "ontology",
    operation_id = "ontology_processes_update",
    summary = "Change the settings of a process",
    description = "Replaces them, for the changes to come: the proposals that wait keep their steps. Same rules as the first settings. Org owner or admin only, and a person: a machine is refused. Permission: ontology.schema:write.",
    params(("key" = String, Path, description = "`<type>.<property>`, as in the body")),
    request_body = ProcessInput,
    responses(
        (status = 200, body = ProcessInput),
        (status = 400, description = "Invalid field (field → token); `key` differs from the path", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(input): Json<ProcessInput>,
) -> Result<Response> {
    person(&org)?;
    if input.key != key {
        return Ok(super::field_error(
            "key",
            pnex_core::err_codes::FIELD_INVALID,
        ));
    }
    reply(processes::save(&ctx.db, org.org.id, org.auth.user.id, &input, false).await)
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/processes/{key}",
    tag = "ontology",
    operation_id = "ontology_processes_delete",
    summary = "Forget the settings of a process",
    description = "The process follows its pack again: one person decides what agents and flows do, with the delays of the pack. No object changes. Org owner or admin only, and a person: a machine is refused. Permission: ontology.schema:delete.",
    params(("key" = String, Path, description = "`<type>.<property>`")),
    responses(
        (status = 204, description = "Forgotten"),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    person(&org)?;
    match processes::delete(&ctx.db, org.org.id, org.auth.user.id, &key).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/processes/{key}/status",
    tag = "ontology",
    operation_id = "ontology_processes_status",
    summary = "Read where the objects of a process are",
    description = "Read-only: how many objects are in each state, how many are late there, and the 50 late for the longest. An object the caller may not read is not counted. Answers for a process without settings too. Permission: ontology:read.",
    params(("key" = String, Path, description = "`<type>.<property>`")),
    responses(
        (status = 200, body = ProcessStatus),
        (status = 403, description = "`access-denied`, or the state is data the caller may not read", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`: no such process", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn status(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    reply(processes::status(&ctx.db, org.org.id, &key, &hide).await)
}
