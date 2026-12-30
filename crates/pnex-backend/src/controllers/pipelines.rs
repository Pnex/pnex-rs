//! Pipelines API (pipelines.md D934, D571, D573): an org's own engine
//! pipelines, their runs, lineage. Org from the principal (R1), permissions
//! applied by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::Json;
use loco_rs::controller::{format, ErrorDetail};
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::pipelines::{
    BuildInput, BuildStep, BuildTargetKind, PipelineInput, PipelineSchedule, PipelineUpdate,
};
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, PageParams};
use crate::services::data_builds::{self, BuildError};
use crate::services::pipeline_stream;
use crate::services::pipelines::{self, PipelineError};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/pipelines", get(list).post(create))
        .add("/pipelines/board", get(board))
        .add("/pipelines/validate", post(validate))
        .add("/pipelines/probe", post(probe))
        .add("/pipelines/{id}", get(one).put(update).delete(remove))
        .add("/pipelines/{id}/versions", get(versions))
        .add("/pipelines/{id}/runs", post(start_run).get(runs))
        .add("/pipelines/{id}/runs/{run_id}", get(run))
        .add("/pipelines/{id}/schedule", put(schedule))
        .add("/pipelines/{id}/stream", get(stream))
        .add("/pipelines/{id}/stream/start", post(stream_start))
        .add("/pipelines/{id}/stream/stop", post(stream_stop))
        .add("/pipelines/{id}/progress", get(progress))
        .add("/pipelines/packs/{pack}/{key}", get(pack_one))
        .add("/pipelines/packs/{pack}/{key}/progress", get(pack_progress))
        .add("/pipelines/{id}/errors", get(errors))
        .add("/pipelines/packs/{pack}/{key}/runs", get(pack_runs))
        .add("/pipelines/packs/{pack}/{key}/runs/{run_id}", get(pack_run))
        .add("/pipelines/packs/{pack}/{key}/errors", get(pack_errors))
        .add("/pipelines/{id}/items/retry", post(retry))
        .add(
            "/pipelines/packs/{pack}/{key}/items/retry",
            post(pack_retry),
        )
        .add(
            "/pipelines/packs/{pack}/{key}/concurrency",
            get(pack_concurrency_get).put(pack_concurrency_put),
        )
        .add("/pipelines/{id}/partitions", get(partitions))
        .add("/pipelines/{id}/coverage", get(coverage))
        .add("/pipelines/packs/{pack}/{key}/coverage", get(pack_coverage))
        .add(
            "/pipelines/packs/{pack}/{key}/partitions",
            get(pack_partitions),
        )
        .add("/data-builds", post(build_start).get(builds))
        .add("/data-builds/plan", get(build_plan))
        .add("/data-builds/{id}", get(build))
        .add("/datasets/{id}/lineage", get(lineage))
}

/// OpenAPI paths of this controller (merged by `crate::openapi::spec`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(
        list,
        board,
        one,
        create,
        validate,
        probe,
        update,
        remove,
        versions,
        start_run,
        runs,
        run,
        schedule,
        stream,
        stream_start,
        stream_stop,
        progress,
        pack_one,
        pack_progress,
        pack_concurrency_get,
        pack_concurrency_put,
        errors,
        pack_errors,
        pack_runs,
        pack_run,
        retry,
        pack_retry,
        partitions,
        pack_partitions,
        coverage,
        pack_coverage,
        builds,
        build,
        build_plan,
        build_start,
        lineage
    ))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn pipeline_error(e: PipelineError) -> Result<Response> {
    let detail =
        |status, code: &str, text: &str| Error::CustomError(status, ErrorDetail::new(code, text));
    Err(match e {
        PipelineError::Invalid { field, token } => return Ok(super::field_error(&field, &token)),
        PipelineError::Document(v) => {
            return Ok(super::violations_error(
                err_codes::PIPELINE_DOCUMENT_INVALID,
                v,
            ))
        }
        PipelineError::NotFound => detail(
            StatusCode::NOT_FOUND,
            err_codes::PIPELINE_NOT_FOUND,
            "Pipeline not found.",
        ),
        PipelineError::RunNotFound => detail(
            StatusCode::NOT_FOUND,
            err_codes::PIPELINE_RUN_NOT_FOUND,
            "Run not found.",
        ),
        PipelineError::NameTaken => detail(
            StatusCode::CONFLICT,
            err_codes::PIPELINE_NAME_TAKEN,
            "A pipeline of the org already has this name.",
        ),
        PipelineError::MarkingRequired(missing) => super::coded_error(
            StatusCode::FORBIDDEN,
            err_codes::MARKING_REQUIRED,
            "A clearance is missing for a marking of a table the pipeline reads.",
            Some(serde_json::json!({ "markings": missing })),
        ),
        PipelineError::RunActive => detail(
            StatusCode::CONFLICT,
            err_codes::PIPELINE_RUN_ACTIVE,
            "A run of this pipeline is queued or running.",
        ),
        PipelineError::Continuous => detail(
            StatusCode::CONFLICT,
            err_codes::PIPELINE_CONTINUOUS,
            "A continuous pipeline is started and stopped, not run.",
        ),
        PipelineError::NotContinuous => detail(
            StatusCode::CONFLICT,
            err_codes::PIPELINE_NOT_CONTINUOUS,
            "This pipeline has no stream step: run it instead.",
        ),
        PipelineError::Stream(code, args) => super::coded_error(
            StatusCode::CONFLICT,
            &code,
            "The continuous pipeline is refused.",
            Some(args),
        ),
        PipelineError::VersionConflict { current } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::PIPELINE_VERSION_CONFLICT,
            "The pipeline changed since it was read; reload it.",
            Some(serde_json::json!({ "current": current })),
        ),
        PipelineError::Db(e) => {
            tracing::error!(error = %e, "pipeline database error");
            Error::InternalServerError
        }
    })
}

/// The Tables a pipeline writes say what its progress says: a missing
/// clearance for one of their markings refuses it (D1076, D801).
async fn tables_cleared(
    ctx: &AppContext,
    org: &OrgContext,
    doc: &pnex_core::pipeline::Document,
) -> Option<Result<Response>> {
    for name in doc.table_writes() {
        let table = match datasets_by_name(ctx, org.org.id, name).await {
            Ok(Some(id)) => id,
            Ok(None) => continue,
            Err(e) => {
                tracing::error!(error = %e, "pipeline progress: tables");
                return Some(Err(Error::InternalServerError));
            }
        };
        if let Some(refused) = super::datasets::governed(ctx, org, table, "progress").await {
            return Some(refused);
        }
    }
    None
}

async fn datasets_by_name(
    ctx: &AppContext,
    org: i64,
    name: &str,
) -> std::result::Result<Option<Uuid>, sea_orm::DbErr> {
    use sea_orm::ConnectionTrait;
    Ok(ctx
        .db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT id FROM datasets WHERE org_id = $1 AND name = $2",
            vec![org.into(), name.into()],
        ))
        .await?
        .and_then(|r| r.try_get::<Uuid>("", "id").ok()))
}

