//! Skills of hosted agents (agents.md D711, D396). The org
//! comes from the principal (R1), permissions are applied by `OrgContext` (R2):
//! `instructions:read` to read, `instructions:write` (member, D1143) to write a draft, activate or reject a version,
//! `agents:delete` to remove. Every text lands as a draft; only a person activates one.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::ai_instructions::{
    Instruction, InstructionActivate, InstructionCreate, InstructionDetail, InstructionKind,
    InstructionReject, InstructionTest, InstructionTestResult, InstructionUpdate, InstructionUses,
    InstructionVersion,
};
use pnex_core::err_codes;
use pnex_core::text_diff::TextDiff;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, PageParams};
use crate::services::ai_instructions::{self, InstructionError};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/instructions", get(list).post(create))
        .add("/instructions/{id}", get(one).patch(update).delete(remove))
        .add("/instructions/{id}/versions", get(versions))
        .add("/instructions/{id}/versions/{number}", get(version))
        .add("/instructions/{id}/diff", get(diff))
        .add("/instructions/{id}/stats", get(stats))
        .add("/instructions/{id}/uses", get(uses))
        .add("/instructions/{id}/test", post(test))
        .add("/instructions/{id}/activate", post(activate))
        .add("/instructions/{id}/versions/{number}/reject", post(reject))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(
            list, create, one, update, remove, versions, version, diff, activate, reject, stats,
            uses, test
        ),
        components(schemas(
            Instruction,
            InstructionCreate,
            InstructionUpdate,
            InstructionVersion,
            InstructionActivate,
            InstructionReject,
            InstructionUses,
            InstructionTest,
            InstructionTestResult,
            pnex_core::ai_instructions::SkillPin,
            pnex_core::ai_instructions::PromptPin,
            pnex_core::revisions::InstructionVersionStats,
            pnex_core::revisions::SkillStats
        ))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

