//! Exposed flows (business-automation.md §3.4–3.6): `/api/v1/x/<route>` starts a run of
//! the deployed flow whose `api_in` node takes the route, and `/api/v1/runs/{id}` reads it.
//! The org comes from the caller (R1), and the run acts with the caller's rights (D1422).

use std::collections::BTreeMap;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::get;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::flow_api::{self, ApiMethod, CallMode, RunStatus};
use serde_json::Value;

use crate::auth::OrgContext;
use crate::controllers::{coded_error, fields_error};
use crate::services::flow_runs::{self, Run};

const IDEMPOTENCY_KEY_MAX: usize = 255;

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/x/{*path}", get(call_get).post(call_post))
        .add("/runs/{id}", get(run_get))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(call_get, call_post, run_get), components(schemas(FlowRunView)))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

/// A run of an exposed flow, as its caller reads it.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct FlowRunView {
    #[schema(format = "uuid")]
    pub id: String,
    pub flow_id: i64,
    pub status: RunStatus,
    /// The answer of `api_out`, once the run succeeded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[schema(format = "date-time")]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = "date-time")]
    pub finished_at: Option<String>,
}

impl From<&Run> for FlowRunView {
    fn from(r: &Run) -> Self {
        Self {
            id: r.id.to_string(),
            flow_id: r.flow_id,
            status: r.status,
            output: r.output.clone(),
            error: r.error.clone(),
            created_at: r.created_at.to_rfc3339(),
            finished_at: r.finished_at.map(|t| t.to_rfc3339()),
        }
    }
}

fn db_error(e: sea_orm::DbErr) -> Error {
    tracing::error!(error = %e, "exposed flow: database error");
    Error::InternalServerError
}

fn accepted(run: &Run) -> Result<Response> {
    let location = format!("/api/v1/runs/{}", run.id);
    Ok((
        StatusCode::ACCEPTED,
        [(header::LOCATION, location)],
        format::json(FlowRunView::from(run)),
    )
        .into_response())
}

/// The answer to a run that is over.
fn over(run: &Run) -> Result<Response> {
    let args = Some(serde_json::json!({ "run_id": run.id.to_string() }));
    match run.status {
        RunStatus::Succeeded => format::json(run.output.clone().unwrap_or(Value::Null)),
        RunStatus::Cancelled => Err(coded_error(
            StatusCode::GATEWAY_TIMEOUT,
            err_codes::FLOW_API_TIMEOUT,
            "the flow gave no answer in time: the run is cancelled",
            args,
        )),
        _ => Err(coded_error(
            StatusCode::BAD_GATEWAY,
            err_codes::FLOW_API_FAILED,
            "the run ended without an answer",
            args,
        )),
    }
}

async fn call(
    ctx: AppContext,
    org: OrgContext,
    method: ApiMethod,
    path: String,
    query: BTreeMap<String, String>,
    headers: HeaderMap,
    body: Value,
) -> Result<Response> {
    // `flows:call` is checked by the extractor.
    let list = flow_runs::exposures(&ctx.db, org.org.id, None)
        .await
        .map_err(db_error)?;
    let Some((exposure, values)) = flow_runs::route_of(&list, method, path.trim_matches('/'))
    else {
        return Err(coded_error(
            StatusCode::NOT_FOUND,
            err_codes::FLOW_API_NOT_FOUND,
            "no deployed flow of this organisation takes this route",
            None,
        ));
    };
    let c = &exposure.config;
    let allowed = c.callers.is_empty()
        || c.callers.iter().any(|want| {
            let want = want.strip_prefix("role:");
            org.grants.0.iter().any(|r| Some(r.key.as_str()) == want)
        });
    if !allowed {
        return Err(coded_error(
            StatusCode::FORBIDDEN,
            err_codes::ACCESS_DENIED,
            "your roles may not call this route",
            None,
        ));
    }
    if !(body.is_null() || body.is_object()) {
        return Ok(field("body", err_codes::FIELD_INVALID));
    }
    let key = match headers.get("idempotency-key").map(|v| v.to_str()) {
        None => None,
        Some(Ok(k)) if !k.is_empty() && k.len() <= IDEMPOTENCY_KEY_MAX => Some(k.to_string()),
        Some(_) => return Ok(field("header.idempotency-key", err_codes::FIELD_INVALID)),
    };
    let headers: BTreeMap<String, String> = headers
        .iter()
        .filter(|(n, _)| !flow_api::SECRET_HEADERS.contains(&n.as_str()))
        .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect();
    let parts = flow_api::Call {
        path: values,
        query,
        body,
        headers,
    };
    let input = match flow_api::apply(&c.map, &parts) {
        Ok(input) => input,
        Err(refused) => {
            let fields = refused.into_iter().map(|(k, t)| (k, t.into())).collect();
            return Ok(fields_error(StatusCode::UNPROCESSABLE_ENTITY, fields));
        }
    };
    let valkey = crate::services::shared_valkey::conn(&ctx.config).await;
    let run = flow_runs::start(
        &ctx.db,
        valkey,
        org.org.id,
        org.auth.user.id,
        exposure,
        input,
        key.as_deref(),
    )
    .await
    .map_err(db_error)?;
    if c.mode == CallMode::Async || run.status.is_over() {
        return match run.status.is_over() {
            true => over(&run),
            false => accepted(&run),
        };
    }
    let wait = Duration::from_secs(u64::from(c.sync_timeout()));
    let Some(run) = flow_runs::wait(&ctx.db, org.org.id, run.id, wait)
        .await
        .map_err(db_error)?
    else {
        return Err(Error::NotFound);
    };
    if run.status.is_over() {
        return over(&run);
    }
    if c.mode == CallMode::Auto {
        return accepted(&run);
    }
    flow_runs::cancel(&ctx.db, run.id).await.map_err(db_error)?;
    match flow_runs::get(&ctx.db, org.org.id, run.id)
        .await
        .map_err(db_error)?
    {
        // The answer came between the last look and the cancel.
        Some(r) if r.status == RunStatus::Succeeded => over(&r),
        _ => over(&Run {
            status: RunStatus::Cancelled,
            ..run
        }),
    }
}

