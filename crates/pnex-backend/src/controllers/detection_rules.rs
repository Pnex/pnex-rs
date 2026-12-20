//! Detection rules (detection-rules.md D1460): the org's own, saved in versions, and a
//! try on one event. Org from the principal (R1), permissions applied by `OrgContext` (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json};
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::detection::{
    CreateDetectionRule, DetectionLevel, DetectionRule, DetectionRuleVersion, DetectionTest,
    DetectionTestResult, UpdateDetectionRule,
};
use pnex_core::err_codes;
use pnex_core::ontology::schema::Performer;
use pnex_core::provenance::Provenance;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, LabeledPageQuery, PageParams};
use crate::services::detection_rules::{self, DetectionError, Filter};
use crate::services::mcp::FromMcp;

/// What a list keeps, beside the labels and the search.
#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct RuleFilter {
    /// Only this severity.
    level: Option<DetectionLevel>,
    /// Only the rules that are on, or off.
    enabled: Option<bool>,
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/detection-rules")
        .add("", get(list).post(create))
        .add("/{rule}", get(one).patch(update).delete(remove))
        .add("/test", post(test))
        .add("/{rule}/versions", get(versions))
        .add("/{rule}/versions/{version_number}", get(version))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list, create, one, update, remove, test, versions, version))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn not_found() -> Error {
    super::coded_error(
        StatusCode::NOT_FOUND,
        err_codes::DETECTION_RULE_NOT_FOUND,
        "Detection rule not found.",
        None,
    )
}

fn rule_error(e: DetectionError) -> Result<Response> {
    Err(match e {
        DetectionError::Invalid(v) => {
            return Ok(super::violations_error(
                err_codes::DETECTION_RULE_INVALID,
                v,
            ))
        }
        DetectionError::NotFound => not_found(),
        DetectionError::KeyTaken => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::DETECTION_RULE_KEY_TAKEN,
            "A detection rule of the org already has this key.",
            None,
        ),
        DetectionError::VersionConflict { expected, current } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::DETECTION_RULE_VERSION_CONFLICT,
            "The detection rule changed since it was read; reload it.",
            Some(serde_json::json!({
                "expected": expected.to_string(),
                "current": current.to_string(),
            })),
        ),
        DetectionError::TooMany => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::DETECTION_RULE_LIMIT,
            "The org has as many detection rules as it may; delete some or turn some off first.",
            None,
        ),
        DetectionError::Busy => super::coded_error(
            StatusCode::SERVICE_UNAVAILABLE,
            err_codes::DETECTION_RULES_BUSY,
            "The detection rules of the org are busy; try again in a moment.",
            None,
        ),
        DetectionError::Db(e) => {
            tracing::error!(error = %e, "detection rule database error");
            Error::InternalServerError
        }
    })
}

fn rule_id(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| not_found())
}

/// `GET /api/v1/detection-rules`
#[utoipa::path(
    get,
    path = "/api/v1/detection-rules",
    tag = "detection-rules",
    operation_id = "detection_rules_list",
    summary = "List the detection rules",
    description = "The detection rules of the org by title, each with its YAML document, its severity, its author and the events it reads (detection-rules.md D1460). Requires `detections:read`. Paginated (`limit`/`offset`), filtered by `search` (title, key or source), `level`, `enabled` and `label`.",
    params(LabeledPageQuery, RuleFilter),
    responses(
        (status = 200, body = pnex_core::Paginated<DetectionRule>),
        (status = 400, description = "Invalid `label` filter", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<LabeledPageQuery>,
    Query(f): Query<RuleFilter>,
) -> Result<Response> {
    let page = q.page();
    let mut filters = q.filters();
    filters.extend(f.level.map(|l| ("level".into(), l.as_str().into())));
    filters.extend(f.enabled.map(|e| ("enabled".into(), e.to_string())));
    let search = q.search.clone().unwrap_or_default();
    // The search reads more than the name: it runs below.
    let labels = LabeledPageQuery { search: None, ..q };
    let kind = pnex_core::resources::KIND_DETECTION_RULE;
    let only = match labels.uuids(&ctx.db, org.org.id, kind).await {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    let filter = Filter {
        search,
        level: f.level,
        enabled: f.enabled,
        only,
    };
    match detection_rules::list(&ctx.db, org.org.id, &filter, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            "/api/v1/detection-rules",
            &filters,
            page,
            count,
            rows,
        )),
        Err(e) => rule_error(e),
    }
}

/// An AI client is none, through the MCP or with its token on these routes.
fn is_person(org: &OrgContext, mcp: bool) -> bool {
    !mcp && org.performer != Some(Performer::Agent)
}

