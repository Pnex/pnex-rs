//! Branches (ontology-evolution.md D1449): definitions changed together, each change agreed
//! alone, all merged at once. Org from the principal (R1), permissions applied by
//! `OrgContext` (R2); a flow or an application change needs its own right on top.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::Json;
use loco_rs::prelude::*;
use pnex_core::ontology::api::ObjectTypeView;
use pnex_core::ontology::branch::{
    BranchChange, BranchChangeInput, BranchChangeKind, BranchInput, BranchMergeInput, BranchView,
    Keep,
};
use serde_json::Value;

use crate::auth::OrgContext;
use crate::controllers::ontology::{actor, onto_error, parse_uuid, reply};
use crate::controllers::pagination::{self, PageQuery};
use crate::services::ontology::{self as onto, branches};

const PATH: &str = "/api/v1/ontology/branches";

pub fn routes() -> Routes {
    Routes::new()
        .prefix(PATH)
        .add("", get(list).post(create))
        .add("/{id}", get(one))
        .add("/{id}/changes", post(change))
        .add("/{id}/changes/{change}", delete(remove))
        .add("/{id}/types", get(types))
        .add("/{id}/submit", post(submit))
        .add("/{id}/reopen", post(reopen))
        .add("/{id}/merge", post(merge))
        .add("/{id}/discard", post(discard))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(
            list, create, one, change, remove, types, submit, reopen, merge, discard
        ),
        components(schemas(
            BranchInput,
            BranchChangeInput,
            BranchChangeKind,
            BranchChange,
            BranchView,
            BranchMergeInput,
            Keep
        ))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

/// The permission that reads what a change changes.
fn reads(kind: BranchChangeKind) -> &'static str {
    match kind {
        BranchChangeKind::Type | BranchChangeKind::LinkType => "ontology.schema:read",
        BranchChangeKind::Flow => "flows:read",
        BranchChangeKind::App => "apps:read",
    }
}

/// A change the reader may not read keeps its place, without its definition.
fn shown(org: &OrgContext, r: onto::Result<BranchView>) -> Result<Response> {
    reply(r.map(|mut v| {
        for c in &mut v.changes {
            if !org.can(reads(c.kind)) {
                c.def = Value::Null;
            }
        }
        v
    }))
}

