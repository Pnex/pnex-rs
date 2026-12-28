//! `/api/v1/manifests` — the YAML form of the configuration objects (api.md §3.5).

use axum::http::{HeaderMap, StatusCode};
use loco_rs::prelude::*;
use pnex_api_contract::kinds::KINDS;
use pnex_core::err_codes;
use pnex_core::manifest::{ManifestApply, ManifestApproval, ManifestLaunch, ManifestText};
use pnex_manifests::{manifest_of, Shape};

use crate::auth::{AuthUser, OrgContext};
use crate::services::compute_limits::{busy_error, Saturated};
use crate::services::manifest_launches::{self as launches, LaunchError};
use crate::services::manifests::{self, Caller, Refused, TooLarge, READ};
use crate::services::mcp::AppRouter;

/// What the engine refused: the answer of the route it played, as it is.
fn refused(e: anyhow::Error) -> Result<Response> {
    if let Some(s) = e.downcast_ref::<Saturated>() {
        return Err(busy_error(*s));
    }
    if e.is::<TooLarge>() {
        return Err(crate::controllers::coded_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            err_codes::MANIFEST_TOO_LARGE,
            "The object, or the lists it refers to, hold too much to write its manifest here.",
            None,
        ));
    }
    match e.downcast::<Refused>() {
        Ok(r) => Ok((r.status, axum::Json(r.body)).into_response()),
        Err(e) => {
            tracing::error!("manifest: {e:#}");
            Err(Error::InternalServerError)
        }
    }
}

/// The manifest of one object.
#[utoipa::path(
    get,
    path = "/api/v1/manifests/{kind}/{name}",
    tag = "manifests",
    operation_id = "manifests_get",
    summary = "Read an object as a YAML manifest",
    description = "The object as `pnex get <kind> <name>` prints it: `apiVersion`, `kind`, `metadata.name`, `metadata.org` (the name of the organisation), `spec`. Other objects are named instead of given by id, and a secret is a vault name, never a value. The object is read with the caller's rights on its own routes. 404 `manifest-none` for an unknown kind or object, and for an object of a pack or managed by PneX, which no manifest can write. 413 `manifest-too-large` past 16 MiB read or 20 seconds, 503 `server-busy` when too many are read at once.",
    params(
        ("kind" = String, Path, description = "Kind of the object, e.g. `Flow`"),
        ("name" = String, Path, description = "Its `metadata.name`, or its id"),
        ("X-Org-Id" = i64, Header, description = "Organisation of the object")
    ),
    responses((status = 200, description = "The manifest", body = ManifestText)),
    security(("bearer" = []))
)]
#[debug_handler(state = AppContext)]
async fn get(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    headers: HeaderMap,
    Path((kind, name)): Path<(String, String)>,
) -> Result<Response> {
    let none = || {
        crate::controllers::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::MANIFEST_NONE,
            "No manifest for this object: it does not exist, or a pack or PneX manages it.",
            None,
        )
    };
    let Some(k) = KINDS.iter().find(|k| k.kind == kind) else {
        return Err(none());
    };
    // The calls below check the membership: the name goes out only with an object they read.
    let id = headers.get(manifests::ORG_HEADER);
    let org_name = match id.and_then(|v| v.to_str().ok()?.parse().ok()) {
        Some(id) => manifests::org_name(&ctx.db, id).await?,
        None => None,
    };
    let read = manifests::with_org(router, Caller::Request(headers), READ, move |org| {
        org.name = org_name;
        let shape = Shape::new(&org.contract, k.kind)?;
        let Some(live) = org.find_any(&shape, &name)? else {
            return Ok(None);
        };
        Ok(Some(ManifestText {
            kind: k.kind.to_string(),
            name: shape.name_of(&live).unwrap_or_default(),
            document: manifest_of(org, &shape, &live)?,
        }))
    });
    match read.await {
        Ok(Some(text)) => format::json(text),
        Ok(None) => Err(none()),
        Err(e) => refused(e),
    }
}