/// `POST /api/v1/detection-rules`
#[utoipa::path(
    post,
    path = "/api/v1/detection-rules",
    tag = "detection-rules",
    operation_id = "detection_rules_create",
    summary = "Create a detection rule",
    description = "Saves version 1 of a rule from its YAML manifest (`apiVersion: pnex.io/v1`, `kind: DetectionRule`, `metadata.name`, `spec` with `enabled`, `values` and `rule`), or from a Sigma rule alone, then kept word for word and not enabled. `spec.values` gives each `%name%` of a template its values; a rule cannot be enabled without them. Requires `detections:write`. A document sent by an AI client stays a draft: only a person turns a rule on.",
    request_body = CreateDetectionRule,
    responses(
        (status = 201, body = DetectionRule),
        (status = 400, description = "`detection-rule-invalid` (`errors.violations`: `path`, `token`, `message`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`detection-rule-key-taken` · `detection-rule-limit`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`detection-rules-busy`: the rules of the org take their processor", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    mcp: Option<Extension<FromMcp>>,
    Json(input): Json<CreateDetectionRule>,
) -> Result<Response> {
    let by = Provenance::manual(org.auth.user.id);
    let person = is_person(&org, mcp.is_some());
    match detection_rules::create(&ctx.db, org.org.id, &by, &input.document, person).await {
        Ok(c) => Ok((StatusCode::CREATED, Json(c)).into_response()),
        Err(e) => rule_error(e),
    }
}

/// `GET /api/v1/detection-rules/{rule}`
#[utoipa::path(
    get,
    path = "/api/v1/detection-rules/{rule}",
    tag = "detection-rules",
    operation_id = "detection_rules_get",
    summary = "Get a detection rule",
    description = "One rule with the document of its current version. Requires `detections:read`.",
    params(("rule" = String, Path, description = "Rule id (UUID) or key")),
    responses(
        (status = 200, body = DetectionRule),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`detection-rule-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    match detection_rules::get(&ctx.db, org.org.id, &id).await {
        Ok(c) => format::json(c),
        Err(e) => rule_error(e),
    }
}

/// `PATCH /api/v1/detection-rules/{rule}`
#[utoipa::path(
    patch,
    path = "/api/v1/detection-rules/{rule}",
    tag = "detection-rules",
    operation_id = "detection_rules_update",
    summary = "Save a new version of a detection rule",
    description = "Adds a version, on the one that was read (`expected_version_number`). `metadata.name`, the `key` of the rule, cannot change. Requires `detections:write`. A document sent by an AI client stays a draft: only a person turns a rule on. Nor does it change a rule that is on.",
    params(("rule" = String, Path, format = "uuid", description = "Rule id (UUID)")),
    request_body = UpdateDetectionRule,
    responses(
        (status = 200, body = DetectionRule),
        (status = 400, description = "`detection-rule-invalid` (`errors.violations`: `path`, `token`, `message`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`detection-rule-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`detection-rule-version-conflict` (args `expected`, `current`) · `detection-rule-limit`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`detection-rules-busy`: the rules of the org take their processor", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    mcp: Option<Extension<FromMcp>>,
    Json(input): Json<UpdateDetectionRule>,
) -> Result<Response> {
    let id = rule_id(&id)?;
    let by = Provenance::manual(org.auth.user.id);
    let person = is_person(&org, mcp.is_some());
    let (expected, text) = (input.expected_version_number, &input.document);
    match detection_rules::update(&ctx.db, org.org.id, &by, id, expected, text, person).await {
        Ok(c) => format::json(c),
        Err(e) => rule_error(e),
    }
}

/// `DELETE /api/v1/detection-rules/{rule}`
#[utoipa::path(
    delete,
    path = "/api/v1/detection-rules/{rule}",
    tag = "detection-rules",
    operation_id = "detection_rules_delete",
    summary = "Delete a detection rule",
    description = "Removes a rule and its versions. Requires `detections:delete`.",
    params(("rule" = String, Path, format = "uuid", description = "Rule id (UUID)")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`detection-rule-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    match detection_rules::delete(&ctx.db, org.org.id, rule_id(&id)?).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => rule_error(e),
    }
}

/// `GET /api/v1/detection-rules/{rule}/versions`
#[utoipa::path(
    get,
    path = "/api/v1/detection-rules/{rule}/versions",
    tag = "detection-rules",
    operation_id = "detection_rules_versions",
    summary = "List the versions of a detection rule",
    description = "Every version the org saved, the latest first. Requires `detections:read`. Paginated (`limit`/`offset`).",
    params(("rule" = String, Path, format = "uuid", description = "Rule id (UUID)"), pagination::PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<DetectionRuleVersion>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`detection-rule-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<LabeledPageQuery>,
) -> Result<Response> {
    let id = rule_id(&id)?;
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    match detection_rules::versions(&ctx.db, org.org.id, id, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            &format!("/api/v1/detection-rules/{id}/versions"),
            &[],
            page,
            count,
            rows,
        )),
        Err(e) => rule_error(e),
    }
}

/// `GET /api/v1/detection-rules/{rule}/versions/{version_number}`
#[utoipa::path(
    get,
    path = "/api/v1/detection-rules/{rule}/versions/{version_number}",
    tag = "detection-rules",
    operation_id = "detection_rules_version_get",
    summary = "Get one version of a detection rule",
    description = "The document of one version, as it was written. Requires `detections:read`.",
    params(
        ("rule" = String, Path, format = "uuid", description = "Rule id (UUID)"),
        ("version_number" = i32, Path, description = "Version number")
    ),
    responses(
        (status = 200, body = DetectionRuleVersion),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`detection-rule-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn version(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, number)): Path<(String, i32)>,
) -> Result<Response> {
    match detection_rules::version(&ctx.db, org.org.id, rule_id(&id)?, number).await {
        Ok(v) => format::json(v),
        Err(e) => rule_error(e),
    }
}

/// `POST /api/v1/detection-rules/test`
#[utoipa::path(
    post,
    path = "/api/v1/detection-rules/test",
    tag = "detection-rules",
    operation_id = "detection_rules_test",
    summary = "Try a detection rule on one event",
    description = "Reads a document, a manifest or a Sigma rule alone, and runs it on one event. Answers whether it matches, the values that made it match, and the fields the rule reads that the event does not carry. Neither the document nor the event is kept. Requires `detections:write`.",
    request_body = DetectionTest,
    responses(
        (status = 200, body = DetectionTestResult),
        (status = 400, description = "`detection-rule-invalid` (`errors.violations`: `path`, `token`, `message`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`detection-rules-busy`: the rules of the org take their processor", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn test(org: OrgContext, Json(input): Json<DetectionTest>) -> Result<Response> {
    match detection_rules::test(org.org.id, input.document, input.event).await {
        Ok(found) => format::json(found),
        Err(e) => rule_error(e),
    }
}
