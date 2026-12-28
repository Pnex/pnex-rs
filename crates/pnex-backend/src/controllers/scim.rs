//! SCIM 2.0 server of each org (iam.md §17, D1573–D1577): the directory adds, changes and
//! removes people with its token. Its answers and refusals keep the SCIM form (RFC 7644
//! §3.12), which directories read. The Access page reads the state and issues the token.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::{get, post, put};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::services::directory::{self, DirError, DirectoryState, GroupView};

const SCIM: &str = "application/scim+json";
/// People in one page of a list, at most.
const PAGE_MAX: u64 = 200;

pub fn routes() -> Routes {
    Routes::new()
        .add("/scim/v2/ServiceProviderConfig", get(provider_config))
        .add("/scim/v2/Users", get(users_list).post(users_create))
        .add(
            "/scim/v2/Users/{id}",
            get(users_get)
                .put(users_replace)
                .patch(users_patch)
                .delete(users_delete),
        )
        .add("/scim/v2/Groups", get(groups_list).post(groups_create))
        .add(
            "/scim/v2/Groups/{id}",
            get(groups_get)
                .put(groups_replace)
                .patch(groups_patch)
                .delete(groups_delete),
        )
        .add(
            "/api/v1/iam/directory",
            get(directory_get).patch(directory_update),
        )
        .add("/api/v1/iam/directory/groups", get(directory_groups))
        .add(
            "/api/v1/iam/directory/groups/{id}",
            put(directory_group_role),
        )
        .add(
            "/api/v1/iam/directory/token",
            post(directory_token_issue).delete(directory_token_revoke),
        )
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(
            provider_config,
            users_list,
            users_create,
            users_get,
            users_replace,
            users_patch,
            users_delete,
            groups_list,
            groups_create,
            groups_get,
            groups_replace,
            groups_patch,
            groups_delete,
            directory_get,
            directory_groups,
            directory_group_role,
            directory_update,
            directory_token_issue,
            directory_token_revoke
        ),
        components(schemas(
            DirectoryState,
            DirectoryUpdate,
            DirectoryToken,
            GroupView,
            GroupRole
        ))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn scim(status: StatusCode, body: Value) -> Response {
    (status, [(header::CONTENT_TYPE, SCIM)], body.to_string()).into_response()
}

/// A refusal in the SCIM form (RFC 7644 §3.12).
fn scim_error(status: StatusCode, scim_type: Option<&str>, detail: &str) -> Response {
    let mut body = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
        "status": status.as_u16().to_string(),
        "detail": detail,
    });
    if let Some(t) = scim_type {
        body["scimType"] = t.into();
    }
    scim(status, body)
}

fn refused(e: DirError) -> Response {
    match e {
        DirError::Taken => scim_error(
            StatusCode::CONFLICT,
            Some("uniqueness"),
            "A person or a group of the directory already has this name.",
        ),
        DirError::NotFound => scim_error(StatusCode::NOT_FOUND, None, "No such resource."),
        DirError::Invalid("filter") => scim_error(
            StatusCode::BAD_REQUEST,
            Some("invalidFilter"),
            "Only userName eq or externalId eq filters are supported.",
        ),
        DirError::Invalid(field) => scim_error(
            StatusCode::BAD_REQUEST,
            Some("invalidValue"),
            &format!("Invalid {field}."),
        ),
        DirError::Owner => scim_error(
            StatusCode::CONFLICT,
            Some("mutability"),
            "The person is an owner of the organization: an owner removes them in PNeX.",
        ),
        DirError::Db(e) => {
            tracing::error!(error = %e, "directory write failed");
            scim_error(StatusCode::INTERNAL_SERVER_ERROR, None, "Internal error.")
        }
    }
}