pub(super) fn launch_error(e: LaunchError) -> Result<Response> {
    let coded = |status, code: &str, text: &str, args| {
        Err(crate::controllers::coded_error(status, code, text, args))
    };
    let detail = |d: String| Some(serde_json::json!({ "detail": d }));
    match e {
        LaunchError::Ontology(e) => super::ontology::onto_error(e),
        LaunchError::Denied(p) => Err(crate::auth::access_denied(p)),
        LaunchError::Busy(s) => Err(busy_error(s)),
        LaunchError::Invalid(d) => coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::MANIFEST_INVALID,
            &format!("These manifests cannot be applied: {d}"),
            detail(d.clone()),
        ),
        LaunchError::Failed(d) => coded(
            StatusCode::CONFLICT,
            err_codes::MANIFEST_APPLY_FAILED,
            &format!("The apply stopped; what was written before stays: {d}"),
            detail(d.clone()),
        ),
        LaunchError::TooLarge => coded(
            StatusCode::PAYLOAD_TOO_LARGE,
            err_codes::MANIFEST_TOO_LARGE,
            "The documents, or the lists they refer to, hold too much for one launch: split it.",
            None,
        ),
        LaunchError::Full => coded(
            StatusCode::CONFLICT,
            err_codes::MANIFEST_LAUNCHES_FULL,
            "Too many of these launches wait for a decision: decide some first.",
            None,
        ),
        LaunchError::Applying => coded(
            StatusCode::CONFLICT,
            err_codes::MANIFEST_APPLYING,
            "These manifests are being applied right now.",
            None,
        ),
        LaunchError::KindRefused(kind) => coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::MANIFEST_KIND_REFUSED,
            &format!("The assistant may not write a {kind}: a person writes it."),
            Some(serde_json::json!({ "kind": kind })),
        ),
        LaunchError::Changed => coded(
            StatusCode::CONFLICT,
            err_codes::MANIFEST_CHANGED,
            "The organisation changed since these differences were shown: read them again, then decide.",
            None,
        ),
        LaunchError::Internal(e) => {
            tracing::error!("manifest launch: {e}");
            Err(Error::InternalServerError)
        }
    }
}