pub(crate) fn skill_error(e: InstructionError) -> Result<Response> {
    Err(match e {
        InstructionError::Invalid { field, token } => {
            return Ok(super::field_error(&field, &token))
        }
        InstructionError::NotFound => super::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::INSTRUCTION_NOT_FOUND,
            "Skill not found.",
            None,
        ),
        InstructionError::VersionNotFound => super::coded_error(
            StatusCode::NOT_FOUND,
            err_codes::INSTRUCTION_VERSION_NOT_FOUND,
            "The skill has no version with this number.",
            None,
        ),
        InstructionError::NameTaken => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::INSTRUCTION_NAME_TAKEN,
            "A skill of the org already has this name.",
            None,
        ),
        InstructionError::VersionConflict { current } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::INSTRUCTION_VERSION_CONFLICT,
            "The skill changed since it was read; reload it.",
            Some(serde_json::json!({ "current": current.to_string() })),
        ),
        InstructionError::Secret => super::coded_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::INSTRUCTION_SECRET,
            "The text holds what looks like a credential; a skill never carries a secret.",
            None,
        ),
        InstructionError::NeedsReview => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::VERSION_NEEDS_REVIEW,
            "an AI text is activated once a person approved it",
            None,
        ),
        InstructionError::Rejected => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::INSTRUCTION_VERSION_REJECTED,
            "A rejected version never activates; write a new draft.",
            None,
        ),
        InstructionError::Stale { active } => super::coded_error(
            StatusCode::CONFLICT,
            err_codes::INSTRUCTION_VERSION_STALE,
            "The active version changed since this draft was proposed.",
            Some(serde_json::json!({
                "active": active.map_or_else(String::new, |n| n.to_string())
            })),
        ),
        InstructionError::EvidenceShort {
            rule,
            revisions,
            authors,
            min_revisions,
            min_authors,
        } => super::coded_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            err_codes::INSTRUCTION_EVIDENCE_SHORT,
            "A rule cites fewer revisions or authors than the skill asks.",
            Some(serde_json::json!({
                "rule": rule.to_string(), "revisions": revisions.to_string(),
                "authors": authors.to_string(), "min_revisions": min_revisions.to_string(),
                "min_authors": min_authors.to_string(),
            })),
        ),
        InstructionError::Proposal(e) => return super::ontology::onto_error(e),
        InstructionError::Db(e) => {
            tracing::error!(error = %e, "agent skill database error");
            Error::InternalServerError
        }
    })
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct PageQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct KindQuery {
    /// Only the prompts or only the skills.
    kind: Option<pnex_core::ai_instructions::InstructionKind>,
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct DiffQuery {
    /// Number of the older text.
    from: i32,
    /// Number of the newer text.
    to: i32,
}

/// `GET /api/v1/instructions`
#[utoipa::path(
    get,
    path = "/api/v1/instructions",
    tag = "instructions",
    operation_id = "instructions_list",
    summary = "List the AI instructions of the org",
    description = "Each prompt or skill with the number of its newest text and of its active one. Requires `instructions:read`. Paginated (`limit`/`offset`), filtered by `kind` and `label` (D218).",
    params(pagination::LabeledPageQuery, KindQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<Instruction>),
        (status = 400, description = "Invalid `label` filter", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<pagination::LabeledPageQuery>,
    Query(k): Query<KindQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let only = match q
        .uuids(&ctx.db, org.org.id, pnex_core::resources::KIND_INSTRUCTION)
        .await
    {
        Ok(only) => only,
        Err(resp) => return Ok(resp),
    };
    let (count, rows) =
        ai_instructions::list(&ctx.db, org.org.id, k.kind, only, page.limit, page.offset)
            .await
            .map_err(Error::DB)?;
    let mut filters = q.filters();
    if let Some(kind) = k.kind {
        filters.push(("kind".into(), kind.as_str().into()));
    }
    format::json(pagination::envelope(
        "/api/v1/instructions",
        &filters,
        page,
        count,
        rows,
    ))
}

/// `POST /api/v1/instructions`
#[utoipa::path(
    post,
    path = "/api/v1/instructions",
    tag = "instructions",
    operation_id = "instructions_create",
    summary = "Create a skill",
    description = "Creates a skill whose text is its first draft; no agent can use it before a person activates a version. A text shaped like a credential is refused. Requires `instructions:write`.",
    request_body = InstructionCreate,
    responses(
        (status = 201, body = Instruction),
        (status = 400, description = "`field-invalid` (`errors.fields`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`instruction-name-taken`", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`instruction-secret`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(body): Json<InstructionCreate>,
) -> Result<Response> {
    match ai_instructions::create(&ctx.db, org.org.id, org.auth.user.id, &body).await {
        Ok(s) => Ok((StatusCode::CREATED, Json(s)).into_response()),
        Err(e) => skill_error(e),
    }
}

/// `GET /api/v1/instructions/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/instructions/{id}",
    tag = "instructions",
    operation_id = "instructions_get",
    summary = "Get a skill",
    description = "With its newest text and parameters. Requires `instructions:read`.",
    params(("id" = String, Path, format = "uuid", description = "Skill id (UUID)")),
    responses(
        (status = 200, body = InstructionDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match ai_instructions::get(&ctx.db, org.org.id, id).await {
        Ok(instruction) => {
            let n = instruction.latest_number;
            match ai_instructions::version(&ctx.db, org.org.id, id, n).await {
                Ok(v) => format::json(InstructionDetail {
                    instruction,
                    body: v.body,
                    params: v.params,
                }),
                Err(e) => skill_error(e),
            }
        }
        Err(e) => skill_error(e),
    }
}

/// `PATCH /api/v1/instructions/{id}`
#[utoipa::path(
    patch,
    path = "/api/v1/instructions/{id}",
    tag = "instructions",
    operation_id = "instructions_update",
    summary = "Change a skill, a new text being a new draft",
    description = "On the version that was read (`expected_version`). A new `body` becomes the next draft; the active version stays until a person activates another. Requires `instructions:write`.",
    params(("id" = String, Path, format = "uuid", description = "Skill id (UUID)")),
    request_body = InstructionUpdate,
    responses(
        (status = 200, body = Instruction),
        (status = 400, description = "`field-invalid` (`errors.fields`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`instruction-version-conflict` (args `current`)", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`instruction-secret`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Json(body): Json<InstructionUpdate>,
) -> Result<Response> {
    match ai_instructions::update(&ctx.db, org.org.id, org.auth.user.id, id, &body).await {
        Ok(s) => format::json(s),
        Err(e) => skill_error(e),
    }
}

/// `DELETE /api/v1/instructions/{id}`
#[utoipa::path(
    delete,
    path = "/api/v1/instructions/{id}",
    tag = "instructions",
    operation_id = "instructions_delete",
    summary = "Delete a skill",
    description = "Removes the skill and all its versions. An agent that still pins it can no longer start a run until its record drops it. Requires `agents:delete` (Admin).",
    params(("id" = String, Path, format = "uuid", description = "Skill id (UUID)")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    match ai_instructions::delete(&ctx.db, org.org.id, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => skill_error(e),
    }
}

/// `GET /api/v1/instructions/{id}/versions`
#[utoipa::path(
    get,
    path = "/api/v1/instructions/{id}/versions",
    tag = "instructions",
    operation_id = "instructions_versions_list",
    summary = "List the texts of a skill",
    description = "Newest first, each with its text and whether it was ever activated. Requires `instructions:read`. Paginated (`limit`/`offset`).",
    params(("id" = String, Path, format = "uuid", description = "Skill id (UUID)"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<InstructionVersion>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    match ai_instructions::versions(&ctx.db, org.org.id, id, page.limit, page.offset).await {
        Ok((count, rows)) => format::json(pagination::envelope(
            &format!("/api/v1/instructions/{id}/versions"),
            &[],
            page,
            count,
            rows,
        )),
        Err(e) => skill_error(e),
    }
}

/// `GET /api/v1/instructions/{id}/versions/{number}`
#[utoipa::path(
    get,
    path = "/api/v1/instructions/{id}/versions/{number}",
    tag = "instructions",
    operation_id = "instructions_versions_get",
    summary = "Get one text of a skill",
    description = "Requires `instructions:read`.",
    params(
        ("id" = String, Path, format = "uuid", description = "Skill id (UUID)"),
        ("number" = i32, Path, description = "Version number")
    ),
    responses(
        (status = 200, body = InstructionVersion),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`, `instruction-version-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn version(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, number)): Path<(Uuid, i32)>,
) -> Result<Response> {
    match ai_instructions::version(&ctx.db, org.org.id, id, number).await {
        Ok(v) => format::json(v),
        Err(e) => skill_error(e),
    }
}

/// `GET /api/v1/instructions/{id}/diff`
#[utoipa::path(
    get,
    path = "/api/v1/instructions/{id}/diff",
    tag = "instructions",
    operation_id = "instructions_diff",
    summary = "Compare two texts of a skill",
    description = "Paragraph by paragraph, from `from` to `to`: what a person reads before activating a version. Requires `instructions:read`.",
    params(("id" = String, Path, format = "uuid", description = "Skill id (UUID)"), DiffQuery),
    responses(
        (status = 200, body = TextDiff),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`, `instruction-version-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn diff(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Query(q): Query<DiffQuery>,
) -> Result<Response> {
    match ai_instructions::diff(&ctx.db, org.org.id, id, q.from, q.to).await {
        Ok(d) => format::json(d),
        Err(e) => skill_error(e),
    }
}

/// `POST /api/v1/instructions/{id}/activate`
#[utoipa::path(
    post,
    path = "/api/v1/instructions/{id}/activate",
    tag = "instructions",
    operation_id = "instructions_activate",
    summary = "Activate a version of a skill",
    description = "A person's decision, after reading its diff: from then on agents may pin this version. Never automatic, whoever wrote the text. On the version of the skill that was read (`expected_version`); a text shaped like a credential is refused. Requires `instructions:write`.",
    params(("id" = String, Path, format = "uuid", description = "Skill id (UUID)")),
    request_body = InstructionActivate,
    responses(
        (status = 200, body = Instruction),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`, `instruction-version-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`instruction-version-conflict` (args `current`); `version-needs-review`: an AI text not yet approved", body = crate::openapi::ErrorDetail),
        (status = 422, description = "`instruction-secret`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn activate(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Json(body): Json<InstructionActivate>,
) -> Result<Response> {
    match ai_instructions::activate(&ctx.db, org.org.id, org.auth.user.id, id, &body).await {
        Ok(s) => format::json(s),
        Err(e) => skill_error(e),
    }
}

/// `POST /api/v1/instructions/{id}/versions/{number}/reject`
#[utoipa::path(
    post,
    path = "/api/v1/instructions/{id}/versions/{number}/reject",
    tag = "instructions",
    operation_id = "instructions_versions_reject",
    summary = "Reject a draft of a skill",
    description = "A person's decision, with a reason: the draft never activates, and the agent that learns from revisions reads the reason so it does not propose the same rule again (proposals.md D1139). An open proposal of this draft is rejected with it. An activated version cannot be rejected. Requires `instructions:write`.",
    params(
        ("id" = String, Path, format = "uuid", description = "Skill id (UUID)"),
        ("number" = i32, Path, description = "Version number")
    ),
    request_body = InstructionReject,
    responses(
        (status = 200, body = InstructionVersion),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`, `instruction-version-not-found`", body = crate::openapi::ErrorDetail),
        (status = 400, description = "`field-invalid`: `reason` missing or longer than 500 characters, `number` already activated", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn reject(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, number)): Path<(Uuid, i32)>,
    Json(body): Json<InstructionReject>,
) -> Result<Response> {
    match ai_instructions::reject(
        &ctx.db,
        org.org.id,
        org.auth.user.id,
        id,
        number,
        &body.reason,
    )
    .await
    {
        Ok(v) => format::json(v),
        Err(e) => skill_error(e),
    }
}

/// `GET /api/v1/instructions/{id}/stats`
#[utoipa::path(
    get,
    path = "/api/v1/instructions/{id}/stats",
    tag = "instructions",
    operation_id = "instructions_stats",
    summary = "Retouche rate of each version of a skill",
    description = "For each version: the AI texts it wrote that a declared pair holds, how many got a final text, how many a person changed, the rate and the mean word distance (agents.md D1142). Requires `instructions:read`.",
    params(("id" = String, Path, format = "uuid", description = "Skill id (UUID)")),
    responses(
        (status = 200, body = pnex_core::revisions::SkillStats),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn stats(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    if let Err(e) = ai_instructions::get(&ctx.db, org.org.id, id).await {
        return skill_error(e);
    }
    let versions = crate::services::revisions::skill_stats(&ctx.db, org.org.id, id)
        .await
        .map_err(Error::DB)?;
    format::json(pnex_core::revisions::SkillStats { versions })
}

/// `GET /api/v1/instructions/{id}/uses`
#[utoipa::path(
    get,
    path = "/api/v1/instructions/{id}/uses",
    tag = "instructions",
    operation_id = "instructions_uses",
    summary = "List the flows and agents that use an instruction",
    description = "Flows with an AI text node that names it, in their newest or deployed version, and agents whose record pins it. The flows need `flows:read` and the agents `agents:read`; a list the caller may not read is empty. Requires `instructions:read`.",
    params(("id" = String, Path, format = "uuid", description = "Instruction id (UUID)")),
    responses(
        (status = 200, body = InstructionUses),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn uses(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let of = match ai_instructions::get(&ctx.db, org.org.id, id).await {
        Ok(of) => of,
        Err(e) => return skill_error(e),
    };
    let mut uses = ai_instructions::uses(&ctx.db, org.org.id, &of)
        .await
        .map_err(Error::DB)?;
    if !org.can("flows:read") {
        uses.flows.clear();
    }
    if !org.can("agents:read") {
        uses.agents.clear();
    }
    format::json(uses)
}

/// `POST /api/v1/instructions/{id}/test`
#[utoipa::path(
    post,
    path = "/api/v1/instructions/{id}/test",
    tag = "instructions",
    operation_id = "instructions_test",
    summary = "Try one version of an instruction",
    description = "Sends one call to the default LLM of the org with version `number`, draft or active, and returns its text: what a person reads before activating. A prompt takes its `params`; a skill is tried on a `task`. Nothing is stored or activated. Counts in the daily AI quota of the org. Requires `instructions:write`.",
    params(("id" = String, Path, format = "uuid", description = "Instruction id (UUID)")),
    request_body = InstructionTest,
    responses(
        (status = 200, body = InstructionTestResult),
        (status = 400, description = "`field-invalid` on `task` (`required`, `max_length:<n>`, `not_allowed`); `instruction-param-missing`, `instruction-param-invalid` (args `name`); `ai-not-configured`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`instruction-not-found`, `instruction-version-not-found`", body = crate::openapi::ErrorDetail),
        (status = 429, description = "`ai-quota-reached` (args `max`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn test(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<Uuid>,
    Json(body): Json<InstructionTest>,
) -> Result<Response> {
    use crate::services::flow_ai::{self, FlowAiError};
    use pnex_core::vision_ai::{LlmTextRequest, LLM_PROMPT_MAX};

    let org_id = org.org.id;
    let of = match ai_instructions::get(&ctx.db, org_id, id).await {
        Ok(of) => of,
        Err(e) => return skill_error(e),
    };
    let v = match ai_instructions::version(&ctx.db, org_id, id, body.number).await {
        Ok(v) => v,
        Err(e) => return skill_error(e),
    };
    let task = body.task.trim();
    match of.kind {
        InstructionKind::Prompt if !task.is_empty() => {
            return Ok(super::field_error("task", "not_allowed"))
        }
        InstructionKind::Skill if task.is_empty() => {
            return Ok(super::field_error("task", "required"))
        }
        InstructionKind::Skill if task.chars().count() > LLM_PROMPT_MAX => {
            return Ok(super::field_error(
                "task",
                &format!("max_length:{LLM_PROMPT_MAX}"),
            ))
        }
        _ => {}
    }
    let played = Some(ai_instructions::ActiveInstruction {
        id,
        name: of.name,
        number: v.number,
        body: v.body,
        params: v.params,
    });
    let (skill, org_prompt) = match of.kind {
        InstructionKind::Skill => (played, None),
        InstructionKind::Prompt => (None, played),
    };
    let req = LlmTextRequest {
        org_id,
        prompt: task.to_string(),
        prompt_ref: String::new(),
        params: body.params,
        skill: String::new(),
        data: serde_json::Value::String(body.data),
        language: String::new(),
        max_chars: 4000,
        provider_id: None,
        // shortcut: counted under flow 0, like the replay (D1141), until it gets its own
        // usage source.
        flow_id: 0,
        node_id: "instruction-test".into(),
    };
    match flow_ai::write(&ctx, &req, skill, org_prompt).await {
        Ok(r) => format::json(InstructionTestResult {
            text: r.text,
            model: r.model,
            took_ms: r.took_ms,
        }),
        Err(e) => Err(match e {
            FlowAiError::Ai(e) => e.into(),
            FlowAiError::NotConfigured => crate::services::ai::AiError::NotConfigured.into(),
            FlowAiError::Param { code, name } => super::coded_error(
                StatusCode::BAD_REQUEST,
                code,
                "A parameter of the prompt has no value, or one of the wrong type.",
                Some(serde_json::json!({ "name": name })),
            ),
            FlowAiError::Quota(max) => super::coded_error(
                StatusCode::TOO_MANY_REQUESTS,
                err_codes::AI_QUOTA_REACHED,
                "The org reached its daily cap of model calls.",
                Some(serde_json::json!({ "max": max.to_string() })),
            ),
            e => super::coded_error(StatusCode::CONFLICT, e.code(), e.to_string(), None),
        }),
    }
}
