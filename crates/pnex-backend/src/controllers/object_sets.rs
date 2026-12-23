//! Saved filters and object sets (ontology-evolution.md D1440, D1441). Org from the principal (R1),
//! permissions applied by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::ontology::object_set::{CompareQuery, CompareResult, ObjectSetInput, ObjectSetView};
use pnex_core::ontology::schema::Performer;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::ontology::{onto_error, redaction};
use crate::controllers::pagination::{self, PageQuery};
use crate::services::ontology::object_sets::{self, Reader};
use crate::services::ontology::OntologyError;

const PATH: &str = "/api/v1/ontology/object-sets";

#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct SetFilter {
    /// Only the queries that start from this object type.
    type_key: Option<String>,
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix(PATH)
        .add("", get(list).post(create))
        .add("/compare/query", post(compare))
        .add("/{id}", get(one).put(update).delete(remove))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list, create, compare, one, update, remove))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn reader(org: &OrgContext) -> Reader {
    Reader {
        org_id: org.org.id,
        user_id: org.auth.user.id,
        admin: org.can("ontology.schema:write"),
        person: org.performer == Some(Performer::Human),
    }
}

fn may_save(org: &OrgContext, input: &ObjectSetInput) -> Result<()> {
    let opens = input.key.is_some() || !input.shared.is_empty();
    if (input.key.is_some() && !org.can("ontology:write")) || (opens && !reader(org).person) {
        return Err(crate::auth::access_denied("ontology:write"));
    }
    Ok(())
}

fn set_id(id: &str) -> std::result::Result<Uuid, OntologyError> {
    Uuid::parse_str(id).map_err(|_| OntologyError::NotFound)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/object-sets",
    tag = "ontology",
    operation_id = "ontology_object_sets_list",
    summary = "List the saved filters and object sets",
    description = "The saved queries the caller may use, by name: their own filters, those shared with them, their team or the org, and the object sets of the org (`key` present). Reading one gives no access to an object: run its `query` with `POST /api/v1/ontology/query`. Permission: ontology:read.",
    params(PageQuery, SetFilter),
    responses(
        (status = 200, body = pnex_core::Paginated<ObjectSetView>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
    Query(f): Query<SetFilter>,
) -> Result<Response> {
    let page = q.page();
    let type_key = f.type_key.filter(|t| !t.is_empty());
    let kept: Vec<(String, String)> = type_key
        .iter()
        .map(|t| ("type_key".into(), t.clone()))
        .collect();
    let who = reader(&org);
    let found = object_sets::list(&ctx.db, &who, type_key.as_deref(), page.limit, page.offset);
    match found.await {
        Ok((count, rows)) => format::json(pagination::envelope(PATH, &kept, page, count, rows)),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/object-sets",
    tag = "ontology",
    operation_id = "ontology_object_sets_create",
    summary = "Save a filter or an object set",
    description = "Saves an ontology query for its author. `shared` lets people, teams or the whole org use it. With `key`, it becomes an object set of the org, which needs `ontology:write`. Only a person shares a filter or names a set. The query is checked by running it. Permission: ontology.filters:write.",
    request_body = ObjectSetInput,
    responses(
        (status = 201, body = ObjectSetView),
        (status = 400, description = "Invalid field or query (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-already-exists`: the key is taken", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<ObjectSetInput>,
) -> Result<Response> {
    may_save(&org, &input)?;
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    match object_sets::create(&ctx.db, &reader(&org), &input, hide).await {
        Ok(v) => Ok((StatusCode::CREATED, Json(v)).into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/object-sets/{id}",
    tag = "ontology",
    operation_id = "ontology_object_sets_get",
    summary = "Get a saved filter or object set",
    description = "One saved query the caller may use. Permission: ontology:read.",
    params(("id" = String, Path, format = "uuid", description = "Id of the filter or set")),
    responses(
        (status = 200, body = ObjectSetView),
        (status = 404, description = "`ontology-not-found`, also when it is not shared with the caller", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let found = async { object_sets::get(&ctx.db, &reader(&org), set_id(&id)?).await };
    match found.await {
        Ok(v) => format::json(v),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/object-sets/{id}",
    tag = "ontology",
    operation_id = "ontology_object_sets_update",
    summary = "Change a filter or an object set",
    description = "Replaces it, on the version that was read (`expected_version`). Its author changes it; an org owner or admin also changes any object set, and a shared filter whose author left the org, which then becomes theirs. Giving a `key` to a filter makes it an object set (`ontology:write`); a key never changes. Permission: ontology.filters:write.",
    params(("id" = String, Path, format = "uuid", description = "Id of the filter or set")),
    request_body = ObjectSetInput,
    responses(
        (status = 200, body = ObjectSetView),
        (status = 400, description = "Invalid field or query (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-not-author` · `access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-version-conflict` (args `current`) · `ontology-already-exists`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<ObjectSetInput>,
) -> Result<Response> {
    may_save(&org, &input)?;
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    let who = reader(&org);
    let done = async { object_sets::update(&ctx.db, &who, set_id(&id)?, &input, hide).await };
    match done.await {
        Ok(v) => format::json(v),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/object-sets/{id}",
    tag = "ontology",
    operation_id = "ontology_object_sets_delete",
    summary = "Delete a filter or an object set",
    description = "Deletes it for everyone who used it. An object set that a rule, a deployed flow, a dashboard or an application still names is refused; pages are not checked. Same rights as a change. Permission: ontology.filters:delete.",
    params(("id" = String, Path, format = "uuid", description = "Id of the filter or set")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`ontology-not-author`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-set-in-use` (`args.names`: what still names it, ten at most)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let done = async { object_sets::delete(&ctx.db, &reader(&org), set_id(&id)?).await };
    match done.await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/object-sets/compare/query",
    tag = "ontology",
    operation_id = "ontology_object_sets_compare_query",
    summary = "Compare two queries",
    description = "Read-only: how many objects two queries share and how many only one of them selects, with one page of the ids of `part`. Read the objects with `ids` in `POST /api/v1/ontology/query`. The caller counts only the objects they may see; 200,000 objects at most on each side. Permission: ontology:read.",
    request_body = CompareQuery,
    responses(
        (status = 200, body = CompareResult),
        (status = 400, description = "Invalid query, or more than 200,000 objects (`left` or `right` → `max_length`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn compare(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(q): Json<CompareQuery>,
) -> Result<Response> {
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    match object_sets::compare(&ctx.db, org.org.id, &q, hide).await {
        Ok(v) => format::json(v),
        Err(e) => onto_error(e),
    }
}