/// `GET /api/v1/pipelines/{id}/progress`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/progress",
    tag = "pipelines",
    operation_id = "pipelines_progress",
    summary = "Read the progress of an org pipeline",
    description = "What the pipeline does now and what it read of each source: state, next run, positions (items by partition and state for a tracked enumeration, the cursor of a connector step, the inbox of a webhook), the rate measured over 1 h and 24 h, and when the items left are read at that rate. Carries 200 partitions at most, the others through `…/partitions`. Gives the last commit of each Table it writes. Requires `datasets:read` and a clearance for every marking of the Tables it writes; the last run, the reason of its state and the pause of a host it reads come with `pipelines:read` only.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineProgress),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn progress(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let p = match pipelines::get(&ctx.db, org.org.id, id).await {
        Ok(p) => p,
        Err(e) => return pipeline_error(e),
    };
    let doc = match pipelines::checked(&p.document) {
        Ok(d) => d,
        Err(e) => return pipeline_error(e),
    };
    if let Some(refused) = tables_cleared(&ctx, &org, &doc).await {
        return refused;
    }
    let full = org.can("pipelines:read");
    match pipelines::progress(&ctx.db, org.org.id, &p, &doc, full, chrono::Utc::now()).await {
        Ok(out) => format::json(out),
        Err(e) => pipeline_error(e),
    }
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/progress`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}/progress",
    tag = "pipelines",
    operation_id = "pipelines_pack_progress",
    summary = "Read the progress of a pack pipeline",
    description = "The progress of a pipeline of a pack the org installed, in the same form as an org pipeline's: state, next run of the pack scheduler, positions, measured rate and when the items left are read. Requires `datasets:read` and a clearance for every marking of the Tables it writes; the last run, the reason of its state and the pause of a host it reads come with `pipelines:read` only.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack")
    ),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineProgress),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_progress(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
) -> Result<Response> {
    use crate::services::pipeline_engine::store;
    let sp = match store::installed(&ctx.db, org.org.id, &pack, &key).await {
        Ok(Some(sp)) => sp,
        Ok(None) => return pipeline_error(PipelineError::NotFound),
        Err(e) => return pipeline_error(PipelineError::Db(e)),
    };
    if let Some(refused) = tables_cleared(&ctx, &org, &sp.doc).await {
        return refused;
    }
    let full = org.can("pipelines:read");
    match store::progress_of(&ctx.db, org.org.id, sp, full, chrono::Utc::now()).await {
        Ok(out) => format::json(out),
        Err(e) => super::datasets::dataset_error(e),
    }
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}",
    tag = "pipelines",
    operation_id = "pipelines_pack_get",
    summary = "Get a pack pipeline",
    description = "A pipeline of a pack the org installed: its name, its document as the pack ships it and the installed pack version. Read-only. Requires `pipelines:read`.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack")
    ),
    responses(
        (status = 200, body = pnex_core::pipelines::PackPipeline),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
) -> Result<Response> {
    use crate::services::pipeline_engine::store;
    let sp = match store::installed(&ctx.db, org.org.id, &pack, &key).await {
        Ok(Some(sp)) => sp,
        Ok(None) => return pipeline_error(PipelineError::NotFound),
        Err(e) => return pipeline_error(PipelineError::Db(e)),
    };
    let pack_version = match store::pack_version(&ctx.db, org.org.id, &sp.pack).await {
        Ok(v) => v,
        Err(e) => return pipeline_error(PipelineError::Db(e)),
    };
    format::json(pnex_core::pipelines::PackPipeline {
        pipeline_ref: sp.id(),
        pack: sp.pack.clone(),
        key: sp.doc.key.clone(),
        name: sp.name(),
        document: sp.text.to_string(),
        steps: sp.doc.steps.iter().map(|s| s.name().to_string()).collect(),
        schedule: sp.doc.schedule.clone(),
        pack_version,
    })
}

/// The journal key of an org pipeline the org holds, or the refusal.
async fn own_key(
    ctx: &AppContext,
    org: i64,
    id: Uuid,
) -> std::result::Result<String, Result<Response>> {
    match pipelines::get(&ctx.db, org, id).await {
        Ok(_) => Ok(id.to_string()),
        Err(e) => Err(pipeline_error(e)),
    }
}

/// The journal key of a pack pipeline the org installed, or the refusal.
async fn pack_key(
    ctx: &AppContext,
    org: i64,
    pack: &str,
    key: &str,
) -> std::result::Result<String, Result<Response>> {
    match crate::services::pipeline_engine::store::installed(&ctx.db, org, pack, key).await {
        Ok(Some(sp)) => Ok(sp.id()),
        Ok(None) => Err(pipeline_error(PipelineError::NotFound)),
        Err(e) => Err(pipeline_error(PipelineError::Db(e))),
    }
}

async fn errors_of(ctx: &AppContext, org: i64, key: &str) -> Result<Response> {
    match crate::services::pipeline_engine::observe::errors(&ctx.db, org, key).await {
        Ok(out) => format::json(out),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

async fn retry_of(
    ctx: &AppContext,
    org: i64,
    key: &str,
    which: &pnex_core::pipelines::ItemsRetry,
) -> Result<Response> {
    match crate::services::pipeline_engine::observe::retry(&ctx.db, org, key, which).await {
        Ok(items) => format::json(pnex_core::pipelines::ItemsRetried { items }),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

/// `GET /api/v1/pipelines/{id}/errors`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/errors",
    tag = "pipelines",
    operation_id = "pipelines_errors",
    summary = "Read the failed items of an org pipeline",
    description = "The items whose last read failed, grouped by code, the largest group first, with the 20 latest items of each group: partition, period, arguments, failures in a row and when a run takes it again. Requires `pipelines:read`.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineErrors),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn errors(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match own_key(&ctx, org.org.id, id).await {
        Ok(key) => errors_of(&ctx, org.org.id, &key).await,
        Err(refused) => refused,
    }
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/errors`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}/errors",
    tag = "pipelines",
    operation_id = "pipelines_pack_errors",
    summary = "Read the failed items of a pack pipeline",
    description = "The failed items of a pipeline of a pack the org installed, in the same form as an org pipeline's. Requires `pipelines:read`.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack")
    ),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineErrors),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_errors(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
) -> Result<Response> {
    match pack_key(&ctx, org.org.id, &pack, &key).await {
        Ok(key) => errors_of(&ctx, org.org.id, &key).await,
        Err(refused) => refused,
    }
}

