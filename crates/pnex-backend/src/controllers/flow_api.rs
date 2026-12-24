//! Exposed flows (business-automation.md §3.4–3.6): `/api/v1/x/<route>` starts a run of
//! the deployed flow whose `api_in` node takes the route, and `/api/v1/runs/{id}` reads it.
//! The org comes from the caller (R1), and the run acts with the caller's rights (D1422).

use std::collections::BTreeMap;
use std::time::Duration;

use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::get;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::flow_api::{self, ApiMethod, CallMode, RunStatus};
use serde_json::Value;

use crate::auth::OrgContext;
use crate::controllers::{coded_error, fields_error};
use crate::services::flow_runs::{self, FlowRunProposal, FlowRunView, Run};
use crate::services::mcp::FromMcp;

const IDEMPOTENCY_KEY_MAX: usize = 255;
const CALLBACK_URL_MAX: usize = 2048;
/// Longest a live stream of one run stays open; the caller opens it again after.
const STREAM_FOR: Duration = Duration::from_secs(600);

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/x/{*path}", get(call_get).post(call_post))
        .add("/x/openapi.json", get(contract))
        .add("/runs/{id}", get(run_get))
        .add("/runs/{id}/events", get(run_events))
        .add(
            "/flows/{id}/callback-key",
            axum::routing::post(callback_key_renew),
        )
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(call_get, call_post, contract, run_get, run_events, callback_key_renew),
        components(schemas(FlowRunView, FlowRunProposal, CallbackKey))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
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
    mcp: bool,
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
    if !may_call(&org, c) {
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
    let callback = match headers.get(flow_api::CALLBACK_HEADER).map(|v| v.to_str()) {
        None => None,
        Some(Ok(u)) if callback_ok(u) => Some(u.to_string()),
        Some(_) => return Ok(field("header.callback-url", err_codes::FIELD_INVALID)),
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
    // D1422: the account an admin made for this exposure; gone since its deploy, no run.
    let acts_as = match c.service_account() {
        None => None,
        Some(name) => Some(
            flow_runs::service_account_id(&ctx.db, org.org.id, name)
                .await
                .map_err(db_error)?
                .ok_or_else(|| {
                    coded_error(
                        StatusCode::CONFLICT,
                        err_codes::FLOW_API_RUN_AS_UNKNOWN,
                        "the service account this flow runs as is gone",
                        None,
                    )
                })?,
        ),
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
        callback.as_deref(),
        acts_as,
    )
    .await
    .map_err(db_error)?;
    // A model waits like in `auto`, then reads the run with `flows_runs_get` (D1427).
    let mode = match (mcp, c.mode) {
        (true, CallMode::Async) => CallMode::Auto,
        (_, mode) => mode,
    };
    if mode == CallMode::Async || run.status.is_over() || run.status == RunStatus::WaitingHuman {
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
    // A person decides later, whatever the mode: the run is never cancelled for it.
    if mode == CallMode::Auto || run.status == RunStatus::WaitingHuman {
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

/// The roles the node names, when it names any, include one of the caller's.
fn may_call(org: &OrgContext, c: &flow_api::ApiInConfig) -> bool {
    c.callers.is_empty()
        || c.callers.iter().any(|want| {
            let want = want.strip_prefix("role:");
            org.grants.0.iter().any(|r| Some(r.key.as_str()) == want)
        })
}

/// An http(s) address the egress policy lets PNeX reach (R8); checked again at each try.
fn callback_ok(raw: &str) -> bool {
    raw.len() <= CALLBACK_URL_MAX
        && reqwest::Url::parse(raw).is_ok_and(|u| {
            matches!(u.scheme(), "https" | "http")
                && u.username().is_empty()
                && u.password().is_none()
                && pnex_core::egress::check_url(&u).is_none()
        })
}

fn field(name: &str, token: &str) -> Response {
    let mut fields = serde_json::Map::new();
    fields.insert(name.to_string(), token.into());
    fields_error(StatusCode::UNPROCESSABLE_ENTITY, fields)
}

const CALL_DESCRIPTION: &str = "Starts a run of the deployed flow whose `api_in` node takes this route and method, with the values its mapping reads from the path, the query, the body and the headers. The run acts with the caller's rights, or with the service account the node names, whose writes are proposals. Mode `sync` answers 200 with the answer of `api_out`, or 504 and cancels the run; `async` answers 202 at once; `auto` waits, then answers 200 or 202. The same `Idempotency-Key` within 24 hours gives the same run. A run that made a proposal waits for the person who decides it and answers 202 in every mode; `Callback-Url` receives the run, signed with the key of the flow, each time it waits or ends. Requires the flow call permission (owner, admin or member), and one of the roles the node names.";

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
        ("Idempotency-Key" = Option<String>, Header, description = "Same key, same run, for 24 hours (255 characters at most)"),
        ("Callback-Url" = Option<String>, Header, description = "An http(s) address that receives the run when it waits for a person or ends, signed in `x-pnex-signature`")
    ),
    responses(
        (status = 200, description = "The answer of the flow", body = serde_json::Value),
        (status = 202, description = "The run goes on, or waits for a person: read it at `Location`", body = FlowRunView),
        (status = 403, description = "Not allowed to call this route (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "No deployed flow takes this route (`flow-api-not-found`)", body = crate::openapi::ErrorDetail),
        (status = 422, description = "A value does not match the mapping; no run is started", body = crate::openapi::ErrorDetail),
        (status = 409, description = "The service account this flow runs as is gone; no run is started", body = crate::openapi::ErrorDetail),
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
    mcp: Option<Extension<FromMcp>>,
    headers: HeaderMap,
) -> Result<Response> {
    let mcp = mcp.is_some();
    call(
        ctx,
        org,
        ApiMethod::Get,
        path,
        query,
        headers,
        Value::Null,
        mcp,
    )
    .await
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
        ("Idempotency-Key" = Option<String>, Header, description = "Same key, same run, for 24 hours (255 characters at most)"),
        ("Callback-Url" = Option<String>, Header, description = "An http(s) address that receives the run when it waits for a person or ends, signed in `x-pnex-signature`")
    ),
    request_body(content = serde_json::Value, content_type = "application/json", description = "A JSON object the mapping reads with `body.<field>`"),
    responses(
        (status = 200, description = "The answer of the flow", body = serde_json::Value),
        (status = 202, description = "The run goes on, or waits for a person: read it at `Location`", body = FlowRunView),
        (status = 403, description = "Not allowed to call this route (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "No deployed flow takes this route (`flow-api-not-found`)", body = crate::openapi::ErrorDetail),
        (status = 422, description = "A value does not match the mapping; no run is started", body = crate::openapi::ErrorDetail),
        (status = 409, description = "The service account this flow runs as is gone; no run is started", body = crate::openapi::ErrorDetail),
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
    mcp: Option<Extension<FromMcp>>,
    headers: HeaderMap,
    raw: axum::body::Bytes,
) -> Result<Response> {
    // Bytes, not Option<Json>: an empty body with a JSON content type must mean no body.
    let body = match raw.is_empty() {
        true => Value::Null,
        // Unreadable JSON falls to the object check of `call`, as a 422.
        false => serde_json::from_slice(&raw).unwrap_or(Value::Bool(false)),
    };
    call(
        ctx,
        org,
        ApiMethod::Post,
        path,
        query,
        headers,
        body,
        mcp.is_some(),
    )
    .await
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

/// `GET /api/v1/runs/{id}/events`
#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/events",
    tag = "flows",
    operation_id = "flows_runs_events",
    summary = "Follow a run of an exposed flow live",
    description = "A server-sent event stream: one `run` event with the run now, then one each time it changes, until it is over or after 10 minutes. Only the caller who started it follows it. Requires the flow call permission (owner, admin or member).",
    params(("id" = String, Path, format = "uuid", description = "Run id")),
    responses(
        (status = 200, description = "`run` events, each the run as `GET /api/v1/runs/{id}` gives it", content_type = "text/event-stream", body = String),
        (status = 404, description = "No such run for this caller", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(crate) async fn run_events(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<uuid::Uuid>,
) -> Result<Response> {
    use axum::response::sse::{Event, KeepAlive, Sse};
    let (org_id, caller) = (org.org.id, org.auth.user.id);
    let mine = |r: Option<Run>| r.filter(|r| r.caller_id == caller);
    let first = mine(
        flow_runs::get(&ctx.db, org_id, id)
            .await
            .map_err(db_error)?,
    )
    .ok_or(Error::NotFound)?;
    let db = ctx.db.clone();
    let until = tokio::time::Instant::now() + STREAM_FOR;
    // State: the run read but not looked at yet, and the status the caller last got.
    let events =
        futures_util::stream::unfold((Some(first), None::<RunStatus>), move |(mut next, sent)| {
            let db = db.clone();
            async move {
                loop {
                    if sent.is_some_and(RunStatus::is_over) || tokio::time::Instant::now() >= until
                    {
                        return None;
                    }
                    let run = match next.take() {
                        Some(run) => run,
                        None => {
                            // shortcut: polls the row each second; wake on a channel if many follow.
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            flow_runs::get(&db, org_id, id).await.ok().flatten()?
                        }
                    };
                    if sent != Some(run.status) {
                        let data = serde_json::to_string(&FlowRunView::from(&run)).ok()?;
                        let event = Event::default().event("run").data(data);
                        let state = (None, Some(run.status));
                        return Some((Ok::<_, std::convert::Infallible>(event), state));
                    }
                }
            }
        });
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response())
}

/// The key that signs the callbacks of an exposed flow, given once.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct CallbackKey {
    /// HMAC-SHA256 key: the signature is `sha256=<hex>` of `timestamp.body`.
    pub callback_key: String,
}

/// `POST /api/v1/flows/{id}/callback-key`
#[utoipa::path(
    post,
    path = "/api/v1/flows/{id}/callback-key",
    tag = "flows",
    operation_id = "flows_callback_key_renew",
    summary = "Renew the key that signs the callbacks of an exposed flow",
    description = "Makes a new signing key for the callbacks of this flow and gives it once; the old one stops at once. The key is kept in the secrets of the organisation. Requires the permission to expose flows (owner or admin).",
    params(("id" = i64, Path, description = "Flow id")),
    responses(
        (status = 200, body = CallbackKey),
        (status = 404, description = "No such flow", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(crate) async fn callback_key_renew(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
) -> Result<Response> {
    // `flows:expose` is checked by the extractor.
    let ring = crate::services::secrets::Keyring::from_config(&ctx.config)
        .map_err(|_| Error::InternalServerError)?;
    let exists = crate::models::_entities::flows::Entity::find_by_id(id)
        .filter(crate::models::_entities::flows::Column::OrgId.eq(org.org.id))
        .one(&ctx.db)
        .await?
        .is_some();
    if !exists {
        return Err(Error::NotFound);
    }
    let key = flow_runs::callback_key(&ctx.db, &ring, org.org.id, org.auth.user.id, id, true)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "callback key not renewed");
            Error::InternalServerError
        })?
        .ok_or(Error::InternalServerError)?;
    format::json(CallbackKey { callback_key: key })
}

/// `GET /api/v1/x/openapi.json`
#[utoipa::path(
    get,
    path = "/api/v1/x/openapi.json",
    tag = "flows",
    operation_id = "flows_contract_get",
    summary = "Read the contract of the exposed flows",
    description = "An OpenAPI 3.1 document of the exposed routes of the organization that the reader may call: the inputs each mapping reads and the answer of each flow. Requires the flow call permission (owner, admin or member).",
    responses(
        (status = 200, description = "An OpenAPI 3.1 document", body = Object),
        (status = 403, description = "The reader may not call flows", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(crate) async fn contract(State(ctx): State<AppContext>, org: OrgContext) -> Result<Response> {
    // `flows:call` is checked by the extractor.
    let list = flow_runs::exposures(&ctx.db, org.org.id, None)
        .await
        .map_err(db_error)?;
    let contracts: Vec<_> = list
        .iter()
        .filter(|e| may_call(&org, &e.config))
        .map(|e| flow_api::Contract {
            name: &e.flow_name,
            input: &e.config,
            answers: &e.answers,
        })
        .collect();
    let title = format!("{} exposed flows", org.org.name);
    format::json(flow_api::org_openapi(&title, &contracts))
}
