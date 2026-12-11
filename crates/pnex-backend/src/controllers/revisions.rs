//! Revisions of the org (proposals.md D1136): AI texts next to the texts people kept,
//! with their word diff. The org comes from the principal (R1); `ontology:read` is
//! applied by `OrgContext` (R2), and a property the caller may not read hides its pair.

use axum::extract::{Query, State};
use axum::routing::get;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::revisions::{DiffKind, DiffOp, Revision};
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, PageParams};
use crate::services::revisions::{self, Filter};

pub fn routes() -> Routes {
    Routes::new().prefix("/api/v1").add("/revisions", get(list))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(list), components(schemas(Revision, DiffOp, DiffKind)))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct RevisionQuery {
    /// Only the texts written by a version of this skill.
    #[param(value_type = Option<String>, format = "uuid")]
    instruction_id: Option<String>,
    /// Only the final texts of this member.
    #[param(value_type = Option<i64>)]
    author_id: Option<String>,
    /// Only the final texts written since this instant (RFC 3339).
    #[param(value_type = Option<String>, format = "date-time")]
    since: Option<String>,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

/// `GET /api/v1/revisions`
#[utoipa::path(
    get,
    path = "/api/v1/revisions",
    tag = "proposals",
    operation_id = "revisions_list",
    summary = "List the revisions of the org",
    description = "Each pair a pack declares (`final_of`) whose two texts are set, and each object proposal accepted with a corrected text: the AI text, the final text, their word diff, the member who wrote the final text and the skill version that wrote the AI text. Most recent first. A pair whose property the caller may not read is left out. Requires `ontology:read`. Paginated (`limit`/`offset`).",
    params(RevisionQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<Revision>),
        (status = 400, description = "`field-invalid` (`instruction_id`, `author_id`, `since`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<RevisionQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let invalid = |f: &str| Ok(super::field_error(f, pnex_core::err_codes::FIELD_INVALID));
    let mut f = Filter::default();
    let mut filters = Vec::new();
    if let Some(v) = q.instruction_id.as_deref().filter(|v| !v.is_empty()) {
        let Ok(id) = Uuid::parse_str(v) else {
            return invalid("instruction_id");
        };
        f.instruction_id = Some(id);
        filters.push(("instruction_id".to_string(), v.to_string()));
    }
    if let Some(v) = q.author_id.as_deref().filter(|v| !v.is_empty()) {
        let Ok(id) = v.parse() else {
            return invalid("author_id");
        };
        f.author_id = Some(id);
        filters.push(("author_id".to_string(), v.to_string()));
    }
    if let Some(v) = q.since.as_deref().filter(|v| !v.is_empty()) {
        let Ok(at) = chrono::DateTime::parse_from_rfc3339(v) else {
            return invalid("since");
        };
        f.since = Some(at.to_utc());
        filters.push(("since".to_string(), v.to_string()));
    }
    let hide = match super::ontology::redaction(&ctx, &org).await {
        Ok(h) => h,
        Err(e) => return super::ontology::onto_error(e),
    };
    let (rows, count) = revisions::list(
        &ctx.db,
        org.org.id,
        &hide,
        &f,
        page.limit as u64,
        page.offset as u64,
    )
    .await
    .map_err(Error::DB)?;
    format::json(pagination::envelope(
        "/api/v1/revisions",
        &filters,
        page,
        count,
        rows,
    ))
}