/// `POST /api/v1/pipelines/{id}/items/retry`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines/{id}/items/retry",
    tag = "pipelines",
    operation_id = "pipelines_items_retry",
    summary = "Take the failed items of an org pipeline again",
    description = "Makes the failed items due at once for the next run, their failures in a row forgotten; a `code` or a `partition` narrows them. Starts no run. Requires `pipelines:run`.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    request_body = pnex_core::pipelines::ItemsRetry,
    responses(
        (status = 200, body = pnex_core::pipelines::ItemsRetried),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn retry(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Json(which): Json<pnex_core::pipelines::ItemsRetry>,
) -> Result<Response> {
    match own_key(&ctx, org.org.id, id).await {
        Ok(key) => retry_of(&ctx, org.org.id, &key, &which).await,
        Err(refused) => refused,
    }
}

/// `POST /api/v1/pipelines/packs/{pack}/{key}/items/retry`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines/packs/{pack}/{key}/items/retry",
    tag = "pipelines",
    operation_id = "pipelines_pack_items_retry",
    summary = "Take the failed items of a pack pipeline again",
    description = "Makes the failed items of a pack pipeline due at once for the org's next run, their failures in a row forgotten; a `code` or a `partition` narrows them. Starts no run. Requires `pipelines:run`.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack")
    ),
    request_body = pnex_core::pipelines::ItemsRetry,
    responses(
        (status = 200, body = pnex_core::pipelines::ItemsRetried),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_retry(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
    Json(which): Json<pnex_core::pipelines::ItemsRetry>,
) -> Result<Response> {
    match pack_key(&ctx, org.org.id, &pack, &key).await {
        Ok(key) => retry_of(&ctx, org.org.id, &key, &which).await,
        Err(refused) => refused,
    }
}

use pnex_core::pipelines::PackConcurrency;

/// A lower value for a pack pipeline (D1086).
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct PackConcurrencyUpdate {
    /// At most the document's value; `null` returns to it.
    pub concurrency: Option<pnex_core::pipeline::doc::Concurrency>,
}

async fn pack_concurrency_of(
    ctx: &AppContext,
    org: i64,
    sp: &crate::services::pipeline_engine::store::Shipped,
) -> Result<Response> {
    use crate::services::pipeline_engine::concurrency;
    let id = sp.id();
    let read = async {
        let lowered = concurrency::lowered(&ctx.db, org, &id).await?;
        let (effective, _) = concurrency::effective(&ctx.db, org, &id, &sp.doc).await?;
        Ok::<_, sea_orm::DbErr>((lowered, effective))
    };
    match read.await {
        Ok((lowered, effective)) => format::json(PackConcurrency {
            document: sp.doc.concurrency.unwrap_or_default(),
            lowered,
            effective,
        }),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/concurrency`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}/concurrency",
    tag = "pipelines",
    operation_id = "pipelines_pack_concurrency_get",
    summary = "Read the concurrency of a pack pipeline",
    description = "Runs at once and items one run reads at once: the document's value, the lower value the org set and the value a run uses. Requires `pipelines:read`.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack")
    ),
    responses(
        (status = 200, body = PackConcurrency),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_concurrency_get(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
) -> Result<Response> {
    use crate::services::pipeline_engine::store;
    match store::installed(&ctx.db, org.org.id, &pack, &key).await {
        Ok(Some(sp)) => pack_concurrency_of(&ctx, org.org.id, sp).await,
        Ok(None) => pipeline_error(PipelineError::NotFound),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

/// `PUT /api/v1/pipelines/packs/{pack}/{key}/concurrency`
#[utoipa::path(
    put,
    path = "/api/v1/pipelines/packs/{pack}/{key}/concurrency",
    tag = "pipelines",
    operation_id = "pipelines_pack_concurrency_set",
    summary = "Lower the concurrency of a pack pipeline",
    description = "Sets a lower value for this org's runs of a pack pipeline, never above the document's; `null` returns to the document's value. Requires `pipelines:write`.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack")
    ),
    request_body = PackConcurrencyUpdate,
    responses(
        (status = 200, body = PackConcurrency),
        (status = 400, description = "`field-invalid`: `concurrency.runs` or `concurrency.items` below 1 or above the document (`max:<n>`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_concurrency_put(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
    Json(body): Json<PackConcurrencyUpdate>,
) -> Result<Response> {
    use crate::services::pipeline_engine::{concurrency, store};
    let sp = match store::installed(&ctx.db, org.org.id, &pack, &key).await {
        Ok(Some(sp)) => sp,
        Ok(None) => return pipeline_error(PipelineError::NotFound),
        Err(e) => return pipeline_error(PipelineError::Db(e)),
    };
    if let Some(c) = body.concurrency {
        let top = sp.doc.concurrency.unwrap_or_default();
        for (field, v, max) in [
            ("concurrency.runs", c.runs, top.runs),
            ("concurrency.items", c.items, top.items),
        ] {
            if v == 0 || v > max {
                return Ok(super::field_error(field, &format!("max:{max}")));
            }
        }
    }
    let id = sp.id();
    if let Err(e) =
        concurrency::set_lowered(&ctx.db, org.org.id, &id, body.concurrency, org.auth.user.id).await
    {
        return pipeline_error(PipelineError::Db(e));
    }
    pack_concurrency_of(&ctx, org.org.id, sp).await
}

async fn partitions_page(
    ctx: &AppContext,
    org: i64,
    pipeline: &str,
    path: &str,
    q: &PageQuery,
) -> Result<Response> {
    use crate::services::pipeline_engine::observe;
    let page = q.page();
    let limit = page.limit.min(observe::PARTITIONS_PAGE_MAX);
    match observe::partitions_page(
        &ctx.db,
        org,
        pipeline,
        chrono::Utc::now(),
        limit,
        page.offset,
    )
    .await
    {
        Ok((count, rows)) => format::json(pagination::envelope(path, &[], page, count, rows)),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

/// `GET /api/v1/pipelines/{id}/partitions`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/partitions",
    tag = "pipelines",
    operation_id = "pipelines_partitions",
    summary = "List the partitions of an org pipeline",
    description = "The partitions of the pipeline's tracked enumeration in pick order, each with its items by state, the last period it is complete through and when its items left are read at the measured rate. Empty for a pipeline without a tracked enumeration. Requires `datasets:read` and a clearance for every marking of the Tables it writes. Paginated (`limit`/`offset`).",
    params(
        ("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)"),
        PageQuery
    ),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::PartitionProgress>),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn partitions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let p = match pipelines::get(&ctx.db, org.org.id, id).await {
        Ok(p) => p,
        Err(e) => return pipeline_error(e),
    };
    let doc = match pipelines::checked(&p.document) {
        Ok(d) => d,
        Err(e) => return pipeline_error(e),
    };
    if let Some(refused) = tables_cleared(&ctx, &org, &doc).await {
        return refused;
    }
    let path = format!("/api/v1/pipelines/{id}/partitions");
    partitions_page(&ctx, org.org.id, &p.id, &path, &q).await
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/partitions`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}/partitions",
    tag = "pipelines",
    operation_id = "pipelines_pack_partitions",
    summary = "List the partitions of a pack pipeline",
    description = "The partitions of a pack pipeline's tracked enumeration, in the same form as an org pipeline's. Requires `datasets:read` and a clearance for every marking of the Tables it writes. Paginated (`limit`/`offset`).",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack"),
        PageQuery
    ),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::PartitionProgress>),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_partitions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    use crate::services::pipeline_engine::store;
    let sp = match store::installed(&ctx.db, org.org.id, &pack, &key).await {
        Ok(Some(sp)) => sp,
        Ok(None) => return pipeline_error(PipelineError::NotFound),
        Err(e) => return pipeline_error(PipelineError::Db(e)),
    };
    if let Some(refused) = tables_cleared(&ctx, &org, &sp.doc).await {
        return refused;
    }
    let path = format!("/api/v1/pipelines/packs/{pack}/{key}/partitions");
    partitions_page(&ctx, org.org.id, &sp.id(), &path, &q).await
}

/// Which part of the coverage grid to read (D1081).
#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct CoverageQuery {
    /// First period column, in the form of `step`: `2024-03-05`, `2024-W09`, `2024-03`, `2024-Q1`, `2024`.
    from: Option<String>,
    /// Last period column, in the same form.
    to: Option<String>,
    /// How periods are grouped: the step of the progress axis (the default) or wider.
    #[param(value_type = Option<pnex_core::pipelines::CoverageStep>)]
    step: Option<String>,
    /// First partition of the page, in pick order.
    #[param(value_type = Option<i64>)]
    partition_offset: Option<String>,
}

