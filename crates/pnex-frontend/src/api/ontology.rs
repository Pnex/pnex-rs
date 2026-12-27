//! Ontology API (ontology.md D176–D191): `/api/v1/ontology/*`.

use pnex_core::ontology::api::{
    ChangeView, LinkClose, LinkInput, LinkTypeView, LinkView, Neighborhood, ObjectImpact,
    ObjectInput, ObjectPath, ObjectPicture, ObjectTypeInput, ObjectTypeVersionView, ObjectTypeView,
    ObjectView, OntologyQuery, PackView, PicturesQuery, ProcessInput, ProcessStatus, QueryResult,
    SeriesView,
};
use pnex_core::ontology::object_set::{CompareQuery, CompareResult, ObjectSetInput, ObjectSetView};
use pnex_core::ontology::LinkTypeDef;
use reqwest::Method;

use crate::api::client;
use crate::api::error::ApiError;
use crate::api::media::urlencode;

fn body<T: serde::Serialize>(input: &T) -> Option<serde_json::Value> {
    Some(serde_json::to_value(input).unwrap_or_default())
}

const BASE: &str = "/api/v1/ontology";

pub async fn types() -> Result<Vec<ObjectTypeView>, ApiError> {
    client::request_all(&format!("{BASE}/types")).await
}

pub async fn create_type(input: &ObjectTypeInput) -> Result<ObjectTypeView, ApiError> {
    client::request(Method::POST, &format!("{BASE}/types"), body(input)).await
}

/// New version on top of `expected_version` (409 `ontology-version-conflict`).
pub async fn update_type(key: &str, input: &ObjectTypeInput) -> Result<ObjectTypeView, ApiError> {
    client::request(
        Method::PUT,
        &format!("{BASE}/types/{}", urlencode(key)),
        body(input),
    )
    .await
}

pub async fn get_type(key: &str) -> Result<ObjectTypeView, ApiError> {
    client::request(
        Method::GET,
        &format!("{BASE}/types/{}", urlencode(key)),
        None,
    )
    .await
}

/// What saving `input` would do (D1510); writes nothing.
pub async fn plan_type(
    key: &str,
    input: &ObjectTypeInput,
) -> Result<pnex_core::ontology::type_plan::TypePlan, ApiError> {
    client::request(
        Method::POST,
        &format!("{BASE}/types/{}/plan", urlencode(key)),
        body(input),
    )
    .await
}

pub async fn lock_type(key: &str, locked: bool, reason: &str) -> Result<ObjectTypeView, ApiError> {
    let input = pnex_core::ontology::type_plan::TypeLockInput {
        locked,
        reason: reason.to_string(),
    };
    client::request(
        Method::PUT,
        &format!("{BASE}/types/{}/lock", urlencode(key)),
        body(&input),
    )
    .await
}

pub async fn delete_type(key: &str) -> Result<Option<()>, ApiError> {
    client::request_opt(
        Method::DELETE,
        &format!("{BASE}/types/{}", urlencode(key)),
        None,
    )
    .await
}

pub async fn type_versions(key: &str) -> Result<Vec<ObjectTypeVersionView>, ApiError> {
    client::request_all(&format!("{BASE}/types/{}/versions", urlencode(key))).await
}

/// The processes the org set something on (D1481).
pub async fn processes() -> Result<Vec<ProcessInput>, ApiError> {
    client::request_all(&format!("{BASE}/processes")).await
}

/// `exists`: the process already has settings.
pub async fn save_process(new: &ProcessInput, exists: bool) -> Result<ProcessInput, ApiError> {
    let (method, path) = match exists {
        true => (
            Method::PUT,
            format!("{BASE}/processes/{}", urlencode(&new.key)),
        ),
        false => (Method::POST, format!("{BASE}/processes")),
    };
    client::request(method, &path, body(new)).await
}

pub async fn delete_process(key: &str) -> Result<Option<()>, ApiError> {
    let path = format!("{BASE}/processes/{}", urlencode(key));
    client::request_opt(Method::DELETE, &path, None).await
}

