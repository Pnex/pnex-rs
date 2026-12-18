//! `/api/v1/manifests` — the YAML form of the configuration objects (api.md §3.5).

use axum::http::{HeaderMap, StatusCode};
use loco_rs::prelude::*;
use pnex_api_contract::kinds::KINDS;
use pnex_core::err_codes;
use pnex_core::manifest::ManifestText;
use pnex_manifests::{manifest_of, Shape};

use crate::auth::AuthUser;
use crate::services::compute_limits::{busy_error, Saturated};
use crate::services::manifests::{self, Refused, TooLarge};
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
    description = "The object as `pnex get <kind> <name>` prints it: `apiVersion`, `kind`, `metadata.name`, `spec`. Other objects are named instead of given by id, and a secret is a vault name, never a value. The object is read with the caller's rights on its own routes. 404 `manifest-none` for an unknown kind or object, and for an object of a pack or managed by PneX, which no manifest can write. 413 `manifest-too-large` past 16 MiB read or 20 seconds, 503 `server-busy` when too many are read at once.",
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
    let read = manifests::with_org(router, &headers, move |org| {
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

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(get))]
    struct Api;
    <Api as utoipa::OpenApi>::openapi()
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/manifests")
        .add("/{kind}/{name}", axum::routing::get(get))
}
