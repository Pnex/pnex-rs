//! `/api/v1/kits` — the catalogue of the hub of kits (hub.md §3.8, D1517–D1520), and
//! `/api/v1/system/hub`, where a platform admin sets where it is read, or turns it off, and
//! `/api/v1/kits/taps`, the other Git repositories of kits an org admin adds (§3.6, D1588).
//! Org from the principal (R1), permissions applied by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, patch, post};
use axum::Json;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::kits::{
    HubSource, HubSourceUpdate, KitChange, KitChangeAction, KitDetail, KitFolderInput,
    KitFolderPlan, KitInstall, KitInstallInput, KitNeed, KitObject, KitPack, KitParam,
    KitShareInput, KitSignature, KitSlot, KitSummary, KitTap, KitTapInput, KitTapUpdate, KitUpdate,
};
use pnex_manifests::kit::semver;
use pnex_manifests::Shape;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use crate::auth::{OrgContext, PlatformAdmin};
use crate::controllers::pagination::{self, PageQuery};
use crate::controllers::secrets::{keyring, store_error};
use crate::models::_entities::packs;
use crate::services::hub::{
    self, HubKit, ReadError, SetError, Tap, TapChange, TapError, TokenChange,
};
use crate::services::manifests::{self, Caller, Refused, TooLarge, READ, WRITE};
use crate::services::mcp::AppRouter;

const PATH: &str = "/api/v1/kits";

pub fn routes() -> Routes {
    Routes::new()
        .add(PATH, get(list))
        .add("/api/v1/kits/installs", get(installs))
        .add("/api/v1/kits/share", post(share))
        .add("/api/v1/kits/folder/query", post(folder_query))
        .add("/api/v1/kits/folder/install", post(folder_install))
        .add("/api/v1/kits/taps", get(taps_list).post(taps_create))
        .add(
            "/api/v1/kits/taps/{name}",
            patch(taps_update).delete(taps_delete),
        )
        .add("/api/v1/kits/{name}", get(one))
        .add("/api/v1/kits/{name}/install", post(install))
        .add("/api/v1/system/hub", get(source_get).put(source_put))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(
        list,
        one,
        install,
        folder_query,
        folder_install,
        installs,
        share,
        taps_list,
        taps_create,
        taps_update,
        taps_delete,
        source_get,
        source_put
    ))]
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
        ReadError::NoTap => return tap_none(),
    };
    crate::controllers::coded_error(StatusCode::SERVICE_UNAVAILABLE, code, text, None)
}

fn tap_none() -> Error {
    crate::controllers::coded_error(
        StatusCode::NOT_FOUND,
        err_codes::KIT_TAP_NONE,
        "The organization has no tap of this name.",
        None,
    )
}

/// Which tap a route of the catalogue reads.
#[derive(Debug, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TapQuery {
    /// The tap; absent: `hub`, the hub of the platform.
    tap: Option<String>,
}

async fn catalogue(
    ctx: &AppContext,
    org_id: i64,
    tap: Option<&str>,
) -> Result<(std::sync::Arc<hub::Catalogue>, Tap)> {
    let ring = keyring(ctx).map_err(|e| {
        tracing::error!("hub keyring: {e:?}");
        Error::InternalServerError
    })?;
    hub::catalogue(&ctx.db, &ring, org_id, tap.unwrap_or(hub::HUB_TAP))
        .await
        .map_err(read_error)
}

