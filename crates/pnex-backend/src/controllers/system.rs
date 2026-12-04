//! System endpoints `/api/v1/system/*` (D72):
//!
//! - O2 retention: effective value of the current org (any member), org
//!   override and platform default (platform admin only);
//! - O2 cleanup of the current org: per stream, time range, full purge
//!   (owner/admin);
//! - platform status and platform LLM providers (platform admin only).

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post, put};
use chrono::{DateTime, Timelike, Utc};
use loco_rs::prelude::*;
use pnex_core::{
    err_codes, O2DeleteRangeRequest, O2DeleteResult, O2PurgeRequest, O2StreamInfo, O2StreamList,
    OrgTierUpdate, RetentionInfo, RetentionUpdate, TierOption,
};

use crate::auth::{OrgContext, PlatformAdmin};
use crate::models::_entities::{organizations, subscription_tiers};
use crate::services::openobserve::{self, Client, OpenobserveSettings};
use crate::services::retention::{self, DeploymentMode};
use crate::services::system_status;

fn coded(status: axum::http::StatusCode, code: &str, msg: &str) -> Error {
    Error::CustomError(
        status,
        loco_rs::controller::ErrorDetail::new(code, msg.to_string()),
    )
}

/// `limit`/`offset` of the platform-admin lists (D240).
#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct PageQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

fn db_err(err: sea_orm::DbErr) -> Error {
    tracing::error!(%err, "system: database error");
    Error::InternalServerError
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/system")
        .add("/retention", get(retention_get))
        .add("/retention/orgs/{org_id}", put(retention_org_put))
        .add("/retention/default", put(retention_default_put))
        .add("/retention/history", put(retention_history_put))
        .add("/o2/streams", get(o2_streams))
        .add("/o2/streams/{name}", delete(o2_stream_delete))
        .add(
            "/o2/streams/{name}/delete-range",
            post(o2_stream_delete_range),
        )
        .add("/o2/purge", post(o2_purge))
        .add("/orgs", get(orgs_overview))
        .add("/orgs/{org_id}/tier", put(org_tier_put))
        .add(
            "/orgs/{org_id}/connector-hosts",
            get(connector_hosts_get).put(connector_hosts_put),
        )
        .add(
            "/orgs/{org_id}/dataset-quota",
            get(dataset_quota_get).put(dataset_quota_put),
        )
        .add(
            "/orgs/{org_id}/pipeline-concurrency",
            get(pipeline_concurrency_get).put(pipeline_concurrency_put),
        )
        .add("/tiers", get(tiers_list))
        .add("/agent-limits", get(agent_limits_get).put(agent_limits_put))
        .add("/status", get(status))
        .add("/secrets/rekey", post(super::secrets::platform_rekey))
}

/// OpenAPI paths of this controller (merged by `crate::openapi::spec`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(
        retention_get,
        retention_org_put,
        retention_default_put,
        retention_history_put,
        connector_hosts_get,
        connector_hosts_put,
        dataset_quota_get,
        dataset_quota_put,
        pipeline_concurrency_get,
        pipeline_concurrency_put,
        o2_streams,
        o2_stream_delete,
        o2_stream_delete_range,
        o2_purge,
        orgs_overview,
        org_tier_put,
        tiers_list,
        agent_limits_get,
        agent_limits_put,
        status,
        super::secrets::platform_rekey
    ))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

// ───────────────────────────── Retention ─────────────────────────────

fn days_u32(days: Option<i32>) -> Option<u32> {
    days.and_then(|d| u32::try_from(d).ok())
}

async fn retention_info(
    ctx: &AppContext,
    org: &organizations::Model,
    platform_admin: bool,
) -> Result<RetentionInfo> {
    let effective = retention::effective_for(&ctx.db, org)
        .await
        .map_err(db_err)?;
    let tier = retention::tier_of(&ctx.db, org).await.map_err(db_err)?;
    let mode = DeploymentMode::from_env();
    let global = match mode {
        DeploymentMode::SelfHosted => retention::global_default(&ctx.db).await.map_err(db_err)?,
        DeploymentMode::Saas => None,
    };
    Ok(RetentionInfo {
        days: effective.days,
        source: effective.source.into(),
        clamped: effective.clamped,
        deployment_mode: mode.into(),
        org_override_days: days_u32(org.data_retention_days),
        global_default_days: global,
        history_days: retention::history_days(&ctx.db).await.map_err(db_err)?,
        tier_name: tier.as_ref().map(|t| t.name.clone()),
        tier_days: tier
            .and_then(|t| t.data_retention_secs)
            .map(|secs| retention::secs_to_days_ceil(secs) as u32),
        editable: platform_admin,
    })
}

