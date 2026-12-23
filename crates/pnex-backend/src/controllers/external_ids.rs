//! External identities (ontology-identity.md D369) under `/api/v1/ontology`: the id
//! an object or a link carries in an outside system. Org from the principal
//! (R1); the permission of each route is in the IAM registry (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Json;
use loco_rs::prelude::*;
use pnex_core::ontology::external::{ExternalIdInput, ExternalIdView};
use sea_orm::TransactionTrait;
use serde::Deserialize;

use super::ontology::{actor, hidden_object, onto_error, paged, parse_uuid, reply, PageQuery};
use crate::auth::OrgContext;
use crate::services::ontology::external_ids::{self, Target};
use crate::services::ontology::{self as onto};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/ontology")
        .add("/objects/{id}/external-ids", get(list_object))
        .add(
            "/objects/{id}/external-ids/{system}",
            axum::routing::put(put_object).delete(delete_object),
        )
        .add("/links/{id}/external-ids", get(list_link))
        .add(
            "/links/{id}/external-ids/{system}",
            axum::routing::put(put_link).delete(delete_link),
        )
        .add("/external-ids", get(resolve))
}

/// OpenAPI paths of this controller (merged by `crate::openapi::spec`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(
            list_object,
            put_object,
            delete_object,
            list_link,
            put_link,
            delete_link,
            resolve
        ),
        components(schemas(TargetKind))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

async fn list(
    ctx: &AppContext,
    org: &OrgContext,
    target: Target,
    q: &PageQuery,
) -> Result<Response> {
    let path = match target {
        Target::Object(id) => format!("/api/v1/ontology/objects/{id}/external-ids"),
        Target::Link(id) => format!("/api/v1/ontology/links/{id}/external-ids"),
    };
    paged(
        &path,
        &[],
        q,
        external_ids::list(&ctx.db, org.org.id, target).await,
    )
}

async fn put(
    ctx: &AppContext,
    org: &OrgContext,
    target: Target,
    system: &str,
    input: &ExternalIdInput,
) -> Result<Response> {
    let r: onto::Result<_> = async {
        let txn = ctx.db.begin().await?;
        let v = external_ids::put(&txn, org.org.id, &actor(org), target, system, input).await?;
        txn.commit().await?;
        Ok(v)
    }
    .await;
    reply(r)
}

