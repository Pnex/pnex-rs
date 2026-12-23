//! Outposts (it-operations.md D1018, D1029, D1325). Org routes declare them and ask for
//! reads; `/outpost/...` routes are called by the outpost itself, known by its client
//! certificate only, and open nothing else.

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::ontology::proposal::ProposalView;
use pnex_core::outposts::{
    name_is_valid, things_are_valid, OutpostAction, OutpostActionCreate, OutpostActionState,
    OutpostActionView, OutpostCertificate, OutpostClaim, OutpostCode, OutpostCreate, OutpostEnrol,
    OutpostOutcome, OutpostProposalCreate, OutpostRead, OutpostRenew, OutpostResult, OutpostRules,
    OutpostRulesAsk, OutpostSeries, OutpostSeriesKept, OutpostSeriesRow, OutpostSeriesStart,
    OutpostSubscription, OutpostSubscriptionView, OutpostThing, OutpostUpdate, OutpostView,
    KEEP_ROWS_HOURS_MAX, NAME_MAX, READS_MAX, SERIES_MAX, SUBSCRIPTIONS_MAX,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::PageParams;
use crate::openapi::ErrorDetail;
use crate::services::outpost_series::{self, BindError, SeriesError};
use crate::services::outposts::{self, OutpostError, OutpostPrincipal, ReadsOf};
use crate::services::settings::IngestSettings;

/// The outpost sends 1 MiB of rows at most; room for JSON around them.
const FINISH_BODY_MAX: usize = 2 * 1024 * 1024;
/// What the policy of an outpost can allow at most.
const ROWS_MAX: usize = 500;
/// One step of an outpost: the same as its location in nginx.
const SERIES_BODY_MAX: usize = 8 * 1024 * 1024;
const CSR_MAX: usize = 8 * 1024;

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/outposts", get(list).post(create))
        .add("/outposts/{id}", get(detail).patch(update).delete(remove))
        .add("/outposts/{id}/enrolment-code", post(create_code))
        .add("/outposts/{id}/actions", get(list_actions).post(ask))
        .add("/outposts/{id}/proposals", post(propose))
        .add("/outpost-actions", get(list_case_actions))
        .add("/outpost-actions/{id}", get(get_action))
        .add("/outpost/enrol", post(enrol))
        .add("/outpost/renew", post(renew))
        .add("/outpost/actions/claim", post(claim))
        .add(
            "/outpost/actions/finish",
            post(finish).layer(DefaultBodyLimit::max(FINISH_BODY_MAX)),
        )
        .add(
            "/outpost/series",
            post(series).layer(DefaultBodyLimit::max(SERIES_BODY_MAX)),
        )
        .add("/outpost/series/start", post(series_start))
        .add("/outpost/rules", post(rules))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ListQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

fn not_found() -> Error {
    super::coded_error(
        StatusCode::NOT_FOUND,
        err_codes::OUTPOST_NOT_FOUND,
        "Outpost or read not found",
        None,
    )
}

fn outpost_error(e: OutpostError) -> Error {
    match e {
        OutpostError::NotFound => not_found(),
        OutpostError::ApprovalRequired => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::OUTPOST_APPROVAL_REQUIRED,
            "This read waits for an approval: file it with its reason",
            None,
        ),
        OutpostError::EnvironmentTaken => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::OUTPOST_ENVIRONMENT_TAKEN,
            "An outpost already holds this environment",
            None,
        ),
        OutpostError::CodeInvalid => super::coded_error(
            StatusCode::BAD_REQUEST,
            err_codes::OUTPOST_CODE_INVALID,
            "Invalid, used or expired enrolment code, or another environment",
            None,
        ),
        OutpostError::CsrInvalid => super::coded_error(
            StatusCode::BAD_REQUEST,
            err_codes::OUTPOST_CSR_INVALID,
            "Certificate signing request not readable",
            None,
        ),
        OutpostError::Cut => super::coded_error(
            StatusCode::UNAUTHORIZED,
            err_codes::OUTPOST_UNAUTHORIZED,
            "Unknown, revoked or expired client certificate",
            None,
        ),
        OutpostError::Pki(e) => {
            tracing::error!("outpost certificate: {e}");
            Error::InternalServerError
        }
        OutpostError::Db(e) => Error::DB(e),
    }
}

fn parse_id(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| not_found())
}