/// The org of the directory token, or the refusal to answer.
async fn directory_org(
    ctx: &AppContext,
    headers: &HeaderMap,
) -> std::result::Result<i64, Response> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let found = match token {
        Some(t) => directory::authenticate(&ctx.db, t).await,
        None => Ok(None),
    };
    match found {
        Ok(Some(org)) => Ok(org),
        Ok(None) => Err(scim_error(
            StatusCode::UNAUTHORIZED,
            None,
            "Unknown or revoked directory token.",
        )),
        Err(e) => Err(refused(DirError::Db(e))),
    }
}

/// Removes the membership a removal of the directory ends (D1576).
async fn remove(
    ctx: &AppContext,
    org_id: i64,
    user: Option<i64>,
) -> std::result::Result<(), Response> {
    let Some(user_id) = user else {
        return Ok(());
    };
    let member = crate::models::_entities::organization_members::Entity::find()
        .filter(
            Condition::all()
                .add(crate::models::_entities::organization_members::Column::OrgId.eq(org_id))
                .add(crate::models::_entities::organization_members::Column::UserId.eq(user_id)),
        )
        .one(&ctx.db)
        .await
        .map_err(|e| refused(DirError::Db(e)))?;
    if let Some(m) = member {
        super::orgs::remove_membership(&ctx.db, m)
            .await
            .map_err(|_| scim_error(StatusCode::INTERNAL_SERVER_ERROR, None, "Internal error."))?;
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/scim/v2/ServiceProviderConfig",
    tag = "scim",
    operation_id = "scim_provider_config",
    summary = "What the SCIM server of the org supports",
    description = "Called by the directory of the org with its SCIM token (RFC 7643 §5): PATCH, filters on userName and externalId, no bulk, no sort, no change password.",
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 401, description = "SCIM error: unknown or revoked token")
    ),
    security(("bearer" = []))
)]
async fn provider_config(State(ctx): State<AppContext>, headers: HeaderMap) -> Result<Response> {
    if let Err(r) = directory_org(&ctx, &headers).await {
        return Ok(r);
    }
    Ok(scim(
        StatusCode::OK,
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
            "patch": {"supported": true},
            "bulk": {"supported": false, "maxOperations": 0, "maxPayloadSize": 0},
            "filter": {"supported": true, "maxResults": PAGE_MAX},
            "changePassword": {"supported": false},
            "sort": {"supported": false},
            "etag": {"supported": false},
            "authenticationSchemes": [{
                "type": "oauthbearertoken",
                "name": "Directory token",
                "description": "The SCIM token issued on the Access page of the organization.",
            }],
        }),
    ))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in = Query)]
struct ListQuery {
    /// `userName eq "…"` or `externalId eq "…"`.
    filter: Option<String>,
    /// First person, from 1.
    start_index: Option<u64>,
    /// People in the page, 200 at most.
    count: Option<u64>,
}

#[utoipa::path(
    get,
    path = "/scim/v2/Users",
    tag = "scim",
    operation_id = "scim_users_list",
    summary = "List the people of the directory",
    description = "Called by the directory with its SCIM token: the people it sent to this org, in the SCIM ListResponse form, filtered by userName or externalId.",
    params(ListQuery),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidFilter`"),
        (status = 401, description = "SCIM error: unknown or revoked token")
    ),
    security(("bearer" = []))
)]
async fn users_list(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let filter = match q.filter.as_deref().map(directory::parse_filter).transpose() {
        Ok(f) => f,
        Err(e) => return Ok(refused(e)),
    };
    let start = q.start_index.unwrap_or(1).max(1);
    let count = q.count.unwrap_or(100).min(PAGE_MAX);
    match directory::list(&ctx.db, org, filter.as_ref(), start, count).await {
        Ok((total, users)) => Ok(scim(
            StatusCode::OK,
            json!({
                "schemas": ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
                "totalResults": total,
                "startIndex": start,
                "itemsPerPage": users.len(),
                "Resources": users.iter().map(directory::resource).collect::<Vec<_>>(),
            }),
        )),
        Err(e) => Ok(refused(DirError::Db(e))),
    }
}

#[utoipa::path(
    post,
    path = "/scim/v2/Users",
    tag = "scim",
    operation_id = "scim_users_create",
    summary = "The directory adds a person",
    description = "Called by the directory with its SCIM token. The userName (or the primary email) is the address the person signs in with. An active person is proposed in To validate, unless the org chose automatic; once accepted, they join as a viewer at their next sign-in with that verified address (D1575).",
    request_body(content = Object, content_type = "application/scim+json"),
    responses(
        (status = 201, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidValue`"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 409, description = "SCIM error `uniqueness`")
    ),
    security(("bearer" = []))
)]
async fn users_create(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let created = match directory::parse_user(&body) {
        Ok(input) => directory::create(&ctx.db, org, input).await,
        Err(e) => Err(e),
    };
    Ok(match created {
        Ok(u) => scim(StatusCode::CREATED, directory::resource(&u)),
        Err(e) => refused(e),
    })
}