/// How many objects are in each state of a process, and which are late.
pub async fn process_status(key: &str) -> Result<ProcessStatus, ApiError> {
    let path = format!("{BASE}/processes/{}/status", urlencode(key));
    client::request(Method::GET, &path, None).await
}

// Scenarios (ontology-evolution.md D1448): actions played over the real data, merged as one agreement.

pub async fn scenarios() -> Result<Vec<pnex_core::ontology::scenario::ScenarioView>, ApiError> {
    client::request_all(&format!("{BASE}/scenarios")).await
}

pub async fn scenario_duration() -> Result<pnex_core::ontology::scenario::ScenarioDuration, ApiError>
{
    client::request(Method::GET, &format!("{BASE}/scenarios/duration"), None).await
}

pub async fn set_scenario_duration(
    revision: &str,
    days: Option<u32>,
) -> Result<pnex_core::ontology::scenario::ScenarioDuration, ApiError> {
    let input = pnex_core::ontology::scenario::ScenarioDurationUpdate { days };
    client::request(
        Method::PUT,
        &client::expecting(&format!("{BASE}/scenarios/duration"), revision),
        body(&input),
    )
    .await
}

pub async fn scenario_merge_rule(
) -> Result<pnex_core::ontology::scenario::ScenarioMergeRule, ApiError> {
    client::request(Method::GET, &format!("{BASE}/scenarios/merge-rule"), None).await
}

pub async fn set_scenario_merge_rule(
    routing: &pnex_core::ontology::proposal::Routing,
) -> Result<pnex_core::ontology::scenario::ScenarioMergeRule, ApiError> {
    client::request(
        Method::PUT,
        &format!("{BASE}/scenarios/merge-rule"),
        body(routing),
    )
    .await
}

pub async fn scenario(id: &str) -> Result<pnex_core::ontology::scenario::ScenarioView, ApiError> {
    let path = format!("{BASE}/scenarios/{}", urlencode(id));
    client::request(Method::GET, &path, None).await
}

pub async fn create_scenario(
    input: &pnex_core::ontology::scenario::ScenarioInput,
) -> Result<pnex_core::ontology::scenario::ScenarioView, ApiError> {
    client::request(Method::POST, &format!("{BASE}/scenarios"), body(input)).await
}

pub async fn play_in_scenario(
    id: &str,
    step: &pnex_core::ontology::scenario::ScenarioStepInput,
) -> Result<pnex_core::ontology::scenario::ScenarioView, ApiError> {
    let path = format!("{BASE}/scenarios/{}/steps", urlencode(id));
    client::request(Method::POST, &path, body(step)).await
}

pub async fn remove_scenario_step(id: &str, step: &str) -> Result<Option<()>, ApiError> {
    let path = format!(
        "{BASE}/scenarios/{}/steps/{}",
        urlencode(id),
        urlencode(step)
    );
    client::request_opt(Method::DELETE, &path, None).await
}

/// The flow trials of a scenario, newest first (D1449).
pub async fn flow_trials(id: &str) -> Result<Vec<pnex_core::flow::FlowTrialView>, ApiError> {
    client::request_all(&format!("{BASE}/scenarios/{}/flow-trials", urlencode(id))).await
}

/// Runs a flow once in a scenario; its writes become actions of the scenario.
pub async fn try_flow(
    id: &str,
    input: &pnex_core::flow::FlowTrialInput,
) -> Result<pnex_core::flow::FlowTrialView, ApiError> {
    let path = format!("{BASE}/scenarios/{}/flow-trials", urlencode(id));
    client::request(Method::POST, &path, body(input)).await
}

/// An object as the scenario leaves it.
pub async fn scenario_object(id: &str, object: &str) -> Result<ObjectView, ApiError> {
    let path = format!(
        "{BASE}/scenarios/{}/objects/{}",
        urlencode(id),
        urlencode(object)
    );
    client::request(Method::GET, &path, None).await
}

/// `verb`: `submit` or `reopen`.
pub async fn scenario_move(
    id: &str,
    verb: &str,
) -> Result<pnex_core::ontology::scenario::ScenarioView, ApiError> {
    let path = format!("{BASE}/scenarios/{}/{verb}", urlencode(id));
    client::request(Method::POST, &path, None).await
}

