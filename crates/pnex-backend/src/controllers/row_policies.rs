//! Row policies of the object types (ontology.md D1442): which objects a member reads,
//! by an attribute an admin gave them. Org from the principal (R1), permissions applied
//! by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Json;
use loco_rs::prelude::*;
use pnex_core::ontology::api::{RowPolicyInput, RowPolicyView};
use pnex_core::ontology::schema::Performer;

use crate::auth::OrgContext;
use crate::controllers::ontology::{onto_error, reply};
use crate::controllers::pagination::{self, PageQuery};
use crate::services::ontology::row_policies;

const PATH: &str = "/api/v1/iam/row-policies";

pub fn routes() -> Routes {
    Routes::new()
        .prefix(PATH)
        .add("", get(list))
        .add("/{type_key}", axum::routing::put(set).delete(remove))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list, set, remove))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

/// A machine would widen its own reads.
fn person(org: &OrgContext) -> Result<()> {
    match org.performer {
        Some(Performer::Human) => Ok(()),
        _ => Err(crate::auth::access_denied("iam:write")),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/iam/row-policies",
    tag = "iam",
    operation_id = "iam_row_policies_list",
    summary = "List the row policies",
    description = "The policies of the organization, by object type. Each one gives the number of objects without a value, which only owners and admins read, and the Tables that hold the same rows: a policy does not protect a Table. Owner or admin.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<RowPolicyView>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    match row_policies::list(&ctx.db, org.org.id).await {
        Ok(rows) => pagination::paged(PATH, &[], q.page(), rows),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/iam/row-policies/{type_key}",
    tag = "iam",
    operation_id = "iam_row_policies_set",
    summary = "Set the row policy of an object type",
    description = "A member reads an object of this type when `property` holds one of the values of their `attribute`; without the attribute, none. Owners and admins read every object. Replaces the policy the type had. A person only: a machine is refused. Owner or admin.",
    params(("type_key" = String, Path, description = "Key of the object type")),
    request_body = RowPolicyInput,
    responses(
        (status = 200, body = RowPolicyView),
        (status = 400, description = "`property`: not an enum nor a reference of the type; `attribute`: not a key", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`: no such type, or a system type", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn set(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(type_key): Path<String>,
    Json(input): Json<RowPolicyInput>,
) -> Result<Response> {
    person(&org)?;
    reply(row_policies::save(&ctx.db, org.org.id, org.auth.user.id, &type_key, &input).await)
}

#[utoipa::path(
    delete,
    path = "/api/v1/iam/row-policies/{type_key}",
    tag = "iam",
    operation_id = "iam_row_policies_delete",
    summary = "Remove the row policy of an object type",
    description = "Every member who reads the ontology reads the objects of this type again. A person only: a machine is refused. Owner or admin.",
    params(("type_key" = String, Path, description = "Key of the object type")),
    responses(
        (status = 204, description = "Removed"),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`: this type has no policy", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(type_key): Path<String>,
) -> Result<Response> {
    person(&org)?;
    match row_policies::delete(&ctx.db, org.org.id, &type_key).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}