#[utoipa::path(
    get,
    path = "/scim/v2/Users/{id}",
    tag = "scim",
    operation_id = "scim_users_get",
    summary = "Read a person of the directory",
    description = "Called by the directory with its SCIM token.",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such person")
    ),
    security(("bearer" = []))
)]
async fn users_get(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return Ok(refused(DirError::NotFound));
    };
    Ok(match directory::get(&ctx.db, org, id).await {
        Ok(u) => scim(StatusCode::OK, directory::resource(&u)),
        Err(e) => refused(e),
    })
}

async fn change(
    ctx: &AppContext,
    headers: &HeaderMap,
    id: &str,
    change: std::result::Result<directory::UserChange, DirError>,
) -> Response {
    let org = match directory_org(ctx, headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let Ok(id) = Uuid::parse_str(id) else {
        return refused(DirError::NotFound);
    };
    let updated = match change {
        Ok(c) => directory::update(&ctx.db, org, id, c).await,
        Err(e) => Err(e),
    };
    match updated {
        Ok((u, removed)) => match remove(ctx, org, removed).await {
            Ok(()) => scim(StatusCode::OK, directory::resource(&u)),
            Err(r) => r,
        },
        Err(e) => refused(e),
    }
}

#[utoipa::path(
    put,
    path = "/scim/v2/Users/{id}",
    tag = "scim",
    operation_id = "scim_users_replace",
    summary = "The directory replaces a person",
    description = "Called by the directory with its SCIM token. The userName stays as created. `active: false` removes the person from the org at once (D1576), except an owner (409 `mutability`); back to true asks again for a decision.",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    request_body(content = Object, content_type = "application/scim+json"),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidValue`"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such person"),
        (status = 409, description = "SCIM error `mutability`: an owner")
    ),
    security(("bearer" = []))
)]
async fn users_replace(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Response> {
    let c = directory::parse_user(&body).map(|u| directory::UserChange {
        external_id: Some(u.external_id),
        display_name: Some(u.display_name),
        active: Some(u.active),
    });
    Ok(change(&ctx, &headers, &id, c).await)
}

#[utoipa::path(
    patch,
    path = "/scim/v2/Users/{id}",
    tag = "scim",
    operation_id = "scim_users_patch",
    summary = "The directory changes a person",
    description = "Called by the directory with its SCIM token: replace or add of active, displayName or externalId (RFC 7644 §3.5.2). `active: false` removes the person from the org at once (D1576), except an owner (409 `mutability`).",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    request_body(content = Object, content_type = "application/scim+json"),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidValue`"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such person"),
        (status = 409, description = "SCIM error `mutability`: an owner")
    ),
    security(("bearer" = []))
)]
async fn users_patch(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Response> {
    Ok(change(&ctx, &headers, &id, directory::parse_patch(&body)).await)
}

#[utoipa::path(
    delete,
    path = "/scim/v2/Users/{id}",
    tag = "scim",
    operation_id = "scim_users_delete",
    summary = "The directory removes a person",
    description = "Called by the directory with its SCIM token. The person leaves the org at once (D1576), except an owner (409 `mutability`); what they wrote stays, under their name.",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    responses(
        (status = 204, description = "Removed"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such person"),
        (status = 409, description = "SCIM error `mutability`: an owner")
    ),
    security(("bearer" = []))
)]
async fn users_delete(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return Ok(refused(DirError::NotFound));
    };
    Ok(match directory::delete(&ctx.db, org, id).await {
        Ok(removed) => match remove(&ctx, org, removed).await {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(r) => r,
        },
        Err(e) => refused(e),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/iam/directory",
    tag = "iam",
    operation_id = "iam_directory_get",
    summary = "State of the directory of the org",
    description = "Whether a SCIM token is issued, whether additions need a decision, and how many people the directory sent. Owner or admin.",
    responses((status = 200, body = DirectoryState)),
    security(("bearer" = [], "org" = []))
)]
async fn directory_get(State(ctx): State<AppContext>, org: OrgContext) -> Result<Response> {
    format::json(directory::state(&ctx.db, org.org.id).await?)
}