/// Every object either scenario acts on: real, in `id`, in `other`.
pub async fn compare_scenarios(
    id: &str,
    other: &str,
) -> Result<pnex_core::ontology::scenario::ScenarioComparison, ApiError> {
    let path = format!(
        "{BASE}/scenarios/{}/compare/{}",
        urlencode(id),
        urlencode(other)
    );
    client::request(Method::GET, &path, None).await
}

/// The real objects changed since the actions of scenario `id`.
pub async fn scenario_gap(
    id: &str,
) -> Result<pnex_core::ontology::scenario::ScenarioGap, ApiError> {
    let path = format!("{BASE}/scenarios/{}/gap", urlencode(id));
    client::request(Method::GET, &path, None).await
}

pub async fn branches() -> Result<Vec<pnex_core::ontology::branch::BranchView>, ApiError> {
    client::request_all(&format!("{BASE}/branches")).await
}

pub async fn branch(id: &str) -> Result<pnex_core::ontology::branch::BranchView, ApiError> {
    let path = format!("{BASE}/branches/{}", urlencode(id));
    client::request(Method::GET, &path, None).await
}

pub async fn create_branch(
    input: &pnex_core::ontology::branch::BranchInput,
) -> Result<pnex_core::ontology::branch::BranchView, ApiError> {
    client::request(Method::POST, &format!("{BASE}/branches"), body(input)).await
}

pub async fn change_in_branch(
    id: &str,
    change: &pnex_core::ontology::branch::BranchChangeInput,
) -> Result<pnex_core::ontology::branch::BranchView, ApiError> {
    let path = format!("{BASE}/branches/{}/changes", urlencode(id));
    client::request(Method::POST, &path, body(change)).await
}

pub async fn remove_branch_change(id: &str, change: &str) -> Result<Option<()>, ApiError> {
    let path = format!(
        "{BASE}/branches/{}/changes/{}",
        urlencode(id),
        urlencode(change)
    );
    client::request_opt(Method::DELETE, &path, None).await
}

/// `verb`: `submit` or `reopen`.
pub async fn branch_move(
    id: &str,
    verb: &str,
) -> Result<pnex_core::ontology::branch::BranchView, ApiError> {
    let path = format!("{BASE}/branches/{}/{verb}", urlencode(id));
    client::request(Method::POST, &path, None).await
}

pub async fn merge_branch(
    id: &str,
    input: &pnex_core::ontology::branch::BranchMergeInput,
) -> Result<pnex_core::ontology::branch::BranchView, ApiError> {
    let path = format!("{BASE}/branches/{}/merge", urlencode(id));
    client::request(Method::POST, &path, body(input)).await
}

pub async fn discard_branch(id: &str) -> Result<Option<()>, ApiError> {
    let path = format!("{BASE}/branches/{}/discard", urlencode(id));
    client::request_opt(Method::POST, &path, None).await
}

pub async fn discard_scenario(id: &str) -> Result<Option<()>, ApiError> {
    let path = format!("{BASE}/scenarios/{}/discard", urlencode(id));
    client::request_opt(Method::POST, &path, None).await
}

pub async fn create_outbox_consumer(
    input: &pnex_core::ontology::api::OutboxConsumerInput,
) -> Result<pnex_core::ontology::api::OutboxConsumer, ApiError> {
    client::request(
        Method::POST,
        &format!("{BASE}/outbox-consumers"),
        body(input),
    )
    .await
}

pub async fn update_outbox_consumer(
    key: &str,
    revision: &str,
    input: &pnex_core::ontology::api::OutboxConsumerInput,
) -> Result<pnex_core::ontology::api::OutboxConsumer, ApiError> {
    client::request(
        Method::PUT,
        &client::expecting(
            &format!("{BASE}/outbox-consumers/{}", urlencode(key)),
            revision,
        ),
        body(input),
    )
    .await
}