/// Who merges or changes needs the right to write each kind.
fn may_write(org: &OrgContext, kinds: &[BranchChangeKind]) -> Result<()> {
    match kinds.iter().find(|k| !org.can(k.permission())) {
        Some(k) => Err(crate::auth::access_denied(k.permission())),
        None => Ok(()),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/branches",
    tag = "ontology",
    operation_id = "ontology_branches_list",
    summary = "List the branches",
    description = "The branches of the organization, newest first, without their changes (500 at most). Permission: ontology.schema:read.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<BranchView>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    match branches::list(&ctx.db, org.org.id).await {
        Ok(rows) => pagination::paged(PATH, &[], q.page(), rows),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/branches",
    tag = "ontology",
    operation_id = "ontology_branches_create",
    summary = "Create a branch",
    description = "An open branch, empty, that expires after 31 days. Nothing changes until a person merges it. A person only. Permission: ontology.schema:write.",
    request_body = BranchInput,
    responses(
        (status = 200, body = BranchView),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `ontology-write-forbidden` (not a person)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<BranchInput>,
) -> Result<Response> {
    shown(
        &org,
        branches::create(&ctx.db, org.org.id, &actor(&org), &input).await,
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/branches/{id}",
    tag = "ontology",
    operation_id = "ontology_branches_get",
    summary = "Read a branch",
    description = "The branch with its changes, in the order made. Each change gives the version it was made on and the version now: a change is in conflict when they differ. The definition of a flow or an application change is left out without `flows:read` or `apps:read`. Permission: ontology.schema:read.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = BranchView),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    shown(&org, branches::get(&ctx.db, org.org.id, id).await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/branches/{id}/changes",
    tag = "ontology",
    operation_id = "ontology_branches_change",
    summary = "Change a definition in a branch",
    description = "Changes an object type (its actions included), a link type, a flow or an application in an open branch. `def` is the body of the route that writes it, without `expected_version`; a type or a link type the org does not hold is created. The branch must still play from start to end with the change, through the checks of that route; a new change of the same definition replaces the previous one. A secret of a flow is chosen from the vault: a value typed in a branch is refused. A person only. Permission: ontology.schema:write, and flows:write or apps:write for a flow or an application.",
    params(("id" = String, Path, format = "uuid")),
    request_body = BranchChangeInput,
    responses(
        (status = 200, body = BranchView),
        (status = 400, description = "Invalid definition (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `ontology-write-forbidden` (not a person)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-branch-closed`, `ontology-branch-full`, `ontology-type-breaking`, `ontology-type-locked`, `ontology-still-active`, `ontology-version-conflict`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn change(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<BranchChangeInput>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    may_write(&org, &[input.kind])?;
    let r = branches::change(&ctx.db, org.org.id, &actor(&org), id, &input).await;
    shown(&org, r)
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/branches/{id}/changes/{change}",
    tag = "ontology",
    operation_id = "ontology_branches_change_remove",
    summary = "Take a change out of a branch",
    description = "Only while the branch is open; the later changes are read again without it. Permission: ontology.schema:delete.",
    params(
        ("id" = String, Path, format = "uuid"),
        ("change" = String, Path, format = "uuid")
    ),
    responses(
        (status = 204, description = "Removed"),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-branch-closed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, change)): Path<(String, String)>,
) -> Result<Response> {
    let (id, change) = (parse_uuid(&id)?, parse_uuid(&change)?);
    match branches::remove(&ctx.db, org.org.id, id, change).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/branches/{id}/types",
    tag = "ontology",
    operation_id = "ontology_branches_types",
    summary = "Read the object types as a branch leaves them",
    description = "Every change of the branch is replayed, then thrown away: nothing is written. Paginated (`limit`/`offset`). Permission: ontology.schema:read.",
    params(("id" = String, Path, format = "uuid"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<ObjectTypeView>),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "A change no longer plays: its error", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn types(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    match branches::types(&ctx.db, org.org.id, &actor(&org), id).await {
        Ok(rows) => pagination::paged(&format!("{PATH}/{id}/types"), &[], q.page(), rows),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/branches/{id}/submit",
    tag = "ontology",
    operation_id = "ontology_branches_submit",
    summary = "Ask for the agreements of a branch",
    description = "The branch must still play from start to end. Each change goes to To validate, as a `branch_change` proposal decided alone. Accepting one writes nothing; refusing one sends the branch back to its author. A person only. Permission: ontology.schema:write.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = BranchView),
        (status = 400, description = "`changes` required: the branch is empty", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-branch-closed`, or the error of a change that no longer plays", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn submit(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    shown(
        &org,
        branches::submit(&ctx.db, org.org.id, &actor(&org), id).await,
    )
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/branches/{id}/reopen",
    tag = "ontology",
    operation_id = "ontology_branches_reopen",
    summary = "Take a submitted branch back",
    description = "Opens the branch again, to correct it: every change waits for a new agreement. Permission: ontology.schema:write.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = BranchView),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-branch-closed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn reopen(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    shown(&org, branches::reopen(&ctx.db, org.org.id, id).await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/branches/{id}/merge",
    tag = "ontology",
    operation_id = "ontology_branches_merge",
    summary = "Merge a branch",
    description = "Every change must be accepted. They are applied in order, in one transaction, with the conversions they carry; a flow gets a new version and is not deployed. A change whose definition changed on the main version since needs `keep`: `branch` replaces the current version, `main` drops the change. A person only. Permission: ontology.schema:write, and flows:write or apps:write when the branch changes a flow or an application.",
    params(("id" = String, Path, format = "uuid")),
    request_body = BranchMergeInput,
    responses(
        (status = 200, body = BranchView),
        (status = 403, description = "`access-denied`, `ontology-write-forbidden` (not a person)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-branch-closed`, `ontology-branch-waiting` (args.changes), `ontology-branch-conflict` (args.changes), or the error of a change that no longer applies", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn merge(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<BranchMergeInput>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    match branches::kinds(&ctx.db, org.org.id, id).await {
        Ok(kinds) => may_write(&org, &kinds)?,
        Err(e) => return onto_error(e),
    }
    let r = branches::merge(&ctx.db, org.org.id, &actor(&org), id, &input).await;
    shown(&org, r)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/branches/{id}/discard",
    tag = "ontology",
    operation_id = "ontology_branches_discard",
    summary = "Throw a branch away",
    description = "While it is open or submitted: it is kept, discarded, and its changes leave To validate. Permission: ontology.schema:write.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 204, description = "Discarded"),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-branch-closed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn discard(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    match branches::discard(&ctx.db, org.org.id, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}