fn summary(k: &HubKit, commit: &str, tap: &Tap) -> KitSummary {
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
        maturity: serde_json::to_value(s.maturity)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        sector: s.sector.clone(),
        process: s.process.clone(),
        license: s.license.clone(),
        description,
        pnex: s.pnex.to_string(),
        fits: version.is_some_and(|v| s.pnex.matches(&v)),
        object_count: k.docs.len(),
        commit: commit.to_string(),
        tap: tap.name.clone(),
        signature: hub::signature(k, tap.public_key.as_deref()),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/kits",
    tag = "kits",
    operation_id = "kits_list",
    summary = "List the kits of the hub",
    description = "The kits of the last commit of a tap, `hub` by default, each checked as `pnex kit check` does; a folder that is no kit is left out. `signature` says whether the kit matches the key of its tap (D1589). The tap is read only here and when a kit is opened, within 10 seconds, then kept 5 minutes (1 minute after a failure). 404 `kit-tap-none`; 503 `kit-hub-off` when the platform or the org turned it off, `kit-hub-unreachable` when it did not answer: nothing else of PNeX depends on it. Permission: kits:read.",
    params(PageQuery, TapQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<KitSummary>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`kit-tap-none`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`kit-hub-off` or `kit-hub-unreachable`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
    Query(t): Query<TapQuery>,
) -> Result<Response> {
    let (c, tap) = catalogue(&ctx, org.org.id, t.tap.as_deref()).await?;
    let rows: Vec<KitSummary> = c.kits.iter().map(|k| summary(k, &c.commit, &tap)).collect();
    let keep: Vec<(String, String)> = t.tap.iter().map(|v| ("tap".into(), v.clone())).collect();
    pagination::paged(PATH, &keep, q.page(), rows)
}

#[utoipa::path(
    get,
    path = "/api/v1/kits/{name}",
    tag = "kits",
    operation_id = "kits_get",
    summary = "Read a kit of the hub before installing it",
    description = "The kit, its README, the objects it writes, and what it reads of the org: for each slot the names of the objects of its kind the caller reads, each secret it needs and whether the vault holds it, each pack and the version installed. When the org holds an install of the kit, `update` says what installing it again with the same bindings and params does to each object, and which ones the org changed since the install (D1537). Read with the caller's rights. 404 `kit-none`, 503 as for the list. Permission: kits:read.",
    params(
        ("name" = String, Path, description = "`metadata.name` of the kit"),
        TapQuery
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
    Query(t): Query<TapQuery>,
) -> Result<Response> {
    let (c, tap) = catalogue(&ctx, org.org.id, t.tap.as_deref()).await?;
    let k = find(&c, &name)?;
    let s = &k.kit.spec;
    let kinds: Vec<String> = s.slots.iter().map(|x| x.kind.clone()).collect();
    let (mut update, todo) = match hub::last_install(&ctx.db, org.org.id, &tap.name, &name).await? {
        None => (None, None),
        Some(ch) => {
            let binds: std::collections::BTreeMap<String, String> = ch
                .binds
                .into_iter()
                .filter(|(n, _)| s.slots.iter().any(|x| &x.name == n))
                .collect();
            let sets: std::collections::BTreeMap<String, serde_json::Value> = ch
                .sets
                .into_iter()
                .filter(|(n, _)| s.params.iter().any(|x| &x.name == n))
                .collect();
            let unbound: Vec<String> = s
                .slots
                .iter()
                .filter(|x| !binds.contains_key(&x.name))
                .map(|x| x.name.clone())
                .collect();
            let todo = match unbound.is_empty() {
                true => Some((rendered(k, &binds, &sets)?, ch.written)),
                false => None,
            };
            let update = KitUpdate {
                installed: ch.version,
                binds,
                sets,
                unbound,
                objects: Vec::new(),
                error: None,
            };
            (Some(update), todo)
        }
    };
    let read = manifests::with_org(router, Caller::Request(headers), READ, move |o| {
        let planned = todo.map(|(docs, written)| plan(o, &docs, &written));
        let planned = planned.map(|r| r.map_err(|e| format!("{e:#}")));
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
        Ok((out, planned))
    });
    let (choices, planned) = match read.await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("kit slots: {e:#}");
            return Err(Error::InternalServerError);
        }
    };
    if let (Some(u), Some(p)) = (update.as_mut(), planned) {
        match p {
            Ok(objects) => u.objects = objects,
            Err(e) => u.error = Some(e),
        }
    }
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
        summary: summary(k, &c.commit, &tap),
        readme: k.readme.clone(),
        objects: k
            .docs
            .iter()
            .map(|(_, d)| KitObject {
                kind: d.kind.clone(),
                name: d.metadata.name.clone(),
                yaml: pnex_manifests::to_yaml(&d.kind, &d.metadata.name, None, &d.spec).ok(),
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
                default: p.default.clone().unwrap_or(serde_json::Value::Null),
                required: p.default.is_none(),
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
        update,
    };
    format::json(detail)
}

fn find<'a>(c: &'a hub::Catalogue, name: &str) -> Result<&'a HubKit> {
    c.kits
        .iter()
        .find(|k| k.kit.metadata.name == name)
        .ok_or_else(|| {
            crate::controllers::coded_error(
                StatusCode::NOT_FOUND,
                err_codes::KIT_NONE,
                "No kit of this name in the tap.",
                None,
            )
        })
}

