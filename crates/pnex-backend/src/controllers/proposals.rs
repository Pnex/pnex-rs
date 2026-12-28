//! Proposals inbox (proposals.md D374): what machines proposed to write,
//! and the human decision. Org from the principal (R1); reading under
//! `proposals:read`, deciding under `proposals:decide` (R2), and the write
//! itself checks the role allowed on the type (D188).

use axum::extract::{Path, Query, State};
use axum::routing::{get, patch, post};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::ontology::proposal::{
    Assignee, AssigneeKind, AssigneeView, DecisionKind, ProposalDecision, ProposalKind,
    ProposalStatus, ProposalView, RoutingUpdate,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::ontology::{actor, onto_error, parse_uuid};
use crate::controllers::pagination::{self, PageParams};
use crate::services::mcp::AppRouter;
use crate::services::ontology::approvals::{self, Approved};
use crate::services::ontology::proposals::{self, ExtraLink, Filter};
use crate::services::ontology::OntologyError;

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/proposals", get(list).post(file))
        .add("/proposals/{id}", get(detail))
        .add("/proposals/{id}/decision", post(decide))
        .add("/proposals/{id}/routing", patch(routing))
        .add("/proposals/{id}/notices", get(notices))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ListQuery {
    /// `proposed` (default), `accepted`, `rejected` or `superseded`.
    status: Option<String>,
    /// Origin prefix: `import:`, `flow:`, `detector:`, `llm:`, `agent:<agent id>`.
    origin: Option<String>,
    /// Only the proposals about this object (UUID).
    object_id: Option<String>,
    /// Only these kinds, comma-separated: `object_create`, `object_update`, `link_create`,
    /// `link_update`, `link_close`, `case_event`, `voice_span`, `object_erase`, `tool_call`,
    /// `dataset_mark`, `instruction_version`, `outpost_read`, `manifest_apply`,
    /// `detection_rule_update`, `detection_exception`, `action_run`, `type_change`,
    /// `scenario_merge`, `branch_change`, `member_add`.
    kind: Option<String>,
    /// `me`: only those addressed to the caller; `my_teams`: also to the caller's teams
    /// and roles (D1063).
    assigned: Option<String>,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/proposals",
    tag = "proposals",
    operation_id = "proposals_list",
    summary = "List proposals",
    description = "What imports, flows and detectors proposed to write and a human has to decide, newest first, by status (proposed by default), kind, origin prefix, object concerned or assignee (the caller, or also the caller's teams and roles). Any member.",
    params(ListQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<ProposalView>),
        (status = 400, description = "Unknown `status`, `kind` or `assigned`, or `object_id` not a UUID (`field-invalid`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<ListQuery>,
) -> Result<Response> {
    let status = match q.status.as_deref() {
        None => None,
        Some(s) => match ProposalStatus::parse(s) {
            Some(s) => Some(s),
            None => {
                return Ok(super::field_error(
                    "status",
                    pnex_core::err_codes::FIELD_INVALID,
                ))
            }
        },
    };
    let object = match q.object_id.as_deref() {
        None => None,
        Some(o) => match Uuid::parse_str(o) {
            Ok(u) => Some(u),
            Err(_) => {
                return Ok(super::field_error(
                    "object_id",
                    pnex_core::err_codes::FIELD_INVALID_UUID,
                ))
            }
        },
    };
    let mut kinds = Vec::new();
    for k in q
        .kind
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
    {
        if k.is_empty() {
            continue;
        }
        match ProposalKind::parse(k) {
            Some(k) => kinds.push(k),
            None => {
                return Ok(super::field_error(
                    "kind",
                    pnex_core::err_codes::FIELD_INVALID,
                ))
            }
        }
    }
    let assigned = match q.assigned.as_deref() {
        None | Some("") => None,
        Some(a @ ("me" | "my_teams")) => Some(proposals::Assigned {
            user_id: org.auth.user.id,
            roles: org.grants.0.iter().map(|r| r.key.clone()).collect(),
            teams: a == "my_teams",
        }),
        Some(_) => {
            return Ok(super::field_error(
                "assigned",
                pnex_core::err_codes::FIELD_INVALID,
            ))
        }
    };
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let filter = Filter {
        assigned,
        kinds,
        status,
        origin: q.origin.filter(|o| !o.trim().is_empty()),
        object,
    };
    match proposals::list(
        &ctx.db,
        org.org.id,
        &filter,
        page.limit as u64,
        page.offset as u64,
    )
    .await
    {
        Ok((count, mut rows)) => {
            match super::ontology::masking_for(&ctx, &org, &rows).await {
                Ok(Some(super::ontology::Masking(m, s))) => {
                    rows.iter_mut().for_each(|p| m.proposal(&s, p))
                }
                Ok(None) => {}
                Err(e) => return super::ontology::onto_error(e),
            }
            format::json(pagination::envelope(
                "/api/v1/proposals",
                &[],
                page,
                count,
                rows,
            ))
        }
        Err(e) => onto_error(e),
    }
}

/// One extra link of a filed proposal, from the new object.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
struct FileLink {
    link_type: String,
    /// Object linked to (UUID), a photo's media for a field note.
    #[schema(format = "uuid")]
    target_id: String,
}

/// `POST /proposals`: a person proposes a new object.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
struct FileProposal {
    /// Object type of the new object.
    type_key: String,
    title: String,
    #[serde(default)]
    #[schema(value_type = Object)]
    values: serde_json::Map<String, serde_json::Value>,
    /// Link type from the new object to `link_target_id` (the object a note is on).
    #[serde(default)]
    link_type: Option<String>,
    #[serde(default)]
    #[schema(format = "uuid")]
    link_target_id: Option<String>,
    /// Other links made on acceptance, at most 20.
    #[serde(default)]
    links: Vec<FileLink>,
}

const FILE_LINKS_MAX: usize = 20;

#[utoipa::path(
    post,
    path = "/api/v1/proposals",
    tag = "proposals",
    operation_id = "proposals_file",
    summary = "Propose a new object",
    description = "A person proposes a new object (a field note on an equipment, with its photos): it waits in the inbox until another person accepts it, never its author. On acceptance the object is created with its links. Filing the same proposal again answers the one already filed (an offline queue may send twice). Any member.",
    request_body = FileProposal,
    responses(
        (status = 201, body = ProposalView),
        (status = 400, description = "Unknown type or link type, empty title, more than 20 links (`field-invalid`, `field-required`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "An object linked to is not in the organization (`ontology-not-found`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn file(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(body): Json<FileProposal>,
) -> Result<Response> {
    if body.title.trim().is_empty() {
        return Ok(super::field_error(
            "title",
            pnex_core::err_codes::FIELD_REQUIRED,
        ));
    }
    if body.links.len() > FILE_LINKS_MAX {
        return Ok(super::field_error(
            "links",
            &format!(
                "{}:{FILE_LINKS_MAX}",
                pnex_core::err_codes::FIELD_MAX_LENGTH
            ),
        ));
    }
    if body.link_type.is_some() != body.link_target_id.is_some() {
        return Ok(super::field_error(
            "link_target_id",
            pnex_core::err_codes::FIELD_REQUIRED,
        ));
    }
    let known = proposals::types_known(
        &ctx.db,
        org.org.id,
        &body.type_key,
        body.link_type
            .iter()
            .chain(body.links.iter().map(|l| &l.link_type)),
    )
    .await;
    match known {
        Ok(None) => {}
        Ok(Some(field)) => {
            return Ok(super::field_error(
                field,
                pnex_core::err_codes::FIELD_INVALID,
            ))
        }
        Err(e) => return onto_error(e),
    }
    // Every object linked to is one of the org (R1).
    for target in body
        .link_target_id
        .iter()
        .chain(body.links.iter().map(|l| &l.target_id))
    {
        let id = parse_uuid(target)?;
        if let Err(e) = crate::services::ontology::objects::find(&ctx.db, org.org.id, id).await {
            return onto_error(e);
        }
    }
    let input = pnex_core::ontology::proposal::ProposalInput {
        kind: Some(ProposalKind::ObjectCreate),
        type_key: body.type_key,
        title: Some(body.title.trim().to_string()),
        values: body.values,
        link_type: body.link_type,
        link_target_id: body.link_target_id,
        evidence: serde_json::Value::Null,
        origin: "member".into(),
        ..Default::default()
    };
    let extra: Vec<ExtraLink> = body
        .links
        .into_iter()
        .map(|l| ExtraLink {
            link_type: l.link_type,
            target_id: l.target_id,
        })
        .collect();
    match proposals::file(&ctx.db, org.org.id, org.auth.user.id, &input, &extra).await {
        Ok(v) => Ok((axum::http::StatusCode::CREATED, Json(v)).into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/proposals/{id}",
    tag = "proposals",
    operation_id = "proposals_get",
    summary = "Get a proposal",
    description = "One proposal with its values, evidence, origin and decision. Any member.",
    params(("id" = String, Path, format = "uuid", description = "Proposal id")),
    responses(
        (status = 200, body = ProposalView),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn detail(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    match proposals::get(&ctx.db, org.org.id, id).await {
        Ok(v) => shown(&ctx, &org, v).await,
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/proposals/{id}/decision",
    tag = "proposals",
    operation_id = "proposals_decide",
    summary = "Accept or reject a proposal",
    description = "`accept` writes what the proposal says through the same checks as the ontology pages (optionally with corrected `values`), provenance `proposal:<id>`; `reject` keeps it with its reason so the same values are never proposed again. Accepting an erasure (`object_erase`, from the retention queue) erases the object's personal data (`POST /ontology/objects/{id}/erase`) and needs a person: never an org rule. Accepting a `tool_call` (a write of an internal agent, D785) runs its exact arguments with the decider's rights; a refusal of the tool keeps it open (409 with the tool's code, or `proposal-tool-failed`). Accepting a `dataset_mark` (personal data detected in a table) marks the table and needs `governance:write`. Accepting an `outpost_read` (a read of a private source whose policy wants an approval) queues it unchanged and needs `outposts:run`. Accepting a `instruction_version` (a skill draft of an agent) activates it, or with `values.body` activates a corrected version, and needs `instructions:write`; it fails with `instruction-version-stale` once another version became active. Rejecting it needs a `reason`. Accepting an `action_run` (an action with declared writes a machine asked for) runs the whole action with the decider's rights, only by a person and only while the object and the action are as proposed. With approval steps (`approval`), an `accept` short of the last approval is recorded and the proposal stays open, handed to the next step's approvers. Repeating the same decision is harmless. Needs the right to decide proposals and to write the type concerned.",
    params(("id" = String, Path, format = "uuid", description = "Proposal id")),
    request_body = ProposalDecision,
    responses(
        (status = 200, body = ProposalView),
        (status = 400, description = "Invalid corrected values (`field-invalid`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied` (also when the type's pack reserves decisions to `<pack>:validate`, as `maintenance:validate`), `ontology-write-forbidden` by the type's write role, `proposal-own` (the author accepts their own proposal), or `proposal-not-approver` (with approval steps: not an approver of the current step, or approved already; a rejection comes from an approver of any step)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`proposal-decided` (decided the other way or superseded), `ontology-version-conflict` (the object changed since it was read), `ontology-link-cardinality`, `proposal-tool-failed` (args `tool`) or the refusal code of the tool of a `tool_call`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn decide(
    State(ctx): State<AppContext>,
    org: OrgContext,
    axum::Extension(AppRouter(router)): axum::Extension<AppRouter>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ProposalDecision>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    let (kind, steps, refs) = match proposals::get(&ctx.db, org.org.id, id).await {
        Ok(p) => (p.kind, !p.approval.is_empty(), p.refs),
        Err(e) => return onto_error(e),
    };
    // The decider writes these objects: one they may not read stops them, as the direct
    // write does (D801, D1442).
    if body.decision == DecisionKind::Accept {
        for object in refs.iter().filter_map(|r| r.id.parse().ok()) {
            if let Some(refused) = super::ontology::hidden_object(&ctx, &org, object).await {
                return refused;
            }
        }
    }
    // No access key gives an approval asked of a person; `OrgContext` refused AI clients.
    let person = org.performer == Some(pnex_core::ontology::schema::Performer::Human);
    if steps && !person {
        return onto_error(OntologyError::ProposalNotApprover);
    }
    // Approvers approve what was proposed: corrected values would be a new proposal (D1064).
    if steps && body.values.is_some() {
        return Ok(super::field_error(
            "values",
            pnex_core::err_codes::FIELD_INVALID,
        ));
    }
    if kind == ProposalKind::ManifestApply && body.decision == DecisionKind::Accept {
        use crate::services::manifest_launches::check_seen;
        if let Err(e) = check_seen(&ctx.db, org.org.id, id, body.seen.as_deref()).await {
            return super::manifests::launch_error(e);
        }
    }
    // A pack may reserve its decisions to validators (`<pack>:validate`, parts-docs.md PD1d).
    let pack = match proposals::pack_of(&ctx.db, org.org.id, id).await {
        Ok(p) => p,
        Err(e) => return onto_error(e),
    };
    if let Some(perm) = pack.and_then(|p| proposals::validate_permission(&p)) {
        if !org.can(perm) {
            return Err(crate::auth::access_denied(perm));
        }
    }
    // Approval steps (D1064): an approval short of the last one only counts.
    let user = person.then_some(org.auth.user.id);
    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(|r| {
            r.chars()
                .take(pnex_core::ontology::proposal::REASON_MAX)
                .collect::<String>()
        });
    let last = match body.decision {
        DecisionKind::Accept => {
            match approvals::approve(&ctx.db, org.org.id, user, id, reason.clone()).await {
                Ok(Approved::Pending) => {
                    return match proposals::get(&ctx.db, org.org.id, id).await {
                        Ok(v) => shown(&ctx, &org, v).await,
                        Err(e) => onto_error(e),
                    };
                }
                Ok(Approved::Final { step }) => step,
                Err(e) => return onto_error(e),
            }
        }
        DecisionKind::Reject => {
            if let Err(e) = approvals::may_reject(&ctx.db, org.org.id, user, id).await {
                return onto_error(e);
            }
            None
        }
    };
    let decided = match kind {
        ProposalKind::ManifestApply => {
            decide_launch(&ctx, &org, router, headers, id, &body).await?
        }
        ProposalKind::ToolCall if body.decision == DecisionKind::Accept => {
            accept_tool_call(&ctx, &org, (router, headers), id, &body).await?
        }
        _ => decide_now(&ctx, &org, id, kind, &body).await?,
    };
    if last.is_none() || !decided.status().is_success() {
        return Ok(decided);
    }
    match proposals::get(&ctx.db, org.org.id, id).await {
        // Other steps were asked for meanwhile: this approval was not one of them.
        Ok(v) if v.status == ProposalStatus::Proposed => return shown(&ctx, &org, v).await,
        Ok(_) => {}
        Err(e) => return onto_error(e),
    }
    // The view shows the approval that let the decision run.
    approvals::record_final(&ctx.db, id, last, user, reason).await;
    match proposals::get(&ctx.db, org.org.id, id).await {
        Ok(v) => shown(&ctx, &org, v).await,
        Err(e) => onto_error(e),
    }
}

/// Manifests sent by a machine are applied as they were sent, with the rights of the
/// decider on each route (api.md D1355).
async fn decide_launch(
    ctx: &AppContext,
    org: &OrgContext,
    router: std::sync::Arc<axum::Router>,
    headers: axum::http::HeaderMap,
    id: Uuid,
    body: &ProposalDecision,
) -> Result<Response> {
    use super::manifests::launch_error;
    use crate::services::manifest_launches::{self, Decider};
    // Another value is another launch.
    if body.values.is_some() {
        return Ok(super::field_error(
            "values",
            pnex_core::err_codes::FIELD_INVALID,
        ));
    }
    if body.decision == DecisionKind::Reject {
        return match manifest_launches::hold(&ctx.db, org.org.id, id).await {
            Ok(()) => decide_now(ctx, org, id, ProposalKind::ManifestApply, body).await,
            Err(e) => launch_error(e),
        };
    }
    let who = Decider {
        caller: crate::services::manifests::Caller::Request(headers),
        grants: org.grants.clone(),
        user_id: org.auth.user.id,
        // Checked; empty matches no digest.
        seen: Some(body.seen.clone().unwrap_or_default()),
    };
    let reason = body.reason.as_deref().map(str::trim);
    let reason = reason.filter(|r| !r.is_empty()).map(str::to_string);
    match manifest_launches::accept(ctx, router, org.org.id, id, who, reason).await {
        Ok(v) => shown(ctx, org, v).await,
        Err(e) => launch_error(e),
    }
}

/// Runs the decision itself, by the proposal's kind.
async fn decide_now(
    ctx: &AppContext,
    org: &OrgContext,
    id: Uuid,
    kind: ProposalKind,
    body: &ProposalDecision,
) -> Result<Response> {
    // A draft of a skill is activated or rejected by its own rules (proposals.md D1138).
    if kind == ProposalKind::InstructionVersion {
        if !org.can("instructions:write") {
            return Err(crate::auth::access_denied("instructions:write"));
        }
        let decided = crate::services::ai_instructions::decide_proposal(
            &ctx.db,
            org.org.id,
            org.auth.user.id,
            id,
            body,
        )
        .await;
        return match decided {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => super::ai_instructions::skill_error(e),
        };
    }
    // Who enters the org is decided by a person who may add members (iam.md D1575).
    if kind == ProposalKind::MemberAdd {
        if !org.can("orgs.members:write") {
            return Err(crate::auth::access_denied("orgs.members:write"));
        }
        let person = org.performer == Some(pnex_core::ontology::schema::Performer::Human);
        if body.decision == DecisionKind::Accept && !person {
            return onto_error(crate::services::ontology::OntologyError::ProposalNotApprover);
        }
        let decided =
            crate::services::directory::decide(&ctx.db, org.org.id, &actor(org), id, body).await;
        return match decided {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => onto_error(e),
        };
    }
    // Marking a table is a governance decision (governance.md D804).
    if kind == ProposalKind::DatasetMark && body.decision == DecisionKind::Accept {
        if !org.can("governance:write") {
            return Err(crate::auth::access_denied("governance:write"));
        }
        let accepted = crate::services::governance::accept_dataset_mark(
            &ctx.db,
            org.org.id,
            &actor(org),
            id,
            body,
        )
        .await;
        return match accepted {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => onto_error(e),
        };
    }
    // The source of a detection rule changed it (detection-rules.md D1471).
    if kind == ProposalKind::DetectionRuleUpdate && body.decision == DecisionKind::Accept {
        use crate::services::detection_sources::{accept, AcceptError};
        if !org.can("detections:write") {
            return Err(crate::auth::access_denied("detections:write"));
        }
        // Another text is written on the page of the rule.
        if body.values.is_some() {
            return Ok(super::field_error(
                "values",
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
        return match accept(&ctx.db, org.org.id, &actor(org), id, body).await {
            Ok(v) => shown(ctx, org, v).await,
            Err(AcceptError::Rule(e)) => super::detection_rules::rule_error(e),
            Err(AcceptError::Proposal(e)) => onto_error(e),
        };
    }
    // An exception a machine proposed from rejected findings (detection-rules.md D1466).
    if kind == ProposalKind::DetectionException && body.decision == DecisionKind::Accept {
        use crate::services::detection_exceptions::accept;
        use crate::services::detection_sources::AcceptError;
        if !org.can("detections:write") {
            return Err(crate::auth::access_denied("detections:write"));
        }
        // Another exception is written on the page of the rule.
        if body.values.is_some() {
            return Ok(super::field_error(
                "values",
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
        return match accept(&ctx.db, org.org.id, &actor(org), id, body).await {
            Ok(v) => shown(ctx, org, v).await,
            Err(AcceptError::Rule(e)) => super::detection_rules::rule_error(e),
            Err(AcceptError::Proposal(e)) => onto_error(e),
        };
    }
    // A read of a private source: the decider could have asked for it (it-operations.md D1336).
    if kind == ProposalKind::OutpostRead && body.decision == DecisionKind::Accept {
        if !org.can("outposts:run") {
            return Err(crate::auth::access_denied("outposts:run"));
        }
        // Another value is another request.
        if body.values.is_some() {
            return Ok(super::field_error(
                "values",
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
        let accepted =
            crate::services::outposts::accept(&ctx.db, org.org.id, &actor(org), id, body).await;
        return match accepted {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => onto_error(e),
        };
    }
    // A change of a branch (ontology-evolution.md D1449): agreed alone, written at the merge.
    if kind == ProposalKind::BranchChange {
        use crate::services::ontology::branches;
        // Another value is another change: it is made in the branch.
        if body.values.is_some() {
            return Ok(super::field_error(
                "values",
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
        let (branch, change) = match branches::of_change(&ctx.db, org.org.id, id).await {
            Ok(b) => b,
            Err(e) => return onto_error(e),
        };
        if !org.can(change.permission()) {
            return Err(crate::auth::access_denied(change.permission()));
        }
        let who = actor(org);
        if body.decision == DecisionKind::Reject {
            let decided =
                crate::services::ontology::proposals::decide(&ctx.db, org.org.id, &who, id, body)
                    .await;
            let decided = match decided {
                Ok(v) => v,
                Err(e) => return onto_error(e),
            };
            return match branches::refused(&ctx.db, org.org.id, branch).await {
                Ok(()) => shown(ctx, org, decided).await,
                Err(e) => onto_error(e),
            };
        }
        let reason = body
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        let reason = reason.map(|r| {
            r.chars()
                .take(pnex_core::ontology::proposal::REASON_MAX)
                .collect()
        });
        if let Err(e) = branches::approve(&ctx.db, org.org.id, &who, id, reason).await {
            return onto_error(e);
        }
        return match crate::services::ontology::proposals::get(&ctx.db, org.org.id, id).await {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => onto_error(e),
        };
    }
    // The merge of a scenario (ontology-evolution.md D1448): every action, or none.
    if kind == ProposalKind::ScenarioMerge {
        use crate::services::ontology::scenarios;
        // Another value is another scenario.
        if body.values.is_some() {
            return Ok(super::field_error(
                "values",
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
        let who = actor(org);
        if body.decision == DecisionKind::Reject {
            let decided =
                crate::services::ontology::proposals::decide(&ctx.db, org.org.id, &who, id, body)
                    .await;
            let decided = match decided {
                Ok(v) => v,
                Err(e) => return onto_error(e),
            };
            return match scenarios::reject(&ctx.db, org.org.id, &who, id).await {
                Ok(()) => shown(ctx, org, decided).await,
                Err(e) => onto_error(e),
            };
        }
        // The decider writes each object: a marking they are not cleared for stops them.
        let objects = match scenarios::merge_objects(&ctx.db, org.org.id, id).await {
            Ok(o) => o,
            Err(e) => return onto_error(e),
        };
        for object in objects {
            if let Some(refused) = super::ontology::hidden_object(ctx, org, object).await {
                return refused;
            }
        }
        let valkey = crate::services::shared_valkey::conn(&ctx.config).await;
        let by = super::ontology::display_name(org);
        if let Err(e) = scenarios::accept(&ctx.db, valkey, org.org.id, &who, &by, id, body).await {
            return onto_error(e);
        }
        return match crate::services::ontology::proposals::get(&ctx.db, org.org.id, id).await {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => onto_error(e),
        };
    }
    // An action a machine asked for (ontology-evolution.md D1438).
    if kind == ProposalKind::ActionRun && body.decision == DecisionKind::Accept {
        // Another value is another request.
        if body.values.is_some() {
            return Ok(super::field_error(
                "values",
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
        let valkey = crate::services::shared_valkey::conn(&ctx.config).await;
        let (who, by) = (actor(org), super::ontology::display_name(org));
        let accepted = crate::services::ontology::actions::accept(
            &ctx.db, valkey, org.org.id, &who, &by, id, body,
        );
        return match accepted.await {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => onto_error(e),
        };
    }
    // A change of an object type (ontology-evolution.md D1510).
    if kind == ProposalKind::TypeChange && body.decision == DecisionKind::Accept {
        use crate::services::ontology::type_plan;
        if !org.can("ontology.schema:write") {
            return Err(crate::auth::access_denied("ontology.schema:write"));
        }
        let (who, by) = (super::ontology::plan_reader(org), actor(org));
        return match type_plan::accept(&ctx.db, org.org.id, &who, &by, id, body).await {
            Ok(v) => shown(ctx, org, v).await,
            Err(e) => onto_error(e),
        };
    }
    match crate::services::ontology::erase::decide(ctx, org.org.id, &actor(org), id, body).await {
        Ok(v) => shown(ctx, org, v).await,
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    patch,
    path = "/api/v1/proposals/{id}/routing",
    tag = "proposals",
    operation_id = "proposals_routing_update",
    summary = "Hand a proposal to someone else",
    description = "Changes who an open proposal is addressed to (a member, a team or a role of the organization) or its due date; an absent field keeps its value. A new due date restarts the escalation. Needs the right to decide proposals.",
    params(("id" = String, Path, format = "uuid", description = "Proposal id")),
    request_body = RoutingUpdate,
    responses(
        (status = 200, body = ProposalView),
        (status = 400, description = "Unknown member, team or role, or a date not in RFC 3339 (`field-invalid`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`proposal-decided`: decided, superseded or expired", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn routing(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(body): Json<RoutingUpdate>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) =
        crate::services::ontology::proposal_routing::update(&ctx.db, org.org.id, id, &body).await
    {
        return onto_error(e);
    }
    match proposals::get(&ctx.db, org.org.id, id).await {
        Ok(v) => shown(&ctx, &org, v).await,
        Err(e) => onto_error(e),
    }
}

/// A proposal as the caller may read it: what the object or link read would hide is
/// masked (D443, D801), its values and the values it replaces too (ontology.md D1069).
async fn shown(ctx: &AppContext, org: &OrgContext, mut v: ProposalView) -> Result<Response> {
    match super::ontology::masking_for(ctx, org, &v).await {
        Ok(Some(super::ontology::Masking(m, s))) => m.proposal(&s, &mut v),
        Ok(None) => {}
        Err(e) => return super::ontology::onto_error(e),
    }
    format::json(v)
}

/// An internal agent's write (D785): its exact arguments, run with the decider's rights.
async fn accept_tool_call(
    ctx: &AppContext,
    org: &OrgContext,
    request: (std::sync::Arc<axum::Router>, axum::http::HeaderMap),
    id: Uuid,
    body: &ProposalDecision,
) -> Result<Response> {
    use crate::services::internal_agents::{self, AcceptError, Decider};
    // The arguments are the ones the agent proposed: corrected values would be a new write.
    if body.values.is_some() {
        return Ok(super::field_error(
            "values",
            pnex_core::err_codes::FIELD_INVALID,
        ));
    }
    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(|r| {
            r.chars()
                .take(pnex_core::ontology::proposal::REASON_MAX)
                .collect()
        });
    let decider = Decider {
        user_id: org.auth.user.id,
        role: org.role,
        grants: org.grants.clone(),
        performer: org.performer,
        request: Some(request),
    };
    match internal_agents::accept_tool_call(ctx, org.org.id, decider, id, reason).await {
        Ok(v) => shown(ctx, org, v).await,
        Err(AcceptError::NotFound) => {
            onto_error(crate::services::ontology::OntologyError::NotFound)
        }
        Err(AcceptError::Decided) => {
            onto_error(crate::services::ontology::OntologyError::ProposalDecided)
        }
        Err(AcceptError::Refused {
            code,
            args,
            message,
        }) => Err(super::coded_error(
            axum::http::StatusCode::CONFLICT,
            code,
            message,
            args,
        )),
        Err(AcceptError::Db(e)) => Err(crate::controllers::db_error(e)),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/proposals/{id}/notices",
    tag = "proposals",
    operation_id = "proposals_notices_list",
    summary = "List who was told about a proposal",
    description = "The notices about one proposal and their deliveries, newest first: each member's bell (read or not), their e-mail and the team's channel (pending, sent, failed or off). A failure's cause stays in the delivery journal. Any member.",
    params(("id" = String, Path, format = "uuid", description = "Proposal id")),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::notice::NoticeDelivery>),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn notices(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = proposals::get(&ctx.db, org.org.id, id).await {
        return onto_error(e);
    }
    let rows =
        crate::services::notice_sends::of_subject(&ctx.db, org.org.id, &format!("proposal:{id}"))
            .await
            .map_err(|_| Error::InternalServerError)?;
    let count = rows.len() as i64;
    Ok(format::json(pagination::envelope(
        &format!("/api/v1/proposals/{id}/notices"),
        &[],
        PageParams::from(None, None),
        count,
        rows,
    ))
    .into_response())
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(list, file, detail, decide, routing, notices),
        components(schemas(
            FileProposal,
            FileLink,
            ProposalView,
            ProposalDecision,
            DecisionKind,
            ProposalKind,
            ProposalStatus,
            RoutingUpdate,
            Assignee,
            AssigneeKind,
            AssigneeView
        ))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}