/// Who decides on the people the directory adds.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
struct DirectoryUpdate {
    /// True: they join without a decision (`autonomous`, D563). False: a person decides.
    automatic: bool,
}

#[utoipa::path(
    patch,
    path = "/api/v1/iam/directory",
    tag = "iam",
    operation_id = "iam_directory_update",
    summary = "Choose who decides on additions",
    description = "Additions of the directory wait in To validate by default; automatic lets them join without a decision. Removals always apply at once. Owner or admin.",
    request_body = DirectoryUpdate,
    responses((status = 200, body = DirectoryState)),
    security(("bearer" = [], "org" = []))
)]
async fn directory_update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<DirectoryUpdate>,
) -> Result<Response> {
    directory::set_automatic(&ctx.db, org.org.id, org.auth.user.id, input.automatic).await?;
    format::json(directory::state(&ctx.db, org.org.id).await?)
}

/// A SCIM token, shown once.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
struct DirectoryToken {
    token: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/iam/directory/token",
    tag = "iam",
    operation_id = "iam_directory_token_issue",
    summary = "Issue the SCIM token of the directory",
    description = "A new token replaces the previous one at once. It is shown once; PNeX keeps its hash only. Owner or admin.",
    responses((status = 201, body = DirectoryToken)),
    security(("bearer" = [], "org" = []))
)]
async fn directory_token_issue(State(ctx): State<AppContext>, org: OrgContext) -> Result<Response> {
    let token = directory::issue_token(&ctx.db, org.org.id, org.auth.user.id).await?;
    Ok((StatusCode::CREATED, format::json(DirectoryToken { token })).into_response())
}