/// The manifests of `k` with the slots bound and the params set, each checked.
fn rendered(
    k: &HubKit,
    binds: &std::collections::BTreeMap<String, String>,
    sets: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<Vec<(String, pnex_manifests::Doc)>> {
    let bind_error = |e: String| {
        let args = serde_json::json!({ "detail": e });
        unprocessable(err_codes::KIT_BIND, e, args)
    };
    let texts = pnex_manifests::kit::render(&k.kit, &k.docs, binds, sets)
        .map_err(|e| bind_error(format!("{e:#}")))?;
    let contract = manifests::contract();
    let mut docs = Vec::new();
    for (file, text) in &texts {
        let found = pnex_manifests::documents(contract, text).map_err(|e| {
            tracing::error!("kit {}: rendered {file}: {e:#}", k.kit.metadata.name);
            Error::InternalServerError
        })?;
        for d in found {
            let shape = Shape::new(contract, &d.kind).map_err(|_| Error::InternalServerError)?;
            shape
                .check(&d.spec)
                .map_err(|e| bind_error(format!("{file}: {e:#}")))?;
            docs.push((file.clone(), d));
        }
    }
    Ok(docs)
}

/// What installing the kit again does: each object against the org, and whether the org
/// changed it since the install wrote it (D1537). Runs in a read of the org.
fn plan(
    o: &mut pnex_manifests::Org,
    docs: &[(String, pnex_manifests::Doc)],
    written: &[pnex_manifests::Doc],
) -> anyhow::Result<Vec<KitChange>> {
    use pnex_manifests::manifest::ManifestAction;
    let same = |a: &pnex_manifests::Doc, b: &pnex_manifests::Doc| {
        a.kind == b.kind && a.metadata.name == b.metadata.name
    };
    let mut out = Vec::new();
    for (_, d) in docs {
        let change = pnex_manifests::change_of(o, d)?;
        let conflict = match written.iter().find(|w| same(w, d)) {
            Some(w) => pnex_manifests::change_of(o, w)?.action == ManifestAction::Update,
            None => false,
        };
        out.push(KitChange {
            kind: change.kind,
            name: change.name,
            action: match change.action {
                ManifestAction::Create => KitChangeAction::Create,
                ManifestAction::None => KitChangeAction::Unchanged,
                _ => KitChangeAction::Update,
            },
            lines: change.lines,
            conflict,
        });
    }
    for w in written
        .iter()
        .filter(|w| !docs.iter().any(|(_, d)| same(w, d)))
    {
        out.push(KitChange {
            kind: w.kind.clone(),
            name: w.metadata.name.clone(),
            action: KitChangeAction::Left,
            lines: Vec::new(),
            conflict: false,
        });
    }
    Ok(out)
}

fn unprocessable(code: &str, text: String, args: serde_json::Value) -> Error {
    crate::controllers::coded_error(StatusCode::UNPROCESSABLE_ENTITY, code, text, Some(args))
}

#[utoipa::path(
    post,
    path = "/api/v1/kits/{name}/install",
    tag = "kits",
    operation_id = "kits_install",
    summary = "Install a kit of the hub",
    description = "Binds each slot to an object of the org, sets the params, then writes the manifests as `pnex apply` does: on the public routes, with the rights of the person. Deploys no flow and acts on no device. A person only: an access key or an agent is refused. The install is recorded with the tap, its commit and the objects written. 409 `kit-changed` when the tap moved past `commit`; 422 `kit-signature` (the signature does not match the key of the tap, D1589), `kit-pnex` (server out of the kit's range), `kit-pack` (a pack missing or out of range), `kit-bind` (a slot not bound, or an unknown name); a route that refuses an object answers as it does. Permission: kits:install.",
    params(
        ("name" = String, Path, description = "`metadata.name` of the kit")
    ),
    request_body = KitInstallInput,
    responses(
        (status = 200, body = KitInstall),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`kit-none`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`kit-changed`", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`kit-signature`, `kit-pnex`, `kit-pack` or `kit-bind`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`kit-hub-off` or `kit-hub-unreachable`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn install(
    State(ctx): State<AppContext>,
    org: OrgContext,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<KitInstallInput>,
) -> Result<Response> {
    person_only(&org)?;
    let (c, tap) = catalogue(&ctx, org.org.id, body.tap.as_deref()).await?;
    let k = find(&c, &name)?;
    if hub::signature(k, tap.public_key.as_deref()) == KitSignature::Invalid {
        return Err(unprocessable(
            err_codes::KIT_SIGNATURE,
            "The signature of the kit does not match the key of its tap.".into(),
            serde_json::json!({ "tap": tap.name }),
        ));
    }
    if body.commit != c.commit {
        return Err(crate::controllers::coded_error(
            StatusCode::CONFLICT,
            err_codes::KIT_CHANGED,
            "The hub changed since this kit was shown: read it again.",
            Some(serde_json::json!({ "commit": c.commit })),
        ));
    }
    write_kit(
        &ctx,
        &org,
        router,
        headers,
        &c,
        &tap.name,
        k,
        &body.binds,
        &body.sets,
    )
    .await
}

/// A machine would install what nobody read (D563).
fn person_only(org: &OrgContext) -> Result<()> {
    if org.auth.service.is_some()
        || !matches!(
            org.performer,
            Some(pnex_core::ontology::schema::Performer::Human)
        )
    {
        return Err(crate::auth::access_denied("kits:install"));
    }
    Ok(())
}

/// Checks the server and the packs, writes the manifests of `k` with the rights of the
/// person, then records the install with `c` and `tap` (D1518).
#[allow(clippy::too_many_arguments)]
async fn write_kit(
    ctx: &AppContext,
    org: &OrgContext,
    router: std::sync::Arc<axum::Router>,
    headers: HeaderMap,
    c: &hub::Catalogue,
    tap: &str,
    k: &HubKit,
    binds: &std::collections::BTreeMap<String, String>,
    sets: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<Response> {
    let name = &k.kit.metadata.name;
    let s = &k.kit.spec;
    let server = pnex_manifests::kit::server_version(&crate::app::app_version())
        .map_err(|_| Error::InternalServerError)?;
    if !s.pnex.matches(&server) {
        let args = serde_json::json!({ "range": s.pnex.to_string(), "server": server.to_string() });
        return Err(unprocessable(
            err_codes::KIT_PNEX,
            format!("The kit installs on PNeX {}.", s.pnex),
            args,
        ));
    }
    let held = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org.org.id))
        .all(&ctx.db)
        .await?;
    for (key, req) in &s.packs {
        let ok = held
            .iter()
            .find(|p| &p.key == key)
            .and_then(|p| semver::Version::parse(&p.version).ok())
            .is_some_and(|v| req.matches(&v));
        if !ok {
            let args = serde_json::json!({ "pack": key, "wanted": req.to_string() });
            return Err(unprocessable(
                err_codes::KIT_PACK,
                format!("Install the pack {key} ({req}) first."),
                args,
            ));
        }
    }
    let docs = rendered(k, binds, sets)?;
    let written = docs.clone();
    let wrote = manifests::with_org(router, Caller::Request(headers), WRITE, move |o| {
        pnex_manifests::apply(o, &docs, &mut |_| {})
    });
    if let Err(e) = wrote.await {
        if let Some(r) = e.downcast_ref::<Refused>() {
            return Ok((r.status, axum::Json(r.body.clone())).into_response());
        }
        if e.is::<TooLarge>() {
            return Err(crate::controllers::coded_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                err_codes::MANIFEST_TOO_LARGE,
                "The kit holds too much to install at once.",
                None,
            ));
        }
        if let Some(s) = e.downcast_ref::<crate::services::compute_limits::Saturated>() {
            return Err(crate::services::compute_limits::busy_error(*s));
        }
        return Err(unprocessable(
            err_codes::KIT_BIND,
            format!("{e:#}"),
            serde_json::json!({ "detail": format!("{e:#}") }),
        ));
    }
    let chose = (binds, sets);
    let id = hub::record(
        &ctx.db,
        org.org.id,
        org.auth.user.id,
        &c,
        tap,
        k,
        chose,
        &written,
    )
    .await?;
    tracing::info!(
        org = org.org.id,
        by = org.auth.user.id,
        kit = name,
        tap = tap,
        commit = c.commit,
        "kit installed"
    );
    let all = hub::installs(&ctx.db, org.org.id).await?;
    match all.into_iter().find(|i| i.id == id) {
        Some(i) => format::json(i),
        None => Err(Error::InternalServerError),
    }
}