/// `GET /api/v1/system/retention` — any member of the org.
#[utoipa::path(
    get,
    path = "/api/v1/system/retention",
    tag = "system",
    operation_id = "system_retention_get",
    summary = "Get the telemetry retention of the organisation",
    description = "Effective OpenObserve retention of the current org and where it comes from (org override, platform default, subscription tier). `editable` is true for platform admins. Any org member.",
    responses(
        (status = 200, body = pnex_core::RetentionInfo)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn retention_get(org: OrgContext, State(ctx): State<AppContext>) -> Result<Response> {
    let info = retention_info(&ctx, &org.org, org.auth.user.platform_admin).await?;
    format::json(info)
}

fn check_days(days: Option<u32>) -> Result<()> {
    match days {
        Some(d) if !(retention::MIN_DAYS..=retention::MAX_DAYS).contains(&d) => Err(coded(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::RETENTION_OUT_OF_RANGE,
            "Retention must be between 1 and 3650 days.",
        )),
        _ => Ok(()),
    }
}

/// `PUT /api/v1/system/retention/orgs/{org_id}` — platform admin; `null`
/// clears the override (back to global default / subscription tier).
#[utoipa::path(
    put,
    path = "/api/v1/system/retention/orgs/{org_id}",
    tag = "system",
    operation_id = "system_retention_org_set",
    summary = "Set the retention override of an organisation",
    description = "Platform admin only. Sets (or clears with `days: null`) the per-org retention override, then reapplies retention on the org streams in the background.",
    params(("org_id" = i64, Path, description = "Organisation id")),
    request_body = pnex_core::RetentionUpdate,
    responses(
        (status = 200, body = pnex_core::RetentionInfo),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail),
        (status = 404, description = "Unknown organisation", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`retention-out-of-range`: days outside 1..=3650", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn retention_org_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
    Json(body): Json<RetentionUpdate>,
) -> Result<Response> {
    check_days(body.days)?;
    let org = organizations::Entity::find_by_id(org_id)
        .one(&ctx.db)
        .await
        .map_err(db_err)?
        .ok_or(Error::NotFound)?;
    let mut active: organizations::ActiveModel = org.into();
    active.data_retention_days = sea_orm::Set(body.days.map(|d| d as i32));
    let org = active.update(&ctx.db).await.map_err(db_err)?;
    tracing::info!(org_id, days = ?body.days, by = admin.0.user.id, "org retention override updated");
    let bg = ctx.clone();
    tokio::spawn(async move { retention::reconcile_org_id(&bg, org_id).await });
    format::json(retention_info(&ctx, &org, true).await?)
}

/// `PUT /api/v1/system/retention/default` — platform admin. Irrelevant in
/// SaaS mode (the tier decides): refused there to avoid a silent no-op.
#[utoipa::path(
    put,
    path = "/api/v1/system/retention/default",
    tag = "system",
    operation_id = "system_retention_default_set",
    summary = "Set the platform default retention",
    description = "Platform admin only, self-hosted deployments only. Sets (or clears with `days: null`) the platform default retention, then reapplies retention on every org in the background. Echoes the stored value.",
    request_body = pnex_core::RetentionUpdate,
    responses(
        (status = 200, body = pnex_core::RetentionUpdate),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`retention-locked-by-plan`: SaaS mode, retention follows the subscription tier", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`retention-out-of-range`: days outside 1..=3650", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn retention_default_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Json(body): Json<RetentionUpdate>,
) -> Result<Response> {
    if DeploymentMode::from_env() == DeploymentMode::Saas {
        return Err(coded(
            axum::http::StatusCode::CONFLICT,
            err_codes::RETENTION_LOCKED_BY_PLAN,
            "SaaS mode: retention follows the subscription tier.",
        ));
    }
    check_days(body.days)?;
    retention::set_global_default(&ctx.db, body.days, admin.0.user.id)
        .await
        .map_err(db_err)?;
    tracing::info!(days = ?body.days, by = admin.0.user.id, "global retention default updated");
    let bg = ctx.clone();
    tokio::spawn(async move { retention::reconcile_all(&bg).await });
    format::json(RetentionUpdate { days: body.days })
}

/// `PUT /api/v1/system/retention/history` — platform admin.
#[utoipa::path(
    put,
    path = "/api/v1/system/retention/history",
    tag = "system",
    operation_id = "system_retention_history_set",
    summary = "Set how long object history is kept",
    description = "Platform admin only. Sets how many days the provenance journal of objects and links is kept, for every org and in every deployment mode, apart from telemetry retention; `days: null` goes back to the default of 3650. Reapplied on every org in the background. Echoes the stored value.",
    request_body = pnex_core::RetentionUpdate,
    responses(
        (status = 200, body = pnex_core::RetentionUpdate),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`retention-out-of-range`: days outside 1..=3650", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn retention_history_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Json(body): Json<RetentionUpdate>,
) -> Result<Response> {
    check_days(body.days)?;
    retention::set_history_days(&ctx.db, body.days, admin.0.user.id)
        .await
        .map_err(db_err)?;
    tracing::info!(days = ?body.days, by = admin.0.user.id, "history retention updated");
    let bg = ctx.clone();
    tokio::spawn(async move { retention::reconcile_all(&bg).await });
    format::json(RetentionUpdate { days: body.days })
}

// ───────────────────────────── Agent limits ─────────────────────────────

async fn agent_limits_info(ctx: &AppContext) -> Result<pnex_core::environments::AgentLimitsInfo> {
    use crate::services::fabric_settings;
    let defaults = fabric_settings::defaults(&ctx.config);
    let stored = fabric_settings::stored(&ctx.db).await.map_err(db_err)?;
    Ok(pnex_core::environments::AgentLimitsInfo {
        overridden: stored.is_some(),
        limits: stored.unwrap_or_else(|| defaults.clone()),
        defaults,
    })
}

/// `GET /api/v1/system/agent-limits` — platform admin.
#[utoipa::path(
    get,
    path = "/api/v1/system/agent-limits",
    tag = "system",
    operation_id = "system_agent_limits_get",
    summary = "Get the global limits of hosted agents",
    description = "Platform admin only. Limits in force for every org (build pod size, retention of SBOMs, scan events and job logs, artifact and dependency cache sizes and keeping), the defaults of the configuration, and whether an admin changed them.",
    responses(
        (status = 200, body = pnex_core::environments::AgentLimitsInfo),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn agent_limits_get(
    _admin: PlatformAdmin,
    State(ctx): State<AppContext>,
) -> Result<Response> {
    format::json(agent_limits_info(&ctx).await?)
}

/// `PUT /api/v1/system/agent-limits` — platform admin.
#[utoipa::path(
    put,
    path = "/api/v1/system/agent-limits",
    tag = "system",
    operation_id = "system_agent_limits_set",
    summary = "Set the global limits of hosted agents",
    description = "Platform admin only. Replaces every limit at once; they apply to the next build, upload, run or sweep without a restart. Putting the defaults back is putting their values.",
    request_body = pnex_core::environments::AgentLimits,
    responses(
        (status = 200, body = pnex_core::environments::AgentLimitsInfo),
        (status = 400, description = "`field-invalid` (`errors.fields`: `invalid`, `range:<min>..<max>`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn agent_limits_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Json(body): Json<pnex_core::environments::AgentLimits>,
) -> Result<Response> {
    let errs = body.check();
    if !errs.is_empty() {
        let fields = errs
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::Value::String(v)))
            .collect();
        return Ok(super::fields_error(
            axum::http::StatusCode::BAD_REQUEST,
            fields,
        ));
    }
    crate::services::fabric_settings::store(&ctx.db, &body, admin.0.user.id)
        .await
        .map_err(db_err)?;
    tracing::info!(by = admin.0.user.id, "agent limits updated");
    format::json(agent_limits_info(&ctx).await?)
}

/// `GET /api/v1/system/orgs/{org_id}/connector-hosts` — platform admin.
#[utoipa::path(
    get,
    path = "/api/v1/system/orgs/{org_id}/connector-hosts",
    tag = "system",
    operation_id = "system_connector_hosts_get",
    summary = "List the private hosts an org may reach",
    description = "Platform admin only. Hosts on private addresses the connectors of this org may reach.",
    params(("org_id" = i64, Path, description = "Organization id")),
    responses(
        (status = 200, body = pnex_core::connectors::ConnectorHosts),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn connector_hosts_get(
    _admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
) -> Result<Response> {
    format::json(
        crate::services::connectors::allowed_hosts(&ctx.db, org_id)
            .await
            .map_err(db_err)?,
    )
}

/// `PUT /api/v1/system/orgs/{org_id}/connector-hosts` — platform admin.
#[utoipa::path(
    put,
    path = "/api/v1/system/orgs/{org_id}/connector-hosts",
    tag = "system",
    operation_id = "system_connector_hosts_set",
    summary = "Set the private hosts an org may reach",
    description = "Platform admin only, never an org admin: anyone who signs up owns an org, and this opens the network of the deployment. Replaces the list of hosts on private addresses the connectors of this org may reach. Loopback and cloud metadata addresses stay refused.",
    params(("org_id" = i64, Path, description = "Organization id")),
    request_body = pnex_core::connectors::ConnectorHosts,
    responses(
        (status = 200, body = pnex_core::connectors::ConnectorHosts),
        (status = 400, description = "`field-invalid` on `hosts`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn connector_hosts_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
    Json(body): Json<pnex_core::connectors::ConnectorHosts>,
) -> Result<Response> {
    let saved = crate::services::connectors::set_allowed_hosts(
        &ctx.db,
        org_id,
        &body.hosts,
        admin.0.user.id,
    )
    .await;
    match saved {
        Ok(hosts) => format::json(hosts),
        Err(e) => crate::controllers::connectors::connector_error(e),
    }
}

/// Body of `PUT …/dataset-quota`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct DatasetQuotaUpdate {
    /// Bytes of table files the org may hold; `null` returns to the default.
    #[schema(value_type = Option<i64>, minimum = 0)]
    pub bytes: Option<u64>,
}

/// Table storage of an org (D821).
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct DatasetQuota {
    /// Value set by a platform admin, `null` when the default applies.
    #[schema(value_type = Option<i64>)]
    pub bytes: Option<u64>,
    /// The deployment default.
    #[schema(value_type = i64)]
    pub default_bytes: u64,
    /// Bytes of committed table files the org holds.
    #[schema(value_type = i64)]
    pub used_bytes: u64,
}

async fn dataset_quota_of(ctx: &AppContext, org_id: i64) -> Result<DatasetQuota> {
    use crate::services::datasets;
    Ok(DatasetQuota {
        bytes: datasets::quota_override(&ctx.db, org_id)
            .await
            .map_err(db_err)?,
        default_bytes: datasets::QUOTA_BYTES,
        used_bytes: datasets::used_bytes(&ctx.db, org_id)
            .await
            .map_err(db_err)?,
    })
}

/// `GET /api/v1/system/orgs/{org_id}/dataset-quota` — platform admin.
#[utoipa::path(
    get,
    path = "/api/v1/system/orgs/{org_id}/dataset-quota",
    tag = "system",
    operation_id = "system_dataset_quota_get",
    summary = "Read an org's table storage quota",
    description = "Platform admin only. The quota of table files set for this org (null = the default), the default and the bytes used.",
    params(("org_id" = i64, Path, description = "Organization id")),
    responses(
        (status = 200, body = DatasetQuota),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn dataset_quota_get(
    _admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
) -> Result<Response> {
    format::json(dataset_quota_of(&ctx, org_id).await?)
}

/// `PUT /api/v1/system/orgs/{org_id}/dataset-quota` — platform admin.
#[utoipa::path(
    put,
    path = "/api/v1/system/orgs/{org_id}/dataset-quota",
    tag = "system",
    operation_id = "system_dataset_quota_set",
    summary = "Set an org's table storage quota",
    description = "Platform admin only, never an org admin: anyone who signs up owns an org and would raise its own. Sets the bytes of table files this org may hold; null returns to the default. Files already written are kept.",
    params(("org_id" = i64, Path, description = "Organization id")),
    request_body = DatasetQuotaUpdate,
    responses(
        (status = 200, body = DatasetQuota),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn dataset_quota_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
    Json(body): Json<DatasetQuotaUpdate>,
) -> Result<Response> {
    crate::services::datasets::set_quota(&ctx.db, org_id, body.bytes, admin.0.user.id)
        .await
        .map_err(db_err)?;
    tracing::info!(by = admin.0.user.id, org_id, bytes = ?body.bytes, "dataset quota set");
    format::json(dataset_quota_of(&ctx, org_id).await?)
}

/// The cap on an org's pipelines at once (D1086).
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct OrgConcurrency {
    /// Value set by a platform admin, `null` when the default applies.
    pub cap: Option<pnex_core::pipeline::doc::Concurrency>,
    /// The deployment default.
    pub default: pnex_core::pipeline::doc::Concurrency,
}

/// A new cap on an org's pipelines (D1086).
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct OrgConcurrencyUpdate {
    /// Runs of the org's pipelines at once and items one run reads at once
    /// (1 to 64); `null` returns to the default.
    pub cap: Option<pnex_core::pipeline::doc::Concurrency>,
}

async fn pipeline_concurrency_of(ctx: &AppContext, org_id: i64) -> Result<OrgConcurrency> {
    use crate::services::pipeline_engine::concurrency;
    Ok(OrgConcurrency {
        cap: concurrency::org_cap_set(&ctx.db, org_id)
            .await
            .map_err(db_err)?,
        default: concurrency::ORG_DEFAULT,
    })
}

/// `GET /api/v1/system/orgs/{org_id}/pipeline-concurrency` — platform admin.
#[utoipa::path(
    get,
    path = "/api/v1/system/orgs/{org_id}/pipeline-concurrency",
    tag = "system",
    operation_id = "system_pipeline_concurrency_get",
    summary = "Read an org's pipeline concurrency cap",
    description = "Platform admin only. The cap on runs of this org's pipelines at once and on items one run reads at once (null = the default), and the default.",
    params(("org_id" = i64, Path, description = "Organization id")),
    responses(
        (status = 200, body = OrgConcurrency),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn pipeline_concurrency_get(
    _admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
) -> Result<Response> {
    format::json(pipeline_concurrency_of(&ctx, org_id).await?)
}

/// `PUT /api/v1/system/orgs/{org_id}/pipeline-concurrency` — platform admin.
#[utoipa::path(
    put,
    path = "/api/v1/system/orgs/{org_id}/pipeline-concurrency",
    tag = "system",
    operation_id = "system_pipeline_concurrency_set",
    summary = "Set an org's pipeline concurrency cap",
    description = "Platform admin only, never an org admin: anyone who signs up owns an org and would raise its own. Sets the runs of this org's pipelines at once and the items one run reads at once; null returns to the default. Runs in progress keep their value.",
    params(("org_id" = i64, Path, description = "Organization id")),
    request_body = OrgConcurrencyUpdate,
    responses(
        (status = 200, body = OrgConcurrency),
        (status = 400, description = "`field-invalid`: `cap.runs` or `cap.items` outside 1 to 64 (`range:1..64`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn pipeline_concurrency_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
    Json(body): Json<OrgConcurrencyUpdate>,
) -> Result<Response> {
    use pnex_core::pipeline::doc::CONCURRENCY_MAX;
    if let Some(c) = body.cap {
        for (field, v) in [("cap.runs", c.runs), ("cap.items", c.items)] {
            if !(1..=CONCURRENCY_MAX).contains(&v) {
                return Ok(super::field_error(
                    field,
                    &format!("range:1..{CONCURRENCY_MAX}"),
                ));
            }
        }
    }
    crate::services::pipeline_engine::concurrency::set_org_cap(
        &ctx.db,
        org_id,
        body.cap,
        admin.0.user.id,
    )
    .await
    .map_err(db_err)?;
    tracing::info!(by = admin.0.user.id, org_id, cap = ?body.cap, "pipeline concurrency cap set");
    format::json(pipeline_concurrency_of(&ctx, org_id).await?)
}

// ───────────────────────────── O2 cleanup ─────────────────────────────

/// O2 client + identifier of the org, or `None` when not provisioned yet.
async fn o2_target(ctx: &AppContext, org_id: i64) -> Result<Option<(Client, String)>> {
    let Some(settings) = OpenobserveSettings::from_config(&ctx.config) else {
        return Err(coded(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            err_codes::O2_NOT_CONFIGURED,
            "OpenObserve is not configured on this server.",
        ));
    };
    let creds = openobserve::provisioned_credentials(&ctx.db, org_id)
        .await
        .map_err(|err| {
            tracing::error!(%err, "system: O2 credentials lookup failed");
            Error::InternalServerError
        })?;
    Ok(creds.map(|c| (Client::new(&settings), c.o2_org)))
}

fn delete_failed(err: String) -> Error {
    tracing::warn!(%err, "system: O2 deletion failed");
    coded(
        axum::http::StatusCode::BAD_GATEWAY,
        err_codes::O2_DELETE_FAILED,
        "OpenObserve rejected the data deletion.",
    )
}

fn us_to_rfc3339(us: Option<i64>) -> Option<String> {
    us.filter(|v| *v > 0)
        .and_then(DateTime::<Utc>::from_timestamp_micros)
        .map(|d| d.to_rfc3339())
}

fn mb_to_bytes(mb: Option<f64>) -> Option<u64> {
    mb.map(|v| (v * 1024.0 * 1024.0).round().max(0.0) as u64)
}

/// `GET /api/v1/system/o2/streams` — any member (read-only listing).
#[utoipa::path(
    get,
    path = "/api/v1/system/o2/streams",
    tag = "system",
    operation_id = "system_o2_streams_list",
    summary = "List the telemetry streams of the organisation",
    description = "OpenObserve metrics streams of the current org with size, time bounds and retention, plus usage against the subscription quota. `configured`/`provisioned` are false when O2 is absent or the org has not ingested telemetry yet. Any org member.",
    responses(
        (status = 200, body = pnex_core::O2StreamList),
        (status = 502, description = "`o2-not-configured`: OpenObserve unreachable", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn o2_streams(org: OrgContext, State(ctx): State<AppContext>) -> Result<Response> {
    if OpenobserveSettings::from_config(&ctx.config).is_none() {
        return format::json(O2StreamList::default());
    }
    let Some((client, o2_org)) = o2_target(&ctx, org.org.id).await? else {
        return format::json(O2StreamList {
            configured: true,
            provisioned: false,
            quota_bytes: retention::quota_bytes(&ctx.db, &org.org)
                .await
                .map_err(db_err)?,
            ..Default::default()
        });
    };
    let mut streams: Vec<O2StreamInfo> = client
        .metric_streams_detailed(&o2_org)
        .await
        .map_err(|err| {
            tracing::warn!(%err, "system: O2 streams listing failed");
            coded(
                axum::http::StatusCode::BAD_GATEWAY,
                err_codes::O2_NOT_CONFIGURED,
                "OpenObserve is unreachable.",
            )
        })?
        .into_iter()
        .map(|s| O2StreamInfo {
            name: s.name,
            doc_num: s.stats.doc_num,
            storage_bytes: mb_to_bytes(s.stats.storage_size),
            compressed_bytes: mb_to_bytes(s.stats.compressed_size),
            time_min: us_to_rfc3339(s.stats.doc_time_min),
            time_max: us_to_rfc3339(s.stats.doc_time_max),
            retention_days: s.data_retention_days,
        })
        .collect();
    streams.sort_by(|a, b| a.name.cmp(&b.name));
    let used_bytes: u64 = streams.iter().filter_map(|s| s.compressed_bytes).sum();
    let quota_bytes = retention::quota_bytes(&ctx.db, &org.org)
        .await
        .map_err(db_err)?;
    format::json(O2StreamList {
        configured: true,
        provisioned: true,
        streams,
        used_bytes,
        quota_bytes,
        over_quota: quota_bytes.is_some_and(|q| used_bytes > q),
    })
}

/// `DELETE /api/v1/system/o2/streams/{name}` — owner/admin.
#[utoipa::path(
    delete,
    path = "/api/v1/system/o2/streams/{name}",
    tag = "system",
    operation_id = "system_o2_streams_delete",
    summary = "Delete a telemetry stream",
    description = "Irreversibly deletes one OpenObserve metrics stream of the current org and all its data. Requires owner or admin role.",
    params(("name" = String, Path, description = "O2 metrics stream name")),
    responses(
        (status = 200, body = pnex_core::O2DeleteResult),
        (status = 404, description = "The org has no telemetry space yet", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`o2-delete-failed`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`o2-not-configured`: OpenObserve is not configured on this server", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn o2_stream_delete(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Path(name): Path<String>,
) -> Result<Response> {
    let Some((client, o2_org)) = o2_target(&ctx, org.org.id).await? else {
        return Err(Error::NotFound);
    };
    client
        .delete_stream(&o2_org, &name)
        .await
        .map_err(delete_failed)?;
    tracing::info!(org_id = org.org.id, stream = %name, by = org.auth.user.id, "O2 stream deleted");
    format::json(O2DeleteResult {
        streams: vec![name],
        ..Default::default()
    })
}

/// `POST /api/v1/system/o2/purge` — owner/admin, typed org-name confirmation.
#[utoipa::path(
    post,
    path = "/api/v1/system/o2/purge",
    tag = "system",
    operation_id = "system_o2_purge",
    summary = "Purge all telemetry of the organisation",
    description = "Irreversibly deletes every OpenObserve metrics stream of the current org. `confirm` must equal the organisation name. Requires owner or admin role.",
    request_body = pnex_core::O2PurgeRequest,
    responses(
        (status = 200, body = pnex_core::O2DeleteResult),
        (status = 422, description = "`confirmation-mismatch`", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`o2-delete-failed`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`o2-not-configured`: OpenObserve is not configured on this server", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn o2_purge(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Json(body): Json<O2PurgeRequest>,
) -> Result<Response> {
    if body.confirm.trim() != org.org.name {
        return Err(coded(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::CONFIRMATION_MISMATCH,
            "The confirmation does not match the organization name.",
        ));
    }
    let Some((client, o2_org)) = o2_target(&ctx, org.org.id).await? else {
        return format::json(O2DeleteResult::default());
    };
    let streams = client
        .purge_metric_streams(&o2_org)
        .await
        .map_err(delete_failed)?;
    tracing::info!(
        org_id = org.org.id,
        purged = streams.len(),
        by = org.auth.user.id,
        "O2 org purged"
    );
    format::json(O2DeleteResult {
        streams,
        ..Default::default()
    })
}

/// Aligns a range on full hours as O2 requires (start floored, end ceiled):
/// the deleted window always covers the requested one.
pub fn align_hours(start: DateTime<Utc>, end: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    let floor = |d: DateTime<Utc>| {
        d.with_minute(0)
            .and_then(|d| d.with_second(0))
            .and_then(|d| d.with_nanosecond(0))
            .unwrap_or(d)
    };
    let start = floor(start);
    let end_floor = floor(end);
    let end = if end_floor == end {
        end
    } else {
        end_floor + chrono::Duration::hours(1)
    };
    (start, end)
}

fn parse_rfc3339(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// `POST /api/v1/system/o2/streams/{name}/delete-range` — owner/admin.
/// Asynchronous on O2 (compactor job): the response says `scheduled`.
#[utoipa::path(
    post,
    path = "/api/v1/system/o2/streams/{name}/delete-range",
    tag = "system",
    operation_id = "system_o2_streams_delete_range",
    summary = "Delete a time range of a telemetry stream",
    description = "Schedules the irreversible deletion of the stream data between `start` and `end` (RFC 3339), widened to full hours. Asynchronous on OpenObserve: the answer has `scheduled: true` and the effective bounds. Requires owner or admin role.",
    params(("name" = String, Path, description = "O2 metrics stream name")),
    request_body = pnex_core::O2DeleteRangeRequest,
    responses(
        (status = 200, body = pnex_core::O2DeleteResult),
        (status = 404, description = "The org has no telemetry space yet", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`o2-time-range-invalid`", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`o2-time-range-unsupported` or `o2-delete-failed`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`o2-not-configured`: OpenObserve is not configured on this server", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn o2_stream_delete_range(
    org: OrgContext,
    State(ctx): State<AppContext>,
    Path(name): Path<String>,
    Json(body): Json<O2DeleteRangeRequest>,
) -> Result<Response> {
    let (Some(start), Some(end)) = (parse_rfc3339(&body.start), parse_rfc3339(&body.end)) else {
        return Err(coded(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::O2_TIME_RANGE_INVALID,
            "Invalid range: RFC 3339 start and end are required.",
        ));
    };
    if start >= end {
        return Err(coded(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::O2_TIME_RANGE_INVALID,
            "Invalid range: start must be before end.",
        ));
    }
    let (start, end) = align_hours(start, end);
    let Some((client, o2_org)) = o2_target(&ctx, org.org.id).await? else {
        return Err(Error::NotFound);
    };
    client
        .delete_stream_range(
            &o2_org,
            &name,
            start.timestamp_micros(),
            end.timestamp_micros(),
        )
        .await
        .map_err(|err| {
            if err.contains("not supported") || err.contains("405") || err.contains("501") {
                tracing::warn!(%err, "system: O2 range deletion unsupported");
                coded(
                    axum::http::StatusCode::BAD_GATEWAY,
                    err_codes::O2_TIME_RANGE_UNSUPPORTED,
                    "OpenObserve does not support time-range deletion on this stream.",
                )
            } else {
                delete_failed(err)
            }
        })?;
    tracing::info!(org_id = org.org.id, stream = %name, %start, %end, by = org.auth.user.id, "O2 range deletion scheduled");
    format::json(O2DeleteResult {
        streams: vec![name],
        scheduled: true,
        start: Some(start.to_rfc3339()),
        end: Some(end.to_rfc3339()),
    })
}

// ───────────────────────────── Platform status ─────────────────────────────

/// `GET /api/v1/system/orgs` — platform admin: every organization with its
/// effective retention, O2 usage and quota. O2 listings run concurrently,
/// each bounded (an unreachable org yields `used_bytes: None`).
#[utoipa::path(
    get,
    path = "/api/v1/system/orgs",
    tag = "system",
    operation_id = "system_orgs_list",
    summary = "Overview of every organisation",
    description = "Platform admin only. Every organisation with its tier, effective retention, telemetry usage and quota (`used_bytes` null when OpenObserve could not be reached), ordered by name, paginated (`limit`/`offset`).",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::OrgSystemRow>),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn orgs_overview(
    _admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    use sea_orm::QueryOrder;
    let page = super::pagination::PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let query = organizations::Entity::find().order_by_asc(organizations::Column::Name);
    let (count, orgs) = super::pagination::sql_page(&ctx.db, query, page)
        .await
        .map_err(db_err)?;
    let client = OpenobserveSettings::from_config(&ctx.config).map(|s| Client::new(&s));
    let mut rows = Vec::with_capacity(orgs.len());
    let mut usage_jobs = Vec::new();
    for org in orgs {
        let effective = retention::effective_for(&ctx.db, &org)
            .await
            .map_err(db_err)?;
        let tier = retention::tier_of(&ctx.db, &org).await.map_err(db_err)?;
        let quota = retention::quota_bytes(&ctx.db, &org)
            .await
            .map_err(db_err)?;
        let o2_org = openobserve::provisioned_credentials(&ctx.db, org.id)
            .await
            .ok()
            .flatten()
            .map(|c| c.o2_org);
        usage_jobs.push((rows.len(), o2_org.clone()));
        rows.push(pnex_core::OrgSystemRow {
            org_id: org.id,
            name: org.name.clone(),
            tier_id: org.subscription_tier_id,
            tier_name: tier.map(|t| t.name),
            retention_days: effective.days,
            retention_source: effective.source.into(),
            org_override_days: days_u32(org.data_retention_days),
            provisioned: o2_org.is_some(),
            used_bytes: None,
            stream_count: None,
            quota_bytes: quota,
        });
    }
    if let Some(client) = client {
        let futures = usage_jobs.into_iter().filter_map(|(idx, o2_org)| {
            let client = client.clone();
            o2_org.map(|o2_org| async move {
                let listing = tokio::time::timeout(
                    system_status::PROBE_TIMEOUT,
                    client.metric_streams_detailed(&o2_org),
                )
                .await;
                (idx, listing.ok().and_then(Result::ok))
            })
        });
        for (idx, streams) in futures_util::future::join_all(futures).await {
            if let Some(streams) = streams {
                let used: u64 = streams
                    .iter()
                    .filter_map(|s| mb_to_bytes(s.stats.compressed_size))
                    .sum();
                rows[idx].used_bytes = Some(used);
                rows[idx].stream_count = Some(streams.len());
            }
        }
    }
    format::json(super::pagination::envelope(
        "/api/v1/system/orgs",
        &[],
        page,
        count,
        rows,
    ))
}

/// `GET /api/v1/system/tiers` — platform admin.
#[utoipa::path(
    get,
    path = "/api/v1/system/tiers",
    tag = "system",
    operation_id = "system_tiers_list",
    summary = "List the subscription tiers",
    description = "Platform admin only. Tiers an organisation can be put on, ordered by id, paginated (`limit`/`offset`).",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::TierOption>),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn tiers_list(
    _admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    use sea_orm::QueryOrder;
    let page = super::pagination::PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let query = subscription_tiers::Entity::find().order_by_asc(subscription_tiers::Column::Id);
    let (count, tiers) = super::pagination::sql_page(&ctx.db, query, page)
        .await
        .map_err(db_err)?;
    let results: Vec<TierOption> = tiers
        .into_iter()
        .map(|t| TierOption {
            id: t.id,
            name: t.name,
        })
        .collect();
    format::json(super::pagination::envelope(
        "/api/v1/system/tiers",
        &[],
        page,
        count,
        results,
    ))
}

/// `PUT /api/v1/system/orgs/{org_id}/tier` — platform admin (O37). The
/// tier drives quotas and retention in SaaS mode only; it is still stored
/// in self-hosted mode so that a later switch to SaaS keeps it.
#[utoipa::path(
    put,
    path = "/api/v1/system/orgs/{org_id}/tier",
    tag = "system",
    operation_id = "system_orgs_tier_set",
    summary = "Set the subscription tier of an organisation",
    description = "Platform admin only. Sets (or removes with `tier_id: null`) the subscription tier; it drives quotas and retention in SaaS mode (retention reapplied in the background). Echoes the stored value.",
    params(("org_id" = i64, Path, description = "Organisation id")),
    request_body = pnex_core::OrgTierUpdate,
    responses(
        (status = 200, body = pnex_core::OrgTierUpdate),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail),
        (status = 404, description = "Unknown organisation", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`tier-unknown`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn org_tier_put(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Path(org_id): Path<i64>,
    Json(body): Json<OrgTierUpdate>,
) -> Result<Response> {
    if let Some(tier_id) = body.tier_id {
        let exists = subscription_tiers::Entity::find_by_id(tier_id)
            .one(&ctx.db)
            .await
            .map_err(db_err)?
            .is_some();
        if !exists {
            return Err(coded(
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                err_codes::TIER_UNKNOWN,
                "Unknown subscription tier.",
            ));
        }
    }
    let org = organizations::Entity::find_by_id(org_id)
        .one(&ctx.db)
        .await
        .map_err(db_err)?
        .ok_or(Error::NotFound)?;
    let mut active: organizations::ActiveModel = org.into();
    active.subscription_tier_id = sea_orm::Set(body.tier_id);
    active.update(&ctx.db).await.map_err(db_err)?;
    tracing::info!(org_id, tier_id = ?body.tier_id, by = admin.0.user.id, "org subscription tier updated");
    // The tier sets the retention in SaaS mode.
    let bg = ctx.clone();
    tokio::spawn(async move { retention::reconcile_org_id(&bg, org_id).await });
    format::json(OrgTierUpdate {
        tier_id: body.tier_id,
    })
}

/// `GET /api/v1/system/status` — platform admin.
#[utoipa::path(
    get,
    path = "/api/v1/system/status",
    tag = "system",
    operation_id = "system_status",
    summary = "Platform status",
    description = "Platform admin only. Health, latency and metrics of every platform component (database, identity provider, OpenObserve, storage...).",
    responses(
        (status = 200, body = pnex_core::SystemStatus),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn status(_admin: PlatformAdmin, State(ctx): State<AppContext>) -> Result<Response> {
    format::json(system_status::collect(&ctx).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        parse_rfc3339(s).unwrap()
    }

    #[test]
    fn range_is_widened_to_full_hours() {
        let (s, e) = align_hours(at("2026-09-28T10:17:05Z"), at("2026-09-28T12:40:00Z"));
        assert_eq!(s, at("2026-09-28T10:00:00Z"));
        assert_eq!(e, at("2026-09-28T13:00:00Z"));
        // Already aligned bounds are kept as-is.
        let (s, e) = align_hours(at("2026-09-28T10:00:00Z"), at("2026-09-28T11:00:00Z"));
        assert_eq!(
            (s, e),
            (at("2026-09-28T10:00:00Z"), at("2026-09-28T11:00:00Z"))
        );
    }
}
