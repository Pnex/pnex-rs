//! Ontology API (docs/architecture/ontology.md D176–D191) under
//! `/api/v1/ontology`. Org from the principal (R1). Schema writes (types,
//! link types, packs, import) need an org admin; object and link writes
//! need `can_write` and the type's write role (R2, D188). Every member
//! reads.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::ontology::api::{
    LinkClose, LinkInput, LinkUpdate, ObjectInput, ObjectTypeInput, OntologyQuery,
};
use pnex_core::ontology::LinkTypeDef;
use serde::Deserialize;
use uuid::Uuid;

use super::coded_error;
use crate::auth::OrgContext;
use crate::models::_entities::resource_edges;
use crate::services::ontology::redact::{Redaction, RowRule};
use crate::services::ontology::{
    self as onto, changes, graph, link_types, links, objects, packs, query, series, types, Actor,
    OntologyError,
};
use crate::services::openobserve::{client::Client, OpenobserveSettings};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/ontology")
        .add("/types", get(list_types).post(create_type))
        .add(
            "/types/{key}",
            get(get_type).put(update_type).delete(delete_type),
        )
        .add("/types/{key}/versions", get(type_versions))
        .add("/types/{key}/plan", post(plan_type))
        .add("/types/{key}/propose", post(propose_type))
        .add("/types/{key}/lock", put(lock_type))
        .add("/link-types", get(list_link_types).post(create_link_type))
        .add(
            "/link-types/{key}",
            axum::routing::put(update_link_type).delete(delete_link_type),
        )
        .add("/objects", post(create_object))
        .add(
            "/objects/{id}",
            get(get_object).put(update_object).delete(archive_object),
        )
        .add("/objects/{id}/erase", post(erase_object))
        .add("/objects/{id}/links", get(object_links))
        .add(
            "/objects/{id}/pages",
            get(object_mentions).post(object_page),
        )
        .add("/objects/{id}/graph", get(object_graph))
        .add("/objects/{id}/hierarchy", get(object_hierarchy))
        .add("/objects/{id}/impact", get(object_impact))
        .add("/objects/{id}/series/{property}", get(object_series))
        .add("/objects/{id}/observations", get(object_observations))
        .add("/objects/{id}/bindings", get(object_bindings))
        .add("/objects/{id}/changes", get(object_changes))
        .add("/objects/{id}/evidence", get(object_evidence))
        .add("/objects/{id}/actions/{key}", post(invoke_action))
        .add("/objects/{id}/actions/{key}/ask", post(ask_action))
        .add("/objects/{id}/actions/{key}/check", post(check_action))
        .add("/action-runs/{id}/undo", post(undo_action))
        .add("/resolve/{kind}/{native_key}", get(resolve))
        .add("/path", get(path))
        .add("/links", post(create_link))
        .add("/links/{id}", axum::routing::put(update_link))
        .add("/links/{id}/close", post(close_link))
        .add("/query", post(run_query))
        .add("/aggregate/query", post(run_aggregate))
        .add("/transitions/query", post(run_transitions))
        .add("/pictures/query", post(run_pictures))
        .add("/packs", get(list_packs))
        .add("/packs/{key}/install", post(install_pack))
        .add("/packs/{key}/take", post(take_pack_version))
        .add(
            "/packs/{key}/settings",
            axum::routing::patch(update_pack_settings),
        )
        .add("/export", get(export))
        .add(
            "/import",
            post(import).layer(axum::extract::DefaultBodyLimit::max(
                packs::YAML_MAX_BYTES * 2,
            )),
        )
}

/// OpenAPI paths of this controller (merged by `crate::openapi::spec`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(
        list_types,
        get_type,
        create_type,
        update_type,
        plan_type,
        propose_type,
        lock_type,
        delete_type,
        type_versions,
        list_link_types,
        create_link_type,
        update_link_type,
        delete_link_type,
        create_object,
        object_mentions,
        object_page,
        invoke_action,
        ask_action,
        check_action,
        undo_action,
        get_object,
        update_object,
        archive_object,
        erase_object,
        resolve,
        object_links,
        object_graph,
        object_hierarchy,
        object_impact,
        path,
        object_series,
        object_observations,
        object_bindings,
        object_changes,
        object_evidence,
        create_link,
        update_link,
        close_link,
        run_query,
        run_aggregate,
        run_transitions,
        run_pictures,
        list_packs,
        install_pack,
        take_pack_version,
        update_pack_settings,
        export,
        import
    ))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

/// A person asks, not an AI client nor an access key.
fn is_person(org: &OrgContext) -> bool {
    org.performer == Some(pnex_core::ontology::schema::Performer::Human)
}

/// A conversion may remove values: only a person gives one (D1437).
fn person_converts(org: &OrgContext, converts: bool) -> std::result::Result<(), OntologyError> {
    match is_person(org) || !converts {
        true => Ok(()),
        false => Err(onto::invalid(
            "conversions",
            pnex_core::err_codes::FIELD_INVALID,
        )),
    }
}

/// Service error → HTTP answer (field errors as `field-invalid`).
pub(crate) fn onto_error(e: OntologyError) -> Result<Response> {
    let coded = |status, code: &str, msg: &str| Err(coded_error(status, code, msg, None));
    match e {
        OntologyError::Invalid { field, token } => Ok(super::field_error(&field, &token)),
        OntologyError::NotFound => coded(
            StatusCode::NOT_FOUND,
            err_codes::ONTOLOGY_NOT_FOUND,
            "Not found in the ontology.",
        ),
        OntologyError::KeyTaken => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_ALREADY_EXISTS,
            "It already exists.",
        ),
        OntologyError::VersionConflict { current } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_VERSION_CONFLICT,
            "It changed since it was read; reload it.",
            Some(serde_json::json!({ "current": current.to_string() })),
        )),
        OntologyError::PackKeysTaken { keys } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_PACK_KEY_TAKEN,
            format!("The organization already has its own {}.", keys.join(", ")),
            Some(serde_json::json!({ "keys": keys.join(", ") })),
        )),
        OntologyError::TypeInUse => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_TYPE_IN_USE,
            "The type is still in use.",
        ),
        OntologyError::Retired { kind, key } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_RETIRED,
            format!("The {kind} {key} is blocked: it takes nothing new."),
            Some(serde_json::json!({ "kind": kind, "key": key })),
        )),
        OntologyError::StillActive { kind, key } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_STILL_ACTIVE,
            format!("The {kind} {key} is active: deprecate it until its end date first."),
            Some(serde_json::json!({ "kind": kind, "key": key })),
        )),
        OntologyError::ScenarioClosed { status } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_SCENARIO_CLOSED,
            format!("The scenario is {status}."),
            Some(serde_json::json!({ "status": status })),
        )),
        OntologyError::BranchClosed { status } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_BRANCH_CLOSED,
            format!("The branch is {status}."),
            Some(serde_json::json!({ "status": status })),
        )),
        OntologyError::BranchFull { cap } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_BRANCH_FULL,
            format!("The branch holds {cap} changes already."),
            Some(serde_json::json!({ "cap": cap })),
        )),
        OntologyError::BranchConflict { changes } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_BRANCH_CONFLICT,
            "Changes of the branch changed on the main version too: keep one version of each."
                .to_string(),
            Some(serde_json::json!({ "changes": changes })),
        )),
        OntologyError::BranchWaiting { changes } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_BRANCH_WAITING,
            "Changes of the branch still wait for their agreement.".to_string(),
            Some(serde_json::json!({ "changes": changes })),
        )),
        OntologyError::ScenarioBranchOpen => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_SCENARIO_BRANCH_OPEN,
            "The scenario plays over a branch not merged yet: merge the branch first.".to_string(),
            None,
        )),
        OntologyError::ScenarioFull { cap } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_SCENARIO_FULL,
            format!("The scenario holds {cap} steps already."),
            Some(serde_json::json!({ "cap": cap })),
        )),
        OntologyError::ScenarioStale { step } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_SCENARIO_STALE,
            format!("Action {step} of the scenario changed since it was played: remove it, then play it again."),
            Some(serde_json::json!({ "step": step })),
        )),
        OntologyError::AsksFull { cap } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_ASKS_FULL,
            "Too many actions asked by this caller wait for a person.",
            Some(serde_json::json!({ "cap": cap })),
        )),
        OntologyError::SetInUse { names } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_SET_IN_USE,
            format!("The object set is still used by {}.", names.join(", ")),
            Some(serde_json::json!({ "names": names.join(", ") })),
        )),
        OntologyError::TypeBreaking { breaking } => {
            let properties = pnex_core::ontology::conversion::summary(&breaking);
            Err(coded_error(
                StatusCode::CONFLICT,
                err_codes::ONTOLOGY_TYPE_BREAKING,
                format!("Stored values would become wrong: {properties}. Say what becomes of them with `conversions`."),
                Some(serde_json::json!({ "properties": properties, "breaking": breaking })),
            ))
        }
        OntologyError::TypePlanRequired => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_TYPE_PLAN_REQUIRED,
            "This change has an effect: read its plan, then send its fingerprint as `plan`.",
        ),
        OntologyError::TypePlanStale => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_TYPE_PLAN_STALE,
            "Something changed since this plan was read: ask for a new one.",
        ),
        OntologyError::TypePerson => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_TYPE_PERSON,
            "Only a person applies this change: propose it instead.",
        ),
        OntologyError::TypeLocked { types } => {
            let keys: Vec<&str> = types.iter().map(|t| t.type_key.as_str()).collect();
            let reasons: Vec<&str> = types.iter().map(|t| t.reason.as_str()).collect();
            Err(coded_error(
                StatusCode::CONFLICT,
                err_codes::ONTOLOGY_TYPE_LOCKED,
                format!("The organization locked {}.", keys.join(", ")),
                Some(serde_json::json!({
                    "types": keys.join(", "),
                    "reason": reasons.join(" · "),
                })),
            ))
        }
        OntologyError::WriteForbidden => coded(
            StatusCode::FORBIDDEN,
            err_codes::ONTOLOGY_WRITE_FORBIDDEN,
            "Your role cannot write objects of this type.",
        ),
        OntologyError::SystemReadOnly => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_SYSTEM_READ_ONLY,
            "System types and objects are edited from their own pages.",
        ),
        OntologyError::LinkNotAllowed => coded(
            StatusCode::BAD_REQUEST,
            err_codes::ONTOLOGY_LINK_NOT_ALLOWED,
            "This link type does not connect these objects.",
        ),
        OntologyError::LinkCardinality => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_LINK_CARDINALITY,
            "An open link already takes this place; close it first.",
        ),
        OntologyError::IdentityConflict => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_IDENTITY_CONFLICT,
            "These objects would be both the same entity and different ones; close the link that is wrong first.",
        ),
        OntologyError::IdentityPerson => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_IDENTITY_PERSON,
            "Only a person may say that these objects are one entity: propose the link instead.",
        ),
        OntologyError::Erased => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_ERASED,
            "This object was erased: it is never edited nor linked again.",
        ),
        OntologyError::ExternalIdTaken => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_EXTERNAL_ID_TAKEN,
            "Another object or link already holds this external id.",
        ),
        OntologyError::ExternalVersionConflict { current } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_EXTERNAL_VERSION_CONFLICT,
            "The external version changed since it was read; reload it.",
            Some(serde_json::json!({ "current": current.unwrap_or_default() })),
        )),
        OntologyError::Opposed => coded(
            StatusCode::CONFLICT,
            err_codes::PROSPECTING_OPPOSED,
            "This person objected to the processing of their data: the link is refused.",
        ),
        OntologyError::ClaimUnsourced => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_CLAIM_UNSOURCED,
            "A claim is corroborated only with two pieces of distinct origins.",
        ),
        OntologyError::CaseLegalBasisRequired => coded(
            StatusCode::CONFLICT,
            err_codes::CASE_LEGAL_BASIS_REQUIRED,
            "Declare the processing basis of personal data before attaching a person.",
        ),
        OntologyError::LinkMemberOnly => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_LINK_MEMBER_ONLY,
            "This link is written by a member, from a case that holds its source.",
        ),
        OntologyError::CaseProposalStale => coded(
            StatusCode::CONFLICT,
            err_codes::CASE_PROPOSAL_STALE,
            "This proposal was already reviewed the other way.",
        ),
        OntologyError::ProposalDecided => coded(
            StatusCode::CONFLICT,
            err_codes::PROPOSAL_DECIDED,
            "This proposal was already decided, or a newer one replaced it.",
        ),
        OntologyError::ProposalOwn => coded(
            StatusCode::FORBIDDEN,
            err_codes::PROPOSAL_OWN,
            "You filed this proposal: another person accepts it.",
        ),
        OntologyError::TransitionRefused { property, from, to } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_TRANSITION_REFUSED,
            "The type does not allow this change of value.",
            Some(serde_json::json!({ "property": property, "from": from, "to": to })),
        )),
        OntologyError::TransitionForbidden { property, to } => Err(coded_error(
            StatusCode::FORBIDDEN,
            err_codes::ONTOLOGY_TRANSITION_FORBIDDEN,
            "This change of value needs a permission or a role you do not have.",
            Some(serde_json::json!({ "property": property, "to": to })),
        )),
        OntologyError::TransitionPerformer { property, to, by } => Err(coded_error(
            StatusCode::FORBIDDEN,
            err_codes::ONTOLOGY_TRANSITION_PERFORMER,
            "This change of value is made by someone else: a person, an agent or a flow.",
            Some(serde_json::json!({ "property": property, "to": to, "by": by })),
        )),
        // Never left unhandled: the service turns it into a proposal.
        OntologyError::TransitionNeedsApproval { .. } => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_TRANSITION_REFUSED,
            "This change of value needs approvals.",
        ),
        OntologyError::TransitionProposed(id) => Ok((
            StatusCode::ACCEPTED,
            Json(pnex_core::ontology::proposal::ProposalFiled {
                proposal_id: id.to_string(),
            }),
        )
            .into_response()),
        OntologyError::ProposalNotApprover => coded(
            StatusCode::FORBIDDEN,
            err_codes::PROPOSAL_NOT_APPROVER,
            "You are not an approver of this step, or you approved it already.",
        ),
        OntologyError::TrackImport(code) => coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            code,
            match code {
                err_codes::TRACK_IMPORT_TIMEZONE_REQUIRED => {
                    "Times carry no offset: give the time zone of the recording."
                }
                err_codes::TRACK_IMPORT_EMPTY => "The file holds no usable point.",
                _ => "Not a GPX file, or a CSV without time, latitude and longitude columns.",
            },
        ),
        OntologyError::ActionNoFlow => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_ACTION_NO_FLOW,
            "No deployed flow handles this action.",
        ),
        OntologyError::ActionRefused { refused } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_ACTION_REFUSED,
            "Conditions of this action do not hold.",
            Some(serde_json::json!({
                "messages": refused.iter().map(|r| r.message.as_str()).collect::<Vec<_>>().join(" "),
                "refused": refused,
            })),
        )),
        OntologyError::ActionChangedSince => coded(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_ACTION_CHANGED_SINCE,
            "What the action wrote changed since: it cannot be undone.",
        ),
        OntologyError::NotAuthor => coded(
            StatusCode::FORBIDDEN,
            err_codes::ONTOLOGY_NOT_AUTHOR,
            "Only its author changes it, or an admin once it is an object set or its author left.",
        ),
        OntologyError::ActionUnavailable => coded(
            StatusCode::SERVICE_UNAVAILABLE,
            err_codes::ONTOLOGY_ACTION_UNAVAILABLE,
            "The action bus is unavailable: the action was not sent.",
        ),
        OntologyError::UniqueDuplicates { property, values } => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::ONTOLOGY_UNIQUE_DUPLICATES,
            "Live objects already share values of this property.",
            Some(serde_json::json!({ "property": property, "values": values.join(", ") })),
        )),
        OntologyError::Import { code, args } => Err(coded_error(
            match code {
                err_codes::IMPORT_SOURCE_UNREADABLE
                | err_codes::IMPORT_SOURCE_TOO_LARGE
                | err_codes::IMPORT_SOURCE_UNREACHABLE => StatusCode::UNPROCESSABLE_ENTITY,
                err_codes::IMPORT_SERVER_STOPPING => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::CONFLICT,
            },
            code,
            "The import was refused.",
            args,
        )),
        OntologyError::AggregateHidden { property } => Err(coded_error(
            StatusCode::FORBIDDEN,
            err_codes::ACCESS_DENIED,
            "This aggregate names what you may not read.",
            Some(serde_json::json!({ "property": property })),
        )),
        OntologyError::AggregateTimeout => coded(
            StatusCode::SERVICE_UNAVAILABLE,
            err_codes::ONTOLOGY_AGGREGATE_TIMEOUT,
            "This aggregate took too long: narrow it, or try again.",
        ),
        OntologyError::PathIncomplete => coded(
            StatusCode::SERVICE_UNAVAILABLE,
            err_codes::ONTOLOGY_PATH_INCOMPLETE,
            "The search stopped before finding a path: too many links to walk. Restrict the link types, or try again.",
        ),
        OntologyError::Db(e) => {
            tracing::error!(error = %e, "ontology database error");
            Err(crate::services::compute_limits::db_busy(&e).unwrap_or(Error::InternalServerError))
        }
    }
}