async fn coverage_of(
    ctx: &AppContext,
    org: i64,
    key: &str,
    doc: &pnex_core::pipeline::Document,
    q: &CoverageQuery,
) -> Result<Response> {
    use crate::services::pipeline_engine::observe;
    use pnex_core::pipeline::doc::Step;
    let axis = match doc.steps.first() {
        Some(Step::Enumerate(e)) if e.track => e.progress_axis().and_then(|a| a.periods),
        _ => None,
    };
    let Some(axis) = axis else {
        return format::json(pnex_core::pipelines::PipelineCoverage {
            step: None,
            periods: Vec::new(),
            partitions: 0,
            rows: Vec::new(),
        });
    };
    let step = match q.step.as_deref() {
        None => observe::axis_step(axis),
        Some(s) => match serde_json::from_value(serde_json::Value::String(s.into())) {
            Ok(step) => step,
            Err(_) => return Ok(super::field_error("step", "invalid")),
        },
    };
    let Some(group) = observe::coverage_group(axis, step) else {
        return Ok(super::field_error("step", "invalid"));
    };
    let offset = match q.partition_offset.as_deref().map(str::parse::<i64>) {
        None => 0,
        Some(Ok(n)) if n >= 0 => n,
        _ => return Ok(super::field_error("partition_offset", "invalid")),
    };
    for (field, value) in [("from", &q.from), ("to", &q.to)] {
        if value.as_ref().is_some_and(|v| v.len() > 16) {
            return Ok(super::field_error(field, "max_length:16"));
        }
    }
    let read = observe::coverage(
        &ctx.db,
        org,
        key,
        step,
        group,
        q.from.as_deref(),
        q.to.as_deref(),
        offset,
    );
    match read.await {
        Ok(c) => format::json(c),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

/// `GET /api/v1/pipelines/{id}/coverage`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/coverage",
    tag = "pipelines",
    operation_id = "pipelines_coverage",
    summary = "Read the coverage of an org pipeline",
    description = "The items of the pipeline's tracked enumeration by period of its progress axis and by partition: each cell counts its items by state (`pending` = enumerated, never asked) and the rows they wrote. 366 periods and 200 partitions at most, the next partitions through `partition_offset`. Without a periods axis, `step` is null and the grid empty. Requires `datasets:read` and a clearance for every marking of the Tables it writes.",
    params(
        ("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)"),
        CoverageQuery
    ),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineCoverage),
        (status = 400, description = "`field-invalid`: `step` narrower than the axis or cutting its periods, a bad `partition_offset`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn coverage(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Query(q): Query<CoverageQuery>,
) -> Result<Response> {
    let p = match pipelines::get(&ctx.db, org.org.id, id).await {
        Ok(p) => p,
        Err(e) => return pipeline_error(e),
    };
    let doc = match pipelines::checked(&p.document) {
        Ok(d) => d,
        Err(e) => return pipeline_error(e),
    };
    if let Some(refused) = tables_cleared(&ctx, &org, &doc).await {
        return refused;
    }
    coverage_of(&ctx, org.org.id, &p.id, &doc, &q).await
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/coverage`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}/coverage",
    tag = "pipelines",
    operation_id = "pipelines_pack_coverage",
    summary = "Read the coverage of a pack pipeline",
    description = "The coverage of a pipeline of a pack the org installed, in the same form as an org pipeline's. Requires `datasets:read` and a clearance for every marking of the Tables it writes.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack"),
        CoverageQuery
    ),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineCoverage),
        (status = 400, description = "`field-invalid`: `step` narrower than the axis or cutting its periods, a bad `partition_offset`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_coverage(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
    Query(q): Query<CoverageQuery>,
) -> Result<Response> {
    use crate::services::pipeline_engine::store;
    let sp = match store::installed(&ctx.db, org.org.id, &pack, &key).await {
        Ok(Some(sp)) => sp,
        Ok(None) => return pipeline_error(PipelineError::NotFound),
        Err(e) => return pipeline_error(PipelineError::Db(e)),
    };
    if let Some(refused) = tables_cleared(&ctx, &org, &sp.doc).await {
        return refused;
    }
    coverage_of(&ctx, org.org.id, &sp.id(), &sp.doc, &q).await
}

fn build_error(e: BuildError) -> Result<Response> {
    let not_found = |code: &str, text: &str| {
        Error::CustomError(StatusCode::NOT_FOUND, ErrorDetail::new(code, text))
    };
    Err(match e {
        BuildError::NotFound => not_found(err_codes::BUILD_NOT_FOUND, "Build not found."),
        BuildError::TargetNotFound => not_found(
            err_codes::BUILD_NOT_FOUND,
            "No pipeline or import of the org has this id.",
        ),
        BuildError::Plan(e) => {
            let (code, args) = data_builds::plan_refusal(&e);
            super::coded_error(
                StatusCode::CONFLICT,
                code,
                "The dependencies of this target cannot be ordered.",
                Some(args),
            )
        }
        BuildError::Db(e) => {
            tracing::error!(error = %e, "build database error");
            Error::InternalServerError
        }
    })
}

/// A build runs what its steps run: its caller needs each right (R2).
fn deny_without_rights(org: &OrgContext, steps: &[BuildStep]) -> Result<()> {
    match data_builds::rights_of(steps)
        .into_iter()
        .find(|p| !org.can(p))
    {
        Some(p) => Err(crate::auth::access_denied(p)),
        None => Ok(()),
    }
}

/// Page of a list (`limit`/`offset`, D14).
#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct PageQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

impl PageQuery {
    fn page(&self) -> PageParams {
        PageParams::from(self.limit.as_deref(), self.offset.as_deref())
    }
}

/// `GET /api/v1/pipelines`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines",
    tag = "pipelines",
    operation_id = "pipelines_list",
    summary = "List the pipelines",
    description = "Pipelines of the org by name, with their current document. Requires `pipelines:read`. Paginated (`limit`/`offset`), filtered by `label` (D218).",
    params(pagination::LabeledPageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::Pipeline>),
        (status = 400, description = "Invalid `label` filter", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<pagination::LabeledPageQuery>,
) -> Result<Response> {
    let page = q.page();
    let only = match q
        .uuids(&ctx.db, org.org.id, pnex_core::resources::KIND_PIPELINE)
        .await
    {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    match pipelines::list(&ctx.db, org.org.id, only, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            "/api/v1/pipelines",
            &q.filters(),
            page,
            count,
            rows,
        )),
        Err(e) => pipeline_error(e),
    }
}

/// Which pipelines of the list to read (§6.3).
#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct BoardQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
    /// Only the pipelines in this state.
    #[param(value_type = Option<pnex_core::pipelines::PipelineState>)]
    state: Option<String>,
    /// Part of a name, a ref or a Table written (case-insensitive).
    q: Option<String>,
    /// Only the org's pipelines or only those of its packs.
    #[param(value_type = Option<pnex_core::pipelines::PipelineOrigin>)]
    origin: Option<String>,
    /// Label filter `name` / `name:value` (D218), on org and pack pipelines alike.
    label: Option<String>,
    /// Only this pipeline: its id, or `<pack>/<key>` (a page's header).
    pipeline: Option<String>,
}

/// `GET /api/v1/pipelines/board`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/board",
    tag = "pipelines",
    operation_id = "pipelines_board",
    summary = "List the pipelines with their state",
    description = "The org's pipelines and those of the packs it installed, by name: state and reason, how the last 20 runs ended, the first position, the next run and the Tables written. A cursor's `value` is given only to a holder of `datasets:read` cleared for every marking of the Tables the pipeline writes. `counts` gives the number of pipelines in each state among those matching `q` and `origin`; `pauses` the host pauses now. `label` keeps the pipelines, org or pack, that carry the labels (D218). Requires `pipelines:read`. Paginated (`limit`/`offset`).",
    params(BoardQuery),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineBoard),
        (status = 400, description = "`field-invalid`: a bad `state` or `origin`, `q` over 255 characters; an invalid `label` filter", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn board(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<BoardQuery>,
) -> Result<Response> {
    use crate::services::pipeline_engine::board;
    fn parse<T: serde::de::DeserializeOwned>(
        v: Option<&str>,
    ) -> std::result::Result<Option<T>, ()> {
        v.map(|s| serde_json::from_value(serde_json::Value::String(s.into())))
            .transpose()
            .map_err(|_| ())
    }
    let Ok(state) = parse(q.state.as_deref()) else {
        return Ok(super::field_error("state", "invalid"));
    };
    let Ok(origin) = parse(q.origin.as_deref()) else {
        return Ok(super::field_error("origin", "invalid"));
    };
    if q.q.as_ref().is_some_and(|v| v.chars().count() > 255) {
        return Ok(super::field_error("q", "max_length:255"));
    }
    let only = match pagination::label_ids(
        &ctx.db,
        org.org.id,
        q.label.as_deref(),
        pnex_core::resources::KIND_PIPELINE,
    )
    .await
    {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    if q.pipeline.as_ref().is_some_and(|v| v.chars().count() > 160) {
        return Ok(super::field_error("pipeline", "max_length:160"));
    }
    // With a label too, only the pipeline if it carries the label.
    let only = match (only, q.pipeline.clone()) {
        (only, None) => only,
        (None, Some(p)) => Some(vec![p]),
        (Some(ids), Some(p)) => Some(ids.into_iter().filter(|i| *i == p).collect()),
    };
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let query = board::BoardQuery {
        state,
        q: q.q.as_deref(),
        origin,
        only,
        limit: page.limit,
        offset: page.offset,
    };
    let mut read = match board::board(&ctx.db, org.org.id, &query, chrono::Utc::now()).await {
        Ok(r) => r,
        Err(e) => return super::datasets::dataset_error(e),
    };
    // A cursor's value is source data: shown as `…/progress` shows it, to a
    // reader of Tables cleared for every Table the pipeline writes.
    for row in &mut read.rows {
        let Some(p) = row.position.as_mut().filter(|p| p.value.is_some()) else {
            continue;
        };
        let mut cleared = org.can("datasets:read");
        for name in &row.writes {
            if !cleared {
                break;
            }
            match datasets_by_name(&ctx, org.org.id, name).await {
                Ok(Some(table)) => {
                    cleared = super::datasets::governed(&ctx, &org, table, "progress")
                        .await
                        .is_none();
                }
                Ok(None) => {}
                Err(_) => cleared = false,
            }
        }
        if !cleared {
            p.value = None;
        }
    }
    let filters: Vec<(String, String)> = [
        ("state", &q.state),
        ("q", &q.q),
        ("origin", &q.origin),
        ("label", &q.label),
        ("pipeline", &q.pipeline),
    ]
    .into_iter()
    .filter_map(|(k, v)| v.clone().map(|v| (k.to_string(), v)))
    .collect();
    let mut body = pagination::envelope(
        "/api/v1/pipelines/board",
        &filters,
        page,
        read.count,
        read.rows,
    );
    body["counts"] = serde_json::to_value(read.counts).unwrap_or_default();
    body["pauses"] = serde_json::to_value(read.pauses).unwrap_or_default();
    format::json(body)
}

/// What it will run unattended, the caller must be able to run now (R2).
fn may_schedule(org: &OrgContext) -> Result<()> {
    match data_builds::PIPELINE_RIGHTS.iter().find(|p| !org.can(p)) {
        Some(p) => Err(crate::auth::access_denied(p)),
        None => Ok(()),
    }
}

/// `POST /api/v1/pipelines`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines",
    tag = "pipelines",
    operation_id = "pipelines_create",
    summary = "Create a pipeline",
    description = "Creates a pipeline from a YAML engine document (steps such as `fetch`, `read`, `sql`, `write`), after its `tests:` pass on the answers they hold. A navigation (`browse`) plays in the starter's browser agent. It may not share into another org, read pack settings, nor hold its schedule: that one goes in `recurrence`. A site rule (`key: site_rule`) is a pipeline too: its `rule` is answered. Requires `pipelines:write`, plus the rights of `PUT …/schedule` with a `recurrence`.",
    request_body = pnex_core::pipelines::PipelineInput,
    responses(
        (status = 201, body = pnex_core::pipelines::Pipeline),
        (status = 400, description = "`pipeline-document-invalid` (`errors.violations`: `path`, `token`; a failed test is under `tests.<n>`) or `field-invalid` on `name` or `recurrence`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`pipeline-name-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<PipelineInput>,
) -> Result<Response> {
    if input.recurrence.is_some() {
        may_schedule(&org)?;
    }
    let (author, recurrence) = (org.auth.user.id, input.recurrence.as_ref());
    match pipelines::create(
        &ctx,
        org.org.id,
        &input.name,
        &input.document,
        recurrence,
        author,
    )
    .await
    {
        Ok(p) => Ok((StatusCode::CREATED, Json(p)).into_response()),
        Err(e) => pipeline_error(e),
    }
}

/// `POST /api/v1/pipelines/validate`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines/validate",
    tag = "pipelines",
    operation_id = "pipelines_validate",
    summary = "Check a pipeline document",
    description = "Checks a YAML document and plays its `tests:` without saving it, and answers the tables it reads and writes and the rights its run needs. Loops through other pipelines are only found at save. Requires `pipelines:read`.",
    request_body = pnex_core::pipelines::PipelineDraft,
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineCheck),
        (status = 400, description = "`pipeline-document-invalid` (`errors.violations`: `path`, `token`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn validate(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<pnex_core::pipelines::PipelineDraft>,
) -> Result<Response> {
    match pipelines::check(&ctx, org.org.id, &input.document).await {
        Ok(doc) => format::json(doc),
        Err(e) => pipeline_error(e),
    }
}