/// The kit of the body, and the choices of the install: the last install of the kit from
/// a folder, overridden by the body (D1599).
async fn folder_kit(
    ctx: &AppContext,
    org_id: i64,
    body: KitFolderInput,
) -> Result<(
    HubKit,
    std::collections::BTreeMap<String, String>,
    std::collections::BTreeMap<String, serde_json::Value>,
    Option<hub::Chosen>,
)> {
    let files = body
        .files
        .into_iter()
        .map(|f| (f.path, f.text.into_bytes()))
        .collect();
    let k = hub::folder(files).map_err(|e| {
        let detail = format!("{e:#}");
        unprocessable(
            err_codes::KIT_FOLDER_INVALID,
            detail.clone(),
            serde_json::json!({ "detail": detail }),
        )
    })?;
    let last = hub::last_install(&ctx.db, org_id, hub::FOLDER_TAP, &k.kit.metadata.name).await?;
    let s = &k.kit.spec;
    let mut binds: std::collections::BTreeMap<String, String> = last
        .iter()
        .flat_map(|l| l.binds.clone())
        .filter(|(n, _)| s.slots.iter().any(|x| &x.name == n))
        .collect();
    binds.extend(body.binds);
    let mut sets: std::collections::BTreeMap<String, serde_json::Value> = last
        .iter()
        .flat_map(|l| l.sets.clone())
        .filter(|(n, _)| s.params.iter().any(|x| &x.name == n))
        .collect();
    sets.extend(body.sets);
    Ok((k, binds, sets, last))
}