#[utoipa::path(
    delete,
    path = "/api/v1/iam/directory/token",
    tag = "iam",
    operation_id = "iam_directory_token_revoke",
    summary = "Revoke the SCIM token of the directory",
    description = "The directory can no longer call. The people it sent stay members. Owner or admin.",
    responses((status = 204, description = "Revoked")),
    security(("bearer" = [], "org" = []))
)]
async fn directory_token_revoke(
    State(ctx): State<AppContext>,
    org: OrgContext,
) -> Result<Response> {
    directory::revoke_token(&ctx.db, org.org.id, org.auth.user.id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn group_id(id: &str) -> std::result::Result<Uuid, Response> {
    Uuid::parse_str(id).map_err(|_| refused(DirError::NotFound))
}

#[utoipa::path(
    get,
    path = "/scim/v2/Groups",
    tag = "scim",
    operation_id = "scim_groups_list",
    summary = "List the groups of the directory",
    description = "Called by the directory with its SCIM token: its groups in this org, filtered by displayName or externalId.",
    params(ListQuery),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidFilter`"),
        (status = 401, description = "SCIM error: unknown or revoked token")
    ),
    security(("bearer" = []))
)]
async fn groups_list(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let filter = match q.filter.as_deref().map(directory::parse_filter).transpose() {
        Ok(f) => f,
        Err(e) => return Ok(refused(e)),
    };
    let start = q.start_index.unwrap_or(1).max(1);
    let count = q.count.unwrap_or(100).min(PAGE_MAX);
    match directory::list_groups(&ctx.db, org, filter.as_ref(), start, count).await {
        Ok((total, groups)) => Ok(scim(
            StatusCode::OK,
            json!({
                "schemas": ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
                "totalResults": total,
                "startIndex": start,
                "itemsPerPage": groups.len(),
                "Resources": groups.iter().map(directory::group_resource).collect::<Vec<_>>(),
            }),
        )),
        Err(e) => Ok(refused(DirError::Db(e))),
    }
}

#[utoipa::path(
    post,
    path = "/scim/v2/Groups",
    tag = "scim",
    operation_id = "scim_groups_create",
    summary = "The directory adds a group",
    description = "Called by the directory with its SCIM token. A group gives no role until an owner or admin chooses one on the Access page (D1577).",
    request_body(content = Object, content_type = "application/scim+json"),
    responses(
        (status = 201, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidValue`"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 409, description = "SCIM error `uniqueness`")
    ),
    security(("bearer" = []))
)]
async fn groups_create(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let created = match directory::parse_group(&body) {
        Ok(c) => directory::create_group(&ctx.db, org, c).await,
        Err(e) => Err(e),
    };
    Ok(match created {
        Ok(g) => scim(StatusCode::CREATED, directory::group_resource(&g)),
        Err(e) => refused(e),
    })
}

#[utoipa::path(
    get,
    path = "/scim/v2/Groups/{id}",
    tag = "scim",
    operation_id = "scim_groups_get",
    summary = "Read a group of the directory",
    description = "Called by the directory with its SCIM token.",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such group")
    ),
    security(("bearer" = []))
)]
async fn groups_get(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let id = match group_id(&id) {
        Ok(i) => i,
        Err(r) => return Ok(r),
    };
    Ok(match directory::get_group(&ctx.db, org, id).await {
        Ok(g) => scim(StatusCode::OK, directory::group_resource(&g)),
        Err(e) => refused(e),
    })
}