/// `POST /api/v1/pipelines/probe`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines/probe",
    tag = "pipelines",
    operation_id = "pipelines_probe",
    summary = "Probe a pipeline document",
    description = "Reads a YAML document up to the step whose `as` is `step`, on one row, without saving it and without writes: its write steps are left out and nothing of the probe is kept. Answers what each step did and the first 20 rows of the last one as text. When a `write: objects` step reads that step and the caller holds `ontology:read`, `objects` counts what it would write, with the first warnings and errors, against the kept base of the saved pipeline `pipeline_id` when given. A document with an `asked` axis takes its rows in `rows`, as a run does. A navigation (`browse`) before the step is refused. Requires `pipelines:run`, the table rights of a run (`datasets:read`, `datasets:write`, `connectors:use` for a connector step) and a clearance for every marking of the tables it reads.",
    request_body = pnex_core::pipelines::PipelineProbe,
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineProbeResult),
        (status = 400, description = "`pipeline-document-invalid` (`errors.violations`: `path`, `token`); `field-invalid`: `step` unknown or after a navigation (`browse`), `rows` as for a run", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn probe(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<pnex_core::pipelines::PipelineProbe>,
) -> Result<Response> {
    let doc = match pipelines::probed(&input.document, &input.step) {
        Ok(d) => d,
        Err(e) => return pipeline_error(e),
    };
    if let Some(p) = doc.rights().into_iter().find(|p| !org.can(p)) {
        return Err(crate::auth::access_denied(p));
    }
    if let Err((field, token)) = run_rows(doc.asked_axis(), &input.rows) {
        return Ok(super::field_error(&field, &token));
    }
    let rows = input
        .rows
        .into_iter()
        .map(|r| r.into_iter().map(|(k, v)| (k, v.into())).collect())
        .collect();
    let full = match pipelines::checked(&input.document) {
        Ok(d) => d,
        Err(e) => return pipeline_error(e),
    };
    let preview = pipelines::Preview {
        full: &full,
        pipeline: input.pipeline_id.as_deref().and_then(|p| p.parse().ok()),
        may_read: org.can("ontology:read"),
    };
    match pipelines::probe(
        &ctx,
        org.org.id,
        org.auth.user.id,
        &input.document,
        &doc,
        rows,
        preview,
    )
    .await
    {
        Ok(r) => format::json(r),
        Err(e) => pipeline_error(e),
    }
}

/// `GET /api/v1/pipelines/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}",
    tag = "pipelines",
    operation_id = "pipelines_get",
    summary = "Get a pipeline",
    description = "One pipeline with its current document. Requires `pipelines:read`.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::Pipeline),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match pipelines::get(&ctx.db, org.org.id, id).await {
        Ok(p) => format::json(p),
        Err(e) => pipeline_error(e),
    }
}