fn code_is_valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= NAME_MAX
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Where an installation calls, as the edge agents get it (D158).
fn server(headers: &HeaderMap) -> outposts::OutpostServer {
    let host = headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    outposts::OutpostServer {
        url: format!(
            "https://{}",
            crate::services::firmware::device_endpoint_env(host)
        ),
        ca_pem: super::meta::local_ca_pem(),
    }
}

fn hours_are_valid(hours: i32) -> bool {
    (1..=KEEP_ROWS_HOURS_MAX).contains(&hours)
}

/// PostgreSQL stores no NUL in a `jsonb`.
fn holds_nul(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains('\0'),
        Value::Array(a) => a.iter().any(holds_nul),
        Value::Object(o) => o.iter().any(|(k, v)| k.contains('\0') || holds_nul(v)),
        _ => false,
    }
}

/// The caller's outpost, from the client certificate the edge saw.
async fn principal(ctx: &AppContext, headers: &HeaderMap) -> Result<OutpostPrincipal> {
    let settings = IngestSettings::from_config(&ctx.config);
    let found = match super::device_link::presented_cert(headers, &settings) {
        Some(pem) => outposts::authenticate(&ctx.db, &pem)
            .await
            .map_err(Error::DB)?,
        None => None,
    };
    found.ok_or_else(|| outpost_error(OutpostError::Cut))
}