/// A write sent by a screen names its application: the server keeps it to
/// the application's scope and action list (app-builder.md D511). It adds no
/// right to the caller's own.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ThroughApp {
    /// The application whose screen sends this write.
    #[param(format = "uuid", value_type = Option<String>)]
    app: Option<Uuid>,
}

/// The caller's masking by classification (crm.md D443) with the schema it
/// reads; `None` when the role reads everything.
pub(crate) async fn masking(ctx: &AppContext, org: &OrgContext) -> onto::Result<Option<Masking>> {
    let r = redaction(ctx, org).await?;
    if r.is_none() {
        return Ok(None);
    }
    Ok(Some(Masking(r, onto::schema(&ctx.db, org.org.id).await?)))
}

/// [`masking`] for the response `v`: it knows which of the objects `v` names are out of the
/// caller's rows (ontology-evolution.md D1442).
pub(crate) async fn masking_for<T: serde::Serialize + ?Sized>(
    ctx: &AppContext,
    org: &OrgContext,
    v: &T,
) -> onto::Result<Option<Masking>> {
    let Some(Masking(m, s)) = masking(ctx, org).await? else {
        return Ok(None);
    };
    if m.rules().is_empty() {
        return Ok(Some(Masking(m, s)));
    }
    let named = serde_json::to_value(v)
        .map_err(|e| onto::OntologyError::Db(sea_orm::DbErr::Json(e.to_string())))?;
    let m = m.for_response(&ctx.db, org.org.id, &named).await?;
    Ok(Some(Masking(m, s)))
}

pub(crate) struct Masking(pub Redaction, pub onto::OrgSchema);

/// A write on an object the caller may not read would overwrite what it never saw
/// (governance.md D801): `Some` is the refusal to send. One out of the caller's rows does
/// not exist for them (ontology-evolution.md D1442).
pub(crate) async fn hidden_object(
    ctx: &AppContext,
    org: &OrgContext,
    id: Uuid,
) -> Option<Result<Response>> {
    if let Err(e) = in_rows(ctx, org, id).await {
        return Some(onto_error(e));
    }
    match redaction(ctx, org).await {
        Ok(r) if r.hides_object(&id.to_string()) => Some(Err(super::coded_error(
            StatusCode::FORBIDDEN,
            err_codes::MARKING_REQUIRED,
            "A clearance is missing for a marking of this object.",
            None,
        ))),
        Ok(_) => None,
        Err(e) => Some(onto_error(e)),
    }
}

/// Refuses an object out of the caller's rows as one that does not exist (D1442); gives
/// their rules, for what the object leads to.
pub(crate) async fn in_rows(
    ctx: &AppContext,
    org: &OrgContext,
    id: Uuid,
) -> onto::Result<Vec<RowRule>> {
    let db = &ctx.db;
    let rules = onto::row_policies::rules_of(db, org.org.id, org.auth.user.id).await?;
    let gone = onto::row_policies::out_of_rows(db, org.org.id, &rules, [id].into()).await?;
    match gone.is_empty() {
        true => Ok(rules),
        false => Err(onto::OntologyError::NotFound),
    }
}

/// The caller's mask: classification by role (D443) and the marked objects it is
/// not cleared for (governance.md D801).
pub(crate) async fn redaction(ctx: &AppContext, org: &OrgContext) -> onto::Result<Redaction> {
    Ok(Redaction::of(|p| org.can(p))
        .with_markings(&ctx.db, org.org.id, org.auth.user.id)
        .await?)
}

/// [`redaction`] for a route outside the ontology.
pub(crate) async fn rights(ctx: &AppContext, org: &OrgContext) -> Result<Redaction> {
    redaction(ctx, org).await.map_err(|e| {
        tracing::error!(error = %e, "ontology rights read failed");
        Error::InternalServerError
    })
}

/// [`masking`] for a route outside the ontology that shows titles.
pub(crate) async fn title_masking<T: serde::Serialize + ?Sized>(
    ctx: &AppContext,
    org: &OrgContext,
    v: &T,
) -> Result<Option<Masking>> {
    masking_for(ctx, org, v).await.map_err(|e| {
        tracing::error!(error = %e, "ontology masking failed");
        Error::InternalServerError
    })
}

/// `r` with the caller's masking applied.
async fn masked<T: serde::Serialize>(
    ctx: &AppContext,
    org: &OrgContext,
    r: onto::Result<T>,
    apply: impl Fn(&Masking, &mut T),
) -> onto::Result<T> {
    let mut v = r?;
    if let Some(m) = masking_for(ctx, org, &v).await? {
        apply(&m, &mut v);
    }
    Ok(v)
}

pub(crate) fn reply<T: serde::Serialize>(r: onto::Result<T>) -> Result<Response> {
    match r {
        Ok(v) => format::json(v),
        Err(e) => onto_error(e),
    }
}

fn created<T: serde::Serialize>(r: onto::Result<T>) -> Result<Response> {
    match r {
        Ok(v) => Ok((StatusCode::CREATED, format::json(v)).into_response()),
        Err(e) => onto_error(e),
    }
}

pub(crate) use super::pagination::PageQuery;

/// Pages an already computed list into the D14 envelope; `filters` are kept
/// in the `next`/`previous` links.
pub(crate) fn paged<T: serde::Serialize>(
    path: &str,
    filters: &[(String, String)],
    q: &PageQuery,
    r: onto::Result<Vec<T>>,
) -> Result<Response> {
    match r {
        Ok(rows) => super::pagination::paged(path, filters, q.page(), rows),
        Err(e) => onto_error(e),
    }
}

pub(crate) fn actor(org: &OrgContext) -> Actor {
    Actor {
        transitions: onto::TransitionRights::Grants(org.grants.clone()),
        performer: org.performer,
        ..Actor::manual(org.auth.user.id, org.role)
    }
}

/// Name of the caller, as a flow and a journal show it.
pub(crate) fn display_name(org: &OrgContext) -> String {
    let user = &org.auth.user;
    let name = user.full_name.clone().filter(|n| !n.trim().is_empty());
    name.unwrap_or_else(|| user.email.clone())
}