async fn delete(
    ctx: &AppContext,
    org: &OrgContext,
    target: Target,
    system: &str,
) -> Result<Response> {
    match external_ids::delete(&ctx.db, org.org.id, &actor(org), target, system).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/external-ids",
    tag = "ontology",
    operation_id = "ontology_objects_external_ids_list",
    summary = "List the external ids of an object",
    description = "The ids this object carries in outside systems, one per system (D369). Paginated (`limit`/`offset`). Needs `ontology:read`.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<ExternalIdView>),
        (status = 403, description = "`access-denied`, or `marking-required`: the object carries a marking the caller is not cleared for", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    list(&ctx, &org, Target::Object(id), &q).await
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/objects/{id}/external-ids/{system}",
    tag = "ontology",
    operation_id = "ontology_objects_external_ids_put",
    summary = "Set the external id of an object",
    description = "Writes or replaces the id this object carries in `system` (D369). With `expected_version`, the stored version must be that one. An archived object holding the same id gives it up. Needs `ontology:write` and the type's write role.",
    params(
        ("id" = String, Path, format = "uuid", description = "Object id (UUID)"),
        ("system" = String, Path, description = "Key of the outside system (lowercase key)")
    ),
    request_body = ExternalIdInput,
    responses(
        (status = 200, body = ExternalIdView),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `ontology-write-forbidden` or `marking-required`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-external-id-taken` (a live object holds it), `ontology-external-version-conflict` (args.current), `ontology-erased`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn put_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, system)): Path<(String, String)>,
    Json(input): Json<ExternalIdInput>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    put(&ctx, &org, Target::Object(id), &system, &input).await
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/objects/{id}/external-ids/{system}",
    tag = "ontology",
    operation_id = "ontology_objects_external_ids_delete",
    summary = "Remove the external id of an object",
    description = "Removes the id this object carries in `system` (D369). 204 with no body. Needs `ontology:delete` and the type's write role.",
    params(
        ("id" = String, Path, format = "uuid", description = "Object id (UUID)"),
        ("system" = String, Path, description = "Key of the outside system")
    ),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "Invalid `system`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `ontology-write-forbidden` or `marking-required`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-erased`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn delete_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, system)): Path<(String, String)>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    delete(&ctx, &org, Target::Object(id), &system).await
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/links/{id}/external-ids",
    tag = "ontology",
    operation_id = "ontology_links_external_ids_list",
    summary = "List the external ids of a link",
    description = "The ids this link carries in outside systems, one per system (D369). Paginated (`limit`/`offset`). Needs `ontology:read`.",
    params(("id" = i64, Path, description = "Link id"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<ExternalIdView>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list_link(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    list(&ctx, &org, Target::Link(id), &q).await
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/links/{id}/external-ids/{system}",
    tag = "ontology",
    operation_id = "ontology_links_external_ids_put",
    summary = "Set the external id of a link",
    description = "Writes or replaces the id this link carries in `system` (D369). With `expected_version`, the stored version must be that one. A closed link holding the same id gives it up. Needs `ontology:write`.",
    params(
        ("id" = i64, Path, description = "Link id"),
        ("system" = String, Path, description = "Key of the outside system (lowercase key)")
    ),
    request_body = ExternalIdInput,
    responses(
        (status = 200, body = ExternalIdView),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-external-id-taken` (an open link holds it), `ontology-external-version-conflict` (args.current)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn put_link(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, system)): Path<(i64, String)>,
    Json(input): Json<ExternalIdInput>,
) -> Result<Response> {
    put(&ctx, &org, Target::Link(id), &system, &input).await
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/links/{id}/external-ids/{system}",
    tag = "ontology",
    operation_id = "ontology_links_external_ids_delete",
    summary = "Remove the external id of a link",
    description = "Removes the id this link carries in `system` (D369). 204 with no body. Needs `ontology:delete`.",
    params(
        ("id" = i64, Path, description = "Link id"),
        ("system" = String, Path, description = "Key of the outside system")
    ),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "Invalid `system`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn delete_link(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, system)): Path<(i64, String)>,
) -> Result<Response> {
    delete(&ctx, &org, Target::Link(id), &system).await
}

/// What a resolution names.
#[derive(Debug, Clone, Copy, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum TargetKind {
    #[default]
    Object,
    Link,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ResolveQuery {
    /// Key of the outside system.
    system: String,
    /// Id in that system.
    external_id: String,
    /// `object` (default) or `link`.
    #[serde(default)]
    kind: TargetKind,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/external-ids",
    tag = "ontology",
    operation_id = "ontology_external_ids_resolve",
    summary = "Resolve an external id",
    description = "The object (`object_id`) or link (`link_id`) of the organisation that carries `external_id` in `system` (D369). Needs `ontology:read`.",
    params(ResolveQuery),
    responses(
        (status = 200, body = ExternalIdView),
        (status = 400, description = "Invalid `system` or `external_id`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`, also for an object the caller is not cleared to read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn resolve(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<ResolveQuery>,
) -> Result<Response> {
    let link = matches!(q.kind, TargetKind::Link);
    let v = match external_ids::resolve(&ctx.db, org.org.id, &q.system, &q.external_id, link).await
    {
        Ok(v) => v,
        Err(e) => return onto_error(e),
    };
    // A marked object the caller may not read is not revealed (D801).
    if let Some(id) = v
        .object_id
        .as_deref()
        .and_then(|i| uuid::Uuid::parse_str(i).ok())
    {
        if hidden_object(&ctx, &org, id).await.is_some() {
            return onto_error(onto::OntologyError::NotFound);
        }
    }
    reply(Ok(v))
}
