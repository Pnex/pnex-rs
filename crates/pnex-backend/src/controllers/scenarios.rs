//! Scenarios (ontology-evolution.md D1448): actions played over the real data, then merged as one
//! agreement. Org from the principal (R1), permissions applied by `OrgContext` (R2); the
//! objects a scenario names keep the rights of the reader (D297, D801, D1442).

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post};
use axum::Json;
use loco_rs::prelude::*;
use pnex_core::ontology::api::ObjectView;
use pnex_core::ontology::scenario::{
    ComparedObject, DriftedObject, ScenarioComparison, ScenarioDuration, ScenarioDurationUpdate,
    ScenarioGap, ScenarioInput, ScenarioStepInput, ScenarioView, SCENARIO_DAYS,
};
use uuid::Uuid;

use crate::auth::OrgContext;
use crate::controllers::ontology::{
    actor, hidden_object, onto_error, parse_uuid, redaction, reply,
};
use crate::controllers::pagination::{self, PageQuery};
use crate::services::ontology::{self as onto, row_policies, scenarios};

const PATH: &str = "/api/v1/ontology/scenarios";

pub fn routes() -> Routes {
    Routes::new()
        .prefix(PATH)
        .add("", get(list).post(create))
        .add("/duration", get(duration).put(set_duration))
        .add("/merge-rule", get(merge_rule).put(set_merge_rule))
        .add("/{id}", get(one))
        .add("/{id}/steps", post(play))
        .add("/{id}/steps/{step}", delete(remove))
        .add("/{id}/flow-trials", get(trials).post(try_flow))
        .add("/{id}/objects/{object_id}", get(object))
        .add("/{id}/compare/{other}", get(compare))
        .add("/{id}/gap", get(gap))
        .add("/{id}/submit", post(submit))
        .add("/{id}/reopen", post(reopen))
        .add("/{id}/discard", post(discard))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(
            list,
            create,
            duration,
            set_duration,
            merge_rule,
            set_merge_rule,
            one,
            play,
            try_flow,
            trials,
            remove,
            object,
            compare,
            gap,
            submit,
            reopen,
            discard
        ),
        components(schemas(
            ScenarioInput,
            ScenarioStepInput,
            ScenarioView,
            pnex_core::flow::FlowTrialInput,
            pnex_core::flow::FlowTrialView,
            pnex_core::flow::FlowTrialStatus,
            pnex_core::flow::TrialBlockedNode,
            ScenarioComparison,
            ComparedObject,
            ScenarioGap,
            DriftedObject,
            ScenarioDuration,
            ScenarioDurationUpdate,
            pnex_core::ontology::scenario::ScenarioMergeRule
        ))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

fn duration_of(org: &OrgContext) -> ScenarioDuration {
    let own = org.org.scenario_days.and_then(|d| u32::try_from(d).ok());
    ScenarioDuration {
        revision: crate::services::item_revision::of(&own),
        days: own.unwrap_or(SCENARIO_DAYS as u32),
        org_days: own,
        editable: org.can("ontology.schema:write"),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios/duration",
    tag = "ontology",
    operation_id = "ontology_scenarios_duration_get",
    summary = "Get the scenario duration",
    description = "How many days a new open scenario of the organization lives, and whether the caller may change it. Permission: ontology:read.",
    responses(
        (status = 200, body = ScenarioDuration),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn duration(org: OrgContext) -> Result<Response> {
    format::json(duration_of(&org))
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/scenarios/duration",
    tag = "ontology",
    operation_id = "ontology_scenarios_duration_update",
    summary = "Set the scenario duration",
    description = "Sets how many days a new open scenario of the organization lives (1 to 365); `null` keeps the default of 31 days. A scenario already open keeps its date. Permission: ontology.schema:write.",
    params(crate::services::item_revision::Expected),
    request_body = ScenarioDurationUpdate,
    responses(
        (status = 200, body = ScenarioDuration),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`item-version-conflict`: changed since it was read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn set_duration(
    State(ctx): State<AppContext>,
    mut org: OrgContext,
    Query(expected): Query<crate::services::item_revision::Expected>,
    Json(body): Json<ScenarioDurationUpdate>,
) -> Result<Response> {
    let held = expected
        .hold(&ctx.db, &format!("scenario-duration:{}", org.org.id))
        .await?;
    held.check(&duration_of(&org).revision)?;
    match scenarios::set_duration(&ctx.db, &org.org, body.days).await {
        Ok(updated) => {
            tracing::info!(org_id = updated.id, days = ?body.days, "scenario duration updated");
            org.org = updated;
            format::json(duration_of(&org))
        }
        Err(e) => onto_error(e),
    }
}

fn merge_rule_of(org: &OrgContext) -> pnex_core::ontology::scenario::ScenarioMergeRule {
    pnex_core::ontology::scenario::ScenarioMergeRule {
        routing: scenarios::merge_rule(&org.org),
        editable: org.can("ontology.schema:write"),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios/merge-rule",
    tag = "ontology",
    operation_id = "ontology_scenarios_merge_rule_get",
    summary = "Get who decides a scenario merge",
    description = "The approval steps of a scenario merge of the organization: none leaves it to a person; a validator agent may read first, then people. Permission: ontology:read.",
    responses(
        (status = 200, body = pnex_core::ontology::scenario::ScenarioMergeRule),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn merge_rule(org: OrgContext) -> Result<Response> {
    format::json(merge_rule_of(&org))
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/scenarios/merge-rule",
    tag = "ontology",
    operation_id = "ontology_scenarios_merge_rule_update",
    summary = "Set who decides a scenario merge",
    description = "Sets the approval steps of the scenario merges submitted from now on (D1063 routing): an empty routing leaves them to a person, an agent step comes first only. A merge already submitted keeps its steps. Permission: ontology.schema:write.",
    request_body = pnex_core::ontology::proposal::Routing,
    responses(
        (status = 200, body = pnex_core::ontology::scenario::ScenarioMergeRule),
        (status = 400, description = "Unknown member, team, role or agent, or an impossible delay (`routing.<field>`)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn set_merge_rule(
    State(ctx): State<AppContext>,
    mut org: OrgContext,
    Json(body): Json<pnex_core::ontology::proposal::Routing>,
) -> Result<Response> {
    match scenarios::set_merge_rule(&ctx.db, &org.org, &body).await {
        Ok(updated) => {
            tracing::info!(
                org_id = updated.id,
                steps = body.approval.len(),
                "scenario merge rule updated"
            );
            org.org = updated;
            format::json(merge_rule_of(&org))
        }
        Err(e) => onto_error(e),
    }
}

/// The objects of the steps keep the rights of the reader: one out of their rows is left
/// out, a marked one is named by its mask.
async fn masked(
    ctx: &AppContext,
    org: &OrgContext,
    mut v: ScenarioView,
) -> onto::Result<ScenarioView> {
    let hide = redaction(ctx, org).await?;
    let s = onto::schema(&ctx.db, org.org.id).await?;
    let rules = row_policies::rules_of(&ctx.db, org.org.id, org.auth.user.id).await?;
    let ids = v
        .steps
        .iter()
        .filter_map(|st| Uuid::parse_str(&st.object.id).ok())
        .collect();
    let gone = row_policies::out_of_rows(&ctx.db, org.org.id, &rules, ids).await?;
    v.steps.retain(|st| !gone.contains(&st.object.id));
    for st in &mut v.steps {
        hide.object_ref(&s, &mut st.object);
    }
    Ok(v)
}

async fn shown(
    ctx: &AppContext,
    org: &OrgContext,
    r: onto::Result<ScenarioView>,
) -> Result<Response> {
    match r {
        Ok(v) => reply(masked(ctx, org, v).await),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios",
    tag = "ontology",
    operation_id = "ontology_scenarios_list",
    summary = "List the scenarios",
    description = "The scenarios of the organization, newest first, without their actions (500 at most). Permission: ontology:read.",
    params(PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<ScenarioView>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    match scenarios::list(&ctx.db, org.org.id).await {
        Ok(rows) => pagination::paged(PATH, &[], q.page(), rows),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/scenarios",
    tag = "ontology",
    operation_id = "ontology_scenarios_create",
    summary = "Create a scenario",
    description = "An open scenario, empty, that expires after the days of the org (31 by default). Nothing real is written until a person accepts its merge. Permission: ontology:write.",
    request_body = ScenarioInput,
    responses(
        (status = 200, body = ScenarioView),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<ScenarioInput>,
) -> Result<Response> {
    reply(scenarios::create(&ctx.db, org.org.id, &actor(&org), &input).await)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios/{id}",
    tag = "ontology",
    operation_id = "ontology_scenarios_get",
    summary = "Read a scenario",
    description = "A scenario with its actions, in the order they were played. An action on an object out of the reader's rows is left out. Permission: ontology:read.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = ScenarioView),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    shown(&ctx, &org, scenarios::get(&ctx.db, org.org.id, id).await).await
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/scenarios/{id}/steps",
    tag = "ontology",
    operation_id = "ontology_scenarios_play",
    summary = "Play an action in a scenario",
    description = "Runs the action on the data as the scenario leaves it, with the caller's rights and conditions, then throws the writes away and keeps the action in the scenario. Nothing real is written and no flow hears it. Permission: ontology:write.",
    params(("id" = String, Path, format = "uuid")),
    request_body = ScenarioStepInput,
    responses(
        (status = 200, body = ScenarioView),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `marking-required`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-closed`, `ontology-scenario-full`, `ontology-scenario-stale`, `ontology-action-refused`, `ontology-action-no-flow`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn play(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<ScenarioStepInput>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if let Some(refused) = hidden_object(&ctx, &org, parse_uuid(&input.object_id)?).await {
        return refused;
    }
    let r = scenarios::play(&ctx.db, org.org.id, &actor(&org), id, &input).await;
    shown(&ctx, &org, r).await
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios/{id}/flow-trials",
    tag = "ontology",
    operation_id = "ontology_scenarios_flow_trials_list",
    summary = "List the flow trials of a scenario",
    description = "The trials of flows in the scenario, newest first (200 at most), with the nodes each did not run. Their writes are the steps of the scenario. Permission: ontology:read.",
    params(("id" = String, Path, format = "uuid"), PageQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::flow::FlowTrialView>),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn trials(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    let path = format!("{PATH}/{id}/flow-trials");
    match onto::flow_trials::list(&ctx.db, org.org.id, id).await {
        Ok(rows) => pagination::paged(&path, &[], q.page(), rows),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/scenarios/{id}/flow-trials",
    tag = "ontology",
    operation_id = "ontology_scenarios_flow_trials_create",
    summary = "Try a flow in a scenario",
    description = "Runs the flow once, as the scenario's branch leaves it, its ontology trigger fed by the chosen object. Its writes become steps of the scenario; nothing real is written before the merge. Nodes outside the trial allowlist (mail, device, outside calls) do not run and come back as blocked. Answers at once; the trial ends on its own. Permission: ontology:write and flows:read.",
    params(("id" = String, Path, format = "uuid")),
    request_body = pnex_core::flow::FlowTrialInput,
    responses(
        (status = 200, body = pnex_core::flow::FlowTrialView),
        (status = 400, description = "Invalid field (field → token)", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`, `marking-required`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-closed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn try_flow(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
    Json(input): Json<pnex_core::flow::FlowTrialInput>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    if !org.can("flows:read") {
        return Err(crate::auth::access_denied("flows:read"));
    }
    if let Some(refused) = hidden_object(&ctx, &org, parse_uuid(&input.object_id)?).await {
        return refused;
    }
    let trial = match onto::flow_trials::create(&ctx.db, org.org.id, &actor(&org), id, &input).await
    {
        Ok(t) => t,
        Err(e) => return onto_error(e),
    };
    let (db, org_id) = (ctx.db.clone(), org.org.id);
    let settings = crate::services::flow::FlowSettings::from_config(&ctx.config);
    let trial_id = parse_uuid(&trial.id)?;
    tokio::spawn(async move {
        if let Err(e) = onto::flow_trials::run(&db, &settings, org_id, trial_id).await {
            tracing::warn!(error = %e, trial = %trial_id, "flow trial did not end cleanly");
        }
    });
    reply(Ok(trial))
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/scenarios/{id}/steps/{step}",
    tag = "ontology",
    operation_id = "ontology_scenarios_remove_step",
    summary = "Take an action out of a scenario",
    description = "Only while the scenario is open. The later actions are read again without it. Permission: ontology:delete.",
    params(("id" = String, Path, format = "uuid"), ("step" = String, Path, format = "uuid")),
    responses(
        (status = 204, description = "Taken out"),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-closed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, step)): Path<(String, String)>,
) -> Result<Response> {
    let (id, step) = (parse_uuid(&id)?, parse_uuid(&step)?);
    match scenarios::remove(&ctx.db, org.org.id, id, step).await {
        Ok(()) => format::empty(),
        Err(e) => onto_error(e),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios/{id}/objects/{object_id}",
    tag = "ontology",
    operation_id = "ontology_scenarios_object",
    summary = "Read an object as a scenario leaves it",
    description = "Plays the actions of the scenario with the reader's rights, reads the object, then throws everything away. An action the reader may not run, or one whose conditions no longer hold, answers its error. Permission: ontology:read.",
    params(("id" = String, Path, format = "uuid"), ("object_id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = ObjectView),
        (status = 403, description = "`access-denied`, `marking-required`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-stale`, `ontology-action-refused`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn object(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, object_id)): Path<(String, String)>,
) -> Result<Response> {
    let (id, object_id) = (parse_uuid(&id)?, parse_uuid(&object_id)?);
    if let Some(refused) = hidden_object(&ctx, &org, object_id).await {
        return refused;
    }
    let read = async {
        let mut v = scenarios::object(&ctx.db, org.org.id, &actor(&org), id, object_id).await?;
        let hide = redaction(&ctx, &org).await?;
        hide.object(&onto::schema(&ctx.db, org.org.id).await?, &mut v);
        Ok::<ObjectView, onto::OntologyError>(v)
    };
    reply(read.await)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios/{id}/compare/{other}",
    tag = "ontology",
    operation_id = "ontology_scenarios_compare",
    summary = "Compare two scenarios object by object",
    description = "Every object either scenario acts on, read in the real data and as each scenario leaves it (actions replayed with the reader's rights, then thrown away), with the properties that differ. An object outside the reader's rows is left out; what the reader may not see is masked. Permission: ontology:read.",
    params(("id" = String, Path, format = "uuid"), ("other" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = ScenarioComparison),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-stale`, `ontology-action-refused`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn compare(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, other)): Path<(String, String)>,
) -> Result<Response> {
    let (left, right) = (parse_uuid(&id)?, parse_uuid(&other)?);
    let read = async {
        let read = scenarios::compare(&ctx.db, org.org.id, &actor(&org), left, right).await?;
        let hide = redaction(&ctx, &org).await?;
        let s = onto::schema(&ctx.db, org.org.id).await?;
        let rules = row_policies::rules_of(&ctx.db, org.org.id, org.auth.user.id).await?;
        let ids = read
            .iter()
            .filter_map(|(o, _, _)| Uuid::parse_str(&o.id).ok())
            .collect();
        let gone = row_policies::out_of_rows(&ctx.db, org.org.id, &rules, ids).await?;
        let mut objects = Vec::new();
        for (mut real, mut l, mut r) in read {
            if gone.contains(&real.id) {
                continue;
            }
            for v in [&mut real, &mut l, &mut r] {
                hide.object(&s, v);
            }
            let object = pnex_core::ontology::api::ObjectRef {
                id: real.id.clone(),
                type_key: real.type_key.clone(),
                title: real.title.clone(),
                native_id: real.native_id.clone(),
            };
            objects.push(ComparedObject::new(
                object,
                real.properties,
                l.properties,
                r.properties,
            ));
        }
        Ok::<_, onto::OntologyError>(ScenarioComparison {
            left: left.to_string(),
            right: right.to_string(),
            objects,
        })
    };
    reply(read.await)
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/scenarios/{id}/gap",
    tag = "ontology",
    operation_id = "ontology_scenarios_gap",
    summary = "What changed in the real data since the actions of a scenario",
    description = "Every object the scenario acts on that changed in the real data since its first action on it: its properties as known then and now, with those that differ. The merge plays the actions on the values of now. An object outside the reader's rows is left out; what the reader may not see is masked. Permission: ontology:read.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = ScenarioGap),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn gap(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    let read = async {
        let read = scenarios::gap(&ctx.db, org.org.id, id).await?;
        let hide = redaction(&ctx, &org).await?;
        let s = onto::schema(&ctx.db, org.org.id).await?;
        let rules = row_policies::rules_of(&ctx.db, org.org.id, org.auth.user.id).await?;
        let ids = read
            .iter()
            .filter_map(|(_, o, _)| Uuid::parse_str(&o.id).ok())
            .collect();
        let gone = row_policies::out_of_rows(&ctx.db, org.org.id, &rules, ids).await?;
        let mut objects = Vec::new();
        for (at, mut then, mut now) in read {
            if gone.contains(&now.id) {
                continue;
            }
            for v in [&mut then, &mut now] {
                hide.object(&s, v);
            }
            let object = pnex_core::ontology::api::ObjectRef {
                id: now.id.clone(),
                type_key: now.type_key.clone(),
                title: now.title.clone(),
                native_id: now.native_id.clone(),
            };
            let exact = then.properties_as_of.as_deref() == Some("exact");
            objects.push(DriftedObject::new(
                object,
                at,
                then.properties,
                now.properties,
                exact,
            ));
        }
        Ok::<_, onto::OntologyError>(ScenarioGap {
            scenario: id.to_string(),
            objects,
        })
    };
    reply(read.await)
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/scenarios/{id}/submit",
    tag = "ontology",
    operation_id = "ontology_scenarios_submit",
    summary = "Ask for the merge of a scenario",
    description = "The scenario must still play from start to end. Files one `scenario_merge` proposal, decided in To validate like any other; accepting it runs every action for real, in one transaction, with the rights of who decides. Permission: ontology:write.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = ScenarioView),
        (status = 400, description = "`steps` required: the scenario is empty", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-closed`, `ontology-scenario-stale`, `ontology-action-refused`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn submit(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    let r = scenarios::submit(&ctx.db, org.org.id, &actor(&org), id).await;
    shown(&ctx, &org, r).await
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/scenarios/{id}/reopen",
    tag = "ontology",
    operation_id = "ontology_scenarios_reopen",
    summary = "Take a submitted scenario back",
    description = "Withdraws its merge proposal and opens the scenario again, to correct it. Permission: ontology:write.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, body = ScenarioView),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-closed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn reopen(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    shown(&ctx, &org, scenarios::reopen(&ctx.db, org.org.id, id).await).await
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/scenarios/{id}/discard",
    tag = "ontology",
    operation_id = "ontology_scenarios_discard",
    summary = "Throw a scenario away",
    description = "Only while it is open: it is kept, discarded, with its actions. Permission: ontology:write.",
    params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 204, description = "Discarded"),
        (status = 404, description = "`ontology-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`ontology-scenario-closed`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn discard(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<String>,
) -> Result<Response> {
    let id = parse_uuid(&id)?;
    match scenarios::discard(&ctx.db, org.org.id, id).await {
        Ok(()) => format::empty(),
        Err(e) => onto_error(e),
    }
}
