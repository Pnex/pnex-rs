//! `/api/v1/kits` — the catalogue of the hub of kits (hub.md §3.8, D1517–D1520), and
//! `/api/v1/system/hub`, where a platform admin sets where it is read, or turns it off.
//! Org from the principal (R1), permissions applied by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::Json;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::kits::{
    HubSource, HubSourceUpdate, KitDetail, KitNeed, KitObject, KitPack, KitParam, KitSlot,
    KitSummary,
};
use pnex_manifests::kit::semver;
use pnex_manifests::Shape;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use crate::auth::{OrgContext, PlatformAdmin};
use crate::controllers::pagination::{self, PageQuery};
use crate::controllers::secrets::{keyring, store_error};
use crate::models::_entities::packs;
use crate::services::hub::{self, HubKit, ReadError, SetError, TokenChange};
use crate::services::manifests::{self, Caller, READ};
use crate::services::mcp::AppRouter;

const PATH: &str = "/api/v1/kits";

pub fn routes() -> Routes {
    Routes::new()
        .add(PATH, get(list))
        .add("/api/v1/kits/{name}", get(one))
        .add("/api/v1/system/hub", get(source_get).put(source_put))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list, one, source_get, source_put))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn read_error(e: ReadError) -> Error {
    let (code, text) = match e {
        ReadError::Off => (
            err_codes::KIT_HUB_OFF,
            "The platform turned the hub of kits off: install a kit from a folder with `pnex kit install`.",
        ),
        ReadError::Unreachable => (
            err_codes::KIT_HUB_UNREACHABLE,
            "The hub of kits did not answer. The rest of PNeX works as usual.",
        ),
    };
    crate::controllers::coded_error(StatusCode::SERVICE_UNAVAILABLE, code, text, None)
}

async fn catalogue(ctx: &AppContext) -> Result<std::sync::Arc<hub::Catalogue>> {
    let ring = keyring(ctx).map_err(|e| {
        tracing::error!("hub keyring: {e:?}");
        Error::InternalServerError
    })?;
    hub::catalogue(&ctx.db, &ring).await.map_err(read_error)
}

fn summary(k: &HubKit, commit: &str) -> KitSummary {
    let s = &k.kit.spec;
    let version = pnex_manifests::kit::server_version(&crate::app::app_version()).ok();
    let description = k
        .readme
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or_default()
        .to_string();
    KitSummary {
        name: k.kit.metadata.name.clone(),
        version: s.version.to_string(),
        maturity: serde_json::to_value(&s.maturity)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        sector: s.sector.clone(),
        process: s.process.clone(),
        license: s.license.clone(),
        description,
        pnex: s.pnex.to_string(),
        fits: version.is_some_and(|v| s.pnex.matches(&v)),
        objects: k.docs.len(),
        commit: commit.to_string(),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/kits",
    tag = "kits",
    operation_id = "kits_list",
    summary = "List the kits of the hub",
    description = "The kits of the last commit of the hub, each checked as `pnex kit check` does; a folder that is no kit is left out. The hub is read only here and when a kit is opened, within 10 seconds, then kept 5 minutes (1 minute after a failure). 503 `kit-hub-off` when the platform turned it off, `kit-hub-unreachable` when it did not answer: nothing else of PNeX depends on it. Permission: kits:read.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<KitSummary>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`kit-hub-off` or `kit-hub-unreachable`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    _org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let c = catalogue(&ctx).await?;
    let rows: Vec<KitSummary> = c.kits.iter().map(|k| summary(k, &c.commit)).collect();
    pagination::paged(PATH, &[], q.page(), rows)
}

#[utoipa::path(
    get,
    path = "/api/v1/kits/{name}",
    tag = "kits",
    operation_id = "kits_get",
    summary = "Read a kit of the hub before installing it",
    description = "The kit, its README, the objects it writes, and what it reads of the org: for each slot the names of the objects of its kind the caller reads, each secret it needs and whether the vault holds it, each pack and the version installed. Read with the caller's rights. 404 `kit-none`, 503 as for the list. Permission: kits:read.",
    params(
        ("name" = String, Path, description = "`metadata.name` of the kit"),
        ("X-Org-Id" = i64, Header, description = "Organisation that would install it")
    ),
    responses(
        (status = 200, body = KitDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`kit-none`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`kit-hub-off` or `kit-hub-unreachable`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Response> {
    let c = catalogue(&ctx).await?;
    let Some(k) = c.kits.iter().find(|k| k.kit.metadata.name == name) else {
        return Err(crate::controllers::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::KIT_NONE,
            "No kit of this name in the hub.",
            None,
        ));
    };
    let s = &k.kit.spec;
    let kinds: Vec<String> = s.slots.iter().map(|x| x.kind.clone()).collect();
    let read = manifests::with_org(router, Caller::Request(headers), READ, move |o| {
        let mut out = Vec::new();
        for kind in kinds {
            let shape = Shape::new(&o.contract, &kind)?;
            let mut names: Vec<String> = o
                .list(&shape)?
                .iter()
                .filter_map(|r| shape.name_of(r))
                .collect();
            names.sort();
            out.push(names);
        }
        Ok(out)
    });
    let choices = match read.await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("kit slots: {e:#}");
            return Err(Error::InternalServerError);
        }
    };
    let held = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org.org.id))
        .all(&ctx.db)
        .await?;
    let mut needs = Vec::new();
    for n in &s.needs {
        let found =
            crate::services::secrets::store::find_by_name(&ctx.db, Some(org.org.id), &n.secret)
                .await;
        needs.push(KitNeed {
            secret: n.secret.clone(),
            description: n.description.clone(),
            present: matches!(found, Ok(Some(_))),
        });
    }
    let detail = KitDetail {
        summary: summary(k, &c.commit),
        readme: k.readme.clone(),
        objects: k
            .docs
            .iter()
            .map(|(_, d)| KitObject {
                kind: d.kind.clone(),
                name: d.metadata.name.clone(),
            })
            .collect(),
        slots: s
            .slots
            .iter()
            .zip(choices)
            .map(|(x, choices)| KitSlot {
                name: x.name.clone(),
                kind: x.kind.clone(),
                description: x.description.clone(),
                choices,
            })
            .collect(),
        params: s
            .params
            .iter()
            .map(|p| KitParam {
                name: p.name.clone(),
                default: p.default.clone(),
                description: p.description.clone(),
            })
            .collect(),
        needs,
        packs: s
            .packs
            .iter()
            .map(|(key, req)| {
                let installed = held
                    .iter()
                    .find(|p| &p.key == key)
                    .map(|p| p.version.clone());
                let fits = installed
                    .as_deref()
                    .and_then(|v| semver::Version::parse(v).ok())
                    .is_some_and(|v| req.matches(&v));
                KitPack {
                    key: key.clone(),
                    wanted: req.to_string(),
                    installed,
                    fits,
                }
            })
            .collect(),
        connectors: s.connectors.clone(),
    };
    format::json(detail)
}