pub async fn delete_outbox_consumer(key: &str) -> Result<Option<()>, ApiError> {
    client::request_opt(
        Method::DELETE,
        &format!("{BASE}/outbox-consumers/{}", urlencode(key)),
        None,
    )
    .await
}

/// The outbox consumers of the org (ontology.md D1061).
pub async fn outbox_consumers() -> Result<Vec<pnex_core::ontology::api::OutboxConsumer>, ApiError> {
    client::request_all(&format!("{BASE}/outbox-consumers")).await
}

pub async fn link_types() -> Result<Vec<LinkTypeView>, ApiError> {
    client::request_all(&format!("{BASE}/link-types")).await
}

pub async fn create_link_type(def: &LinkTypeDef) -> Result<LinkTypeView, ApiError> {
    client::request(Method::POST, &format!("{BASE}/link-types"), body(def)).await
}

pub async fn update_link_type(
    key: &str,
    input: &pnex_core::ontology::api::LinkTypeInput,
) -> Result<LinkTypeView, ApiError> {
    client::request(
        Method::PUT,
        &format!("{BASE}/link-types/{}", urlencode(key)),
        body(input),
    )
    .await
}

pub async fn delete_link_type(key: &str) -> Result<Option<()>, ApiError> {
    client::request_opt(
        Method::DELETE,
        &format!("{BASE}/link-types/{}", urlencode(key)),
        None,
    )
    .await
}

/// The saved filters the caller may use and the object sets of the org (D1440, D1441).
pub async fn object_sets() -> Result<Vec<ObjectSetView>, ApiError> {
    client::request_all(&format!("{BASE}/object-sets")).await
}

/// Creates one (`id` absent) or changes it on `expected_version`.
pub async fn save_object_set(
    id: Option<&str>,
    input: &ObjectSetInput,
) -> Result<ObjectSetView, ApiError> {
    let (method, path) = match id {
        Some(id) => (Method::PUT, format!("{BASE}/object-sets/{}", urlencode(id))),
        None => (Method::POST, format!("{BASE}/object-sets")),
    };
    client::request(method, &path, body(input)).await
}

pub async fn compare(q: &CompareQuery) -> Result<CompareResult, ApiError> {
    let path = format!("{BASE}/object-sets/compare/query");
    client::request(Method::POST, &path, body(q)).await
}

pub async fn delete_object_set(id: &str) -> Result<Option<()>, ApiError> {
    let path = format!("{BASE}/object-sets/{}", urlencode(id));
    client::request_opt(Method::DELETE, &path, None).await
}

pub async fn query(q: &OntologyQuery) -> Result<QueryResult, ApiError> {
    client::request(Method::POST, &format!("{BASE}/query"), body(q)).await
}

/// `POST /ontology/aggregate/query`: numbers over the objects of a query.
pub async fn transitions(
    t: &pnex_core::ontology::aggregate::TransitionsSource,
) -> Result<pnex_core::ontology::aggregate::AggregateResult, ApiError> {
    client::request(Method::POST, &format!("{BASE}/transitions/query"), body(t)).await
}

pub async fn aggregate(
    q: &pnex_core::ontology::aggregate::AggregateQuery,
) -> Result<pnex_core::ontology::aggregate::AggregateResult, ApiError> {
    client::request(Method::POST, &format!("{BASE}/aggregate/query"), body(q)).await
}

pub async fn object(id: &str) -> Result<ObjectView, ApiError> {
    client::request(Method::GET, &format!("{BASE}/objects/{id}"), None).await
}

/// Identity of a system object from its native key (device id, media id…).
pub async fn resolve(kind: &str, native_id: &str) -> Result<ObjectView, ApiError> {
    client::request(
        Method::GET,
        &format!(
            "{BASE}/resolve/{}/{}",
            urlencode(kind),
            urlencode(native_id)
        ),
        None,
    )
    .await
}

/// The application whose screen writes (app-builder.md D511), as a query.
fn through(app: Option<&str>) -> String {
    app.map(|a| format!("?app={}", urlencode(a)))
        .unwrap_or_default()
}