/// `PUT /api/v1/pipelines/{id}`
#[utoipa::path(
    put,
    path = "/api/v1/pipelines/{id}",
    tag = "pipelines",
    operation_id = "pipelines_update",
    summary = "Save a new version of a pipeline",
    description = "Replaces the document and adds a version, on the version that was read (`expected_version`). A run keeps the version it started with. `recurrence` sets its schedule, `null` stops it, absent leaves it. Requires `pipelines:write`, plus the rights of `PUT …/schedule` to change it.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    request_body = pnex_core::pipelines::PipelineUpdate,
    responses(
        (status = 200, body = pnex_core::pipelines::Pipeline),
        (status = 400, description = "`pipeline-document-invalid` (`errors.violations`: `path`, `token`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`pipeline-version-conflict` (args `current`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Json(input): Json<PipelineUpdate>,
) -> Result<Response> {
    // A file applied again gives the same schedule back: neither a right nor a new date.
    let recurrence = match &input.recurrence {
        None => None,
        Some(wanted) => match pipelines::get(&ctx.db, org.org.id, id).await {
            Ok(p) => (*wanted != p.recurrence).then_some(wanted.as_ref()),
            Err(e) => return pipeline_error(e),
        },
    };
    match recurrence {
        Some(Some(_)) => may_schedule(&org)?,
        Some(None) if !org.can("pipelines:run") => {
            return Err(crate::auth::access_denied("pipelines:run"))
        }
        _ => {}
    }
    let saved = pipelines::update(
        &ctx,
        org.org.id,
        id,
        &input.document,
        input.expected_version,
        recurrence,
        org.auth.user.id,
    )
    .await;
    match saved {
        Ok(p) => format::json(p),
        Err(e) => pipeline_error(e),
    }
}

/// `DELETE /api/v1/pipelines/{id}`
#[utoipa::path(
    delete,
    path = "/api/v1/pipelines/{id}",
    tag = "pipelines",
    operation_id = "pipelines_delete",
    summary = "Delete a pipeline",
    description = "Removes a pipeline, its versions, its runs and the lineage they wrote; the datasets it computed stay. Requires `pipelines:delete`.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`pipeline-run-active`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match pipelines::delete(&ctx.db, org.org.id, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => pipeline_error(e),
    }
}

/// `GET /api/v1/pipelines/{id}/versions`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/versions",
    tag = "pipelines",
    operation_id = "pipelines_versions_list",
    summary = "List the versions of a pipeline",
    description = "Saved documents, newest first. Requires `pipelines:read`. Paginated (`limit`/`offset`).",
    params(
        ("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)"),
        PageQuery
    ),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::PipelineVersion>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let page = q.page();
    match pipelines::versions(&ctx.db, org.org.id, id, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            &format!("/api/v1/pipelines/{id}/versions"),
            &[],
            page,
            count,
            rows,
        )),
        Err(e) => pipeline_error(e),
    }
}