async fn source_view(ctx: &AppContext) -> Result<HubSource> {
    let s = hub::source(&ctx.db).await?;
    Ok(HubSource {
        url: s.url,
        set: s.set,
        token_set: s.token.is_some(),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hub",
    tag = "system",
    operation_id = "system_hub_get",
    summary = "Read where the hub of kits is read",
    description = "Platform admin only. The HTTPS address of the Git repository of the hub, or `null` when it is off; whether it was set here or comes from the deployment (`PNEX_HUB_URL`, empty for none, unset for the public hub); whether a token is held. The token is never given.",
    responses(
        (status = 200, body = HubSource),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn source_get(_admin: PlatformAdmin, State(ctx): State<AppContext>) -> Result<Response> {
    format::json(source_view(&ctx).await?)
}

#[utoipa::path(
    put,
    path = "/api/v1/system/hub",
    tag = "system",
    operation_id = "system_hub_set",
    summary = "Set where the hub of kits is read, or turn it off",
    description = "Platform admin only. `url`: the HTTPS address of a Git repository, the public hub or an internal one; `null` or empty turns the hub off, for an install with no way out. `token`: kept in the platform's vault, sent as the password of the user `git`; `remove_token` removes it. The next read uses the new source. 400 `url` `field-invalid`: not HTTPS, no repository path, or a user name in it.",
    request_body = HubSourceUpdate,
    responses(
        (status = 200, body = HubSource),
        (status = 400, description = "`url`: `field-invalid`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn source_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Json(body): Json<HubSourceUpdate>,
) -> Result<Response> {
    let ring = match keyring(&ctx) {
        Ok(r) => r,
        Err(e) => return store_error(e),
    };
    let token = match (body.remove_token, body.token) {
        (true, _) => TokenChange::Remove,
        (false, Some(t)) if !t.trim().is_empty() => TokenChange::Set(t),
        _ => TokenChange::Keep,
    };
    let user = admin.0.user.id;
    match hub::set(&ctx.db, &ring, user, body.url.as_deref(), token).await {
        Ok(()) => {}
        Err(SetError::Url) => {
            return Ok(crate::controllers::field_error(
                "url",
                err_codes::FIELD_INVALID,
            ))
        }
        Err(SetError::Vault(e)) => return store_error(e),
    }
    tracing::info!(by = user, "hub source set");
    format::json(source_view(&ctx).await?)
}