/// Applies manifests as a service account.
#[utoipa::path(
    post,
    path = "/api/v1/manifests/apply",
    tag = "manifests",
    operation_id = "manifests_apply",
    summary = "Apply YAML manifests from a machine",
    description = "For the access key of a service account; a person applies with their own rights (`pnex apply`) and gets 403 `access-key-required`. Files one request for all the documents, with their differences, and the setting of the service account decides who accepts it: a person by default, a validator agent, several steps, or nobody (`automatic`). Accepted by a person, it writes with that person's rights; accepted by a validator or automatically, with the roles of the service account. A document whose `metadata.org` names another organisation than that of the service account is refused. What those roles do not allow, and access and roles (`Role`, `Team`, `ServiceAccount`), always wait for a person. Deletes nothing and deploys no flow. `unchanged` files nothing; the same documents sent again while they wait answer the same request. The documents are kept encrypted and erased with the decision. Needs `manifests:apply`.",
    request_body = ManifestApply,
    responses(
        (status = 200, description = "The launch: `state` says whether it waits, was applied or failed", body = ManifestLaunch),
        (status = 403, description = "`access-key-required`, or missing permission (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`manifest-launches-full`: 20 launches of this account wait already", body = crate::openapi::ErrorDetail),
        (status = 413, description = "`manifest-too-large`: more than 1 MiB, or too much to compare", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`manifest-invalid`: unknown kind, field or name, or another organisation, with `args.detail`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
#[debug_handler(state = AppContext)]
async fn apply(
    State(ctx): State<AppContext>,
    org: OrgContext,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    Json(body): Json<ManifestApply>,
) -> Result<Response> {
    let Some(sp) = &org.auth.service else {
        return Err(crate::controllers::coded_error(
            StatusCode::FORBIDDEN,
            err_codes::ACCESS_KEY_REQUIRED,
            "Only the access key of a service account launches an apply here.",
            None,
        ));
    };
    let reason = body.reason.as_deref().unwrap_or_default().trim();
    if reason.chars().count() > pnex_core::ontology::proposal::REASON_MAX || reason.contains('\0') {
        return Ok(super::field_error("reason", err_codes::FIELD_INVALID));
    }
    let name = org.auth.user.full_name.clone().unwrap_or_default();
    let filed = launches::file(
        &ctx,
        router,
        sp,
        (org.auth.user.id, &name),
        &org.grants,
        body.document,
        reason,
    );
    match filed.await {
        Ok(v) => format::json(launches::masked(v, |p| org.can(p))),
        Err(e) => launch_error(e),
    }
}

/// One launch.
#[utoipa::path(
    get,
    path = "/api/v1/manifests/launches/{id}",
    tag = "manifests",
    operation_id = "manifests_launches_get",
    summary = "Read a launch of manifests",
    description = "The differences of a launch sent by a service account, what the last try wrote and why it stopped. `id` is the proposal. The lines of a kind the caller may not read are left out. Needs `proposals:read`.",
    params(("id" = String, Path, format = "uuid", description = "Proposal id")),
    responses(
        (status = 200, body = ManifestLaunch),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
#[debug_handler(state = AppContext)]
async fn launch(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = super::ontology::parse_uuid(&id)?;
    match launches::view(&ctx.db, org.org.id, id).await {
        Ok(v) => format::json(launches::masked(v, |p| org.can(p))),
        Err(e) => launch_error(e),
    }
}

/// Who decides.
#[utoipa::path(
    get,
    path = "/api/v1/manifests/approvals/{id}",
    tag = "manifests",
    operation_id = "manifests_approvals_get",
    summary = "Read who decides when a service account applies manifests",
    description = "The setting of one service account; without one, a person decides. Needs `manifests:manage`.",
    params(("id" = String, Path, format = "uuid", description = "Service account id")),
    responses(
        (status = 200, body = ManifestApproval),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
#[debug_handler(state = AppContext)]
async fn approval(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = super::ontology::parse_uuid(&id)?;
    match launches::approval(&ctx.db, org.org.id, id).await {
        Ok(v) => format::json(v),
        Err(e) => launch_error(e),
    }
}

/// Chooses who decides.
#[utoipa::path(
    put,
    path = "/api/v1/manifests/approvals/{id}",
    tag = "manifests",
    operation_id = "manifests_approvals_set",
    summary = "Choose who decides when a service account applies manifests",
    description = "Replaces the setting, for the launches to come: those that wait keep their steps. `automatic` applies at once with the roles of the service account. A step may be a validator agent, first only. Needs `manifests:manage`.",
    params(("id" = String, Path, format = "uuid", description = "Service account id")),
    request_body = ManifestApproval,
    responses(
        (status = 200, body = ManifestApproval),
        (status = 400, description = "Unknown member, team, role or agent, or an impossible delay (`routing.<field>`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
#[debug_handler(state = AppContext)]
async fn set_approval(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(body): Json<ManifestApproval>,
) -> Result<Response> {
    let id = super::ontology::parse_uuid(&id)?;
    match launches::set_approval(&ctx.db, org.org.id, id, &body).await {
        Ok(()) => format::json(body),
        Err(e) => launch_error(e),
    }
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(get, apply, launch, approval, set_approval))]
    struct Api;
    <Api as utoipa::OpenApi>::openapi()
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/manifests")
        .add("/apply", axum::routing::post(apply))
        .add("/launches/{id}", axum::routing::get(launch))
        .add(
            "/approvals/{id}",
            axum::routing::get(approval).put(set_approval),
        )
        .add("/{kind}/{name}", axum::routing::get(get))
}