async fn change_group(
    ctx: &AppContext,
    headers: &HeaderMap,
    id: &str,
    change: std::result::Result<directory::GroupChange, DirError>,
) -> Response {
    let org = match directory_org(ctx, headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let id = match group_id(id) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let updated = match change {
        Ok(c) => directory::update_group(&ctx.db, org, id, c).await,
        Err(e) => Err(e),
    };
    match updated {
        Ok(g) => scim(StatusCode::OK, directory::group_resource(&g)),
        Err(e) => refused(e),
    }
}

#[utoipa::path(
    put,
    path = "/scim/v2/Groups/{id}",
    tag = "scim",
    operation_id = "scim_groups_replace",
    summary = "The directory replaces a group",
    description = "Called by the directory with its SCIM token: its name and its people. The role of its people follows the role the org gave the group.",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    request_body(content = Object, content_type = "application/scim+json"),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidValue`"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such group"),
        (status = 409, description = "SCIM error `uniqueness`")
    ),
    security(("bearer" = []))
)]
async fn groups_replace(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Response> {
    Ok(change_group(&ctx, &headers, &id, directory::parse_group(&body)).await)
}

#[utoipa::path(
    patch,
    path = "/scim/v2/Groups/{id}",
    tag = "scim",
    operation_id = "scim_groups_patch",
    summary = "The directory changes a group",
    description = "Called by the directory with its SCIM token: people added, removed or replaced, and the name (RFC 7644 §3.5.2). The role of its people follows the role the org gave the group.",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    request_body(content = Object, content_type = "application/scim+json"),
    responses(
        (status = 200, body = Object, content_type = "application/scim+json"),
        (status = 400, description = "SCIM error `invalidValue`"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such group"),
        (status = 409, description = "SCIM error `uniqueness`")
    ),
    security(("bearer" = []))
)]
async fn groups_patch(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Response> {
    Ok(change_group(&ctx, &headers, &id, directory::parse_group_patch(&body)).await)
}

#[utoipa::path(
    delete,
    path = "/scim/v2/Groups/{id}",
    tag = "scim",
    operation_id = "scim_groups_delete",
    summary = "The directory removes a group",
    description = "Called by the directory with its SCIM token. Its people stay members; their role follows their other groups.",
    params(("id" = String, Path, format = "uuid", description = "Id given by PNeX at the creation")),
    responses(
        (status = 204, description = "Removed"),
        (status = 401, description = "SCIM error: unknown or revoked token"),
        (status = 404, description = "SCIM error: no such group")
    ),
    security(("bearer" = []))
)]
async fn groups_delete(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    let org = match directory_org(&ctx, &headers).await {
        Ok(o) => o,
        Err(r) => return Ok(r),
    };
    let id = match group_id(&id) {
        Ok(i) => i,
        Err(r) => return Ok(r),
    };
    Ok(match directory::delete_group(&ctx.db, org, id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => refused(e),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/iam/directory/groups",
    tag = "iam",
    operation_id = "iam_directory_groups_list",
    summary = "Groups of the directory and the role each gives",
    description = "The groups the directory sent, their number of people and the role an owner or admin gave each. Owner or admin.",
    params(GroupsQuery),
    responses((status = 200, body = pnex_core::Paginated<GroupView>)),
    security(("bearer" = [], "org" = []))
)]
async fn directory_groups(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<GroupsQuery>,
) -> Result<Response> {
    let (_, groups) = directory::list_groups(&ctx.db, org.org.id, None, 1, 10_000).await?;
    super::pagination::paged(
        "/api/v1/iam/directory/groups",
        &[],
        super::pagination::PageParams::from(q.limit.as_deref(), q.offset.as_deref()),
        groups.iter().map(GroupView::from).collect(),
    )
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct GroupsQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

/// The role a group gives.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
struct GroupRole {
    /// `viewer`, `member` or `admin`; null gives none. Owner is never given by a group.
    role: Option<String>,
}

#[utoipa::path(
    put,
    path = "/api/v1/iam/directory/groups/{id}",
    tag = "iam",
    operation_id = "iam_directory_groups_set_role",
    summary = "Choose the role a group of the directory gives",
    description = "Once a group gives a role, the directory decides the role of its people: the highest their groups give, viewer without one. An owner keeps their role. Owner or admin.",
    params(("id" = String, Path, format = "uuid", description = "Group id")),
    request_body = GroupRole,
    responses(
        (status = 200, body = GroupView),
        (status = 400, description = "`field-invalid` on `role`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`directory-group-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn directory_group_role(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<GroupRole>,
) -> Result<Response> {
    let not_found = || {
        super::coded_error(
            StatusCode::NOT_FOUND,
            pnex_core::err_codes::DIRECTORY_GROUP_NOT_FOUND,
            "No such group of the directory.",
            None,
        )
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return Err(not_found());
    };
    let by = org.auth.user.id;
    match directory::set_group_role(&ctx.db, org.org.id, id, input.role.as_deref(), by).await {
        Ok(g) => format::json(GroupView::from(&g)),
        Err(DirError::Invalid(_)) => Ok(super::field_error(
            "role",
            pnex_core::err_codes::FIELD_INVALID,
        )),
        Err(DirError::NotFound) => Err(not_found()),
        Err(DirError::Db(e)) => Err(e.into()),
        Err(_) => Err(Error::InternalServerError),
    }
}