/// `POST /api/v1/pipelines/{id}/runs`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines/{id}/runs",
    tag = "pipelines",
    operation_id = "pipelines_runs_start",
    summary = "Run a pipeline",
    description = "Queues a run of the current version; read its state with `GET /pipelines/{id}/runs/{run_id}`. A pipeline whose enumerate step has an `asked` axis (a site rule) takes its rows in `rows` (one row per value: the axis column and its asked columns), at most 100; any other pipeline refuses them. Body optional. Requires `pipelines:run`, the rights its writes need (`datasets:read` and `datasets:write` always; `ontology:write`, `time-ranges:write`, `proposals:file` or `media:write` for those targets), and a clearance for every marking of the tables it reads. The run checks them again when it starts.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    request_body = Option<pnex_core::pipelines::PipelineRunStart>,
    responses(
        (status = 202, body = pnex_core::pipelines::PipelineRun),
        (status = 400, description = "`field-invalid`: `rows` required, refused or too many; `rows.<n>.<column>` missing, unknown or too long", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`pipeline-run-active`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn start_run(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    // Read by hand: `Option<Json<_>>` refuses an empty body sent with a JSON
    // content type, and a run usually has no body.
    raw: axum::body::Bytes,
) -> Result<Response> {
    let current = match pipelines::get(&ctx.db, org.org.id, id).await {
        Ok(p) => p,
        Err(e) => return pipeline_error(e),
    };
    let doc = pipelines::checked(&current.document).ok();
    // A document saved checked: one of an older format needs the table rights only.
    let rights = doc
        .as_ref()
        .map(|d| d.rights())
        .unwrap_or_else(|| vec!["datasets:read", "datasets:write"]);
    if let Some(p) = rights.into_iter().find(|p| !org.can(p)) {
        return Err(crate::auth::access_denied(p));
    }
    let rows = match raw.is_empty() {
        true => Vec::new(),
        false => match serde_json::from_slice::<pnex_core::pipelines::PipelineRunStart>(&raw) {
            Ok(b) => b.rows,
            Err(_) => return Ok(super::field_error("rows", "invalid")),
        },
    };
    if let Err((field, token)) = run_rows(doc.as_ref().and_then(|d| d.asked_axis()), &rows) {
        return Ok(super::field_error(&field, &token));
    }
    let rows = rows
        .into_iter()
        .map(|r| r.into_iter().map(|(k, v)| (k, v.into())).collect())
        .collect();
    match pipelines::start_run(&ctx.db, org.org.id, id, org.auth.user.id, rows).await {
        Ok(r) => Ok((StatusCode::ACCEPTED, Json(r)).into_response()),
        Err(e) => pipeline_error(e),
    }
}

/// Checks the rows a start gives against the document's `asked` axis:
/// `Err((field, token))` on the first fault.
fn run_rows(
    axis: Option<&pnex_core::pipeline::doc::Axis>,
    rows: &[std::collections::BTreeMap<String, String>],
) -> std::result::Result<(), (String, String)> {
    use pnex_core::pipelines::RUN_ROWS_MAX;
    let Some(axis) = axis else {
        return match rows.is_empty() {
            true => Ok(()),
            false => Err(("rows".into(), "invalid".into())),
        };
    };
    if rows.is_empty() {
        return Err(("rows".into(), "required".into()));
    }
    if rows.len() > RUN_ROWS_MAX {
        return Err(("rows".into(), format!("max_items:{RUN_ROWS_MAX}")));
    }
    let asked = axis.asked.as_deref().unwrap_or_default();
    for (n, row) in rows.iter().enumerate() {
        if row.get(&axis.as_).is_none_or(|v| v.trim().is_empty()) {
            return Err((format!("rows.{n}.{}", axis.as_), "required".into()));
        }
        for (k, v) in row {
            if *k != axis.as_ && !asked.contains(k) {
                return Err((format!("rows.{n}.{k}"), "invalid".into()));
            }
            // Same bound as a navigation's parameters.
            if v.chars().count() > 500 {
                return Err((format!("rows.{n}.{k}"), "max_length:500".into()));
            }
        }
    }
    Ok(())
}

/// A page of the run journal, optionally of one end (D1077).
#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct RunsQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
    /// Keep the runs that ended so: `running`, `done`, `empty`, `throttled`, `failed`, `stopped` or `lost`.
    #[param(value_type = Option<pnex_core::pipelines::PipelineRunEnd>)]
    reason: Option<String>,
    /// Keep this run only: the `run_id` a version of a Table names (D1229).
    #[param(value_type = Option<String>, format = "uuid")]
    run_id: Option<String>,
}

async fn runs_of(
    ctx: &AppContext,
    org: i64,
    key: &str,
    path: &str,
    q: &RunsQuery,
) -> Result<Response> {
    const ENDS: [&str; 7] = [
        "running",
        "done",
        "empty",
        "throttled",
        "failed",
        "stopped",
        "lost",
    ];
    if q.reason.as_deref().is_some_and(|r| !ENDS.contains(&r)) {
        return Ok(super::field_error("reason", "invalid"));
    }
    let Ok(run) = q.run_id.as_deref().map(Uuid::parse_str).transpose() else {
        return Ok(super::field_error("run_id", "invalid"));
    };
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let read = crate::services::pipeline_engine::observe::runs_page(
        &ctx.db,
        org,
        key,
        q.reason.as_deref(),
        run,
        page.limit,
        page.offset,
    );
    match read.await {
        Ok((count, rows)) => format::json(pagination::envelope(path, &[], page, count, rows)),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

/// `GET /api/v1/pipelines/{id}/runs`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/runs",
    tag = "pipelines",
    operation_id = "pipelines_runs_list",
    summary = "List the run journal of an org pipeline",
    description = "One line per run, newest first: how it ended, its items by end, rows, bytes, push backs by host, time per step and the code of a failure. A queued run is not listed until it starts. Requires `pipelines:read`. Paginated (`limit`/`offset`), filtered by `reason` or `run_id`.",
    params(
        ("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)"),
        RunsQuery
    ),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::PipelineRunLine>),
        (status = 400, description = "`field-invalid`: `reason` is not an end of a run, or `run_id` not a UUID", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn runs(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Query(q): Query<RunsQuery>,
) -> Result<Response> {
    match own_key(&ctx, org.org.id, id).await {
        Ok(key) => {
            runs_of(
                &ctx,
                org.org.id,
                &key,
                &format!("/api/v1/pipelines/{id}/runs"),
                &q,
            )
            .await
        }
        Err(refused) => refused,
    }
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/runs`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}/runs",
    tag = "pipelines",
    operation_id = "pipelines_pack_runs_list",
    summary = "List the run journal of a pack pipeline",
    description = "The run journal of a pipeline of a pack the org installed, in the same form as an org pipeline's. Requires `pipelines:read`. Paginated (`limit`/`offset`), filtered by `reason` or `run_id`.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack"),
        RunsQuery
    ),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::PipelineRunLine>),
        (status = 400, description = "`field-invalid`: `reason` is not an end of a run, or `run_id` not a UUID", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`: no such pipeline, or the org did not install its pack", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_runs(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key)): Path<(String, String)>,
    Query(q): Query<RunsQuery>,
) -> Result<Response> {
    let path = format!("/api/v1/pipelines/packs/{pack}/{key}/runs");
    match pack_key(&ctx, org.org.id, &pack, &key).await {
        Ok(key) => runs_of(&ctx, org.org.id, &key, &path, &q).await,
        Err(refused) => refused,
    }
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/runs/{run_id}`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/packs/{pack}/{key}/runs/{run_id}",
    tag = "pipelines",
    operation_id = "pipelines_pack_runs_get",
    summary = "Get a run of a pack pipeline",
    description = "One line of the run journal of a pipeline of a pack the org installed, with the steps it played: the rows each gave and the error of the one that failed. Requires `pipelines:read`.",
    params(
        ("pack" = String, Path, description = "Pack key"),
        ("key" = String, Path, description = "Pipeline key in the pack"),
        ("run_id" = String, Path, format = "uuid", description = "Run id (UUID), a line of the run journal")
    ),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineRunDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found` or `pipeline-run-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn pack_run(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((pack, key, run_id)): Path<(String, String, Uuid)>,
) -> Result<Response> {
    let key = match pack_key(&ctx, org.org.id, &pack, &key).await {
        Ok(key) => key,
        Err(refused) => return refused,
    };
    let db = &ctx.db;
    let read = crate::services::pipeline_engine::observe::runs_page(
        db,
        org.org.id,
        &key,
        None,
        Some(run_id),
        1,
        0,
    );
    let line = match read.await {
        Ok((_, mut lines)) => match lines.pop() {
            Some(line) => line,
            None => return pipeline_error(PipelineError::RunNotFound),
        },
        Err(e) => return pipeline_error(PipelineError::Db(e)),
    };
    let node = format!("pipeline:{key}");
    match crate::services::ingest::run_steps(db, org.org.id, &node, run_id).await {
        Ok(journal) => format::json(pnex_core::pipelines::PipelineRunDetail { line, journal }),
        Err(e) => pipeline_error(PipelineError::Db(e)),
    }
}

/// `GET /api/v1/pipelines/{id}/runs/{run_id}`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/runs/{run_id}",
    tag = "pipelines",
    operation_id = "pipelines_runs_get",
    summary = "Get a run of a pipeline",
    description = "The job that carried one run, with its failure code, its arguments and its steps. `run_id` is a line of the run journal or the job `POST …/runs` answered. Requires `pipelines:read`.",
    params(
        ("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)"),
        ("run_id" = String, Path, format = "uuid", description = "Run id (UUID)")
    ),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineRun),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-run-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn run(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    match pipelines::get_run(&ctx.db, org.org.id, id, run_id).await {
        Ok(r) => format::json(r),
        Err(e) => pipeline_error(e),
    }
}

/// `PUT /api/v1/pipelines/{id}/schedule`
#[utoipa::path(
    put,
    path = "/api/v1/pipelines/{id}/schedule",
    tag = "pipelines",
    operation_id = "pipelines_schedule_set",
    summary = "Schedule a pipeline",
    description = "Sets when the pipeline and what it depends on run on their own, in order: a duration from `5m` to `24h`, or whole days (`start`, `every`, `unit`); `null` stops it. The caller answers for these runs: each one checks they may still run it. Requires `pipelines:run`, plus to set one `datasets:read` and `datasets:write`, and `ontology:write` when a step is an import.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    request_body = pnex_core::pipelines::PipelineSchedule,
    responses(
        (status = 200, body = pnex_core::pipelines::Pipeline),
        (status = 400, description = "`field-invalid` on `recurrence`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`build-cycle`, `build-dependency-missing`, `build-too-long` or `pipeline-continuous`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn schedule(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Json(input): Json<PipelineSchedule>,
) -> Result<Response> {
    // What it will run unattended, the caller must be able to run now.
    if input.recurrence.is_some() {
        let kind = BuildTargetKind::Pipeline;
        match data_builds::steps_of(&ctx.db, org.org.id, kind, id).await {
            Ok((_, steps)) => deny_without_rights(&org, &steps)?,
            Err(BuildError::TargetNotFound) => {} // Answered below, as for any route.
            Err(e) => return build_error(e),
        }
    }
    let recurrence = input.recurrence.as_ref();
    match pipelines::schedule(&ctx.db, org.org.id, id, recurrence, org.auth.user.id).await {
        Ok(p) => format::json(p),
        Err(e) => pipeline_error(e),
    }
}

/// `GET /api/v1/pipelines/{id}/stream`
#[utoipa::path(
    get,
    path = "/api/v1/pipelines/{id}/stream",
    tag = "pipelines",
    operation_id = "pipelines_stream_get",
    summary = "State of a continuous pipeline",
    description = "Where a continuous pipeline (one with a `stream` step) stands: its state, the version it runs, its last checkpoint and its last result. `code` says why it failed, or that rows were lost while it goes on. Requires `pipelines:read`.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineStream),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`pipeline-not-continuous`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn stream(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match pipeline_stream::get(&ctx.db, org.org.id, id).await {
        Ok(s) => format::json(s),
        Err(e) => pipeline_error(e),
    }
}

/// `POST /api/v1/pipelines/{id}/stream/start`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines/{id}/stream/start",
    tag = "pipelines",
    operation_id = "pipelines_stream_start",
    summary = "Start a continuous pipeline",
    description = "Starts the current version. It carries on from where the same query stopped; a changed query reads again what the streams still hold (24 hours), without writing a result twice. The caller answers for it: their rights are checked each minute while it runs. Requires `pipelines:run`, `datasets:read`, `datasets:write`, and a clearance for every marking of the tables it follows.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineStream),
        (status = 403, description = "`access-denied`, `marking-required` (`errors.args.markings`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`pipeline-not-continuous`, `pipeline-run-active`, `pipeline-stream-limit` (`errors.args.max`), `pipeline-input-missing`, `pipeline-sql-invalid`, `version-needs-review`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn stream_start(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    for p in ["datasets:read", "datasets:write"] {
        if !org.can(p) {
            return Err(crate::auth::access_denied(p));
        }
    }
    match pipeline_stream::start(&ctx, org.org.id, id, org.auth.user.id).await {
        Ok(s) => format::json(s),
        Err(e) => pipeline_error(e),
    }
}

/// `POST /api/v1/pipelines/{id}/stream/stop`
#[utoipa::path(
    post,
    path = "/api/v1/pipelines/{id}/stream/stop",
    tag = "pipelines",
    operation_id = "pipelines_stream_stop",
    summary = "Stop a continuous pipeline",
    description = "Stops it and keeps its position: a start reads the rows written meanwhile. If another continuous pipeline follows the same table, a stop of more than 24 hours loses rows, which the state says. Without effect on one already stopped. Requires `pipelines:run`.",
    params(("id" = String, Path, format = "uuid", description = "Pipeline id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::PipelineStream),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`pipeline-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`pipeline-not-continuous`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn stream_stop(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match pipeline_stream::stop(&ctx.db, org.org.id, id).await {
        Ok(s) => format::json(s),
        Err(e) => pipeline_error(e),
    }
}

/// `GET /api/v1/data-builds`
#[utoipa::path(
    get,
    path = "/api/v1/data-builds",
    tag = "pipelines",
    operation_id = "data_builds_list",
    summary = "List the chained runs",
    description = "Runs of a target and what it depends on, newest first, each with the state of its steps. Requires `pipelines:read`. Paginated (`limit`/`offset`).",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::Build>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn builds(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let page = q.page();
    match data_builds::list(&ctx.db, org.org.id, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            "/api/v1/data-builds",
            &[],
            page,
            count,
            rows,
        )),
        Err(e) => build_error(e),
    }
}

/// `GET /api/v1/data-builds/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/data-builds/{id}",
    tag = "pipelines",
    operation_id = "data_builds_get",
    summary = "Get a chained run",
    description = "One chained run with the state of its steps. Requires `pipelines:read`.",
    params(("id" = String, Path, format = "uuid", description = "Build id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::Build),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`build-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn build(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match data_builds::get(&ctx.db, org.org.id, id).await {
        Ok(b) => format::json(b),
        Err(e) => build_error(e),
    }
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct PlanQuery {
    target_kind: BuildTargetKind,
    /// Pipeline or import id.
    #[param(format = "uuid", value_type = String)]
    target_id: Uuid,
}

/// `GET /api/v1/data-builds/plan`
#[utoipa::path(
    get,
    path = "/api/v1/data-builds/plan",
    tag = "pipelines",
    operation_id = "data_builds_plan",
    summary = "Show what a chained run would do",
    description = "The steps a run of this target would go through, dependencies first, without starting anything. Requires `pipelines:read`.",
    params(PlanQuery),
    responses(
        (status = 200, body = pnex_core::pipelines::BuildPlan),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`build-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`build-cycle`, `build-dependency-missing`, `build-too-long` or `pipeline-continuous`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn build_plan(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PlanQuery>,
) -> Result<Response> {
    match data_builds::steps_of(&ctx.db, org.org.id, q.target_kind, q.target_id).await {
        Ok((_, steps)) => format::json(pnex_core::pipelines::BuildPlan { steps }),
        Err(e) => build_error(e),
    }
}

/// `POST /api/v1/data-builds`
#[utoipa::path(
    post,
    path = "/api/v1/data-builds",
    tag = "pipelines",
    operation_id = "data_builds_start",
    summary = "Run a target and what it depends on",
    description = "Runs the dependencies of a pipeline or an import in order, then the target. A failed step blocks what depends on it, which keeps its last valid version. During a run of the same target, asks for one more pass and returns the running one. Requires `pipelines:run`, plus `datasets:read` and `datasets:write` when a step is a pipeline and `ontology:write` when a step is an import.",
    request_body = pnex_core::pipelines::BuildInput,
    responses(
        (status = 202, body = pnex_core::pipelines::Build),
        (status = 400, description = "`field-invalid` on `target_id`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`build-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`build-cycle`, `build-dependency-missing`, `build-too-long` or `pipeline-continuous`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn build_start(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<BuildInput>,
) -> Result<Response> {
    let Ok(target) = input.target_id.parse::<Uuid>() else {
        return Ok(super::field_error(
            "target_id",
            err_codes::FIELD_INVALID_UUID,
        ));
    };
    let org_id = org.org.id;
    let kind = input.target_kind;
    let steps = match data_builds::steps_of(&ctx.db, org_id, kind, target).await {
        Ok((_, steps)) => steps,
        Err(e) => return build_error(e),
    };
    deny_without_rights(&org, &steps)?;
    match data_builds::request(
        &ctx.db,
        org_id,
        kind,
        target,
        "manual",
        Some(org.auth.user.id),
    )
    .await
    {
        Ok(b) => Ok((StatusCode::ACCEPTED, Json(b)).into_response()),
        Err(e) => build_error(e),
    }
}

/// `GET /api/v1/datasets/{id}/lineage`
#[utoipa::path(
    get,
    path = "/api/v1/datasets/{id}/lineage",
    tag = "datasets",
    operation_id = "datasets_lineage",
    summary = "Get the lineage of a dataset",
    description = "Datasets it was computed from and datasets computed from it, as written by the runs, and whether an input has changed since. Requires `datasets:read`.",
    params(("id" = String, Path, format = "uuid", description = "Dataset id (UUID)")),
    responses(
        (status = 200, body = pnex_core::pipelines::DatasetLineage),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`dataset-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn lineage(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let Ok(dataset) = crate::services::datasets::get(&ctx.db, org.org.id, id).await else {
        return Err(Error::CustomError(
            StatusCode::NOT_FOUND,
            ErrorDetail::new(err_codes::DATASET_NOT_FOUND, "Dataset not found."),
        ));
    };
    match pipelines::lineage(&ctx.db, &dataset).await {
        Ok(l) => format::json(l),
        Err(e) => pipeline_error(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::run_rows;
    use std::collections::BTreeMap;

    fn row(cells: &[(&str, &str)]) -> BTreeMap<String, String> {
        cells
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn rows_must_fit_the_asked_axis() {
        let doc: pnex_core::pipeline::Document = serde_json::from_value(serde_json::json!({
            "key": "site_rule", "name": "p",
            "steps": [{"enumerate": {"as": "start", "track": true,
                "cross": [{"as": "code", "asked": ["year"]}]}}],
        }))
        .unwrap();
        let axis = doc.asked_axis();
        assert!(axis.is_some());
        let err = |rows: &[BTreeMap<String, String>]| run_rows(axis, rows).err();
        assert_eq!(
            run_rows(axis, &[row(&[("code", "A1"), ("year", "2026")])]),
            Ok(())
        );
        assert_eq!(err(&[]), Some(("rows".into(), "required".into())));
        assert_eq!(
            err(&[row(&[("year", "2026")])]),
            Some(("rows.0.code".into(), "required".into()))
        );
        assert_eq!(
            err(&[row(&[("code", "A1"), ("other", "x")])]),
            Some(("rows.0.other".into(), "invalid".into()))
        );
        let long = "x".repeat(501);
        assert_eq!(
            err(&[row(&[("code", &long)])]),
            Some(("rows.0.code".into(), "max_length:500".into()))
        );
        assert_eq!(
            err(&vec![row(&[("code", "A1")]); 101]),
            Some(("rows".into(), "max_items:100".into()))
        );
        // A pipeline with no asked axis takes no rows.
        assert_eq!(run_rows(None, &[]), Ok(()));
        assert_eq!(
            run_rows(None, &[row(&[("code", "A1")])]).err(),
            Some(("rows".into(), "invalid".into()))
        );
    }
}