pub(crate) fn o2(ctx: &AppContext) -> Option<Client> {
    OpenobserveSettings::from_config(&ctx.config).map(|s| Client::new(&s))
}

pub(crate) fn parse_uuid(raw: &str) -> Result<Uuid> {
    Uuid::parse_str(raw).map_err(|_| {
        coded_error(
            StatusCode::NOT_FOUND,
            err_codes::ONTOLOGY_NOT_FOUND,
            "Not found in the ontology.",
            None,
        )
    })
}

// ─────────────────────────── types ───────────────────────────

#[utoipa::path(
    get,
    path = "/api/v1/ontology/types",
    tag = "ontology",
    operation_id = "ontology_types_list",
    summary = "List the object types",
    description = "Every object type visible to the organisation: the system types (version 0, native tables) and the org's own types, each with its live object count. Paginated (`limit`/`offset`). Any org member.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::ObjectTypeView>)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list_types(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let rules = onto::row_policies::rules_of(&ctx.db, org.org.id, org.auth.user.id).await?;
    let rows = types::list_for(&ctx.db, org.org.id, &rules).await;
    paged("/api/v1/ontology/types", &[], &q, rows)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/types/{key}",
    tag = "ontology",
    operation_id = "ontology_types_get",
    summary = "Get an object type",
    description = "One object type (system or org) by its key, at its current version. Any org member.",
    params(("key" = String, Path, description = "Type key (`[a-z][a-z0-9_]*`)")),
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectTypeView),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn get_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    let rules = onto::row_policies::rules_of(&ctx.db, org.org.id, org.auth.user.id).await?;
    let all = types::list_for(&ctx.db, org.org.id, &rules).await;
    reply(all.and_then(|t| {
        let found = t.into_iter().find(|t| t.def.key == key);
        found.ok_or(onto::OntologyError::NotFound)
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/types",
    tag = "ontology",
    operation_id = "ontology_types_create",
    summary = "Create an object type",
    description = "Creates an org object type (version 1) from `def`; `expected_version` is ignored. Org owner or admin only. Field errors come back as `field-invalid` (`errors.fields`).",
    request_body = pnex_core::ontology::api::ObjectTypeInput,
    responses(
        (status = 201, body = pnex_core::ontology::api::ObjectTypeView),
        (status = 400, description = "Invalid definition (field → token)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-already-exists` (key taken, system keys included)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<ObjectTypeInput>,
) -> Result<Response> {
    if let Err(e) = types::check_by_hand(&input.def, None) {
        return onto_error(e);
    }
    created(
        types::create(
            &ctx.db,
            org.org.id,
            &pnex_core::provenance::Provenance::manual(org.auth.user.id),
            &input.def,
            None,
        )
        .await,
    )
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/types/{key}",
    tag = "ontology",
    operation_id = "ontology_types_update",
    summary = "Publish a new version of an object type",
    description = "Replaces the definition of an org type with `def`, creating a new type version. A change that makes stored values wrong, or removes a property that holds some, is refused (`ontology-type-breaking`) unless `conversions` says what becomes of them: `cast`, `move`, `fill`, `drop`, `map` (rename values), `scale` (compute numbers in a new unit) or `keep` (the previous unit was a mistake), applied in order to the live objects, all or none. Only a person gives conversions. A change that converts values, or breaks or changes what names the type, needs `plan`: the `fingerprint` of `POST /ontology/types/{key}/plan` for the same body. The history keeps the previous values. `expected_version` (optimistic concurrency) must match the current version when set. A `lifecycle` left out of the type or of a property keeps the stored one. System types are read-only. Org owner or admin only. Only a person changes the transitions of a property that names who makes one (`by`).",
    params(("key" = String, Path, description = "Type key")),
    request_body = pnex_core::ontology::api::ObjectTypeInput,
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectTypeView),
        (status = 400, description = "Invalid definition (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-still-active` (args.kind = property, args.key): an active or deprecated property removed before its end date, `ontology-version-conflict` (args.current = current version), `ontology-type-breaking` (args.breaking: property, reason, count, examples), `ontology-type-plan-required`, `ontology-type-plan-stale`, `ontology-type-person` (it breaks a dependent and the caller is not a person), `ontology-type-locked` (args.types, args.reason), `ontology-system-read-only`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(raw): Json<serde_json::Value>,
) -> Result<Response> {
    let input = match types::input_of(&ctx.db, org.org.id, &key, raw).await {
        Ok(i) => i,
        Err(e) => return onto_error(e),
    };
    if let Err(e) = person_converts(&org, !input.conversions.is_empty()) {
        return onto_error(e);
    }
    if let Err(e) = types::check_performers(&ctx.db, org.org.id, org.performer, &input.def).await {
        return onto_error(e);
    }
    reply(
        types::change(
            &ctx.db,
            org.org.id,
            &plan_reader(&org),
            is_person(&org),
            &key,
            &pnex_core::provenance::Provenance::manual(org.auth.user.id),
            &input,
            None,
        )
        .await,
    )
}

pub(crate) fn plan_reader(org: &OrgContext) -> onto::type_plan::Reader<'_> {
    onto::type_plan::Reader {
        user_id: org.auth.user.id,
        grants: &org.grants,
        admin: onto::role_allows(&org.role, pnex_core::ontology::WriteRole::Admin),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/types/{key}/plan",
    tag = "ontology",
    operation_id = "ontology_types_plan",
    summary = "Plan a change of an object type",
    description = "What publishing `def` would do, computed without writing anything: the stored values that need a conversion, those the given `conversions` leave wrong, and what names the type (flows as deployed, rules, dashboards, live blocks of pages, applications, agents, imports, object sets), each `broken`, `changed` or `none`. What the caller may not see is counted in `hidden`, never named. Code and prompts are read as text: a property named there is `changed`, never `broken`. Send `fingerprint` back as `plan` to publish; it no longer holds once the version, a dependent or the lock changes. `expected_version` is optional. Org owner or admin only.",
    params(("key" = String, Path, description = "Type key")),
    request_body = pnex_core::ontology::api::ObjectTypeInput,
    responses(
        (status = 200, body = pnex_core::ontology::type_plan::TypePlan),
        (status = 400, description = "Invalid definition or conversion (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-version-conflict` (args.current = current version), or `ontology-still-active` (args.kind, args.key: an active property removed, D1447)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn plan_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(raw): Json<serde_json::Value>,
) -> Result<Response> {
    let input = match types::input_of(&ctx.db, org.org.id, &key, raw).await {
        Ok(i) => i,
        Err(e) => return onto_error(e),
    };
    reply(
        onto::type_plan::plan_checked(&ctx.db, org.org.id, &plan_reader(&org), &key, &input).await,
    )
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/types/{key}/propose",
    tag = "ontology",
    operation_id = "ontology_types_propose",
    summary = "Propose a change of an object type",
    description = "Files the change in `To validate` and publishes nothing, whoever asks: this is how an agent or a service account gets a change that converts values or breaks a dependent. Conversions are allowed. The proposal waits 7 days; its plan is computed again when a person decides. The same change on the same plan answers the proposal already filed. Org owner or admin only.",
    params(("key" = String, Path, description = "Type key")),
    request_body = pnex_core::ontology::api::ObjectTypeInput,
    responses(
        (status = 202, body = pnex_core::ontology::proposal::ProposalView),
        (status = 400, description = "Invalid definition or conversion (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-version-conflict` (args.current), `ontology-type-plan-stale`, `ontology-type-locked` (args.types, args.reason)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn propose_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(raw): Json<serde_json::Value>,
) -> Result<Response> {
    let input = match types::input_of(&ctx.db, org.org.id, &key, raw).await {
        Ok(i) => i,
        Err(e) => return onto_error(e),
    };
    let (who, by) = (plan_reader(&org), actor(&org));
    match onto::type_plan::propose(&ctx.db, org.org.id, &who, &by, &key, &input).await {
        Ok(v) => Ok((StatusCode::ACCEPTED, format::json(v)).into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/types/{key}/lock",
    tag = "ontology",
    operation_id = "ontology_types_lock",
    summary = "Lock or unlock an object type",
    description = "A locked type refuses any change that breaks stored values or a dependent, whoever asks, the upgrade of a pack included, and it cannot be deleted. There is no way around: remove the lock first. `reason` is required to lock and to unlock; both go to the journal of the organization. A person only, org owner or admin. A system type without a property of the organization cannot be locked.",
    params(("key" = String, Path, description = "Type key")),
    request_body = pnex_core::ontology::type_plan::TypeLockInput,
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectTypeView),
        (status = 400, description = "`field-invalid`: reason missing or too long", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-type-person`: an access key or an AI client, `ontology-system-read-only`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn lock_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(input): Json<pnex_core::ontology::type_plan::TypeLockInput>,
) -> Result<Response> {
    if !is_person(&org) {
        return onto_error(OntologyError::TypePerson);
    }
    let (org_id, user) = (org.org.id, org.auth.user.id);
    if let Err(e) = onto::type_plan::set_lock(&ctx.db, org_id, user, &key, &input).await {
        return onto_error(e);
    }
    reply(types::get(&ctx.db, org_id, &key).await)
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/types/{key}",
    tag = "ontology",
    operation_id = "ontology_types_delete",
    summary = "Delete an object type",
    description = "Deletes an org type that no live object or link type uses any more. System types cannot be deleted. Org owner or admin only. 204 with no body.",
    params(("key" = String, Path, description = "Type key")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-type-in-use`, `ontology-type-locked`, `ontology-system-read-only`, `ontology-still-active` (args.kind, args.key): only an experimental or a blocked type is deleted", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn delete_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    match types::delete(&ctx.db, org.org.id, &key).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/types/{key}/versions",
    tag = "ontology",
    operation_id = "ontology_types_versions",
    summary = "List the versions of an object type",
    description = "Every published definition of an org type with its creation date. Paginated (`limit`/`offset`). Any org member.",
    params(("key" = String, Path, description = "Type key"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::ObjectTypeVersionView>),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn type_versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let rows = types::versions(&ctx.db, org.org.id, &key).await;
    paged(
        &format!("/api/v1/ontology/types/{key}/versions"),
        &[],
        &q,
        rows,
    )
}

// ─────────────────────────── link types ───────────────────────────

#[utoipa::path(
    get,
    path = "/api/v1/ontology/link-types",
    tag = "ontology",
    operation_id = "ontology_link_types_list",
    summary = "List the link types",
    description = "Every link type visible to the organisation (system and org), with the types each one connects. Paginated (`limit`/`offset`). Any org member.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::LinkTypeView>)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list_link_types(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let rows = link_types::list(&ctx.db, org.org.id).await;
    paged("/api/v1/ontology/link-types", &[], &q, rows)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/link-types",
    tag = "ontology",
    operation_id = "ontology_link_types_create",
    summary = "Create a link type",
    description = "Creates an org link type (version 1). The body is the bare definition, not wrapped in `def`. Org owner or admin only.",
    request_body = pnex_core::ontology::LinkTypeDef,
    responses(
        (status = 201, body = pnex_core::ontology::api::LinkTypeView),
        (status = 400, description = "Invalid definition (field → token)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-already-exists`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create_link_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(def): Json<LinkTypeDef>,
) -> Result<Response> {
    created(link_types::create(&ctx.db, org.org.id, &def, None).await)
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/link-types/{key}",
    tag = "ontology",
    operation_id = "ontology_link_types_update",
    summary = "Publish a new version of a link type",
    description = "Replaces the definition of an org link type; `expected_version` must match the current version when set; a `lifecycle` left out keeps the stored one. A change that makes open links wrong is refused (`ontology-type-breaking`): `conversions` says what becomes of attribute values, and links outside a new cardinality or new end types must be closed first. Only a person gives conversions. System link types are read-only. Org owner or admin only.",
    params(("key" = String, Path, description = "Link type key")),
    request_body = pnex_core::ontology::api::LinkTypeInput,
    responses(
        (status = 200, body = pnex_core::ontology::api::LinkTypeView),
        (status = 400, description = "Invalid definition (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-version-conflict` (args.current), `ontology-type-breaking` (args.breaking), `ontology-system-read-only`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update_link_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(raw): Json<serde_json::Value>,
) -> Result<Response> {
    let input = match link_types::input_of(&ctx.db, org.org.id, &key, raw).await {
        Ok(i) => i,
        Err(e) => return onto_error(e),
    };
    if let Err(e) = person_converts(&org, !input.conversions.is_empty()) {
        return onto_error(e);
    }
    let by = format!("manual:{}", org.auth.user.id);
    reply(link_types::update(&ctx.db, org.org.id, &key, &by, &input).await)
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/link-types/{key}",
    tag = "ontology",
    operation_id = "ontology_link_types_delete",
    summary = "Delete a link type",
    description = "Deletes an org link type no link uses any more. System link types cannot be deleted. Org owner or admin only. 204 with no body.",
    params(("key" = String, Path, description = "Link type key")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-type-in-use`, `ontology-system-read-only`, `ontology-still-active` (args.kind, args.key): only an experimental or a blocked link type is deleted", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn delete_link_type(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    match link_types::delete(&ctx.db, org.org.id, &key).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

// ─────────────────────────── objects ───────────────────────────

#[utoipa::path(
    post,
    path = "/api/v1/ontology/objects",
    tag = "ontology",
    operation_id = "ontology_objects_create",
    summary = "Create an object",
    description = "Creates an object of an org type with a title and properties validated against the type; the change is journaled. Needs a writer role and the type's write role. System objects are created from their own pages, not here. Search first (`GET /search`, `POST /ontology/query`, `GET /ontology/external-ids`): the same thing must not exist twice.",
    params(ThroughApp),
    request_body = pnex_core::ontology::api::ObjectInput,
    responses(
        (status = 201, body = pnex_core::ontology::api::ObjectView, headers(("Sunset" = String, description = "The type is deprecated: from this date on it makes no new object (RFC 8594)"))),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-write-forbidden`, `app-out-of-scope`, `ontology-transition-forbidden` (args.property, args.to)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (unknown type)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-system-read-only`, `ontology-transition-refused` (args.property, args.to): the type declares initial values and this is not one, `ontology-retired` (args.kind, args.key): the type or a property is blocked", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(through): Query<ThroughApp>,
    Json(input): Json<ObjectInput>,
) -> Result<Response> {
    if let Some(app) = through.app {
        if let Err(e) =
            crate::services::apps::guard_type(&ctx.db, org.org.id, app, &input.type_key).await
        {
            return super::apps::app_error(e);
        }
    }
    let r: onto::Result<_> = changes::deferred(async {
        let txn = ctx.db.begin().await?;
        let v = objects::create(&txn, org.org.id, &actor(&org), &input).await?;
        txn.commit().await?;
        changes::flush();
        Ok(v)
    })
    .await;
    let sunset = match &r {
        Ok(_) => types::get(&ctx.db, org.org.id, &input.type_key)
            .await
            .ok()
            .and_then(|t| sunset_of(&t.def.lifecycle)),
        Err(_) => None,
    };
    let mut res = created(r)?;
    if let Some(v) = sunset {
        res.headers_mut()
            .insert(axum::http::header::HeaderName::from_static("sunset"), v);
    }
    Ok(res)
}

/// The end date of a deprecated type as an HTTP date (RFC 8594): a client is warned that
/// it makes no new object from that day on (D1447).
fn sunset_of(l: &pnex_core::ontology::lifecycle::Lifecycle) -> Option<axum::http::HeaderValue> {
    let pnex_core::ontology::lifecycle::Lifecycle::Deprecated { ends_on, .. } = l else {
        return None;
    };
    let at = ends_on.and_hms_opt(0, 0, 0)?.and_utc();
    axum::http::HeaderValue::from_str(&at.format("%a, %d %b %Y %H:%M:%S GMT").to_string()).ok()
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
struct InvokeBody {
    /// Action parameters by key, validated against the action's `params`.
    #[serde(default)]
    #[schema(value_type = Object)]
    params: serde_json::Map<String, serde_json::Value>,
}

/// Invokes an action of the object's type (D183): 202 with the flows it
/// was dispatched to, 409 `ontology-action-no-flow` when none listens.
#[utoipa::path(
    post,
    path = "/api/v1/ontology/objects/{id}/actions/{key}",
    tag = "ontology",
    operation_id = "ontology_objects_invoke_action",
    summary = "Invoke an action on an object",
    description = "Runs an action declared on the object's type. Its declared writes are applied first in one transaction, all or nothing; then the invocation is published to the deployed flows that hold a matching action trigger. Journaled in the object's history. Needs the type's write role; only a person runs an action that has declared writes: called by an AI client, nothing runs and `proposed` is true, the whole action waits in `To validate` as the proposal `invocation_id`, for 7 days. Answers 202 with the flows it was dispatched to, the links opened and closed, and `flows_unreached` when the writes are done but the flows could not be reached.",
    params(
        ("id" = String, Path, format = "uuid", description = "Object id (UUID)"),
        ("key" = String, Path, description = "Action key declared on the type"),
        ThroughApp
    ),
    request_body = InvokeBody,
    responses(
        (status = 202, body = pnex_core::ontology::action::ActionInvocation),
        (status = 400, description = "Invalid parameter (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-write-forbidden`, `app-out-of-scope`, `marking-required`: the object carries a marking the caller is not cleared for", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (object or action)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-action-refused` (args.refused: message of each condition that does not hold), `ontology-action-no-flow`: no declared write and no deployed flow handles the action, or any refusal of an object or link write", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`ontology-action-unavailable`: the action bus is down, nothing was sent", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn invoke_action(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, key)): Path<(String, String)>,
    Query(through): Query<ThroughApp>,
    Json(body): Json<InvokeBody>,
) -> Result<Response> {
    if let Some(app) = through.app {
        let guard = match objects::find(&ctx.db, org.org.id, parse_uuid(&id)?).await {
            Ok(o) => {
                crate::services::apps::guard_action(&ctx.db, org.org.id, app, &o.type_key, &key)
                    .await
            }
            Err(e) => return onto_error(e),
        };
        if let Err(e) = guard {
            return super::apps::app_error(e);
        }
    }
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    let by = display_name(&org);
    let valkey = crate::services::shared_valkey::conn(&ctx.config).await;
    match onto::actions::invoke(
        &ctx.db,
        valkey,
        org.org.id,
        &actor(&org),
        &by,
        id,
        &key,
        &body.params,
        None,
    )
    .await
    {
        Ok(v) => Ok((StatusCode::ACCEPTED, format::json(v)).into_response()),
        Err(e) => onto_error(e),
    }
}

/// Asks for an action: nothing runs until a person accepts it.
#[utoipa::path(
    post,
    path = "/api/v1/ontology/objects/{id}/actions/{key}/ask",
    tag = "ontology",
    operation_id = "ontology_objects_ask_action",
    summary = "Ask for an action on an object",
    description = "Files one proposal for a whole action and runs nothing, whoever asks: this is how a service account starts an action. `invocation_id` is the id of the proposal, which waits 7 days in `To validate`; a person accepts it with their own rights, while the object and the action are as asked. The same request answers the proposal still open, or the one a person refused until it expires. The conditions on the object and the parameters are checked now, those on the person when they accept. Needs `ontology.actions:ask`.",
    params(
        ("id" = String, Path, format = "uuid", description = "Object id (UUID)"),
        ("key" = String, Path, description = "Action key declared on the type")
    ),
    request_body = InvokeBody,
    responses(
        (status = 202, body = pnex_core::ontology::action::ActionInvocation),
        (status = 400, description = "Invalid parameter (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `marking-required`: the object carries a marking the caller is not cleared for", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (object or action)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-action-refused` (args.refused: message of each condition that does not hold), `ontology-action-no-flow`: no declared write and no deployed flow handles the action, `ontology-asks-full` (args.cap): too many actions of this caller wait for a person", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn ask_action(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, key)): Path<(String, String)>,
    Json(body): Json<InvokeBody>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    match onto::actions::ask(&ctx.db, org.org.id, &actor(&org), id, &key, &body.params).await {
        Ok(v) => Ok((StatusCode::ACCEPTED, format::json(v)).into_response()),
        Err(e) => onto_error(e),
    }
}

/// The dry run of an action: nothing is written nor sent.
#[utoipa::path(
    post,
    path = "/api/v1/ontology/objects/{id}/actions/{key}/check",
    tag = "ontology",
    operation_id = "ontology_objects_check_action",
    summary = "Check an action without running it",
    description = "Dry run of an action: the conditions that do not hold, the properties it would set, the links it would open and close, the deployed flows that would run. Nothing is written nor sent. Needs the type's write role.",
    params(
        ("id" = String, Path, format = "uuid", description = "Object id (UUID)"),
        ("key" = String, Path, description = "Action key declared on the type")
    ),
    request_body = InvokeBody,
    responses(
        (status = 200, body = pnex_core::ontology::action_write::ActionCheck),
        (status = 400, description = "Invalid parameter (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-write-forbidden`, `marking-required`: the object carries a marking the caller is not cleared for", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (object or action)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn check_action(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, key)): Path<(String, String)>,
    Json(body): Json<InvokeBody>,
) -> Result<Response> {
    let (id, actor) = (parse_uuid(&id)?, actor(&org));
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    reply(onto::actions::dry_run(&ctx.db, org.org.id, &actor, id, &key, &body.params).await)
}

/// Takes back the declared writes of an action (D1439).
#[utoipa::path(
    post,
    path = "/api/v1/ontology/action-runs/{id}/undo",
    tag = "ontology",
    operation_id = "ontology_action_runs_undo",
    summary = "Undo an action",
    description = "Takes back the declared writes of an action: the previous values in a new version, the links it opened closed, those it closed opened again. All or nothing. Only the person who ran the action, or an org owner or admin, with the rights the action needs now. Messages and effects of its flows are not taken back. 204 with no body.",
    params(("id" = String, Path, format = "uuid", description = "`invocation_id` the action answered")),
    responses(
        (status = 204, description = "Undone"),
        (status = 403, description = "`ontology-write-forbidden`: neither the author nor an admin, or a machine", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (run or object)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-action-changed-since`: the object or a link changed since, or the action was undone already", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn undo_action(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    match onto::action_run::undo(&ctx.db, org.org.id, &actor(&org), id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}",
    tag = "ontology",
    operation_id = "ontology_objects_get",
    summary = "Get an object",
    description = "One object of the organisation (system or org type) with its properties and version. With `as_of`, the title and properties known at that instant (`properties_as_of`: `exact`, or `unknown` when the history does not reach it and the current ones are returned); 404 when the object's own `known_at` is later. Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID); a malformed id answers 404"), ObjectAsOf),
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectView),
        (status = 400, description = "Invalid `as_of` (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn get_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<ObjectAsOf>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    let at = match onto::parse_instant("as_of", q.as_of.as_deref()) {
        Ok(at) => at,
        Err(e) => return onto_error(e),
    };
    let mut r = match at {
        Some(at) => objects::get_as_of(&ctx.db, org.org.id, id, at).await,
        None => {
            let mut r = objects::get(&ctx.db, org.org.id, id).await;
            if let Some(v) = r.as_mut().ok().filter(|_| org.can("pois:read")) {
                if let Err(e) = objects::join_positions(&ctx.db, org.org.id, &mut [v]).await {
                    return onto_error(e);
                }
            }
            r
        }
    };
    if let Ok(v) = r.as_mut() {
        if let Err(e) = with_derived(&ctx, &org, v, at).await {
            return onto_error(e);
        }
    }
    reply(masked(&ctx, &org, r, |Masking(m, s), v| m.object(s, v)).await)
}

/// Every derived value of the object's type (D1444) and its composed links (D1451), with the
/// rights of the reader.
async fn with_derived(
    ctx: &AppContext,
    org: &OrgContext,
    v: &mut pnex_core::ontology::api::ObjectView,
    at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
) -> onto::Result<()> {
    let s = onto::schema(&ctx.db, org.org.id).await?;
    let Ok(id) = uuid::Uuid::parse_str(&v.id) else {
        return Ok(());
    };
    let composed = s.links.iter().any(|(l, _, _)| !l.path.is_empty());
    let derived = s
        .object_type(&v.type_key)
        .is_some_and(|t| !t.derived.is_empty());
    if !composed && !derived {
        return Ok(());
    }
    let hide = redaction(ctx, org).await?;
    if composed {
        v.composed =
            onto::composed::of_object(&ctx.db, org.org.id, &s, &v.type_key, id, at, &hide).await?;
    }
    let Some(t) = s.object_type(&v.type_key).filter(|t| !t.derived.is_empty()) else {
        return Ok(());
    };
    let keys: Vec<String> = t.derived.iter().map(|d| d.key.clone()).collect();
    let mut values = onto::derived::values(
        &ctx.db,
        org.org.id,
        &s,
        &v.type_key,
        &keys,
        &[id],
        at,
        &hide,
    )
    .await?;
    v.derived = values.remove(&v.id).unwrap_or_default();
    Ok(())
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/objects/{id}",
    tag = "ontology",
    operation_id = "ontology_objects_update",
    summary = "Update an object",
    description = "Replaces the title and properties of an object (for a system object, only the org's extra properties are writable). What the caller may not read stays as stored. `expected_version` must match the current version when set. Journaled. Needs a writer role and the type's write role. A change of an enum value follows the transitions the type declares: one that asks for approvals writes nothing and answers 202 with the proposal that carries the whole change.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), ThroughApp),
    request_body = pnex_core::ontology::api::ObjectInput,
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectView),
        (status = 202, description = "The transition asks for approvals: nothing is written, the change waits as this proposal", body = pnex_core::ontology::proposal::ProposalFiled),
        (status = 400, description = "Invalid field (field → token), `required` for a property the transition requires", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-write-forbidden`, `app-out-of-scope`, `marking-required`: the object carries a marking the caller is not cleared for, or `ontology-transition-forbidden` (args.property, args.to): the transition needs a permission or a role the caller lacks", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-retired` (args.kind, args.key): a first value in a blocked property, `ontology-version-conflict` (args.current), `ontology-system-read-only`, `ontology-erased` (an erased object is a read-only shell), `ontology-transition-refused` (args.property, args.from, args.to): no declared transition goes there, or `proposal-decided`: the same change was refused on this version", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(through): Query<ThroughApp>,
    Json(mut input): Json<ObjectInput>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(app) = through.app {
        let guard = match objects::find(&ctx.db, org.org.id, id).await {
            Ok(o) => crate::services::apps::guard_type(&ctx.db, org.org.id, app, &o.type_key).await,
            Err(e) => return onto_error(e),
        };
        if let Err(e) = guard {
            return super::apps::app_error(e);
        }
    }
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    let kept: onto::Result<()> = async {
        if let Some(Masking(m, s)) = masking(&ctx, &org).await? {
            let stored = objects::get(&ctx.db, org.org.id, id).await?;
            m.keep_hidden(&s, &stored, &mut input);
        }
        Ok(())
    }
    .await;
    if let Err(e) = kept {
        return onto_error(e);
    }
    let r = objects::update(&ctx.db, org.org.id, &actor(&org), id, &input).await;
    // `keep_hidden` restored what the caller cannot read: never send it back.
    reply(masked(&ctx, &org, r, |Masking(m, s), v| m.object(s, v)).await)
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/objects/{id}",
    tag = "ontology",
    operation_id = "ontology_objects_archive",
    summary = "Archive an object",
    description = "Archives an org object: sets its `valid_to` (history kept) and drops its labels and containment like any deleted resource. System objects are archived from their own pages. Journaled. Needs a writer role and the type's write role. 204 with no body.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)")),
    responses(
        (status = 204, description = "Archived"),
        (status = 403, description = "`ontology-write-forbidden`, or `marking-required`: the object carries a marking the caller is not cleared for", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-system-read-only`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn archive_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    let r: onto::Result<()> = changes::deferred(async {
        let txn = ctx.db.begin().await?;
        objects::archive(&txn, org.org.id, &actor(&org), id).await?;
        txn.commit().await?;
        changes::flush();
        Ok(())
    })
    .await;
    match r {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/resolve/{kind}/{native_key}",
    tag = "ontology",
    operation_id = "ontology_resolve",
    summary = "Resolve a native row to its object",
    description = "Finds the ontology object that mirrors a native row of a system type (e.g. a device registry id), to reach its links and history. Any org member.",
    params(
        ("kind" = String, Path, description = "System type key (e.g. `device`)"),
        ("native_key" = String, Path, description = "Key of the native row (device id, media id…)")
    ),
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectView),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn resolve(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((kind, native_id)): Path<(String, String)>,
) -> Result<Response> {
    let s = onto::schema(&ctx.db, org.org.id)
        .await
        .map_err(|_| Error::InternalServerError)?;
    let r = match objects::find_by_native(&ctx.db, org.org.id, &kind, &native_id).await {
        Ok(o) => in_rows(&ctx, &org, o.id)
            .await
            .map(|_| objects::view(&o, &s)),
        Err(e) => Err(e),
    };
    reply(masked(&ctx, &org, r, |Masking(m, s), v| m.object(s, v)).await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/objects/{id}/erase",
    tag = "ontology",
    operation_id = "ontology_objects_erase",
    summary = "Erase the personal data of an object",
    description = "Removes the properties, link attributes and title the schema classifies personal or sensitive, and keeps the object as an empty shell so the links and provenance of other objects hold (crm.md D446). A person also enters the org's opposition list (its name at each of its accounts, its profile addresses), its captured profile texts are deleted and the identifiers it uses are erased with it. Its history is then read redacted. Irreversible; an object already erased is returned as is. Needs the delete permission and the type's write role.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)")),
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectView),
        (status = 403, description = "`ontology-write-forbidden`, or `marking-required`: a clearance is missing for a marking of the object", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn erase_object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, id).await {
        return refused;
    }
    let r = onto::erase::erase(&ctx, org.org.id, &actor(&org), id).await;
    reply(masked(&ctx, &org, r, |Masking(m, s), v| m.object(s, v)).await)
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ObjectAsOf {
    /// RFC 3339: the object as known at that instant (D900).
    as_of: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct LinksQuery {
    /// RFC 3339: links as known at that instant (D913), valid at `valid_at`
    /// (default `as_of`); a link recorded later is absent.
    as_of: Option<String>,
    /// RFC 3339: links valid at that instant in the world (D912). Alone,
    /// what is known today about that instant.
    valid_at: Option<String>,
    /// true: closed links too (the whole history).
    history: Option<bool>,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/links",
    tag = "ontology",
    operation_id = "ontology_objects_links",
    summary = "List the links of an object",
    description = "Links where the object is source or target, valid at `valid_at` as known at `as_of` (both default now; `valid_at` defaults to `as_of`): a link recorded after `as_of` is absent, a closing recorded later is not seen, `history: partial` marks a state taken over at the versioning migration. `history=true` lists every link ever (as known at `as_of` when given). Paginated (`limit`/`offset`). Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), LinksQuery, PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::LinkView>),
        (status = 400, description = "Invalid `as_of` or `valid_at` (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_links(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<LinksQuery>,
    Query(page): Query<PageQuery>,
) -> Result<Response> {
    if let Err(e) = in_rows(&ctx, &org, parse_uuid(&id)?).await {
        return onto_error(e);
    }
    let as_of = match onto::parse_instant("as_of", q.as_of.as_deref()) {
        Ok(t) => t,
        Err(e) => return onto_error(e),
    };
    let valid_at = match onto::parse_instant("valid_at", q.valid_at.as_deref()) {
        Ok(t) => t,
        Err(e) => return onto_error(e),
    };
    let history = q.history.unwrap_or(false);
    let rows = links::for_object(
        &ctx.db,
        org.org.id,
        parse_uuid(&id)?,
        as_of,
        valid_at,
        history,
    )
    .await;
    let rows = masked(&ctx, &org, rows, |Masking(m, s), rows| m.links(s, rows)).await;
    let mut filters = vec![("history".to_string(), history.to_string())];
    if let Some(t) = q.as_of {
        filters.push(("as_of".to_string(), t));
    }
    if let Some(t) = q.valid_at {
        filters.push(("valid_at".to_string(), t));
    }
    paged(
        &format!("/api/v1/ontology/objects/{id}/links"),
        &filters,
        &page,
        rows,
    )
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct GraphQuery {
    /// Hops from the object (graph: 1–2, default 1; impact: 1–4, default 4).
    depth: Option<u32>,
    /// Impact only: walk the links backwards (what this object depends on).
    upstream: Option<bool>,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/graph",
    tag = "ontology",
    operation_id = "ontology_objects_graph",
    summary = "Get the neighbourhood graph of an object",
    description = "Objects within `depth` hops (clamped to 1–2) through open links, and the links among them. `truncated` is true when the walk stopped at its cap of 5,000 links: more links exist than shown. `upstream` is ignored here. Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), GraphQuery),
    responses(
        (status = 200, body = pnex_core::ontology::api::Neighborhood),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_graph(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<GraphQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    let r = match in_rows(&ctx, &org, id).await {
        Ok(rules) => {
            let depth = q.depth.unwrap_or(1);
            graph::neighborhood(&ctx.db, org.org.id, id, depth, &rules).await
        }
        Err(e) => Err(e),
    };
    reply(masked(&ctx, &org, r, |Masking(m, s), n| m.neighborhood(s, n)).await)
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct HierarchyQuery {
    /// Hierarchy key (default: the one that starts above an object of this type, else the
    /// first one of the installed packs).
    key: Option<String>,
    /// RFC 3339: links as known and valid at this instant, node titles and
    /// properties as recorded then (D913, D900). Default now.
    at: Option<String>,
    /// RFC 3339: links valid at that instant in the world (D912), as known
    /// at `at` (default `at`). Alone: what is known today about it.
    valid_at: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/hierarchy",
    tag = "ontology",
    operation_id = "ontology_objects_hierarchy",
    summary = "Get the hierarchy tree under an object",
    description = "Tree computed on the links a hierarchy of an installed pack declares (depth ≤ 6, 500 nodes), links valid at `valid_at` as known at `at` (both default now; `valid_at` defaults to `at`; a link recorded later is absent), node titles and properties as recorded then for packs with a history. A node with several parents appears under each, with the others in `also_under`. A hierarchy that climbs (`up`) starts at the top of what the object belongs to and marks the object `current`; `inherited` lists the links its ancestors hold for it, `around` its own links and the objects it shares them with. Lists the installed hierarchies too. Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), HierarchyQuery),
    responses(
        (status = 200, body = pnex_core::ontology::api::HierarchyView),
        (status = 400, description = "Invalid `at` or `valid_at` (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_hierarchy(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<HierarchyQuery>,
) -> Result<Response> {
    if let Err(e) = in_rows(&ctx, &org, parse_uuid(&id)?).await {
        return onto_error(e);
    }
    let at = match onto::parse_instant("at", q.at.as_deref()) {
        Ok(t) => t,
        Err(e) => return onto_error(e),
    };
    let valid_at = match onto::parse_instant("valid_at", q.valid_at.as_deref()) {
        Ok(t) => t,
        Err(e) => return onto_error(e),
    };
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    let r = onto::hierarchy::tree(
        &ctx.db,
        org.org.id,
        parse_uuid(&id)?,
        q.key.as_deref(),
        at,
        valid_at,
        hide,
    )
    .await;
    reply(masked(&ctx, &org, r, |Masking(m, s), h| m.hierarchy(s, h)).await)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/impact",
    tag = "ontology",
    operation_id = "ontology_objects_impact",
    summary = "List the objects impacted by an object",
    description = "Objects reachable from the object through open links within `depth` hops (1–4, default 4): downstream by default, upstream with `upstream=true`. `truncated` is true when the walk stopped at its cap of 5,000 links: the list is incomplete. Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), GraphQuery),
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectImpact),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_impact(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<GraphQuery>,
) -> Result<Response> {
    let depth = q
        .depth
        .unwrap_or(4)
        .clamp(1, pnex_core::ontology::api::MAX_HOPS as u32);
    let id = parse_uuid(&id)?;
    let r = match in_rows(&ctx, &org, id).await {
        Ok(rules) => {
            let upstream = q.upstream.unwrap_or(false);
            graph::impact(&ctx.db, org.org.id, id, upstream, depth, &rules).await
        }
        Err(e) => Err(e),
    };
    reply(masked(&ctx, &org, r, |Masking(m, s), i| m.refs(s, &mut i.objects)).await)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/pages",
    tag = "ontology",
    operation_id = "ontology_objects_pages_list",
    summary = "List the pages that cite an object",
    description = "Pages of the org that mention this object, most recently edited first, each with the text around the mentions, paginated (`limit`/`offset`). Refreshed a few seconds after an edit. A page the caller is not cleared for is left out; an object they are not cleared for answers 404. Needs `docs:read`.",
    params(("id" = String, Path, format = "uuid", description = "Object id"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pages::DocReference>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_mentions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    let object = match objects::get(&ctx.db, org.org.id, id).await {
        Ok(o) => o,
        Err(e) => return onto_error(e),
    };
    let hidden = super::docs::hidden(&ctx.db, org.org.id, org.auth.user.id).await?;
    if hidden.contains(&id) {
        return onto_error(OntologyError::NotFound);
    }
    // A page is an object too: it is also cited by a link to its page id.
    let page_id = if object.type_key == pnex_core::resources::KIND_DOC {
        object.native_id.parse().unwrap_or_default()
    } else {
        Uuid::nil()
    };
    let page = super::pagination::PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let (count, results) = crate::services::pages::links::backlinks(
        &ctx.db,
        org.org.id,
        page_id,
        id,
        &hidden,
        page.limit,
        page.offset,
    )
    .await
    .map_err(|e| {
        tracing::warn!(object_id = %id, error = %e, "pages: mentions of an object not read");
        Error::InternalServerError
    })?;
    let path = format!("/api/v1/ontology/objects/{id}/pages");
    Ok(format::json(super::pagination::envelope(
        &path,
        &[],
        page,
        count,
        results,
    ))
    .into_response())
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/objects/{id}/pages",
    tag = "ontology",
    operation_id = "ontology_objects_pages_create",
    summary = "Create a page from a template, filled from an object",
    description = "Creates a page from an installed pack's template whose subject is the object's type (an account plan, a competitor sheet, a meeting preparation): its placeholders are filled with the object, its open links and its hierarchies as of now, then the page is linked to the object. The page is a snapshot, edited freely afterwards. Needs the right to write pages, and to write the object's type for the link.",
    params(("id" = String, Path, format = "uuid", description = "Object id")),
    request_body = pnex_core::ontology::api::ObjectPageInput,
    responses(
        (status = 201, body = pnex_core::pages::DocSummary),
        (status = 400, description = "Unknown template for this type, or title too long (`field-invalid`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, or `ontology-write-forbidden` by the type's write role", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_page(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<pnex_core::ontology::api::ObjectPageInput>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    created(
        onto::cases::pages::from_object(&ctx.db, org.org.id, &actor(&org), id, &input, hide).await,
    )
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct PathQuery {
    /// Start object id (UUID).
    from: Option<String>,
    /// End object id (UUID).
    to: Option<String>,
    /// Link type keys the path may follow, comma-separated (at most 20);
    /// all when absent. An introduction path follows the links between
    /// people: `knows,recommended,employs,manages,member_of`.
    links: Option<String>,
    /// Instead of `from`: every object at the source of an open link of
    /// these types, comma-separated (`follows_account` = the team that
    /// follows accounts); the shortest path from any of them wins (D338).
    from_links: Option<String>,
    /// Read the records joined by open `same_as` links as one entity: going
    /// from one to the other costs no hop, whatever `links` says (D1404).
    resolve_identity: Option<bool>,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/path",
    tag = "ontology",
    operation_id = "ontology_path",
    summary = "Find a path between two objects",
    description = "Shortest chain of open links, followed in either direction, within 4 hops, from `from` or from the nearest object at the source of an open link of a `from_links` type (several starts), along the given link types only when `links` is set: the objects along it, ends included. With `resolve_identity`, the records of one real entity count as one object: the path shows the records it goes through. 404 when there is no such path. When the search stops at its cap, `truncated` is true on a path found (a shorter one may exist), and no path found gives 503 rather than a false 404. Any org member.",
    params(PathQuery),
    responses(
        (status = 200, body = pnex_core::ontology::api::ObjectPath),
        (status = 400, description = "Missing `from` (or `from_links`) or `to`, or more than 20 `links` (`field-invalid`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (malformed or unknown id, or no path)", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`ontology-path-incomplete`: the search stopped at its cap before finding a path; `server-busy`: too many searches at once, retry", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn path(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PathQuery>,
) -> Result<Response> {
    let depth = pnex_core::ontology::api::MAX_HOPS as u32;
    let keys = |raw: &Option<String>| -> Vec<String> {
        raw.as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    };
    let (links, from_links) = (keys(&q.links), keys(&q.from_links));
    for (field, list) in [("links", &links), ("from_links", &from_links)] {
        if list.len() > 20 || list.iter().any(|l| l.len() > 64) {
            return onto_error(onto::invalid(field, err_codes::FIELD_INVALID));
        }
    }
    let Some(to) = q.to else {
        return onto_error(onto::invalid("to", err_codes::FIELD_REQUIRED));
    };
    let to = parse_uuid(&to)?;
    let same = q.resolve_identity.unwrap_or(false);
    let rules = match in_rows(&ctx, &org, to).await {
        Ok(rules) => rules,
        Err(e) => return onto_error(e),
    };
    let _slot = crate::services::compute_limits::path_search()
        .acquire()
        .await?;
    let r = match (q.from, from_links.is_empty()) {
        (Some(from), _) => {
            if let Err(e) = in_rows(&ctx, &org, parse_uuid(&from)?).await {
                return onto_error(e);
            }
            graph::path(
                &ctx.db,
                org.org.id,
                parse_uuid(&from)?,
                to,
                depth,
                &links,
                same,
                &rules,
            )
            .await
        }
        (None, false) => {
            graph::path_from_any(
                &ctx.db,
                org.org.id,
                &from_links,
                to,
                depth,
                &links,
                same,
                &rules,
            )
            .await
        }
        (None, true) => return onto_error(onto::invalid("from", err_codes::FIELD_REQUIRED)),
    };
    reply(masked(&ctx, &org, r, |Masking(m, s), p| m.refs(s, &mut p.path)).await)
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ObservationsQuery {
    /// One metric only.
    metric: Option<String>,
    /// The values as known at this instant (RFC 3339); default now.
    #[param(format = DateTime)]
    as_of: Option<String>,
    /// Also the values whose publication date is lost. Default: true
    /// without `as_of`, false with it.
    include_backfilled: Option<bool>,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/observations",
    tag = "ontology",
    operation_id = "ontology_objects_observations",
    summary = "Read the dated values of an object",
    description = "Values read from primary sources for this object (reported figures of a company, a macroeconomic series), latest period first. For each period, the last value known at `as_of`: a restated figure does not rewrite what was known before. Paginated (`limit`/`offset`). Any org member.",
    params(
        ("id" = String, Path, format = "uuid", description = "Object id (UUID)"),
        ObservationsQuery,
        PageQuery
    ),
    responses(
        (status = 200, body = pnex_core::pagination::Paginated<pnex_core::ontology::api::ObservationView>),
        (status = 400, description = "Invalid `as_of` (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_observations(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<ObservationsQuery>,
    Query(page): Query<PageQuery>,
) -> Result<Response> {
    if let Err(e) = in_rows(&ctx, &org, parse_uuid(&id)?).await {
        return onto_error(e);
    }
    let as_of = match onto::parse_instant("as_of", q.as_of.as_deref()) {
        Ok(t) => t,
        Err(e) => return onto_error(e),
    };
    let object = parse_uuid(&id)?;
    if let Err(e) = objects::find(&ctx.db, org.org.id, object).await {
        return onto_error(e);
    }
    let rows = crate::services::markets::read(
        &ctx.db,
        org.org.id,
        object,
        q.metric.as_deref(),
        as_of,
        q.include_backfilled,
    )
    .await
    .map_err(OntologyError::from);
    let mut filters = Vec::new();
    if let Some(m) = q.metric {
        filters.push(("metric".to_string(), m));
    }
    if let Some(t) = q.as_of {
        filters.push(("as_of".to_string(), t));
    }
    if let Some(b) = q.include_backfilled {
        filters.push(("include_backfilled".to_string(), b.to_string()));
    }
    paged(
        &format!("/api/v1/ontology/objects/{id}/observations"),
        &filters,
        &page,
        rows,
    )
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct SeriesQuery {
    /// `5m` | `15m` | `30m` | `1h` | `6h` | `24h` (default) | `7d` | `30d`.
    window: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/series/{property}",
    tag = "ontology",
    operation_id = "ontology_objects_series",
    summary = "Read the time series of an object property",
    description = "Recomposes a `series` property over the window from the telemetry of every device that measured it (`measures` links), segment by segment, so a sensor replacement does not break the curve. Empty points when telemetry is unavailable. Any org member.",
    params(
        ("id" = String, Path, format = "uuid", description = "Object id (UUID)"),
        ("property" = String, Path, description = "Key of a `series` property of the object's type"),
        SeriesQuery
    ),
    responses(
        (status = 200, body = pnex_core::ontology::api::SeriesView),
        (status = 400, description = "Invalid `window` or property (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_series(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, property)): Path<(String, String)>,
    Query(q): Query<SeriesQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    let s = match onto::schema(&ctx.db, org.org.id).await {
        Ok(s) => s,
        Err(e) => return onto_error(e.into()),
    };
    let object = match objects::find(&ctx.db, org.org.id, id).await {
        Ok(o) => o,
        Err(e) => return onto_error(e),
    };
    let client = o2(&ctx);
    reply(
        series::read(
            &ctx.db,
            client.as_ref(),
            org.org.id,
            &s,
            &object,
            &property,
            q.window.as_deref().unwrap_or("24h"),
        )
        .await,
    )
}

/// `GET /api/v1/ontology/objects/{id}/bindings` — current sensor of each
/// bound series property (type dashboards, D187).
#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/bindings",
    tag = "ontology",
    operation_id = "ontology_objects_bindings",
    summary = "List the current sensors of an object",
    description = "For each `series` property bound by an open `measures` link: the telemetry `device_id` label and metric that feed it now (what a type dashboard reads). Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::SeriesBinding>),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_bindings(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    if let Err(e) = objects::find(&ctx.db, org.org.id, id).await {
        return onto_error(e);
    }
    let rows = series::current_bindings(&ctx.db, org.org.id, id).await;
    paged(
        &format!("/api/v1/ontology/objects/{id}/bindings"),
        &[],
        &q,
        rows,
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/changes",
    tag = "ontology",
    operation_id = "ontology_objects_changes",
    summary = "Get the change history of an object",
    description = "The last 200 changes of the object (create, update, archive, link open/close, action invocations) from the change journal, newest first, with before/after values. Paginated (`limit`/`offset`). 503 `ontology-changes-unavailable` when the journal cannot be read. Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::ChangeView>),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`ontology-changes-unavailable`: the change journal cannot be read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_changes(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    let erased = match objects::find(&ctx.db, org.org.id, id).await {
        Ok(o) => o.erased_at.is_some(),
        Err(e) => return onto_error(e),
    };
    let rows = match changes::history(&ctx, org.org.id, &id.to_string(), 200).await {
        Ok(Some(rows)) => rows,
        Ok(None) => return Err(changes_unavailable()),
        Err(e) => {
            tracing::warn!("object changes read failed: {e}");
            return Err(changes_unavailable());
        }
    };
    // The history of an erased object never shows what was erased (D446).
    let rows = match erased {
        true => onto::schema(&ctx.db, org.org.id)
            .await
            .map_err(Into::into)
            .map(|s| {
                let mut rows = rows;
                rows.iter_mut().for_each(|c| Redaction::ALL.change(&s, c));
                rows
            }),
        false => {
            masked(&ctx, &org, Ok(rows), |Masking(m, s), rows| {
                rows.iter_mut().for_each(|c| m.change(s, c))
            })
            .await
        }
    };
    paged(
        &format!("/api/v1/ontology/objects/{id}/changes"),
        &[],
        &q,
        rows,
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/objects/{id}/evidence",
    tag = "ontology",
    operation_id = "ontology_objects_evidence",
    summary = "List the evidence of an object",
    description = "The media proving the object (external-apps.md D437), reached through link types declared `evidence`, two hops at most (a finding, the page it was seen in, the parts of that page's web proof), open links only. Each item gives the media id to download (`GET /media/{id}/content`, `media:read`), its current version and SHA-256, the link types followed, and for a web proof part the proof's seal (sequence, manifest SHA-256, previous seal). Paginated (`limit`/`offset`). Any org member.",
    params(("id" = String, Path, format = "uuid", description = "Object id (UUID)"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::EvidenceItem>),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object_evidence(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Err(e) = in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    paged(
        &format!("/api/v1/ontology/objects/{id}/evidence"),
        &[],
        &q,
        crate::services::ontology::evidence::of(&ctx.db, org.org.id, id).await,
    )
}

fn changes_unavailable() -> Error {
    coded_error(
        StatusCode::SERVICE_UNAVAILABLE,
        err_codes::ONTOLOGY_CHANGES_UNAVAILABLE,
        "The change journal cannot be read.",
        None,
    )
}

// ─────────────────────────── links ───────────────────────────

/// Refuses a link with an end out of the caller's rows as one that does not exist: link ids
/// follow one another, so anybody can guess one (D1442).
pub(crate) async fn link_in_rows(ctx: &AppContext, org: &OrgContext, id: i64) -> onto::Result<()> {
    let edge = resource_edges::Entity::find_by_id(id)
        .filter(resource_edges::Column::OrgId.eq(org.org.id))
        .one(&ctx.db)
        .await?
        .ok_or(onto::OntologyError::NotFound)?;
    for end in [edge.source_object_id, edge.target_object_id]
        .into_iter()
        .flatten()
    {
        in_rows(ctx, org, end).await?;
    }
    Ok(())
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/links",
    tag = "ontology",
    operation_id = "ontology_links_create",
    summary = "Create a link between two objects",
    description = "Opens a link of `link_type` from `source_id` to `target_id`, starting at `valid_from` (default now; may be in the past). With `valid_to` (after `valid_from`, not in the future) the link is written closed, as history, even while the same pair has an open link; cardinalities bind open links only. Checks the link type allows these object types and its cardinality. Journaled on both ends. Needs a writer role. Read the allowed link types first (`GET /ontology/link-types`) and the open links of the source (`GET /ontology/objects/{id}/links`): an existing link is updated, not created again.",
    request_body = pnex_core::ontology::api::LinkInput,
    responses(
        (status = 201, body = pnex_core::ontology::api::LinkView),
        (status = 400, description = "Invalid field (field → token), or `ontology-link-not-allowed`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-write-forbidden`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (link type or object)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-retired` (args.kind, args.key): the link type is blocked, `ontology-link-cardinality` (an open link already takes this place), `ontology-identity-conflict` (`same_as` and `different_from` would contradict each other), `ontology-identity-person` (only a person may write this `same_as`), `ontology-already-exists`, `ontology-erased` (an end was erased), `prospecting-opposed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create_link(
    State(ctx): State<AppContext>,
    org: OrgContext,
    mcp: Option<axum::Extension<crate::services::mcp::FromMcp>>,
    Json(input): Json<LinkInput>,
) -> Result<Response> {
    for end in [&input.source_id, &input.target_id] {
        if let Ok(id) = Uuid::parse_str(end) {
            if let Err(e) = in_rows(&ctx, &org, id).await {
                return onto_error(e);
            }
        }
    }
    let mut actor = actor(&org);
    // A model wrote it, not the person whose key it holds (D1405).
    if mcp.is_some() && input.link_type == pnex_core::ontology::REL_SAME_AS {
        actor.source_ref = format!("mcp:{}", org.auth.user.id);
    }
    let r: onto::Result<_> = changes::deferred(async {
        let txn = ctx.db.begin().await?;
        let v = links::create(&txn, org.org.id, &actor, &input).await?;
        txn.commit().await?;
        changes::flush();
        Ok(v)
    })
    .await;
    created(masked(&ctx, &org, r, |Masking(m, s), v| m.link(s, v)).await)
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/links/{id}",
    tag = "ontology",
    operation_id = "ontology_links_update",
    summary = "Update a link's attributes",
    description = "Replaces the attributes of a link, open or closed, validated against its link type (a source added, a note corrected). Ends, type and validity do not change: close the link and create another. Not for `measures` bindings. On a `depicts` link only `main` may change (the object's main image, a picture of an open link): the server takes it from the object's other pictures. Attributes the caller may not read stay as stored. Journaled as `link.update` with the previous version. Needs a writer role.",
    params(("id" = i64, Path, description = "Link id"), crate::services::item_revision::Expected),
    request_body = pnex_core::ontology::api::LinkUpdate,
    responses(
        (status = 200, body = pnex_core::ontology::api::LinkView),
        (status = 400, description = "Invalid attribute (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-write-forbidden`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`item-version-conflict`: changed since it was read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update_link(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Query(expected): Query<crate::services::item_revision::Expected>,
    Json(mut input): Json<LinkUpdate>,
) -> Result<Response> {
    let held = expected.hold(&ctx.db, &format!("link:{id}")).await?;
    if let Err(e) = link_in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    match links::revision(&ctx.db, org.org.id, id).await {
        Ok(now) => held.check(&now)?,
        Err(e) => return onto_error(e),
    }
    let r: onto::Result<_> = changes::deferred(async {
        let txn = ctx.db.begin().await?;
        if let Some(Masking(m, s)) = masking(&ctx, &org).await? {
            let stored = resource_edges::Entity::find_by_id(id)
                .filter(resource_edges::Column::OrgId.eq(org.org.id))
                .one(&txn)
                .await?
                .ok_or(onto::OntologyError::NotFound)?;
            let attributes = stored.attributes.as_object().cloned().unwrap_or_default();
            m.keep_hidden_attributes(&s, &stored.relation, &attributes, &mut input.attributes);
        }
        let v = links::update(&txn, org.org.id, &actor(&org), id, &input.attributes).await?;
        txn.commit().await?;
        changes::flush();
        Ok(v)
    })
    .await;
    reply(masked(&ctx, &org, r, |Masking(m, s), v| m.link(s, v)).await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/links/{id}/close",
    tag = "ontology",
    operation_id = "ontology_links_close",
    summary = "Close a link",
    description = "Ends an open link at `valid_to` (default now); the link stays in the history. The body is optional (empty = now). Journaled. Needs a writer role.",
    params(("id" = i64, Path, description = "Link id")),
    request_body(content = Option<pnex_core::ontology::api::LinkClose>, description = "Optional; empty body = close now"),
    responses(
        (status = 200, body = pnex_core::ontology::api::LinkView),
        (status = 400, description = "Invalid `valid_to` (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-write-forbidden`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn close_link(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    raw: axum::body::Bytes,
) -> Result<Response> {
    if let Err(e) = link_in_rows(&ctx, &org, id).await {
        return onto_error(e);
    }
    // Optional body: read raw (an empty body may still carry a JSON type).
    let body: LinkClose = if raw.is_empty() {
        LinkClose::default()
    } else {
        match serde_json::from_slice(&raw) {
            Ok(b) => b,
            Err(_) => return onto_error(onto::invalid("valid_to", err_codes::FIELD_INVALID)),
        }
    };
    let valid_to = body.valid_to;
    let r: onto::Result<_> = changes::deferred(async {
        let txn = ctx.db.begin().await?;
        let v = links::close(&txn, org.org.id, &actor(&org), id, valid_to.as_deref()).await?;
        txn.commit().await?;
        changes::flush();
        Ok(v)
    })
    .await;
    reply(masked(&ctx, &org, r, |Masking(m, s), v| m.link(s, v)).await)
}

// ─────────────────────────── query ───────────────────────────

#[utoipa::path(
    post,
    path = "/api/v1/ontology/query",
    tag = "ontology",
    operation_id = "ontology_query",
    summary = "Run an ontology query",
    description = "Read-only declarative query: selects objects (by type, object set of the org, ids, title text, property filters, label, containment), traverses up to 4 link hops, optionally reads every record of one real entity together (`resolve_identity`), joins the last value of `series` properties and the links of each row (`with_links`), then pages (`limit` up to 500, `offset`). `count` is the total before paging. With `scenario`, the objects are read as the actions of that scenario leave them, with the caller's rights. Any org member.",
    request_body = pnex_core::ontology::api::OntologyQuery,
    responses(
        (status = 200, body = pnex_core::ontology::api::QueryResult),
        (status = 400, description = "Invalid query (field → token)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn run_query(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(q): Json<OntologyQuery>,
) -> Result<Response> {
    if org.point_in_time() && q.as_of.as_deref().is_none_or(str::is_empty) {
        return Err(crate::auth::as_of_required("as_of"));
    }
    // Labels, containment and what a set selects are current state: not dated (D900).
    let undated = q.object_set.is_some()
        || q.label.as_deref().is_some_and(|l| !l.trim().is_empty())
        || q.within.as_deref().is_some_and(|w| !w.is_empty());
    if org.point_in_time() && undated {
        return Err(crate::auth::as_of_unsupported());
    }
    let client = o2(&ctx);
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    let mut r = match q.scenario.as_deref() {
        Some(id) => {
            let id = parse_uuid(id)?;
            let who = actor(&org);
            let read = crate::services::ontology::scenarios::query(
                &ctx.db,
                client.as_ref(),
                org.org.id,
                &who,
                id,
                &q,
                hide,
            );
            read.await
        }
        None => query::run(&ctx.db, client.as_ref(), org.org.id, &q, hide).await,
    };
    // A position has no history: never joined to a read as of a past instant.
    if let Some(found) = r
        .as_mut()
        .ok()
        .filter(|_| q.as_of.is_none() && org.can("pois:read"))
    {
        let mut views: Vec<_> = found.rows.iter_mut().map(|r| &mut r.object).collect();
        if let Err(e) = objects::join_positions(&ctx.db, org.org.id, &mut views).await {
            return onto_error(e);
        }
    }
    reply(masked(&ctx, &org, r, |Masking(m, s), r| m.query(s, r)).await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/aggregate/query",
    tag = "ontology",
    operation_id = "ontology_aggregate_query",
    summary = "Aggregate the objects of an ontology query",
    description = "Read-only: count, distinct count, sum, average, minimum, maximum and ratios over the objects a query selects, optionally split by property, date or link (two hops). A money property answers one value per currency, never a total across them. An object linked to two targets counts in both groups. With `resolve_identity` in the query, it still counts records, not entities. Refused when it names a property or title the caller may not read. Permission: ontology:read.",
    request_body = pnex_core::ontology::aggregate::AggregateQuery,
    responses(
        (status = 200, body = pnex_core::ontology::aggregate::AggregateResult),
        (status = 400, description = "Invalid request (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "Names what the caller may not read (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 503, description = "Ran past its time cap (`ontology-aggregate-timeout`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn run_aggregate(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(q): Json<pnex_core::ontology::aggregate::AggregateQuery>,
) -> Result<Response> {
    let hide = redaction(&ctx, &org)
        .await
        .map_err(|_| Error::InternalServerError)?;
    reply(onto::aggregate::run(&ctx.db, org.org.id, &q, hide).await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/pictures/query",
    tag = "ontology",
    operation_id = "ontology_pictures_query",
    summary = "Read the main image of objects",
    description = "Read-only (POST for its list of ids, at most 2000): for each object that has one, the media of its main image (a `depicts` link with `main`). An object or a media the caller may not read is left out, so the reader sees the object's icon. Needs `ontology:read`.",
    request_body = pnex_core::ontology::api::PicturesQuery,
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::ObjectPicture>),
        (status = 400, description = "More than 2000 ids, or one that is not a UUID (`ids` → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = crate::openapi::ErrorDetail),
    ),
    security(("bearer" = [], "org" = []))
)]
async fn run_pictures(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(page): Query<PageQuery>,
    Json(q): Json<pnex_core::ontology::api::PicturesQuery>,
) -> Result<Response> {
    use pnex_core::ontology::api::{ObjectPicture, PICTURES_MAX};
    let ids: Option<Vec<Uuid>> = q.ids.iter().map(|i| Uuid::parse_str(i).ok()).collect();
    let Some(ids) = ids.filter(|i| i.len() <= PICTURES_MAX) else {
        return Ok(super::field_error("ids", err_codes::FIELD_INVALID));
    };
    let found = async {
        let found = links::main_pictures(&ctx.db, org.org.id, &ids).await?;
        // Neither the object nor its picture may be one the reader does not see (D801, D1442).
        let named: Vec<[String; 2]> = found
            .iter()
            .map(|(o, m, _)| [o.to_string(), m.to_string()])
            .collect();
        let mask = masking_for(&ctx, &org, &named).await?;
        let hidden = |id: &Uuid| {
            mask.as_ref()
                .is_some_and(|Masking(m, _)| m.hides_object(&id.to_string()))
        };
        Ok(found
            .into_iter()
            .filter(|(o, m, _)| !hidden(o) && !hidden(m))
            .map(|(o, _, media)| ObjectPicture {
                object_id: o.to_string(),
                media_id: media,
            })
            .collect::<Vec<_>>())
    }
    .await;
    paged("/api/v1/ontology/pictures/query", &[], &page, found)
}

// ─────────────────────────── packs ───────────────────────────

#[utoipa::path(
    post,
    path = "/api/v1/ontology/transitions/query",
    tag = "ontology",
    operation_id = "ontology_transitions_query",
    summary = "Read how objects move through the values of a property",
    description = "Read-only: per value of a property with a history, how many objects reached it (`reached`), the percentage that reached the next one (`rate`) and the average days spent in it (`days`). Recorded best effort, so a trend. Needs `ontology:read`.",
    request_body = pnex_core::ontology::aggregate::TransitionsSource,
    responses(
        (status = 200, body = pnex_core::ontology::aggregate::AggregateResult),
        (status = 400, description = "Unknown type, or a property without a history (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "Missing permission (`access-denied`)", body = crate::openapi::ErrorDetail),
        (status = 503, description = "The journal cannot be read (`ontology-changes-unavailable`)", body = crate::openapi::ErrorDetail),
    ),
    security(("bearer" = [], "org" = []))
)]
async fn run_transitions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(t): Json<pnex_core::ontology::aggregate::TransitionsSource>,
) -> Result<Response> {
    match onto::transitions::run(&ctx, org.org.id, &t).await {
        Ok(Some(r)) => format::json(r),
        Ok(None) => Err(changes_unavailable()),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/packs",
    tag = "ontology",
    operation_id = "ontology_packs_list",
    summary = "List the ontology packs",
    description = "The packs shipped with the server (ready-made types, link types and page templates) and the version the org installed, if any, then the packs the org imported as YAML. Any org member.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::ontology::api::PackView>)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list_packs(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let rows = packs::list(&ctx.db, org.org.id).await;
    paged("/api/v1/ontology/packs", &[], &q, rows)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/packs/{key}/install",
    tag = "ontology",
    operation_id = "ontology_packs_install",
    summary = "Install a shipped pack",
    description = "Installs (or upgrades) a shipped pack into the org: creates or versions its object types, link types and page templates. No body. Org owner or admin only.",
    params(("key" = String, Path, description = "Pack key")),
    responses(
        (status = 200, body = pnex_core::ontology::api::PackView),
        (status = 400, description = "Invalid pack content (field → token)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (unknown pack)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-pack-key-taken` (`args.keys`: the org's own type or link type keys the pack also ships, D1159), `ontology-type-locked` (args.types, args.reason: it would break a locked type), `ontology-type-person` (it converts values or breaks a dependent and the caller is not a person), `ontology-already-exists`, `ontology-system-read-only`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn install_pack(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    let Some(pack) = packs::shipped().into_iter().find(|p| p.key == key) else {
        return onto_error(OntologyError::NotFound);
    };
    if let Err(e) = packs::check_person(&ctx.db, org.org.id, org.performer, &pack).await {
        return onto_error(e);
    }
    reply(packs::install(&ctx.db, org.org.id, Some(org.auth.user.id), &pack).await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/packs/{key}/take",
    tag = "ontology",
    operation_id = "ontology_packs_take",
    summary = "Take the pack's version of edited functions and flows",
    description = "Writes the installed pack's version of functions and flows the org edited (names listed in the pack's `kept`) as a new version over the org's, which stays in their history. A flow runs it at its next deploy. Org owner or admin only.",
    params(("key" = String, Path, description = "Pack key")),
    request_body = pnex_core::ontology::api::PackTakeInput,
    responses(
        (status = 200, body = pnex_core::ontology::api::PackView),
        (status = 400, description = "A name the org did not edit, or the pack is not at its shipped version (`field-invalid`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (unknown or not installed pack)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn take_pack_version(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(input): Json<pnex_core::ontology::api::PackTakeInput>,
) -> Result<Response> {
    reply(packs::take(&ctx.db, org.org.id, Some(org.auth.user.id), &key, &input).await)
}

#[utoipa::path(
    patch,
    path = "/api/v1/ontology/packs/{key}/settings",
    tag = "ontology",
    operation_id = "ontology_packs_settings_update",
    summary = "Set the org's values of a pack's settings",
    description = "Overrides settings an installed pack declares (thresholds, weights) in the org's own layer, kept across pack upgrades; `null` returns a setting to the pack's default. Pack functions read the values in force at the next deploy of their flow. Org owner or admin only.",
    params(("key" = String, Path, description = "Pack key"), crate::services::item_revision::Expected),
    request_body = pnex_core::ontology::api::PackSettingsInput,
    responses(
        (status = 200, body = pnex_core::ontology::api::PackView),
        (status = 400, description = "A key the pack does not declare, or a value of the wrong kind or out of bounds (`field-invalid`, `field-max-length`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found` (unknown or not installed pack)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`item-version-conflict`: changed since it was read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update_pack_settings(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Query(expected): Query<crate::services::item_revision::Expected>,
    Json(input): Json<pnex_core::ontology::api::PackSettingsInput>,
) -> Result<Response> {
    let held = expected
        .hold(&ctx.db, &format!("pack-settings:{}:{key}", org.org.id))
        .await?;
    match packs::revision(&ctx.db, org.org.id, &key).await {
        Ok(now) => held.check(&now)?,
        Err(e) => return onto_error(e),
    }
    reply(packs::set_settings(&ctx.db, org.org.id, &key, &input).await)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/export",
    tag = "ontology",
    operation_id = "ontology_export",
    summary = "Export the org schema as a pack",
    description = "The org's own object types and link types as pack YAML (the format `POST /api/v1/ontology/import` reads). Any org member.",
    responses(
        (status = 200, content_type = "application/yaml", body = String)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn export(State(ctx): State<AppContext>, org: OrgContext) -> Result<Response> {
    match packs::export(&ctx.db, org.org.id).await {
        Ok(yaml) => Ok((
            [(axum::http::header::CONTENT_TYPE, "application/yaml")],
            yaml,
        )
            .into_response()),
        Err(e) => onto_error(e),
    }
}

/// `POST /api/v1/ontology/import` — the YAML of a pack (D186 as-code).
#[utoipa::path(
    post,
    path = "/api/v1/ontology/import",
    tag = "ontology",
    operation_id = "ontology_import",
    summary = "Import a pack from YAML",
    description = "Installs a pack given as YAML text (schema as code): creates or versions its object types, link types and page templates in the org, and brings its hierarchies, settings, causal pairs and named queries. Its `conversions` say what becomes of the stored values a new version refuses; only a person may import a pack that has some, or that changes a transition kept to a performer (403 `ontology-transition-performer`). Body up to 512 KiB. Org owner or admin only.",
    request_body(content = String, content_type = "application/yaml", description = "Pack YAML"),
    responses(
        (status = 200, body = pnex_core::ontology::api::PackView),
        (status = 400, description = "Not UTF-8, unreadable YAML or invalid content (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`ontology-transition-performer`: a machine would change a step kept to a performer; `access-denied`: the pack brings named queries and the caller lacks `named-requests:write`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-already-exists`, `ontology-system-read-only`, or `ontology-type-breaking` (args.breaking): the new version would make stored values wrong, nothing is written", body = crate::openapi::ErrorDetail),
        (status = 413, description = "Body over the limit")
    ),
    security(("bearer" = [], "org" = []))
)]
async fn import(
    State(ctx): State<AppContext>,
    org: OrgContext,
    raw: axum::body::Bytes,
) -> Result<Response> {
    let Ok(body) = std::str::from_utf8(&raw) else {
        return onto_error(onto::invalid("yaml", err_codes::FIELD_INVALID));
    };
    let pack = match packs::parse(body) {
        Ok(p) => p,
        Err(e) => return onto_error(e),
    };
    // The right `POST /named-requests` asks for: a request acts with the account of its connector.
    if !pack.queries.is_empty() && !org.can("named-requests:write") {
        return Err(crate::auth::access_denied("named-requests:write"));
    }
    if let Err(e) = person_converts(&org, !pack.conversions.is_empty()) {
        return onto_error(e);
    }
    if let Err(e) = packs::check_performers(&ctx.db, org.org.id, org.performer, &pack).await {
        return onto_error(e);
    }
    if let Err(e) = packs::check_person(&ctx.db, org.org.id, org.performer, &pack).await {
        return onto_error(e);
    }
    reply(packs::install(&ctx.db, org.org.id, Some(org.auth.user.id), &pack).await)
}