fn field(name: &str, token: &str) -> Response {
    let mut fields = serde_json::Map::new();
    fields.insert(name.to_string(), token.into());
    fields_error(StatusCode::UNPROCESSABLE_ENTITY, fields)
}

const CALL_DESCRIPTION: &str = "Starts a run of the deployed flow whose `api_in` node takes this route and method, with the values its mapping reads from the path, the query, the body and the headers. The run acts with the caller's rights. Mode `sync` answers 200 with the answer of `api_out`, or 504 and cancels the run; `async` answers 202 at once; `auto` waits, then answers 200 or 202. The same `Idempotency-Key` within 24 hours gives the same run. Requires the flow call permission (owner, admin or member), and one of the roles the node names.";

/// `GET /api/v1/x/{path}`
#[utoipa::path(
    get,
    path = "/api/v1/x/{path}",
    tag = "flows",
    operation_id = "flows_call_get",
    summary = "Call an exposed flow (GET)",
    description = CALL_DESCRIPTION,
    params(
        ("path" = String, Path, description = "Route of the `api_in` node, such as orders/c-12"),
        ("Idempotency-Key" = Option<String>, Header, description = "Same key, same run, for 24 hours (255 characters at most)")
    ),
    responses(
        (status = 200, description = "The answer of the flow", body = serde_json::Value),
        (status = 202, description = "The run goes on: read it at `Location`", body = FlowRunView),
        (status = 403, description = "Not allowed to call this route (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "No deployed flow takes this route (`flow-api-not-found`)", body = crate::openapi::ErrorDetail),
        (status = 422, description = "A value does not match the mapping; no run is started", body = crate::openapi::ErrorDetail),
        (status = 502, description = "The run ended without an answer (`flow-api-failed`)", body = crate::openapi::ErrorDetail),
        (status = 504, description = "No answer in time; the run is cancelled (`flow-api-timeout`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(crate) async fn call_get(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(path): Path<String>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response> {
    call(ctx, org, ApiMethod::Get, path, query, headers, Value::Null).await
}

/// `POST /api/v1/x/{path}`
#[utoipa::path(
    post,
    path = "/api/v1/x/{path}",
    tag = "flows",
    operation_id = "flows_call_post",
    summary = "Call an exposed flow (POST)",
    description = CALL_DESCRIPTION,
    params(
        ("path" = String, Path, description = "Route of the `api_in` node, such as orders/c-12"),
        ("Idempotency-Key" = Option<String>, Header, description = "Same key, same run, for 24 hours (255 characters at most)")
    ),
    request_body(content = serde_json::Value, content_type = "application/json", description = "A JSON object the mapping reads with `body.<field>`"),
    responses(
        (status = 200, description = "The answer of the flow", body = serde_json::Value),
        (status = 202, description = "The run goes on: read it at `Location`", body = FlowRunView),
        (status = 403, description = "Not allowed to call this route (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "No deployed flow takes this route (`flow-api-not-found`)", body = crate::openapi::ErrorDetail),
        (status = 422, description = "A value does not match the mapping; no run is started", body = crate::openapi::ErrorDetail),
        (status = 502, description = "The run ended without an answer (`flow-api-failed`)", body = crate::openapi::ErrorDetail),
        (status = 504, description = "No answer in time; the run is cancelled (`flow-api-timeout`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(crate) async fn call_post(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(path): Path<String>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    raw: axum::body::Bytes,
) -> Result<Response> {
    // Bytes, not Option<Json>: an empty body with a JSON content type must mean no body.
    let body = match raw.is_empty() {
        true => Value::Null,
        // Unreadable JSON falls to the object check of `call`, as a 422.
        false => serde_json::from_slice(&raw).unwrap_or(Value::Bool(false)),
    };
    call(ctx, org, ApiMethod::Post, path, query, headers, body).await
}

/// `GET /api/v1/runs/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}",
    tag = "flows",
    operation_id = "flows_runs_get",
    summary = "Read a run of an exposed flow",
    description = "The state of one run and, once it succeeded, its answer. Only the caller who started it reads it, since the answer holds what this caller may read. Requires the flow call permission (owner, admin or member).",
    params(("id" = String, Path, format = "uuid", description = "Run id")),
    responses(
        (status = 200, body = FlowRunView),
        (status = 404, description = "No such run for this caller", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(crate) async fn run_get(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<uuid::Uuid>,
) -> Result<Response> {
    let run = flow_runs::get(&ctx.db, org.org.id, id)
        .await
        .map_err(db_error)?
        // The output holds what the caller may read: nobody else sees it, an admin neither.
        .filter(|r| r.caller_id == org.auth.user.id)
        .ok_or(Error::NotFound)?;
    format::json(FlowRunView::from(&run))
}