pub async fn create_object(input: &ObjectInput) -> Result<ObjectView, ApiError> {
    create_object_via(input, None).await
}

/// What an object update did: written, or held as a proposal because its transition
/// asks for approvals (proposals.md D1062).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
pub enum Saved {
    Written(Box<ObjectView>),
    // The id is the API's answer; the pages only tell that it waits for approval.
    Proposed(#[allow(dead_code)] pnex_core::ontology::proposal::ProposalFiled),
}

pub async fn update_object(id: &str, input: &ObjectInput) -> Result<Saved, ApiError> {
    update_object_via(id, input, None).await
}

pub async fn create_object_via(
    input: &ObjectInput,
    app: Option<&str>,
) -> Result<ObjectView, ApiError> {
    let url = format!("{BASE}/objects{}", through(app));
    client::request(Method::POST, &url, body(input)).await
}

pub async fn update_object_via(
    id: &str,
    input: &ObjectInput,
    app: Option<&str>,
) -> Result<Saved, ApiError> {
    let url = format!("{BASE}/objects/{id}{}", through(app));
    client::request(Method::PUT, &url, body(input)).await
}

/// Invokes an action of the object's type (D183): the flows it was sent to.
pub async fn invoke_action(
    id: &str,
    action: &str,
    params: &serde_json::Map<String, serde_json::Value>,
    app: Option<&str>,
) -> Result<pnex_core::ontology::action::ActionInvocation, ApiError> {
    client::request(
        Method::POST,
        &format!(
            "{BASE}/objects/{id}/actions/{}{}",
            urlencode(action),
            through(app)
        ),
        Some(serde_json::json!({ "params": params })),
    )
    .await
}

/// Dry run of an action (D1438): what it would write, nothing written.
pub async fn check_action(
    id: &str,
    action: &str,
    params: &serde_json::Map<String, serde_json::Value>,
) -> Result<pnex_core::ontology::action_write::ActionCheck, ApiError> {
    client::request(
        Method::POST,
        &format!("{BASE}/objects/{id}/actions/{}/check", urlencode(action)),
        Some(serde_json::json!({ "params": params })),
    )
    .await
}

/// Takes back what an action wrote (D1439).
pub async fn undo_action(run_id: &str) -> Result<Option<()>, ApiError> {
    client::request_opt(
        Method::POST,
        &format!("{BASE}/action-runs/{run_id}/undo"),
        None,
    )
    .await
}

pub async fn archive_object(id: &str) -> Result<Option<()>, ApiError> {
    client::request_opt(Method::DELETE, &format!("{BASE}/objects/{id}"), None).await
}

/// Erases the personal data of an object (crm.md D446): irreversible.
pub async fn erase_object(id: &str) -> Result<ObjectView, ApiError> {
    client::request(Method::POST, &format!("{BASE}/objects/{id}/erase"), None).await
}

/// Links of an object: valid at `valid_at` as known at `as_of` (RFC 3339,
/// both default now; D912), or every link ever with `history`.
/// The pages that mention an object, latest first: the first `limit` ones.
pub async fn object_pages(
    id: &str,
    limit: usize,
) -> Result<pnex_core::Paginated<pnex_core::pages::DocReference>, ApiError> {
    client::request(
        Method::GET,
        &format!("{BASE}/objects/{id}/pages?limit={limit}"),
        None,
    )
    .await
}

pub async fn object_links(
    id: &str,
    as_of: Option<&str>,
    valid_at: Option<&str>,
    history: bool,
) -> Result<Vec<LinkView>, ApiError> {
    let mut path = format!("{BASE}/objects/{id}/links?history={history}");
    if let Some(t) = as_of {
        path.push_str(&format!("&as_of={}", urlencode(t)));
    }
    if let Some(t) = valid_at {
        path.push_str(&format!("&valid_at={}", urlencode(t)));
    }
    client::request_all(&path).await
}

/// Hierarchy tree under an object (D305); empty `key` = the first one,
/// `at` = a `YYYY-MM-DD` day (links valid at its end), empty = now.
pub async fn hierarchy(
    id: &str,
    key: &str,
    at: &str,
) -> Result<pnex_core::ontology::api::HierarchyView, ApiError> {
    let mut path = format!("{BASE}/objects/{id}/hierarchy?");
    if !key.is_empty() {
        path.push_str(&format!("key={}&", urlencode(key)));
    }
    if !at.is_empty() {
        path.push_str(&format!("at={}", urlencode(&format!("{at}T23:59:59Z"))));
    }
    client::request(Method::GET, &path, None).await
}

pub async fn graph(id: &str, depth: u32) -> Result<Neighborhood, ApiError> {
    client::request(
        Method::GET,
        &format!("{BASE}/objects/{id}/graph?depth={depth}"),
        None,
    )
    .await
}

/// `POST /ontology/objects/{id}/pages`: a page from a template, filled
/// from the object (D340).
pub async fn page_from_template(
    id: &str,
    input: &pnex_core::ontology::api::ObjectPageInput,
) -> Result<pnex_core::pages::DocSummary, ApiError> {
    client::request(
        Method::POST,
        &format!("{BASE}/objects/{id}/pages"),
        Some(serde_json::to_value(input).unwrap_or_default()),
    )
    .await
}

/// Shortest chain of links between two objects (both directions, bounded),
/// along `links` only when not empty. The records of one real entity count as
/// one object (D1404).
pub async fn path(from: &str, to: &str, links: &[&str]) -> Result<ObjectPath, ApiError> {
    let only = if links.is_empty() {
        String::new()
    } else {
        format!("&links={}", links.join(","))
    };
    let found: ObjectPath = client::request(
        Method::GET,
        &format!("{BASE}/path?from={from}&to={to}{only}&resolve_identity=true"),
        None,
    )
    .await?;
    Ok(found)
}

/// Shortest introduction chain to `to` from whoever is at the source of an
/// open link of `from_links` (D338), along `links` only when not empty.
pub async fn path_from_links(
    from_links: &[&str],
    to: &str,
    links: &[&str],
) -> Result<ObjectPath, ApiError> {
    client::request(
        Method::GET,
        &format!(
            "{BASE}/path?from_links={}&to={to}&links={}",
            from_links.join(","),
            links.join(",")
        ),
        None,
    )
    .await
}

pub async fn impact(id: &str, upstream: bool) -> Result<ObjectImpact, ApiError> {
    client::request(
        Method::GET,
        &format!("{BASE}/objects/{id}/impact?upstream={upstream}"),
        None,
    )
    .await
}

pub async fn series(id: &str, property: &str, window: &str) -> Result<SeriesView, ApiError> {
    client::request(
        Method::GET,
        &format!(
            "{BASE}/objects/{id}/series/{}?window={}",
            urlencode(property),
            urlencode(window)
        ),
        None,
    )
    .await
}

/// Dated values of an object as known at `as_of` (markets-research.md D541).
pub async fn observations(
    id: &str,
    as_of: Option<&str>,
) -> Result<Vec<pnex_core::ontology::api::ObservationView>, ApiError> {
    let mut path = format!("{BASE}/objects/{id}/observations");
    if let Some(t) = as_of {
        path.push_str(&format!("?as_of={}", urlencode(t)));
    }
    client::request_all(&path).await
}

/// Current sensor of each bound series property (type dashboards, D187).
pub async fn bindings(id: &str) -> Result<Vec<pnex_core::SeriesBinding>, ApiError> {
    client::request_all(&format!("{BASE}/objects/{id}/bindings")).await
}

/// History of an object; `available` = false when the server answers
/// `ontology-changes-unavailable` (the change journal cannot be read).
#[derive(Debug, Clone, PartialEq)]
pub struct Changes {
    pub available: bool,
    pub changes: Vec<ChangeView>,
}

/// The ids an object carries in outside systems (D369).
pub async fn external_ids(
    id: &str,
) -> Result<Vec<pnex_core::ontology::external::ExternalIdView>, ApiError> {
    client::request_all(&format!("{BASE}/objects/{id}/external-ids")).await
}

/// The ids a link carries in outside systems (D369).
pub async fn link_external_ids(
    id: i64,
) -> Result<Vec<pnex_core::ontology::external::ExternalIdView>, ApiError> {
    client::request_all(&format!("{BASE}/links/{id}/external-ids")).await
}

/// Removes an object's identity in one outside system (`ontology:delete`).
pub async fn delete_external_id(object_id: &str, system: &str) -> Result<Option<()>, ApiError> {
    client::request_opt(
        Method::DELETE,
        &format!(
            "{BASE}/objects/{object_id}/external-ids/{}",
            urlencode(system)
        ),
        None,
    )
    .await
}

pub async fn changes(id: &str) -> Result<Changes, ApiError> {
    match client::request_all(&format!("{BASE}/objects/{id}/changes")).await {
        Ok(changes) => Ok(Changes {
            available: true,
            changes,
        }),
        Err(e) if e.code.as_deref() == Some(pnex_core::err_codes::ONTOLOGY_CHANGES_UNAVAILABLE) => {
            Ok(Changes {
                available: false,
                changes: Vec::new(),
            })
        }
        Err(e) => Err(e),
    }
}

pub async fn create_link(input: &LinkInput) -> Result<LinkView, ApiError> {
    client::request(Method::POST, &format!("{BASE}/links"), body(input)).await
}

/// Replaces a link's attributes (on a `depicts` link: only `main`).
pub async fn update_link(
    id: i64,
    attributes: &serde_json::Map<String, serde_json::Value>,
) -> Result<LinkView, ApiError> {
    let input = serde_json::json!({ "attributes": attributes });
    client::request(Method::PUT, &format!("{BASE}/links/{id}"), Some(input)).await
}

/// The main image of each object of `ids` that has one (cases.md D1511), every page.
pub async fn pictures(ids: &[String]) -> Result<Vec<ObjectPicture>, ApiError> {
    let q = body(&PicturesQuery { ids: ids.to_vec() });
    let mut out: Vec<ObjectPicture> = Vec::new();
    loop {
        let path = format!("{BASE}/pictures/query?limit=100&offset={}", out.len());
        let page: pnex_core::Paginated<ObjectPicture> =
            client::request(Method::POST, &path, q.clone()).await?;
        let last = page.next.is_none();
        out.extend(page.results);
        if last {
            return Ok(out);
        }
    }
}

pub async fn close_link(id: i64, close: &LinkClose) -> Result<LinkView, ApiError> {
    client::request(
        Method::POST,
        &format!("{BASE}/links/{id}/close"),
        body(close),
    )
    .await
}

pub async fn packs() -> Result<Vec<PackView>, ApiError> {
    client::request_all(&format!("{BASE}/packs")).await
}

/// The org's values of a pack's settings (D368); `null` = the pack's default.
pub async fn update_pack_settings(
    key: &str,
    revision: &str,
    input: &pnex_core::ontology::api::PackSettingsInput,
) -> Result<PackView, ApiError> {
    client::request(
        Method::PATCH,
        &client::expecting(
            &format!("{BASE}/packs/{}/settings", urlencode(key)),
            revision,
        ),
        Some(serde_json::to_value(input).unwrap_or_default()),
    )
    .await
}

pub async fn take_pack_version(
    key: &str,
    input: &pnex_core::ontology::api::PackTakeInput,
) -> Result<PackView, ApiError> {
    client::request(
        Method::POST,
        &format!("{BASE}/packs/{}/take", urlencode(key)),
        body(input),
    )
    .await
}

pub async fn install_pack(key: &str) -> Result<PackView, ApiError> {
    client::request(
        Method::POST,
        &format!("{BASE}/packs/{}/install", urlencode(key)),
        None,
    )
    .await
}

/// The org schema as pack YAML.
pub async fn export_yaml() -> Result<Vec<u8>, ApiError> {
    client::request_bytes(Method::GET, &format!("{BASE}/export")).await
}

pub async fn import_yaml(yaml: Vec<u8>) -> Result<PackView, ApiError> {
    client::request_upload(Method::POST, &format!("{BASE}/import"), yaml).await
}