#[utoipa::path(
    get,
    path = "/api/v1/outposts",
    tag = "outposts",
    operation_id = "outposts_list",
    summary = "List outposts",
    description = "Outposts of the org, one per environment, with the policy each one announced and whether it was seen recently. Needs `outposts:read`.",
    params(ListQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<OutpostView>),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let (count, results) = outposts::list(&ctx.db, org.org.id, page.limit, page.offset)
        .await
        .map_err(Error::DB)?;
    format::json(pnex_core::Paginated {
        count,
        next: page.next_offset(count).map(|o| o.to_string()),
        previous: page.previous_offset().map(|o| o.to_string()),
        results,
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/outposts",
    tag = "outposts",
    operation_id = "outposts_create",
    summary = "Declare an outpost",
    description = "Declares the outpost of one environment and returns its enrolment code, valid once and for one hour, shown once. Needs `outposts:manage`.",
    request_body = OutpostCreate,
    responses(
        (status = 200, body = OutpostCode),
        (status = 400, description = "Invalid `environment` or `keep_rows_hours`", body = ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 409, description = "Environment already held (`outpost-environment-taken`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    headers: HeaderMap,
    Json(body): Json<OutpostCreate>,
) -> Result<Response> {
    if !name_is_valid(&body.environment) {
        return Ok(super::field_error("environment", err_codes::FIELD_INVALID));
    }
    if !hours_are_valid(body.keep_rows_hours) {
        return Ok(super::field_error(
            "keep_rows_hours",
            err_codes::FIELD_INVALID,
        ));
    }
    let code = outposts::create(
        &ctx.db,
        org.org.id,
        org.auth.user.id,
        &body.environment,
        body.keep_rows_hours,
        server(&headers),
    )
    .await
    .map_err(outpost_error)?;
    format::json(code)
}

#[utoipa::path(
    get,
    path = "/api/v1/outposts/{id}",
    tag = "outposts",
    operation_id = "outposts_get",
    summary = "Get an outpost",
    description = "One outpost of the org, with the policy it announced and whether it was seen recently. Needs `outposts:read`.",
    params(("id" = String, Path, format = "uuid", description = "Outpost id")),
    responses(
        (status = 200, body = OutpostView),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Not in this org (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn detail(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let view = outposts::get(&ctx.db, org.org.id, parse_id(&id)?)
        .await
        .map_err(outpost_error)?;
    format::json(view)
}

#[utoipa::path(
    patch,
    path = "/api/v1/outposts/{id}",
    tag = "outposts",
    operation_id = "outposts_update",
    summary = "Change the settings of an outpost",
    description = "Sets how long the server keeps the rows read through this outpost (a shorter time also erases older rows), whether the LLM sees them, and the approval rules by read name: `required` makes a read wait even when the policy lets it go alone, `routing` says who is told, the approval steps in order, the reminder, the takeover and the expiry. A rule never lifts an approval the policy wants. `tables` gives each subscription named in it the Table that receives its series, empty for none: nothing comes in before. `detections` puts the detection rules of the org that are on to each subscription named in it, with what its events are and the Table of what they find, empty to take them off; the policy of the outpost must let them run. An absent field keeps its value. Needs `outposts:manage`, `datasets:write` with `tables` or `detections`, and `detections:write` with `detections`.",
    params(("id" = String, Path, format = "uuid", description = "Outpost id")),
    request_body = OutpostUpdate,
    responses(
        (status = 200, body = OutpostView),
        (status = 400, description = "Invalid `keep_rows_hours`, `journal_stream` or `approvals` (`routing.<field>`)", body = ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Not in this org (`outpost-not-found`, `dataset-not-found`), or a subscription this outpost does not announce", body = ErrorDetail),
        (status = 409, description = "More series than an org follows (`outpost-series-limit`), a subscription whose policy lets no rule run (`outpost-detections-closed`), or a Table an import fills (`dataset-reserved`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(body): Json<OutpostUpdate>,
) -> Result<Response> {
    let id = parse_id(&id)?;
    if !body.keep_rows_hours.is_none_or(hours_are_valid) {
        return Ok(super::field_error(
            "keep_rows_hours",
            err_codes::FIELD_INVALID,
        ));
    }
    if !body
        .journal_stream
        .as_deref()
        .is_none_or(pnex_core::outposts::journal_stream_is_valid)
    {
        return Ok(super::field_error(
            "journal_stream",
            err_codes::FIELD_INVALID,
        ));
    }
    if let Some(rules) = &body.approvals {
        if let Err(e) = outposts::check_approvals(&ctx.db, org.org.id, rules).await {
            return super::ontology::onto_error(e);
        }
    }
    if let Some(tables) = &body.tables {
        if !org.can("datasets:write") {
            return Err(crate::auth::access_denied("datasets:write"));
        }
        if let Err(e) = outpost_series::bind(&ctx.db, org.org.id, id, tables).await {
            return bind_error(e);
        }
    }
    if let Some(detections) = &body.detections {
        for needed in ["detections:write", "datasets:write"] {
            if !org.can(needed) {
                return Err(crate::auth::access_denied(needed));
            }
        }
        if let Err(e) = outpost_series::detect(&ctx.db, org.org.id, id, detections).await {
            return bind_error(e);
        }
    }
    let view = outposts::update(&ctx.db, org.org.id, id, &body)
        .await
        .map_err(outpost_error)?;
    format::json(view)
}

#[utoipa::path(
    delete,
    path = "/api/v1/outposts/{id}",
    tag = "outposts",
    operation_id = "outposts_delete",
    summary = "Revoke an outpost",
    description = "Cuts the outpost at once: its certificate and its code stop working. The journal of its reads stays. Needs `outposts:delete`.",
    params(("id" = String, Path, format = "uuid", description = "Outpost id")),
    responses(
        (status = 204, description = "Revoked"),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Not in this org (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    outposts::revoke(&ctx.db, org.org.id, parse_id(&id)?)
        .await
        .map_err(outpost_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[utoipa::path(
    post,
    path = "/api/v1/outposts/{id}/enrolment-code",
    tag = "outposts",
    operation_id = "outposts_enrolment_code_create",
    summary = "Create a new enrolment code",
    description = "Returns a new code, valid once and for one hour, shown once; the code before stops working. Using it cuts the installation in place. Needs `outposts:manage`.",
    params(("id" = String, Path, format = "uuid", description = "Outpost id")),
    responses(
        (status = 200, body = OutpostCode),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Not in this org (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create_code(
    State(ctx): State<AppContext>,
    org: OrgContext,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    let code = outposts::new_code(&ctx.db, org.org.id, parse_id(&id)?, server(&headers))
        .await
        .map_err(outpost_error)?;
    format::json(code)
}

#[utoipa::path(
    post,
    path = "/api/v1/outposts/{id}/actions",
    tag = "outposts",
    operation_id = "outposts_actions_create",
    summary = "Ask for a named read",
    description = "Queues one read of the outpost's own policy, for a case. The policy holds the text of the request and decides; a read not taken within five minutes expires. Journaled with the caller. Needs `outposts:run`.",
    params(("id" = String, Path, format = "uuid", description = "Outpost id")),
    request_body = OutpostActionCreate,
    responses(
        (status = 200, body = OutpostActionView),
        (status = 400, description = "Invalid `name`, `version`, `params` or `case_id`", body = ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Not in this org (`outpost-not-found`)", body = ErrorDetail),
        (status = 409, description = "A rule of the org wants an approval: `POST /outposts/{id}/proposals` (`outpost-approval-required`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn ask(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(body): Json<OutpostActionCreate>,
) -> Result<Response> {
    let id = parse_id(&id)?;
    let case_id = match outposts::check_read(&ctx.db, org.org.id, org.auth.user.id, &body)
        .await
        .map_err(Error::DB)?
    {
        Ok(case_id) => case_id,
        Err(field) => return Ok(super::field_error(field, err_codes::FIELD_INVALID)),
    };
    let who = format!("user:{}", org.auth.user.id);
    let action = outposts::ask(&ctx.db, org.org.id, id, &who, case_id, &body)
        .await
        .map_err(outpost_error)?;
    format::json(action)
}

#[utoipa::path(
    post,
    path = "/api/v1/outposts/{id}/proposals",
    tag = "outposts",
    operation_id = "outposts_proposals_create",
    summary = "Ask for a read that wants an approval",
    description = "Files a read of the outpost's policy in the proposals inbox, with its reason. Nothing leaves before another person accepts it (`POST /proposals/{id}/decision`); the read is then queued unchanged. It expires after 24 hours. Needs `outposts:run`.",
    params(("id" = String, Path, format = "uuid", description = "Outpost id")),
    request_body = OutpostProposalCreate,
    responses(
        (status = 200, body = ProposalView),
        (status = 400, description = "Invalid `name`, `version`, `params`, `case_id` or `reason`", body = ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Not in this org (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn propose(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(body): Json<OutpostProposalCreate>,
) -> Result<Response> {
    let outpost = outposts::get(&ctx.db, org.org.id, parse_id(&id)?)
        .await
        .map_err(outpost_error)?;
    if let Err(field) = outposts::check_read(&ctx.db, org.org.id, org.auth.user.id, &body.read)
        .await
        .map_err(Error::DB)?
    {
        return Ok(super::field_error(field, err_codes::FIELD_INVALID));
    }
    let reason = body.reason.trim();
    if !outposts::reason_is_valid(reason) {
        return Ok(super::field_error("reason", err_codes::FIELD_INVALID));
    }
    let author = org.auth.user.id;
    let origin = format!("manual:{author}");
    let scope = format!("|{}", Uuid::new_v4());
    match outposts::propose(
        &ctx.db, org.org.id, &outpost, author, &origin, &body.read, reason, &scope,
    )
    .await
    {
        Ok(v) => {
            outposts::hand_to_validator(&ctx.db, Some(&ctx), org.org.id, &outpost, &v)
                .await
                .map_err(Error::DB)?;
            let id = Uuid::parse_str(&v.id).map_err(|e| Error::string(&e.to_string()))?;
            match crate::services::ontology::proposals::get(&ctx.db, org.org.id, id).await {
                Ok(v) => format::json(v),
                Err(e) => super::ontology::onto_error(e),
            }
        }
        Err(e) => super::ontology::onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/outposts/{id}/actions",
    tag = "outposts",
    operation_id = "outposts_actions_list",
    summary = "List the reads of an outpost",
    description = "Who asked what, when and for which case, newest first, without the rows. Needs `outposts:run`.",
    params(("id" = String, Path, format = "uuid", description = "Outpost id"), ListQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<OutpostActionView>),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Malformed id (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list_actions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let id = parse_id(&id)?;
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    list_of(&ctx, &org, ReadsOf::Outpost(id), page).await
}

async fn list_of(
    ctx: &AppContext,
    org: &OrgContext,
    of: ReadsOf,
    page: PageParams,
) -> Result<Response> {
    let seen = outposts::unseen(&ctx.db, org.org.id, org.auth.user.id)
        .await
        .map_err(Error::DB)?;
    let (count, results) =
        outposts::list_actions(&ctx.db, org.org.id, of, &seen, page.limit, page.offset)
            .await
            .map_err(Error::DB)?;
    format::json(pnex_core::Paginated {
        count,
        next: page.next_offset(count).map(|o| o.to_string()),
        previous: page.previous_offset().map(|o| o.to_string()),
        results,
    })
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct CaseReadsQuery {
    /// Case id.
    #[param(value_type = String, format = "uuid")]
    case_id: String,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/outpost-actions",
    tag = "outposts",
    operation_id = "outpost_actions_list",
    summary = "List the reads of a case",
    description = "Reads asked for one case, through every outpost, newest first, without the rows. Needs `outposts:run`.",
    params(CaseReadsQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<OutpostActionView>),
        (status = 400, description = "Invalid `case_id`", body = ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list_case_actions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<CaseReadsQuery>,
) -> Result<Response> {
    let Ok(case_id) = Uuid::parse_str(&q.case_id) else {
        return Ok(super::field_error("case_id", err_codes::FIELD_INVALID));
    };
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    list_of(&ctx, &org, ReadsOf::Case(case_id), page).await
}

#[utoipa::path(
    get,
    path = "/api/v1/outpost-actions/{id}",
    tag = "outposts",
    operation_id = "outpost_actions_get",
    summary = "Get a read and its rows",
    description = "State of one read, with its rows until the time its environment sets is over. Needs `outposts:run`.",
    params(("id" = String, Path, format = "uuid", description = "Read id")),
    responses(
        (status = 200, body = OutpostActionView),
        (status = 403, description = "Missing permission (`access-denied`)", body = ErrorDetail),
        (status = 404, description = "Not in this org (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn get_action(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let action = outposts::get_action(&ctx.db, org.org.id, parse_id(&id)?)
        .await
        .map_err(outpost_error)?;
    // The read of a case the reader may not see is no read for them.
    let case_id =
        Uuid::parse_str(&action.case_id).map_err(|_| outpost_error(OutpostError::NotFound))?;
    if outposts::case_hidden(&ctx.db, org.org.id, org.auth.user.id, case_id)
        .await
        .map_err(Error::DB)?
    {
        return Err(outpost_error(OutpostError::NotFound));
    }
    format::json(action)
}

#[utoipa::path(
    post,
    path = "/api/v1/outpost/enrol",
    tag = "outposts",
    operation_id = "outpost_enrol",
    summary = "Enrol an outpost with its code",
    description = "Called by `pnex-outpost`, no user session: consumes the code and signs a 30-day client certificate for the key the outpost made. Cuts an installation before it. Rate limited per client address.",
    request_body = OutpostEnrol,
    responses(
        (status = 200, body = OutpostCertificate),
        (status = 400, description = "Invalid code (`outpost-code-invalid`) or signing request (`outpost-csr-invalid`)", body = ErrorDetail),
        (status = 429, description = "Too many attempts", body = ErrorDetail)
    ),
    security(())
)]
async fn enrol(State(ctx): State<AppContext>, Json(body): Json<OutpostEnrol>) -> Result<Response> {
    if body.csr_pem.len() > CSR_MAX {
        return Err(outpost_error(OutpostError::CsrInvalid));
    }
    let ring = super::secrets::keyring(&ctx).map_err(|_| Error::InternalServerError)?;
    let certificate = outposts::enrol(&ctx.db, &ring, &body)
        .await
        .map_err(outpost_error)?;
    format::json(certificate)
}

#[utoipa::path(
    post,
    path = "/api/v1/outpost/renew",
    tag = "outposts",
    operation_id = "outpost_renew",
    summary = "Renew the certificate of an outpost",
    description = "Called by the outpost with its client certificate: signs a new one for 30 days. The old one stops working once the new one is seen.",
    request_body = OutpostRenew,
    responses(
        (status = 200, body = OutpostCertificate),
        (status = 400, description = "Signing request not readable (`outpost-csr-invalid`)", body = ErrorDetail),
        (status = 401, description = "Unknown, revoked or expired certificate (`outpost-unauthorized`)", body = ErrorDetail)
    ),
    security(())
)]
async fn renew(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<OutpostRenew>,
) -> Result<Response> {
    let who = principal(&ctx, &headers).await?;
    if body.csr_pem.len() > CSR_MAX {
        return Err(outpost_error(OutpostError::CsrInvalid));
    }
    let ring = super::secrets::keyring(&ctx).map_err(|_| Error::InternalServerError)?;
    let certificate = outposts::renew(&ctx.db, &ring, &who, &body.csr_pem)
        .await
        .map_err(outpost_error)?;
    format::json(certificate)
}

#[utoipa::path(
    post,
    path = "/api/v1/outpost/actions/claim",
    tag = "outposts",
    operation_id = "outpost_actions_claim",
    summary = "Take the next read",
    description = "Called by the outpost with its client certificate: takes the oldest read waiting for its environment, once, or answers 204. `reads`, when given, replaces what its policy allows.",
    request_body = OutpostClaim,
    responses(
        (status = 200, body = OutpostAction),
        (status = 204, description = "Nothing waits"),
        (status = 400, description = "Invalid `reads` or `subscriptions`", body = ErrorDetail),
        (status = 401, description = "Unknown, revoked or expired certificate (`outpost-unauthorized`)", body = ErrorDetail),
        (status = 409, description = "The policy names another environment (`outpost-environment-mismatch`)", body = ErrorDetail)
    ),
    security(())
)]
async fn claim(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<OutpostClaim>,
) -> Result<Response> {
    let who = principal(&ctx, &headers).await?;
    if body.environment != who.environment {
        return Err(super::coded_error(
            StatusCode::CONFLICT,
            err_codes::OUTPOST_ENVIRONMENT_MISMATCH,
            "This certificate belongs to another environment",
            None,
        ));
    }
    if body
        .reads
        .as_ref()
        .is_some_and(|r| r.len() > READS_MAX || !r.iter().all(OutpostRead::is_valid))
    {
        return Ok(super::field_error("reads", err_codes::FIELD_INVALID));
    }
    if body.subscriptions.as_ref().is_some_and(|s| {
        s.len() > SUBSCRIPTIONS_MAX || !s.iter().all(OutpostSubscription::is_valid)
    }) {
        return Ok(super::field_error(
            "subscriptions",
            err_codes::FIELD_INVALID,
        ));
    }
    match outposts::claim(&ctx.db, &who, &body)
        .await
        .map_err(Error::DB)?
    {
        Some(action) => format::json(action),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/outpost/actions/finish",
    tag = "outposts",
    operation_id = "outpost_actions_finish",
    summary = "Give back how a read ended",
    description = "Called by the outpost that took the read. Repeating the call changes nothing.",
    request_body = OutpostResult,
    responses(
        (status = 204, description = "Kept"),
        (status = 400, description = "Invalid `code`, `rows` or `things`", body = ErrorDetail),
        (status = 401, description = "Unknown, revoked or expired certificate (`outpost-unauthorized`)", body = ErrorDetail),
        (status = 404, description = "Not taken by this outpost (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(())
)]
async fn finish(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<OutpostResult>,
) -> Result<Response> {
    let who = principal(&ctx, &headers).await?;
    let id = parse_id(&body.id)?;
    if body.code.as_deref().is_some_and(|c| !code_is_valid(c)) {
        return Ok(super::field_error("code", err_codes::FIELD_INVALID));
    }
    if body.rows.len() > ROWS_MAX || body.rows.iter().any(|r| !r.is_object() || holds_nul(r)) {
        return Ok(super::field_error("rows", err_codes::FIELD_INVALID));
    }
    if !things_are_valid(&body.things) {
        return Ok(super::field_error("things", err_codes::FIELD_INVALID));
    }
    outposts::finish(&ctx.db, &who, id, &body)
        .await
        .map_err(outpost_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[utoipa::path(
    post,
    path = "/api/v1/outpost/series",
    tag = "outposts",
    operation_id = "outpost_series_write",
    summary = "Give one finished step of a subscription",
    description = "Called by the outpost that follows the stream. What the detection rules found goes to the Table of the findings, and the rows go to the Table a person chose for this subscription, then to the metrics, where an identifier stands for each entity. A step already kept changes nothing.",
    request_body = OutpostSeries,
    responses(
        (status = 204, description = "Kept"),
        (status = 400, description = "Invalid `at`, `rows`, `findings` or `unseen`", body = ErrorDetail),
        (status = 401, description = "Unknown, revoked or expired certificate (`outpost-unauthorized`)", body = ErrorDetail),
        (status = 404, description = "A subscription this outpost does not announce (`outpost-not-found`)", body = ErrorDetail),
        (status = 409, description = "No Table chosen yet (`outpost-series-no-table`), or the Table refuses the rows (`dataset-schema-mismatch`, `dataset-quota`…)", body = ErrorDetail)
    ),
    security(())
)]
async fn series(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<OutpostSeries>,
) -> Result<Response> {
    let who = principal(&ctx, &headers).await?;
    match outpost_series::keep(&ctx, &who, &body).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => series_error(e),
    }
}

fn bind_error(e: BindError) -> Result<Response> {
    match e {
        BindError::Unknown => Err(not_found()),
        BindError::Invalid(field) => Ok(super::field_error(&field, err_codes::FIELD_INVALID)),
        BindError::Table(e) => super::datasets::dataset_error(e),
        BindError::TooMany => Err(super::coded_error(
            StatusCode::CONFLICT,
            err_codes::OUTPOST_SERIES_LIMIT,
            "The subscriptions with a Table add up to more series than an org follows",
            Some(serde_json::json!({ "max": SERIES_MAX })),
        )),
        BindError::Closed(name) => Err(super::coded_error(
            StatusCode::CONFLICT,
            err_codes::OUTPOST_DETECTIONS_CLOSED,
            "The policy of the outpost lets no rule run on this subscription",
            Some(serde_json::json!({ "name": name })),
        )),
    }
}

fn series_error(e: SeriesError) -> Result<Response> {
    match e {
        SeriesError::Unknown => Err(not_found()),
        SeriesError::Invalid(field) => Ok(super::field_error(field, err_codes::FIELD_INVALID)),
        SeriesError::NoTable => Err(super::coded_error(
            StatusCode::CONFLICT,
            err_codes::OUTPOST_SERIES_NO_TABLE,
            "Nobody chose a Table for this subscription yet",
            None,
        )),
        SeriesError::Busy => Err(super::coded_error(
            StatusCode::SERVICE_UNAVAILABLE,
            err_codes::DETECTION_RULES_BUSY,
            "The detection rules of the org are busy; try again in a moment.",
            None,
        )),
        SeriesError::Table(e) => super::datasets::dataset_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/outpost/series/start",
    tag = "outposts",
    operation_id = "outpost_series_start",
    summary = "Say where a subscription starts again",
    description = "Called by the outpost that follows a stream which keeps no position for it. Answers the start of the first step not kept. A subscription followed for the first time takes `first` as its position.",
    request_body = OutpostSeriesStart,
    responses(
        (status = 200, description = "The position", body = OutpostSeriesKept),
        (status = 400, description = "Invalid `first`", body = ErrorDetail),
        (status = 401, description = "Unknown, revoked or expired certificate (`outpost-unauthorized`)", body = ErrorDetail),
        (status = 404, description = "A subscription this outpost does not announce (`outpost-not-found`)", body = ErrorDetail)
    ),
    security(())
)]
async fn series_start(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<OutpostSeriesStart>,
) -> Result<Response> {
    let who = principal(&ctx, &headers).await?;
    match outpost_series::start(&ctx.db, &who, &body).await {
        Ok(kept_until) => format::json(OutpostSeriesKept { kept_until }),
        Err(e) => series_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/outpost/rules",
    tag = "outposts",
    operation_id = "outpost_rules_read",
    summary = "Read the detection rules of a subscription",
    description = "Called by the outpost that follows a stream its policy opens to the rules. Answers those of the org that are on, whole, with what the stream carries: the outpost runs them at the client.",
    request_body = OutpostRulesAsk,
    responses(
        (status = 200, body = OutpostRules),
        (status = 204, description = "The same as `digest`"),
        (status = 401, description = "Unknown, revoked or expired certificate (`outpost-unauthorized`)", body = ErrorDetail),
        (status = 404, description = "A subscription this outpost does not announce (`outpost-not-found`)", body = ErrorDetail),
        (status = 503, description = "The rules of the org are busy (`detection-rules-busy`)", body = ErrorDetail)
    ),
    security(())
)]
async fn rules(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    Json(body): Json<OutpostRulesAsk>,
) -> Result<Response> {
    let who = principal(&ctx, &headers).await?;
    match outpost_series::rules(&ctx.db, &who, &body).await {
        Ok(Some(rules)) => format::json(rules),
        Ok(None) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => series_error(e),
    }
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(
            list,
            detail,
            create,
            update,
            remove,
            create_code,
            ask,
            list_actions,
            list_case_actions,
            propose,
            get_action,
            enrol,
            renew,
            claim,
            finish,
            series,
            series_start,
            rules
        ),
        components(schemas(
            OutpostView,
            OutpostCreate,
            OutpostUpdate,
            OutpostCode,
            OutpostActionCreate,
            OutpostActionView,
            OutpostActionState,
            OutpostEnrol,
            OutpostRenew,
            OutpostCertificate,
            OutpostClaim,
            OutpostRead,
            OutpostAction,
            OutpostResult,
            OutpostThing,
            OutpostOutcome,
            OutpostSubscription,
            OutpostSubscriptionView,
            OutpostRulesAsk,
            OutpostRules,
            OutpostSeries,
            OutpostSeriesRow
        ))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}