#[utoipa::path(
    post,
    path = "/api/v1/kits/folder/query",
    tag = "kits",
    operation_id = "kits_folder_query",
    summary = "Read what installing a kit from a folder does",
    description = "Checks the kit sent as its files, binds and sets it with the choices of its last install from a folder, overridden by the body, then compares each object with the org: created, updated or unchanged, and `conflict` when the org changed it since that install wrote it (D1599). Writes nothing. Read with the caller's rights. 422 `kit-folder-invalid` (the files are no valid kit) or `kit-bind`. Permission: kits:read.",
    request_body = KitFolderInput,
    responses(
        (status = 200, body = KitFolderPlan),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`kit-folder-invalid` or `kit-bind`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn folder_query(
    State(ctx): State<AppContext>,
    org: OrgContext,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    headers: HeaderMap,
    Json(body): Json<KitFolderInput>,
) -> Result<Response> {
    let (k, binds, sets, last) = folder_kit(&ctx, org.org.id, body).await?;
    let docs = rendered(&k, &binds, &sets)?;
    let written = last.as_ref().map(|l| l.written.clone()).unwrap_or_default();
    let read = manifests::with_org(router, Caller::Request(headers), READ, move |o| {
        plan(o, &docs, &written)
    });
    let objects = read.await.map_err(|e| {
        tracing::error!("kit folder plan: {e:#}");
        Error::InternalServerError
    })?;
    format::json(KitFolderPlan {
        kit: k.kit.metadata.name.clone(),
        version: k.kit.spec.version.to_string(),
        digest: k.digest.clone(),
        installed: last.map(|l| l.version),
        binds,
        sets,
        objects,
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/kits/folder/install",
    tag = "kits",
    operation_id = "kits_folder_install",
    summary = "Install a kit from a folder",
    description = "Installs the kit sent as its files, as `POST /api/v1/kits/{name}/install` does for a kit of a tap, with the choices of its last install from a folder, overridden by the body. The install is recorded with the tap `folder` and the digest of the files as its commit, so that the next install from a folder shows what the org changed (D1599). Deploys no flow and acts on no device. A person only: an access key applies the manifests through `POST /api/v1/manifests/apply` instead, unrecorded. 422 `kit-folder-invalid`, `kit-pnex`, `kit-pack` or `kit-bind`; a route that refuses an object answers as it does. Permission: kits:install.",
    request_body = KitFolderInput,
    responses(
        (status = 200, body = KitInstall),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`kit-folder-invalid`, `kit-pnex`, `kit-pack` or `kit-bind`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn folder_install(
    State(ctx): State<AppContext>,
    org: OrgContext,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    headers: HeaderMap,
    Json(body): Json<KitFolderInput>,
) -> Result<Response> {
    person_only(&org)?;
    let (k, binds, sets, _) = folder_kit(&ctx, org.org.id, body).await?;
    let c = hub::Catalogue {
        url: hub::FOLDER_TAP.into(),
        commit: k.digest.clone(),
        kits: Vec::new(),
        refused: Vec::new(),
    };
    write_kit(
        &ctx,
        &org,
        router,
        headers,
        &c,
        hub::FOLDER_TAP,
        &k,
        &binds,
        &sets,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/api/v1/kits/installs",
    tag = "kits",
    operation_id = "kits_installs_list",
    summary = "List the kits installed in the organization",
    description = "Each install of a kit of the hub, newest first: kit, version, hub and commit, who and when, and the objects it wrote. Needs no hub: it reads only PNeX. Permission: kits:read.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<KitInstall>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn installs(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let rows = hub::installs(&ctx.db, org.org.id).await?;
    pagination::paged("/api/v1/kits/installs", &[], q.page(), rows)
}

async fn source_view(ctx: &AppContext) -> Result<HubSource> {
    let s = hub::source(&ctx.db).await?;
    Ok(HubSource {
        url: s.url,
        set: s.set,
        token_set: s.token.is_some(),
        public_key: s.public_key,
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
    description = "Platform admin only. `url`: the HTTPS address of a Git repository, the public hub or an internal one; `null` or empty turns the hub off, for an install with no way out. `token`: kept in the platform's vault, sent as the password of the user `git`; `remove_token` removes it. `public_key`: the PEM key (cosign, ECDSA P-256) its kits are checked with; empty removes it (D1587). The next read uses the new source. 400 `url` `field-invalid`: not HTTPS, no repository path, or a user name in it; `public_key` `field-invalid`: no P-256 public key.",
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
    let set = hub::set(
        &ctx.db,
        &ring,
        user,
        body.url.as_deref(),
        token,
        body.public_key.as_deref(),
    );
    match set.await {
        Ok(()) => {}
        Err(SetError::Url) => {
            return Ok(crate::controllers::field_error(
                "url",
                err_codes::FIELD_INVALID,
            ));
        }
        Err(SetError::Key) => {
            return Ok(crate::controllers::field_error(
                "public_key",
                err_codes::FIELD_INVALID,
            ));
        }
        Err(SetError::Vault(e)) => return store_error(e),
    }
    tracing::info!(by = user, "hub source set");
    format::json(source_view(&ctx).await?)
}

fn tap_view(t: Tap) -> KitTap {
    KitTap {
        builtin: t.builtin(),
        name: t.name,
        url: t.url,
        enabled: t.enabled,
        token_set: t.token.is_some(),
        public_key: t.public_key,
    }
}

fn tap_error(e: TapError) -> Result<Response> {
    let field = |f: &str, code: &str| Ok(crate::controllers::field_error(f, code));
    match e {
        TapError::Name => field("name", err_codes::FIELD_INVALID),
        TapError::Url => field("url", err_codes::FIELD_INVALID),
        TapError::Key => field("public_key", err_codes::FIELD_INVALID),
        TapError::Full => field("name", &format!("max_items:{}", hub::TAPS_MAX)),
        TapError::Taken => Err(crate::controllers::coded_error(
            StatusCode::CONFLICT,
            err_codes::KIT_TAP_TAKEN,
            "The organization has a tap of this name already.",
            None,
        )),
        TapError::None => Err(tap_none()),
        TapError::Vault(e) => store_error(e),
    }
}

async fn taps_view(ctx: &AppContext, org_id: i64) -> Result<Vec<KitTap>> {
    Ok(hub::taps(&ctx.db, org_id)
        .await?
        .into_iter()
        .map(tap_view)
        .collect())
}

async fn tap_one(ctx: &AppContext, org_id: i64, name: &str) -> Result<KitTap> {
    taps_view(ctx, org_id)
        .await?
        .into_iter()
        .find(|t| t.name == name)
        .ok_or_else(tap_none)
}

#[utoipa::path(
    get,
    path = "/api/v1/kits/taps",
    tag = "kits",
    operation_id = "kits_taps_list",
    summary = "List the taps of the organization",
    description = "`hub`, the hub of the platform, first, then the Git repositories of kits the org added (D1588): address, whether it is on, whether a token is held, the public key its kits are checked with. A token is never given. Reads no tap. Permission: kits:read.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<KitTap>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn taps_list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let rows = taps_view(&ctx, org.org.id).await?;
    pagination::paged("/api/v1/kits/taps", &[], q.page(), rows)
}

#[utoipa::path(
    post,
    path = "/api/v1/kits/taps",
    tag = "kits",
    operation_id = "kits_taps_create",
    summary = "Add a tap to the organization",
    description = "Admin. A Git repository that follows the structure of the hub, read as the hub is: HTTPS, through the egress guard, within a short time and size. `token` goes to the org's vault; `public_key` is the PEM key (cosign, ECDSA P-256) its kits are checked with. At most 10 taps. 400 `name`, `url` or `public_key` `field-invalid`, `name` `max_items:10`; 409 `kit-tap-taken`. Permission: kits.taps:write.",
    request_body = KitTapInput,
    responses(
        (status = 201, body = KitTap),
        (status = 400, description = "`field-invalid`, `max_items:10`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`kit-tap-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn taps_create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(body): Json<KitTapInput>,
) -> Result<Response> {
    let ring = match keyring(&ctx) {
        Ok(r) => r,
        Err(e) => return store_error(e),
    };
    let added = hub::add_tap(
        &ctx.db,
        &ring,
        org.org.id,
        org.auth.user.id,
        body.name.trim(),
        &body.url,
        body.token.as_deref(),
        body.public_key.as_deref(),
    );
    if let Err(e) = added.await {
        return tap_error(e);
    }
    tracing::info!(
        org = org.org.id,
        by = org.auth.user.id,
        tap = body.name,
        "kit tap added"
    );
    let made = tap_one(&ctx, org.org.id, body.name.trim()).await?;
    Ok((StatusCode::CREATED, axum::Json(made)).into_response())
}

#[utoipa::path(
    patch,
    path = "/api/v1/kits/taps/{name}",
    tag = "kits",
    operation_id = "kits_taps_update",
    summary = "Change a tap of the organization, or turn it off",
    description = "Admin. An absent field is kept. `enabled: false` turns the tap off for the org; of `hub` only this changes, and a hub the platform turned off stays off. `public_key` empty removes the key; `remove_token` removes the token. 400 `url` or `public_key` `field-invalid`; 404 `kit-tap-none`. Permission: kits.taps:write.",
    params(("name" = String, Path, description = "Name of the tap")),
    request_body = KitTapUpdate,
    responses(
        (status = 200, body = KitTap),
        (status = 400, description = "`field-invalid`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`kit-tap-none`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn taps_update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(name): Path<String>,
    Json(body): Json<KitTapUpdate>,
) -> Result<Response> {
    let ring = match keyring(&ctx) {
        Ok(r) => r,
        Err(e) => return store_error(e),
    };
    let token = match (body.remove_token, body.token) {
        (true, _) => Some(TokenChange::Remove),
        (false, Some(t)) if !t.trim().is_empty() => Some(TokenChange::Set(t)),
        _ => None,
    };
    let change = TapChange {
        url: body.url.as_deref(),
        token,
        public_key: body.public_key.as_deref(),
        enabled: body.enabled,
    };
    let changed = hub::change_tap(&ctx.db, &ring, org.org.id, org.auth.user.id, &name, change);
    if let Err(e) = changed.await {
        return tap_error(e);
    }
    tracing::info!(
        org = org.org.id,
        by = org.auth.user.id,
        tap = name,
        "kit tap changed"
    );
    format::json(tap_one(&ctx, org.org.id, &name).await?)
}

#[utoipa::path(
    delete,
    path = "/api/v1/kits/taps/{name}",
    tag = "kits",
    operation_id = "kits_taps_delete",
    summary = "Remove a tap of the organization",
    description = "Admin. Removes the tap and its token. The installs of its kits stay, and so do the objects they wrote. `hub` is turned off with `PATCH`, never removed: 400 `name` `field-invalid`. 404 `kit-tap-none`. Permission: kits.taps:delete.",
    params(("name" = String, Path, description = "Name of the tap")),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "`field-invalid`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`kit-tap-none`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn taps_delete(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(name): Path<String>,
) -> Result<Response> {
    if let Err(e) = hub::remove_tap(&ctx.db, org.org.id, &name).await {
        return tap_error(e);
    }
    tracing::info!(
        org = org.org.id,
        by = org.auth.user.id,
        tap = name,
        "kit tap removed"
    );
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Objects one share takes at most.
const SHARE_MAX: usize = 100;

/// The objects of the org as the folder of a kit (D1590): the export of `pnex kit export`,
/// zipped. Read with the rights of the person; a secret is a vault name, never a value.
#[utoipa::path(
    post,
    path = "/api/v1/kits/share",
    tag = "kits",
    operation_id = "kits_share",
    summary = "Share objects of the org as a kit",
    description = "Reads each object as `pnex get` does, with the rights of the person, then returns the folder of a kit as a ZIP: `<name>/kit.yaml` with its slots and needs, `<name>/objects/`, and `<name>/README.md`. An object the kit does not hold becomes a slot, named by its kind; a secret is named, never given. The README lists the text values of `*_id` fields left as they were, for the person to make params (D1598). Writes nothing and opens no merge request: the person copies the folder into a clone of a tap. A person only: an access key or an agent is refused. 400 `name` `field-invalid`, `objects` `required` or `max_items:100`, `objects` `field-invalid` for an unknown kind; 404 `manifest-none` for an object the person cannot read. Permission: kits:share.",
    request_body = KitShareInput,
    responses(
        (status = 200, description = "Zip archive", content_type = "application/zip", body = Vec<u8>),
        (status = 400, description = "`name` or `objects` invalid", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, also for a machine", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`manifest-none`", body = crate::openapi::ErrorDetail),
        (status = 413, description = "`manifest-too-large`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn share(
    org: OrgContext,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    headers: HeaderMap,
    Json(body): Json<KitShareInput>,
) -> Result<Response> {
    if org.auth.service.is_some()
        || !matches!(
            org.performer,
            Some(pnex_core::ontology::schema::Performer::Human)
        )
    {
        return Err(crate::auth::access_denied("kits:share"));
    }
    let field = |f: &str, code: &str| Ok(crate::controllers::field_error(f, code));
    let server = pnex_manifests::kit::server_version(&crate::app::app_version())
        .map_err(|_| Error::InternalServerError)?;
    let name = body.name.trim().to_string();
    if pnex_manifests::kit::new(&name, pnex_manifests::kit::range_of(&server)).is_err() {
        return field("name", err_codes::FIELD_INVALID);
    }
    if body.objects.is_empty() {
        return field("objects", "required");
    }
    if body.objects.len() > SHARE_MAX {
        return field("objects", &format!("max_items:{SHARE_MAX}"));
    }
    if body.objects.iter().any(|o| {
        !pnex_api_contract::kinds::KINDS
            .iter()
            .any(|k| k.kind == o.kind)
    }) {
        return field("objects", err_codes::FIELD_INVALID);
    }
    let wanted: Vec<(String, String)> =
        body.objects.into_iter().map(|o| (o.kind, o.name)).collect();
    let folder = name.clone();
    let read = manifests::with_org(router, Caller::Request(headers), READ, move |o| {
        let (k, mut files, local) =
            pnex_manifests::kit::export(o, &name, pnex_manifests::kit::range_of(&server), &wanted)?;
        let readme = pnex_manifests::kit::readme(&name, &local);
        files.push((pnex_manifests::kit::README.to_string(), readme));
        Ok(zip_kit(&folder, &serde_saphyr::to_string(&k)?, &files)?)
    });
    let bytes = match read.await {
        Ok(b) => b,
        Err(e) if e.is::<TooLarge>() => {
            return Err(crate::controllers::coded_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                err_codes::MANIFEST_TOO_LARGE,
                "These objects hold too much to share at once.",
                None,
            ))
        }
        Err(e) => match e.downcast::<Refused>() {
            Ok(r) => return Ok((r.status, axum::Json(r.body)).into_response()),
            Err(e) => {
                tracing::info!("kit share: {e:#}");
                return Err(crate::controllers::coded_error(
                    StatusCode::NOT_FOUND,
                    err_codes::MANIFEST_NONE,
                    "An object cannot be read: it does not exist, or a pack or PneX manages it.",
                    None,
                ));
            }
        },
    };
    let disposition = format!("attachment; filename=\"{}.zip\"", body.name.trim());
    Ok((
        StatusCode::OK,
        [
            ("content-type", "application/zip".to_string()),
            ("content-disposition", disposition),
        ],
        bytes,
    )
        .into_response())
}

/// `<folder>/kit.yaml` and the files of the export, as the CLI writes them.
fn zip_kit(folder: &str, kit: &str, files: &[(String, String)]) -> anyhow::Result<Vec<u8>> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let kit_file = (pnex_manifests::kit::FILE.to_string(), kit.to_string());
    for (path, text) in std::iter::once(&kit_file).chain(files) {
        zip.start_file(format!("{folder}/{path}"), options)?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}
