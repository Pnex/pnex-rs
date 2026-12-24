//! Ontology flow nodes on the server side (partners.md D312). The
//! flow runtime runs user code and is not trusted: each call names its
//! deployed node, whose config is read from the *deployed* version of the
//! flow (never from the request); the writes go through the services the
//! HTTP controller uses (same validations, same 409), as the flow
//! (`flow:<id>@<version>:<node>`, member role: an admin-only type stays out of
//! reach), never on a native system type, within a per-org write budget.

use std::collections::HashMap;
use std::sync::Mutex;

use pnex_core::flow::{FlowGraph, FlowNodeKind};
use pnex_core::ontology::aggregate::AggregateResult;
use pnex_core::ontology::api::{
    LinkInput, ObjectInput, OntologyQuery, PropertyFilter, QueryResult,
};
use pnex_core::ontology::flow::{
    FlowDetectionAck, FlowDetectionRequest, FlowLinkRequest, FlowMatchRequest, FlowNodeRef,
    FlowOutboxRequest, FlowQueryReply, FlowQueryRequest, FlowQueryRow, FlowUpsertAck,
    FlowUpsertRequest, MatchReport, LINKS_PER_ROW_MAX, WRITES_PER_MINUTE,
};
use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
use pnex_core::ontology::PropertyKind;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    TransactionSession, TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

use super::redact::Redaction;
use super::{invalid, links, objects, query, schema, Actor, OntologyError, Result};
use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
use crate::models::_entities::{flow_versions, flows, resource_edges};

/// Why a call is refused before any ontology rule (runtime diagnostics).
#[derive(Debug)]
pub enum NodeError {
    /// No deployed node of that kind at that version: stale or forged.
    NotDeployed,
    /// The org spent its write budget of the minute.
    Budget,
    /// A node of an exposed flow outside a live run (business-automation.md D1422).
    OutsideRun,
    /// The caller of the run lacks this permission.
    Denied(&'static str),
    Onto(OntologyError),
}

impl From<OntologyError> for NodeError {
    fn from(e: OntologyError) -> Self {
        Self::Onto(e)
    }
}

impl From<sea_orm::DbErr> for NodeError {
    fn from(e: sea_orm::DbErr) -> Self {
        Self::Onto(e.into())
    }
}

/// The deployed node named by `r`.
pub(crate) async fn deployed(
    db: &DatabaseConnection,
    r: &FlowNodeRef,
) -> std::result::Result<FlowNodeKind, NodeError> {
    use crate::services::db_lock::{is_lock_timeout, ns, TenantLock};
    use std::time::Duration;
    // The runtime runs a flow before its deploy marks it in the database: a refusal here would
    // lose the message, so give a deploy of the org in progress 5 s, under its 10 s ack. Each
    // try reads the database first: a stop holds this lock while it waits for this very node to
    // end, and a blocking wait would hold a connection the deploy may need to finish.
    if r.trial_id.is_some() {
        return deployed_now(db, r).await;
    }
    for _ in 0..20 {
        let found = deployed_now(db, r).await;
        if !matches!(found, Err(NodeError::NotDeployed)) {
            return found;
        }
        match TenantLock::acquire(db, ns::FLOW_DEPLOY, r.org_id, Duration::from_millis(1)).await {
            Ok(lock) => {
                lock.release().await;
                break;
            }
            Err(e) if is_lock_timeout(&e) => tokio::time::sleep(Duration::from_millis(250)).await,
            Err(_) => break,
        }
    }
    deployed_now(db, r).await
}

async fn deployed_now(
    db: &DatabaseConnection,
    r: &FlowNodeRef,
) -> std::result::Result<FlowNodeKind, NodeError> {
    if r.trial_id.is_some() {
        return super::flow_trials::node(db, r).await;
    }
    let flow = flows::Entity::find_by_id(r.flow_id)
        .filter(flows::Column::OrgId.eq(r.org_id))
        .filter(flows::Column::Status.eq(pnex_core::FLOW_STATUS_DEPLOYED))
        .one(db)
        .await?
        .ok_or(NodeError::NotDeployed)?;
    let version =
        flow_versions::Entity::find_by_id(flow.deployed_version_id.ok_or(NodeError::NotDeployed)?)
            .one(db)
            .await?
            .filter(|v| v.version_number == r.version && v.flow_id == flow.id)
            .ok_or(NodeError::NotDeployed)?;
    let graph: FlowGraph =
        serde_json::from_value(version.graph).map_err(|_| NodeError::NotDeployed)?;
    graph
        .nodes
        .into_iter()
        .find(|n| n.id == r.node_id)
        .map(|n| n.kind)
        .ok_or(NodeError::NotDeployed)
}

/// The run of this node acts as a service account, which holds the right to propose.
async fn service_run(
    db: &DatabaseConnection,
    r: &FlowNodeRef,
) -> std::result::Result<bool, NodeError> {
    let rights = crate::services::flow_runs::caller_rights(db, r, "ontology:write").await?;
    Ok(rights.is_some_and(|c| c.service))
}

/// A flow node writes as the flow; declared transitions take the rights of the member
/// who deployed it (proposals.md D1062), a viewer's when nobody did. In an exposed flow,
/// the rights of the caller of the run (business-automation.md D1422).
pub(crate) async fn actor(
    db: &DatabaseConnection,
    r: &FlowNodeRef,
) -> std::result::Result<Actor, NodeError> {
    let source_ref = pnex_core::flow::flow_source_ref(r.flow_id, r.version, &r.node_id);
    let caller = crate::services::flow_runs::caller_rights(db, r, "ontology:write").await?;
    let grants = match caller {
        Some(c) => c.grants,
        None => match crate::services::provenance::launcher(db, &source_ref)
            .await
            .map_err(OntologyError::from)?
        {
            Some(user) => crate::services::iam::store::grants(db, r.org_id, user, None)
                .await
                .map_err(OntologyError::from)?,
            None => crate::services::iam::Grants::managed(&OrgMemberRole::Viewer),
        },
    };
    Ok(Actor {
        source_dates: false,
        performer: Some(pnex_core::ontology::schema::Performer::Flow),
        transitions: super::TransitionRights::Grants(grants),
        user_id: None,
        role: OrgMemberRole::Member,
        source_ref,
        ai: Default::default(),
    })
}

/// Per-org writes of the current minute (this process).
// shortcut: counted per pod, not cluster-wide; move to Valkey (rate_limit)
// if flows of one org ever run on several pods at once.
static BUDGET: Mutex<Option<HashMap<i64, (i64, u32)>>> = Mutex::new(None);

pub(crate) fn spend(org_id: i64) -> std::result::Result<(), NodeError> {
    let minute = chrono::Utc::now().timestamp() / 60;
    let mut guard = BUDGET.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let slot = map.entry(org_id).or_insert((minute, 0));
    if slot.0 != minute {
        *slot = (minute, 0);
    }
    if slot.1 >= WRITES_PER_MINUTE {
        return Err(NodeError::Budget);
    }
    slot.1 += 1;
    Ok(())
}

/// The node's filters with the values the runtime resolved (`$today`,
/// `$msg.…`), positionally.
async fn resolved_filters(
    db: &DatabaseConnection,
    req: &FlowQueryRequest,
    declared: &[PropertyFilter],
) -> std::result::Result<Vec<PropertyFilter>, NodeError> {
    let mut filters = Vec::with_capacity(declared.len());
    for (i, f) in declared.iter().enumerate() {
        let mut value = req
            .values
            .get(i)
            .cloned()
            .unwrap_or_else(|| f.value.clone());
        if let Some(key) = pnex_core::ontology::flow::setting_of(&f.value) {
            let codes = super::packs::setting_value(db, req.node.org_id, key)
                .await?
                .as_ref()
                .and_then(Value::as_str)
                .map(pnex_core::ontology::import::PerObjectSetting::codes)
                .unwrap_or_default();
            // An empty setting follows everything (D423).
            if codes.is_empty() {
                continue;
            }
            value = Value::from(codes);
        }
        filters.push(PropertyFilter { value, ..f.clone() });
    }
    Ok(filters)
}

/// `ontology_aggregate` (viz.md D587). A deployed flow reads
/// what its deployer's org holds, as `query` does.
pub async fn aggregate(
    db: &DatabaseConnection,
    req: &FlowQueryRequest,
) -> std::result::Result<AggregateResult, NodeError> {
    aggregate_on(db, db, req, true).await
}

/// `aggregate` that reads the objects on `data` (a scenario's transaction in a trial, D1449).
pub async fn aggregate_on<C: ConnectionTrait + TransactionTrait>(
    db: &DatabaseConnection,
    data: &C,
    req: &FlowQueryRequest,
    read_only: bool,
) -> std::result::Result<AggregateResult, NodeError> {
    let FlowNodeKind::OntologyAggregate { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    let hide = crate::services::flow_runs::caller_rights(db, &req.node, "ontology:read")
        .await?
        .map_or(Redaction::NONE, |c| c.hide);
    let filters = resolved_filters(db, req, &config.filters).await?;
    let q = config.request(filters);
    Ok(super::aggregate::run_on(data, req.node.org_id, &q, hide, read_only).await?)
}

/// `ontology_outbox_read` (ontology.md D1061): the next page of the node's consumer. A
/// deployed flow reads what its deployer's org holds, as `query` does.
pub async fn outbox_read(
    db: &DatabaseConnection,
    req: &FlowOutboxRequest,
) -> std::result::Result<pnex_core::ontology::api::OutboxPage, OutboxNodeError> {
    let FlowNodeKind::OntologyOutboxRead { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed.into());
    };
    let limit = u64::from(config.limit.unwrap_or(500));
    Ok(super::outbox::read(db, req.node.org_id, &config.consumer, limit, None).await?)
}

/// `ontology_outbox_ack` (ontology.md D1061): moves the node's consumer to `up_to`.
pub async fn outbox_ack(
    db: &DatabaseConnection,
    req: &FlowOutboxRequest,
) -> std::result::Result<pnex_core::ontology::api::OutboxConsumer, OutboxNodeError> {
    let FlowNodeKind::OntologyOutboxAck { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed.into());
    };
    let up_to = req.up_to.as_deref().unwrap_or_default();
    Ok(super::outbox::ack(db, req.node.org_id, &config.consumer, up_to).await?)
}

/// A refused outbox node call: not deployed, or refused by the outbox service.
#[derive(Debug)]
pub enum OutboxNodeError {
    Node(NodeError),
    Outbox(super::outbox::OutboxError),
}

impl From<NodeError> for OutboxNodeError {
    fn from(e: NodeError) -> Self {
        Self::Node(e)
    }
}

impl From<super::outbox::OutboxError> for OutboxNodeError {
    fn from(e: super::outbox::OutboxError) -> Self {
        Self::Outbox(e)
    }
}

/// `ontology_query`: the node's filters, then the objects they select.
pub async fn query(
    db: &DatabaseConnection,
    req: &FlowQueryRequest,
) -> std::result::Result<FlowQueryReply, NodeError> {
    query_on(db, db, req, true).await
}

/// `query` that reads the objects on `data` (a scenario's transaction in a trial, D1449).
pub async fn query_on<C: ConnectionTrait + TransactionTrait>(
    db: &DatabaseConnection,
    data: &C,
    req: &FlowQueryRequest,
    read_only: bool,
) -> std::result::Result<FlowQueryReply, NodeError> {
    let FlowNodeKind::OntologyQuery { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    let filters = resolved_filters(db, req, &config.filters).await?;
    let q = OntologyQuery {
        type_key: Some(config.object_type.clone()),
        object_set: config.object_set.clone(),
        filters,
        order_by: config.order_by.clone(),
        descending: config.descending,
        limit: Some(config.limit.unwrap_or(100)),
        traverse: config.traverse.clone(),
        with_external_ids: config.with_external_ids,
        resolve_identity: config.resolve_identity,
        // A shell refuses every write: a rule reading one would retry forever.
        skip_erased: true,
        ..Default::default()
    };
    // A deployed flow reads what its deployer's org holds; its outputs are
    // not an ontology read of a member (masking applies where they surface).
    // An exposed flow reads as its caller (D1422), masked as their own reads are.
    let org = req.node.org_id;
    let caller = crate::services::flow_runs::caller_rights(db, &req.node, "ontology:read").await?;
    let hide = caller.map(|c| c.hide);
    let none = hide.clone().unwrap_or(Redaction::NONE);
    let mut result = query::run_on(data, Some(db), None, org, &q, none, read_only).await?;
    let hide = match hide {
        Some(h) => {
            let named = serde_json::to_value(&result)
                .map_err(|e| OntologyError::Db(sea_orm::DbErr::Json(e.to_string())))?;
            let h = h.for_response(data, org, &named).await?;
            h.query(&schema(data, org).await?, &mut result);
            Some(h)
        }
        None => None,
    };
    let mut links = joined_links(data, org, &result, &config.with_links, hide.as_ref()).await?;
    Ok(FlowQueryReply {
        count: result.count,
        rows: result
            .rows
            .into_iter()
            .map(|r| FlowQueryRow {
                links: links.remove(&r.object.id).unwrap_or_default(),
                object: r.object,
                external_ids: r.external_ids,
                identity: r.identity,
            })
            .collect(),
    })
}

/// Open links of `types` touching the rows, by row id then link type
/// (partners.md D402): one statement for the links, one for their
/// other ends.
async fn joined_links<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    result: &QueryResult,
    types: &[String],
    hide: Option<&Redaction>,
) -> Result<HashMap<String, serde_json::Map<String, Value>>> {
    let mut out: HashMap<String, serde_json::Map<String, Value>> = HashMap::new();
    let ids: Vec<Uuid> = result
        .rows
        .iter()
        .filter_map(|r| Uuid::parse_str(&r.object.id).ok())
        .collect();
    if types.is_empty() || ids.is_empty() {
        return Ok(out);
    }
    let now = chrono::Utc::now();
    let edges = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::Relation.is_in(types.iter().cloned()))
        .filter(resource_edges::Column::ValidFrom.lte(now))
        .filter(
            sea_orm::Condition::any()
                .add(resource_edges::Column::ValidTo.is_null())
                .add(resource_edges::Column::ValidTo.gt(now)),
        )
        .filter(
            sea_orm::Condition::any()
                .add(resource_edges::Column::SourceObjectId.is_in(ids.clone()))
                .add(resource_edges::Column::TargetObjectId.is_in(ids.clone())),
        )
        .order_by_asc(resource_edges::Column::Id)
        .all(db)
        .await?;
    let others: Vec<Uuid> = edges
        .iter()
        .flat_map(|e| [e.source_object_id, e.target_object_id])
        .flatten()
        .collect();
    let s = schema(db, org_id).await?;
    // The caller of an exposed flow sees no end they may not read.
    let gone = match hide {
        Some(h) if !h.rules().is_empty() => {
            super::row_policies::out_of_rows(
                db,
                org_id,
                h.rules(),
                others.iter().copied().collect(),
            )
            .await?
        }
        _ => Default::default(),
    };
    let ends: HashMap<Uuid, Value> = crate::models::_entities::objects::Entity::find()
        .filter(crate::models::_entities::objects::Column::OrgId.eq(org_id))
        .filter(crate::models::_entities::objects::Column::Id.is_in(others))
        .all(db)
        .await?
        .iter()
        .filter(|o| {
            let id = o.id.to_string();
            !gone.contains(&id) && !hide.is_some_and(|h| h.hides_object(&id))
        })
        .map(|o| {
            let mut v = objects::view(o, &s);
            if let Some(h) = hide {
                h.object(&s, &mut v);
            }
            (
                o.id,
                serde_json::json!({
                    "id": v.id, "type": v.type_key, "title": v.title, "properties": v.properties,
                }),
            )
        })
        .collect();
    let rows: std::collections::HashSet<Uuid> = ids.into_iter().collect();
    for e in &edges {
        for (here, there, direction) in [
            (e.source_object_id, e.target_object_id, "out"),
            (e.target_object_id, e.source_object_id, "in"),
        ] {
            let (Some(here), Some(there)) = (here, there) else {
                continue;
            };
            let Some(other) = ends.get(&there).filter(|_| rows.contains(&here)) else {
                continue;
            };
            let list = out
                .entry(here.to_string())
                .or_default()
                .entry(e.relation.clone())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(a) = list {
                if a.len() < LINKS_PER_ROW_MAX {
                    a.push(serde_json::json!({
                        "direction": direction,
                        "attributes": e.attributes,
                        "valid_from": e.valid_from.to_rfc3339(),
                        "other": other,
                    }));
                }
            }
        }
    }
    Ok(out)
}

/// `object_upsert`: on the natural key (or the id), created when absent.
pub async fn upsert(
    db: &DatabaseConnection,
    req: &FlowUpsertRequest,
) -> std::result::Result<FlowUpsertAck, NodeError> {
    let (ack, concluded) = upsert_on(db, db, req).await?;
    if let Some(page) = concluded {
        super::cases::on_concluded(db, req.node.org_id, &actor(db, &req.node).await?, &page).await;
    }
    Ok(ack)
}

/// `upsert` with the objects read and written on `data` (a scenario's transaction in a
/// trial, D1449); the node, its rights and its author are read on `db`. Also returns the
/// conclusion page of a case it concluded, versioned by the caller after its commit.
pub async fn upsert_on<C: ConnectionTrait + TransactionTrait>(
    db: &DatabaseConnection,
    data: &C,
    req: &FlowUpsertRequest,
) -> std::result::Result<(FlowUpsertAck, Option<String>), NodeError> {
    let mut concluded = None;
    let out: std::result::Result<FlowUpsertAck, NodeError> = async {
        let FlowNodeKind::ObjectUpsert { mut config } = deployed(db, &req.node).await? else {
            return Err(NodeError::NotDeployed);
        };
        // A service account writes only by a proposal a person decides (D1422).
        config.propose |= service_run(db, &req.node).await?;
        let req = &FlowUpsertRequest {
            properties: config.with_phone_countries(&req.properties),
            ..req.clone()
        };
        let org = req.node.org_id;
        let s = schema(data, org).await?;
        let def = s
            .object_type(&config.object_type)
            .ok_or_else(|| invalid("object_type", pnex_core::err_codes::FIELD_INVALID))?;
        // No write on a native system type (device, flow, media…).
        if def.native() {
            return Err(OntologyError::SystemReadOnly.into());
        }
        spend(org)?;
        if !req.links.is_empty() && !config.propose {
            return Err(invalid("links", pnex_core::err_codes::FIELD_INVALID).into());
        }
        // Stored forms (normalized e-mail, phone…): the key and the objection
        // checks compare what would be written. `required` is checked on write.
        let loose: Vec<_> = def
            .properties
            .iter()
            .map(|p| pnex_core::ontology::PropertyDef {
                required: false,
                ..p.clone()
            })
            .collect();
        let checked = pnex_core::ontology::schema::check_values(&loose, &req.properties)
            .map_err(|(f, t)| invalid(f, t))?;
        let caller =
            crate::services::flow_runs::caller_rights(db, &req.node, "ontology:write").await?;
        // D369: `@external:<system>` names the object by its id in that system.
        let external = match pnex_core::ontology::external::external_system(&config.key) {
            Some(system) => {
                let id = req
                    .external_id
                    .as_deref()
                    .and_then(pnex_core::ontology::external::external_id_of)
                    .ok_or_else(|| invalid("external_id", pnex_core::err_codes::FIELD_INVALID))?;
                Some((system, id))
            }
            None => None,
        };
        // `@linked:<link_type>`: the object linked to `msg.linked_id`.
        let linked = match pnex_core::ontology::flow::linked_type(&config.key) {
            Some(lt) => Some(linked_end(data, &s, org, def, lt, req).await?),
            None => None,
        };
        let existing = if let Some(l) = &linked {
            l.find(data, org, &config.object_type).await?
        } else if let Some((system, eid)) = &external {
            match super::external_ids::resolve(data, org, system, eid, false).await {
                Ok(x) => {
                    let id = x.object_id.as_deref().and_then(|i| Uuid::parse_str(i).ok());
                    let o = objects::find(data, org, id.ok_or(OntologyError::NotFound)?).await?;
                    if o.type_key != config.object_type {
                        return Err(OntologyError::ExternalIdTaken.into());
                    }
                    // An archived holder gives the identity to the new object.
                    o.valid_to.is_none().then_some(o)
                }
                Err(OntologyError::NotFound) => None,
                Err(e) => return Err(e.into()),
            }
        } else if config.key == "id" {
            let id = req
                .object_id
                .as_deref()
                .and_then(|i| Uuid::parse_str(i).ok())
                .ok_or_else(|| invalid("object_id", pnex_core::err_codes::FIELD_INVALID_UUID))?;
            let o = objects::find(data, org, id).await?;
            if o.type_key != config.object_type || o.valid_to.is_some() {
                return Err(OntologyError::NotFound.into());
            }
            Some(o)
        } else {
            let p = def
                .properties
                .iter()
                .find(|p| p.key == config.key)
                .ok_or_else(|| invalid("key", pnex_core::err_codes::FIELD_INVALID))?;
            if !checked.contains_key(&config.key) {
                return Err(
                    invalid(config.key.clone(), pnex_core::err_codes::FIELD_REQUIRED).into(),
                );
            }
            objects::find_by_natural_key(data, org, def, p, &checked).await?
        };
        // The caller of an exposed flow writes only what they may read, and leaves it so.
        if let Some(c) = &caller {
            let named = existing.iter().map(|o| o.id.to_string());
            let named = named.chain(linked.iter().map(|l| l.other.to_string()));
            for id in named.chain(req.links.iter().map(|l| l.target_id.trim().to_string())) {
                c.sees(db, org, &id).await?;
            }
            let held = existing.as_ref().and_then(|o| o.properties.as_object());
            let mut after = held.cloned().unwrap_or_default();
            after.extend(req.properties.clone());
            after.extend(checked.clone());
            super::row_policies::leaves_within(c.hide.rules(), &def.key, &after)?;
        }
        // Only creation: an object already there was kept by a person.
        if existing.is_none()
            && (super::opposition::contact_opposed(data, def, org, &checked).await?
                || name_opposed(data, def, org, req, &config.key).await?)
        {
            return Ok(FlowUpsertAck {
                created: false,
                object: None,
                proposed: false,
                proposal_id: None,
                opposed: true,
            });
        }
        let mut actor = actor(db, &req.node).await?;
        actor.source_dates = external.is_some();
        if let Some(ai) = &req.ai {
            actor.ai.generated = true;
            actor.ai.model =
                Some(ai.model.chars().take(200).collect()).filter(|m: &String| !m.is_empty());
            let refs: Vec<String> = [&ai.prompt, &ai.skill]
                .into_iter()
                .flatten()
                .map(|s| format!("{}@{}", s.id, s.number))
                .collect();
            actor.ai.instructions = (!refs.is_empty()).then(|| refs.join(","));
        }
        let ack = |created, mut object| {
            if let Some(c) = &caller {
                c.hide.object(&s, &mut object);
            }
            FlowUpsertAck {
                created,
                object: Some(object),
                proposed: false,
                proposal_id: None,
                opposed: false,
            }
        };
        match existing {
            // Left as is (a reviewed finding is never reset by a rule).
            Some(o) if config.skip_existing => Ok(ack(false, objects::view(&o, &s))),
            // D375: what the message changes is proposed, never written.
            Some(o) if config.propose => {
                let values: serde_json::Map<String, Value> = req
                    .properties
                    .iter()
                    .filter(|(k, v)| o.properties.get(k.as_str()) != Some(*v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let title = req.title.clone().filter(|t| *t != o.title);
                let object = objects::view(&o, &s);
                if values.is_empty() && title.is_none() {
                    return Ok(ack(false, object));
                }
                let input = ProposalInput {
                    kind: Some(ProposalKind::ObjectUpdate),
                    type_key: o.type_key.clone(),
                    target_id: Some(o.id.to_string()),
                    title,
                    values,
                    base_version: Some(o.version),
                    ..proposal(&actor, req, &config.routing)
                };
                let filed = super::proposals::propose(data, org, &input).await?;
                Ok(FlowUpsertAck {
                    proposed: true,
                    proposal_id: asked(data, &req.node, &input, filed).await?,
                    ..ack(false, object)
                })
            }
            None if config.propose => {
                let input = ProposalInput {
                    kind: Some(ProposalKind::ObjectCreate),
                    type_key: config.object_type.clone(),
                    title: Some(new_title(req, &config.key, &config.object_type)),
                    values: req.properties.clone(),
                    ..proposal(&actor, req, &config.routing)
                };
                let extra = new_links(data, &s, org, def, &req.links).await?;
                let id = super::proposals::propose_by(data, org, &input, None, "", &extra).await?;
                Ok(FlowUpsertAck {
                    created: false,
                    object: None,
                    proposed: true,
                    proposal_id: asked(data, &req.node, &input, id).await?,
                    opposed: false,
                })
            }
            Some(o) => {
                let mut props = o.properties.as_object().cloned().unwrap_or_default();
                props.extend(req.properties.clone());
                let title = req.title.clone().unwrap_or(o.title.clone());
                // Compared with the server's dates in place: they are not the message's to change.
                objects::stamp(def, &actor, o.properties.as_object(), &mut props);
                // A null clears a property; on an absent one it changes nothing.
                props.retain(|_, v| !v.is_null());
                // A sync that repeats the same values writes no new version.
                if Value::Object(props.clone()) == o.properties && title == o.title {
                    return Ok(ack(false, objects::view(&o, &s)));
                }
                let written = objects::update_on(
                    data,
                    org,
                    &actor,
                    o.id,
                    &ObjectInput {
                        type_key: o.type_key.clone(),
                        title,
                        properties: props,
                        expected_version: Some(req.expected_version.unwrap_or(o.version)),
                    },
                )
                .await;
                match written {
                    Ok((object, c)) => {
                        concluded = c;
                        Ok(ack(false, object))
                    }
                    // A transition that asks for approvals became a proposal (D1062).
                    Err(OntologyError::TransitionProposed(id)) => Ok(FlowUpsertAck {
                        proposed: true,
                        proposal_id: Some(id.to_string()),
                        ..ack(false, objects::view(&o, &s))
                    }),
                    Err(e) => Err(e.into()),
                }
            }
            None => {
                let input = ObjectInput {
                    type_key: config.object_type.clone(),
                    title: new_title(req, &config.key, &config.object_type),
                    properties: req.properties.clone(),
                    expected_version: None,
                };
                if let Some(l) = &linked {
                    return Ok(ack(true, l.create(data, org, &actor, &input).await?));
                }
                let Some((system, eid)) = &external else {
                    return Ok(ack(
                        true,
                        crate::services::ontology::changes::committed!(data, |txn| {
                            objects::create(txn, org, &actor, &input)
                        })?,
                    ));
                };
                // The object and its identity, in one transaction (D369).
                let object = super::changes::deferred(async {
                    let txn = data.begin().await?;
                    let object = objects::create(&txn, org, &actor, &input).await?;
                    let id = Uuid::parse_str(&object.id).map_err(|_| OntologyError::NotFound)?;
                    super::external_ids::attach_new(
                        &txn,
                        org,
                        super::external_ids::Target::Object(id),
                        system,
                        eid,
                    )
                    .await?;
                    txn.commit().await?;
                    super::changes::flush();
                    Ok::<_, OntologyError>(object)
                })
                .await?;
                Ok(ack(true, object))
            }
        }
    }
    .await;
    Ok((out?, concluded))
}

/// The other end of an `@linked` upsert and the side the upserted object
/// takes: source when its type is a source type of the link type.
struct LinkedEnd {
    link_type: String,
    other: Uuid,
    as_source: bool,
}

async fn linked_end<C: ConnectionTrait>(
    db: &C,
    s: &super::OrgSchema,
    org: i64,
    def: &pnex_core::ontology::ObjectTypeDef,
    link_type: &str,
    req: &FlowUpsertRequest,
) -> Result<LinkedEnd> {
    let lt = s
        .link_type(link_type)
        .ok_or_else(|| invalid("key", pnex_core::err_codes::FIELD_INVALID))?;
    let other = req
        .linked_id
        .as_deref()
        .and_then(|i| Uuid::parse_str(i.trim()).ok())
        .ok_or_else(|| invalid("linked_id", pnex_core::err_codes::FIELD_INVALID_UUID))?;
    // In the org, live; the link's own checks judge its type on creation.
    let o = objects::find(db, org, other).await?;
    if o.valid_to.is_some() {
        return Err(OntologyError::NotFound);
    }
    Ok(LinkedEnd {
        link_type: link_type.to_string(),
        other,
        as_source: lt.from_types.contains(&def.key),
    })
}

impl LinkedEnd {
    fn sides(&self) -> (&'static str, &'static str) {
        match self.as_source {
            true => ("source_object_id", "target_object_id"),
            false => ("target_object_id", "source_object_id"),
        }
    }

    /// The live object of `object_type` linked by an open link; the most
    /// recently created when several are.
    async fn find<C: ConnectionTrait>(
        &self,
        db: &C,
        org: i64,
        object_type: &str,
    ) -> Result<Option<crate::models::_entities::objects::Model>> {
        use sea_orm::FromQueryResult;
        let (mine, theirs) = self.sides();
        Ok(crate::models::_entities::objects::Model::find_by_statement(
            sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT o.* FROM objects o JOIN resource_edges e ON e.{mine} = o.id
                         WHERE e.org_id = $1 AND e.relation = $2 AND e.{theirs} = $3
                           AND e.valid_to IS NULL AND o.org_id = $1 AND o.type_key = $4
                           AND o.valid_to IS NULL AND o.erased_at IS NULL
                         ORDER BY o.created_at DESC, o.id LIMIT 1"
                ),
                vec![
                    org.into(),
                    self.link_type.clone().into(),
                    self.other.into(),
                    object_type.into(),
                ],
            ),
        )
        .one(db)
        .await?)
    }

    /// The object and its link, in one transaction: the link's checks
    /// (types, objections) refuse both.
    async fn create<C: ConnectionTrait + TransactionTrait>(
        &self,
        db: &C,
        org: i64,
        actor: &Actor,
        input: &ObjectInput,
    ) -> Result<pnex_core::ontology::api::ObjectView> {
        super::changes::deferred(async {
            let txn = db.begin().await?;
            let object = objects::create(&txn, org, actor, input).await?;
            let (source_id, target_id) = match self.as_source {
                true => (object.id.clone(), self.other.to_string()),
                false => (self.other.to_string(), object.id.clone()),
            };
            links::create(
                &txn,
                org,
                actor,
                &LinkInput {
                    link_type: self.link_type.clone(),
                    source_id,
                    target_id,
                    attributes: Default::default(),
                    valid_from: None,
                    valid_to: None,
                },
            )
            .await?;
            txn.commit().await?;
            super::changes::flush();
            Ok(object)
        })
        .await
    }
}

/// Most links one proposed object may carry (`msg.links`).
const NEW_LINKS_MAX: usize = 10;

/// `msg.links` of a proposed object, checked now so that the proposal does
/// not fail on acceptance: link types from this object type, live targets
/// of the org (R1) whose type the link type accepts.
async fn new_links<C: ConnectionTrait>(
    db: &C,
    s: &super::OrgSchema,
    org: i64,
    def: &pnex_core::ontology::ObjectTypeDef,
    wanted: &[pnex_core::ontology::flow::FlowNewLink],
) -> Result<Vec<super::proposals::ExtraLink>> {
    if wanted.len() > NEW_LINKS_MAX {
        return Err(invalid("links", pnex_core::err_codes::FIELD_INVALID));
    }
    let mut out = Vec::with_capacity(wanted.len());
    for (i, l) in wanted.iter().enumerate() {
        let field = |f: &str| format!("links[{i}].{f}");
        let lt = s
            .link_type(&l.link_type)
            .filter(|lt| lt.from_types.admits(&def.key, &|t, i| s.implements(t, i)))
            .ok_or_else(|| invalid(field("link_type"), pnex_core::err_codes::FIELD_INVALID))?;
        let id = Uuid::parse_str(l.target_id.trim())
            .map_err(|_| invalid(field("target_id"), pnex_core::err_codes::FIELD_INVALID_UUID))?;
        let o = objects::find(db, org, id).await?;
        if o.valid_to.is_some() {
            return Err(OntologyError::NotFound);
        }
        if !lt.to_types.admits(&o.type_key, &|t, i| s.implements(t, i)) {
            return Err(invalid(
                field("target_id"),
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
        out.push(super::proposals::ExtraLink {
            link_type: l.link_type.clone(),
            target_id: id.to_string(),
        });
    }
    Ok(out)
}

/// `case_detection` (live-monitoring.md D1399): an unusual series, proposed to the cases.
pub async fn detection(
    db: &DatabaseConnection,
    req: &FlowDetectionRequest,
) -> std::result::Result<FlowDetectionAck, NodeError> {
    let FlowNodeKind::CaseDetection { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    spend(req.node.org_id)?;
    let actor = actor(db, &req.node).await?;
    Ok(super::cases::series::propose(db, req.node.org_id, &actor, &config, req).await?)
}

/// `identity_match` (ontology-identity.md D1405): what one object shares with the others of its type.
pub async fn identity_match(
    db: &DatabaseConnection,
    req: &FlowMatchRequest,
) -> std::result::Result<MatchReport, NodeError> {
    let FlowNodeKind::IdentityMatch { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    spend(req.node.org_id)?;
    let id = Uuid::parse_str(req.object_id.trim())
        .map_err(|_| invalid("object_id", pnex_core::err_codes::FIELD_INVALID_UUID))?;
    let actor = actor(db, &req.node).await?;
    Ok(super::matching::run(db, req.node.org_id, &actor, &config, id).await?)
}

/// `check_record`: one run of a watch check (partners.md D426).
pub async fn check(
    db: &DatabaseConnection,
    req: &pnex_core::ontology::check::CheckRecordRequest,
) -> std::result::Result<super::cases::watch::Recorded, NodeError> {
    let FlowNodeKind::CheckRecord { .. } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    spend(req.node.org_id)?;
    let actor = actor(db, &req.node).await?;
    let origin = pnex_core::ontology::EVENT_ORIGIN_FLOW;
    let mut rec =
        super::cases::watch::record(db, req.node.org_id, &actor, origin, &req.run).await?;
    // A case the deployer may not see: the run is recorded, its ids never go back (SEC-145).
    if let Some(case) = rec
        .ack
        .case_id
        .as_deref()
        .and_then(|c| Uuid::parse_str(c).ok())
    {
        let user = crate::services::provenance::launcher(db, &actor.source_ref).await?;
        if super::cases::hidden(db, req.node.org_id, user.unwrap_or(-1), case).await? {
            rec.ack.case_id = None;
            rec.ack.event_id = None;
        }
    }
    Ok(rec)
}

/// Title of an object created from a message: the message's, else its key.
/// Whether the name of a new object with a personal title objected at the
/// object it is about (`msg.about`, D447): an employee list must not bring
/// back someone who objected at that company.
async fn name_opposed<C: ConnectionTrait>(
    db: &C,
    def: &pnex_core::ontology::ObjectTypeDef,
    org: i64,
    req: &FlowUpsertRequest,
    key: &str,
) -> Result<bool> {
    let Some(about) = req.about.as_deref().and_then(|a| Uuid::parse_str(a).ok()) else {
        return Ok(false);
    };
    if !def.title_classification.is_personal() {
        return Ok(false);
    }
    let title = new_title(req, key, &def.key);
    super::opposition::any_recorded(db, org, &[super::opposition::title_key(&title, about)]).await
}

fn new_title(req: &FlowUpsertRequest, key: &str, object_type: &str) -> String {
    req.title
        .clone()
        .unwrap_or_else(|| match req.properties.get(key) {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => object_type.to_string(),
        })
}

/// What every proposal of an upsert carries: who proposes, how sure, why, and who
/// decides by when (D1063).
fn proposal(
    actor: &Actor,
    req: &FlowUpsertRequest,
    routing: &pnex_core::ontology::proposal::Routing,
) -> ProposalInput {
    ProposalInput {
        routing: routing.clone(),
        origin: actor.source_ref.clone(),
        confidence: req.confidence.map(|c| c.clamp(0.0, 100.0)),
        evidence: req.evidence.clone(),
        ..Default::default()
    }
}

/// The id a proposal node answers. In a run of an exposed flow, a change asked for before
/// answers the proposal it has, so that the run waits for it or fails with it.
async fn asked<C: ConnectionTrait>(
    db: &C,
    node: &FlowNodeRef,
    input: &ProposalInput,
    filed: Option<Uuid>,
) -> Result<Option<String>> {
    let id = match filed {
        None if node.run_id.is_some() => {
            super::proposals::filed_before(db, node.org_id, input).await?
        }
        filed => filed,
    };
    Ok(id.map(|i| i.to_string()))
}

/// `link_upsert`: open (or update the attributes of the open link), or
/// close it after merging the message's attributes (a reason, who
/// decided). With `skip_closed`, a pair closed before answers its last
/// closed link instead of opening a new one (web-presence.md D362).
pub async fn link(
    db: &DatabaseConnection,
    req: &FlowLinkRequest,
) -> std::result::Result<Value, NodeError> {
    link_on(db, db, req, false).await
}

/// `link` with the links and objects read and written on `data` (a scenario's transaction in
/// a trial, D1449); the node, its rights and its author are read on `db`.
pub async fn link_on<C: ConnectionTrait + TransactionTrait>(
    db: &DatabaseConnection,
    data: &C,
    req: &FlowLinkRequest,
    trial: bool,
) -> std::result::Result<Value, NodeError> {
    let FlowNodeKind::LinkUpsert { mut config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    let service = service_run(db, &req.node).await?;
    config.propose |= service;
    let org = req.node.org_id;
    spend(org)?;
    let actor = actor(db, &req.node).await?;
    let (src, tgt) = (
        link_end(
            data,
            org,
            &config.source_key,
            "source",
            &req.source_id,
            &req.source_external_id,
        )
        .await?,
        link_end(
            data,
            org,
            &config.target_key,
            "target",
            &req.target_id,
            &req.target_external_id,
        )
        .await?,
    );
    let s = schema(data, org).await?;
    let (src, tgt) = match s.link_type(&config.link_type) {
        Some(lt) => lt.ordered(src, tgt),
        None => (src, tgt),
    };
    let caller = crate::services::flow_runs::caller_rights(db, &req.node, "ontology:write").await?;
    if let Some(c) = &caller {
        c.sees(db, org, &src.to_string()).await?;
        c.sees(db, org, &tgt.to_string()).await?;
    }
    let view = |mut l: pnex_core::ontology::api::LinkView| {
        if let Some(c) = &caller {
            c.hide.link(&s, &mut l);
        }
        view(l)
    };
    // D369: the link named by its own identity, when the node keys it so.
    let identity = match pnex_core::ontology::external::external_system(&config.link_key) {
        Some(system) => Some((
            system,
            req.link_external_id
                .as_deref()
                .and_then(pnex_core::ontology::external::external_id_of)
                .ok_or_else(|| invalid("link_external_id", pnex_core::err_codes::FIELD_INVALID))?,
        )),
        None => None,
    };
    let named = match &identity {
        Some((system, eid)) => named_link(data, org, &config.link_type, system, eid).await?,
        None => None,
    };
    // The link an identity names may join other objects than the message says.
    if let (Some(c), Some(e)) = (&caller, &named) {
        for end in [e.source_object_id, e.target_object_id]
            .into_iter()
            .flatten()
        {
            c.sees(db, org, &end.to_string()).await?;
        }
    }
    if let (Some(e), Some((system, eid)), false) = (&named, &identity, config.close) {
        // A service account moves none: refused below, as any change of an open link.
        if !service && (e.source_object_id, e.target_object_id) != (Some(src), Some(tgt)) {
            // Moved in the outside system: the old pair closes, the new one takes
            // the identity, in one transaction (Shan, 2026-12-03).
            let id = e.id;
            let input = link_input(&config.link_type, src, tgt, req);
            let moved = super::changes::deferred(async {
                let txn = data.begin().await?;
                links::close(&txn, org, &actor, id, req.valid_from.as_deref()).await?;
                let created = links::create(&txn, org, &actor, &input).await?;
                super::external_ids::attach_new(
                    &txn,
                    org,
                    super::external_ids::Target::Link(created.id),
                    system,
                    eid,
                )
                .await?;
                txn.commit().await?;
                super::changes::flush();
                Ok::<_, OntologyError>(created)
            })
            .await?;
            return Ok(view(moved));
        }
    }
    let was_named = named.is_some();
    let open = match named {
        Some(e) => Some(e),
        None => {
            resource_edges::Entity::find()
                .filter(resource_edges::Column::OrgId.eq(org))
                .filter(resource_edges::Column::Relation.eq(&config.link_type))
                .filter(resource_edges::Column::SourceObjectId.eq(src))
                .filter(resource_edges::Column::TargetObjectId.eq(tgt))
                .filter(resource_edges::Column::ValidTo.is_null())
                .one(data)
                .await?
        }
    };
    // An open link of the pair that has no identity in that system yet takes it.
    let unnamed = identity.is_some() && !was_named && open.is_some();
    if open.is_none() && config.skip_closed && !config.close {
        let closed = resource_edges::Entity::find()
            .filter(resource_edges::Column::OrgId.eq(org))
            .filter(resource_edges::Column::Relation.eq(&config.link_type))
            .filter(resource_edges::Column::SourceObjectId.eq(src))
            .filter(resource_edges::Column::TargetObjectId.eq(tgt))
            .order_by_desc(resource_edges::Column::ValidTo)
            .one(data)
            .await?;
        if let Some(e) = closed {
            return Ok(view(links::views(data, org, &[e]).await?.remove(0)));
        }
    }
    // A service account proposes a new link; it closes or changes none (D1422).
    if service && (open.is_some() || config.close) {
        return Err(NodeError::Denied("ontology:write"));
    }
    // D375: a new link is proposed, never written by the flow itself.
    if open.is_none() && config.propose && !config.close {
        let input = pnex_core::ontology::proposal::ProposalInput {
            kind: Some(pnex_core::ontology::proposal::ProposalKind::LinkCreate),
            type_key: config.link_type.clone(),
            source_id: Some(src.to_string()),
            link_target_id: Some(tgt.to_string()),
            values: req.attributes.clone(),
            origin: actor.source_ref.clone(),
            confidence: req.confidence.map(|c| c.clamp(0.0, 100.0)),
            evidence: req.evidence.clone(),
            routing: config.routing.clone(),
            ..Default::default()
        };
        let id = match req.accept.as_deref().filter(|_| !service) {
            // shortcut: a link proposal of a trial skips its auto-accept (`decide` writes outside
            // the scenario's transaction), even at the merge: a person accepts it. Upgrade when
            // `decide` runs on a given connection.
            Some(rule) if !trial => {
                super::proposals::propose_accepted(db, org, &actor, &input, rule).await?
            }
            _ => super::proposals::propose(data, org, &input).await?,
        };
        let id = asked(data, &req.node, &input, id).await?;
        return Ok(serde_json::json!({ "proposed": true, "proposal_id": id }));
    }
    Ok(view(match (open, config.close) {
        (Some(e), true) => crate::services::ontology::changes::committed!(data, |txn| async {
            if !req.attributes.is_empty() {
                let mut attrs = e.attributes.as_object().cloned().unwrap_or_default();
                attrs.extend(req.attributes.clone());
                links::update(txn, org, &actor, e.id, &attrs).await?;
            }
            links::close(txn, org, &actor, e.id, req.valid_from.as_deref()).await
        })?,
        (None, true) => return Err(OntologyError::NotFound.into()),
        (Some(e), false) if !keeps_best(&config.keep_best, &e.attributes, &req.attributes) => {
            links::views(data, org, &[e]).await?.remove(0)
        }
        (Some(e), false) => {
            let mut attrs = e.attributes.as_object().cloned().unwrap_or_default();
            attrs.extend(req.attributes.clone());
            crate::services::ontology::changes::committed!(data, |txn| async {
                let v = links::update(txn, org, &actor, e.id, &attrs).await?;
                if let (true, Some((system, eid))) = (unnamed, &identity) {
                    let target = super::external_ids::Target::Link(v.id);
                    super::external_ids::attach_new(txn, org, target, system, eid).await?;
                }
                Ok::<_, OntologyError>(v)
            })?
        }
        (None, false) => {
            let input = link_input(&config.link_type, src, tgt, req);
            let Some((system, eid)) = &identity else {
                return Ok(view(crate::services::ontology::changes::committed!(
                    data,
                    |txn| links::create(txn, org, &actor, &input)
                )?));
            };
            // The link and its identity, in one transaction (D369).
            super::changes::deferred(async {
                let txn = data.begin().await?;
                let created = links::create(&txn, org, &actor, &input).await?;
                super::external_ids::attach_new(
                    &txn,
                    org,
                    super::external_ids::Target::Link(created.id),
                    system,
                    eid,
                )
                .await?;
                txn.commit().await?;
                super::changes::flush();
                Ok::<_, OntologyError>(created)
            })
            .await?
        }
    }))
}

fn link_input(link_type: &str, src: Uuid, tgt: Uuid, req: &FlowLinkRequest) -> LinkInput {
    LinkInput {
        link_type: link_type.to_string(),
        source_id: src.to_string(),
        target_id: tgt.to_string(),
        attributes: req.attributes.clone(),
        valid_from: req.valid_from.clone(),
        valid_to: None,
    }
}

/// The open link of this type an identity names, if any. A closed one gave
/// its identity up (D369).
async fn named_link<C: ConnectionTrait>(
    db: &C,
    org: i64,
    link_type: &str,
    system: &str,
    external_id: &str,
) -> Result<Option<resource_edges::Model>> {
    let id = match super::external_ids::resolve(db, org, system, external_id, true).await {
        Ok(x) => x.link_id,
        Err(OntologyError::NotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(id) = id else {
        return Ok(None);
    };
    Ok(resource_edges::Entity::find_by_id(id)
        .filter(resource_edges::Column::OrgId.eq(org))
        .filter(resource_edges::Column::Relation.eq(link_type))
        .filter(resource_edges::Column::ValidTo.is_null())
        .one(db)
        .await?)
}

/// One end of a link: its object id, or its external id when `key` is
/// `@external:<system>` (D369); unknown in the org is not found.
async fn link_end<C: ConnectionTrait>(
    db: &C,
    org: i64,
    key: &str,
    side: &str,
    id: &str,
    external_id: &Option<String>,
) -> Result<Uuid> {
    let Some(system) = pnex_core::ontology::external::external_system(key) else {
        return Uuid::parse_str(id.trim()).map_err(|_| {
            invalid(
                format!("{side}_id"),
                pnex_core::err_codes::FIELD_INVALID_UUID,
            )
        });
    };
    let eid = external_id
        .as_deref()
        .and_then(pnex_core::ontology::external::external_id_of)
        .ok_or_else(|| {
            invalid(
                format!("{side}_external_id"),
                pnex_core::err_codes::FIELD_INVALID,
            )
        })?;
    super::external_ids::resolve(db, org, system, &eid, false)
        .await?
        .object_id
        .as_deref()
        .and_then(|i| Uuid::parse_str(i).ok())
        .ok_or(OntologyError::NotFound)
}

/// Whether the message may rewrite an open link's attributes under
/// `keep_best`: not when it brings a lower value of that attribute.
fn keeps_best(key: &str, stored: &Value, incoming: &serde_json::Map<String, Value>) -> bool {
    let (Some(old), Some(new)) = (
        stored.get(key).and_then(Value::as_f64),
        incoming.get(key).and_then(Value::as_f64),
    ) else {
        return true;
    };
    new >= old
}

fn view(l: pnex_core::ontology::api::LinkView) -> Value {
    serde_json::to_value(l).unwrap_or(Value::Null)
}

/// What a node needs in the org schema.
enum Need {
    Query {
        object_type: String,
        links: Vec<String>,
    },
    Writable {
        object_type: String,
        key: String,
    },
    Link(String),
    /// States of an enum property.
    States {
        object_type: String,
        property: String,
        states: Vec<String>,
    },
    /// A type that declares clues, all on link types of the organization.
    Clues(String),
    Aggregate(Box<pnex_core::ontology::aggregate::AggregateQuery>),
}

impl Need {
    fn met(&self, s: &super::OrgSchema) -> bool {
        match self {
            Self::Query { object_type, links } => {
                s.knows(object_type) && links.iter().all(|l| s.link_type(l).is_some())
            }
            Self::Writable { object_type, key } => s.object_type(object_type).is_some_and(|t| {
                !t.native()
                    && match pnex_core::ontology::flow::linked_type(key) {
                        // The type is one end of the link type.
                        Some(l) => s.link_type(l).is_some_and(|lt| {
                            lt.from_types.contains(&t.key) || lt.to_types.contains(&t.key)
                        }),
                        None => {
                            key == "id"
                                || pnex_core::ontology::external::external_system(key).is_some()
                                || t.properties.iter().any(|p| &p.key == key && p.unique)
                        }
                    }
            }),
            Self::Link(l) => s.link_type(l).is_some(),
            Self::States {
                object_type,
                property,
                states,
            } => {
                let state_of = |t: &pnex_core::ontology::ObjectTypeDef, key: &str| {
                    t.properties
                        .iter()
                        .find(|p| p.key == key)
                        .filter(|p| p.is_state())
                        .is_some_and(|p| match &p.kind {
                            PropertyKind::Enum { values } => {
                                states.iter().all(|v| values.contains(v))
                            }
                            _ => false,
                        })
                };
                match s.object_type(object_type) {
                    Some(t) => state_of(t, property),
                    // An interface (D1443): every type that implements it, on the property
                    // that fills the field.
                    None => {
                        let mut filled = s.types.iter().filter_map(|(t, _, _)| {
                            Some((t, t.implements.get(object_type)?.get(property)?))
                        });
                        let mut any = false;
                        filled.all(|(t, p)| {
                            any = true;
                            state_of(t, p)
                        }) && any
                    }
                }
            }
            Self::Clues(t) => s.object_type(t).is_some_and(|t| {
                !t.clues.is_empty()
                    && t.clues
                        .iter()
                        .filter_map(|c| c.link_type())
                        .all(|l| s.link_type(l).is_some())
            }),
            Self::Aggregate(q) => super::aggregate::validate(s, q, Redaction::NONE).is_ok(),
        }
    }
}

/// Deploy gate: the ontology nodes name a type (with its unique key) or a
/// link type of the org schema.
pub async fn deploy_violations(
    db: &DatabaseConnection,
    org_id: i64,
    g: &FlowGraph,
) -> Result<Vec<pnex_core::FlowViolation>> {
    let mut out = Vec::new();
    let mut needs = Vec::new();
    for n in &g.nodes {
        let (check, need) = match &n.kind {
            FlowNodeKind::OntologyQuery { config } => (
                config.check_deployable(),
                Need::Query {
                    object_type: config.object_type.clone(),
                    links: config.link_types().cloned().collect(),
                },
            ),
            FlowNodeKind::OntologyAggregate { config } => (
                config.check_deployable(),
                Need::Aggregate(Box::new(config.request(config.filters.clone()))),
            ),
            FlowNodeKind::ObjectUpsert { config } => (
                config.check_deployable(),
                Need::Writable {
                    object_type: config.object_type.clone(),
                    key: config.key.clone(),
                },
            ),
            FlowNodeKind::LinkUpsert { config } => (
                config.check_deployable(),
                Need::Link(config.link_type.clone()),
            ),
            FlowNodeKind::OntologyTrigger { config } if !config.states.is_empty() => (
                config.check_deployable(),
                Need::States {
                    object_type: config.object_type.clone(),
                    property: config.properties.concat(),
                    states: config.states.clone(),
                },
            ),
            FlowNodeKind::CaseDetection { config } => (
                config.check_deployable(),
                Need::Writable {
                    object_type: config.object_type.clone(),
                    key: config.key.clone(),
                },
            ),
            FlowNodeKind::IdentityMatch { config } => (
                config.check_deployable(),
                Need::Clues(config.object_type.clone()),
            ),
            _ => continue,
        };
        match check {
            Some((code, message)) => out.push(pnex_core::FlowViolation::new(
                Some(n.id.as_str()),
                code,
                message,
            )),
            None => needs.push((n.id.clone(), need)),
        }
    }
    // Outbox nodes name a consumer of the org (D1061).
    for n in &g.nodes {
        let (FlowNodeKind::OntologyOutboxRead { config }
        | FlowNodeKind::OntologyOutboxAck { config }) = &n.kind
        else {
            continue;
        };
        let problem = match config.check_deployable() {
            Some(p) => Some(p),
            None => match super::outbox::get(db, org_id, &config.consumer).await {
                Ok(_) => None,
                Err(super::outbox::OutboxError::NotFound) => Some((
                    pnex_core::err_codes::OUTBOX_CONSUMER_NOT_FOUND,
                    "the node names no outbox consumer of the organization".to_string(),
                )),
                Err(super::outbox::OutboxError::Db(e)) => return Err(e.into()),
                Err(_) => None,
            },
        };
        if let Some((code, message)) = problem {
            out.push(pnex_core::FlowViolation::new(
                Some(n.id.as_str()),
                code,
                message,
            ));
        }
    }
    for n in &g.nodes {
        let object_set = match &n.kind {
            FlowNodeKind::OntologyQuery { config } => &config.object_set,
            FlowNodeKind::OntologyAggregate { config } => &config.object_set,
            _ => continue,
        };
        let Some(key) = object_set else { continue };
        if super::object_sets::query_of(db, org_id, key)
            .await?
            .is_none()
        {
            out.push(pnex_core::FlowViolation::new(
                Some(n.id.as_str()),
                pnex_core::err_codes::ONTOLOGY_NODE_UNKNOWN,
                "the node names an object set absent from the organization",
            ));
        }
    }
    if needs.is_empty() {
        return Ok(out);
    }
    let s = schema(db, org_id).await?;
    for (id, need) in needs {
        if !need.met(&s) {
            out.push(pnex_core::FlowViolation::new(
                Some(id.as_str()),
                pnex_core::err_codes::ONTOLOGY_NODE_UNKNOWN,
                "the node names a type, key, state or link type absent from the organization ontology",
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_best_never_lowers_an_open_link() {
        let stored = serde_json::json!({"score": 100, "nda_proof": true});
        let msg = |v: Value| {
            serde_json::json!({"score": v})
                .as_object()
                .cloned()
                .unwrap()
        };
        assert!(!keeps_best("score", &stored, &msg(70.into())));
        assert!(keeps_best("score", &stored, &msg(100.into())));
        assert!(keeps_best("", &stored, &msg(70.into())), "option off");
        assert!(
            keeps_best("score", &serde_json::json!({}), &msg(70.into())),
            "nothing stored"
        );
    }

    /// D1443: a trigger on an interface waits for a state of every type that implements it.
    #[test]
    fn states_on_an_interface_need_them_on_every_type() {
        let typed = |key: &str, prop: &str, values: Value| -> pnex_core::ontology::ObjectTypeDef {
            serde_json::from_value(serde_json::json!({ "key": key, "name": key,
                "implements": { "running": { "state": prop } },
                "properties": [{ "key": prop, "kind": "enum", "values": values }] }))
            .unwrap()
        };
        let schema = |b: Value| super::super::OrgSchema {
            types: vec![
                (
                    typed("pump", "status", serde_json::json!(["on", "off"])),
                    1,
                    None,
                ),
                (typed("fan", "mode", b), 1, None),
            ],
            links: Vec::new(),
            transition_rules: Vec::new(),
        };
        let need = |states: &[&str]| Need::States {
            object_type: "running".into(),
            property: "state".into(),
            states: states.iter().map(|s| s.to_string()).collect(),
        };
        let both = schema(serde_json::json!(["on", "off", "eco"]));
        assert!(need(&["off"]).met(&both));
        assert!(!need(&["eco"]).met(&both), "a pump has no eco");
        assert!(!need(&["off"]).met(&schema(serde_json::json!(["on"]))));
        let unknown = Need::States {
            object_type: "nothing".into(),
            property: "state".into(),
            states: vec!["off".into()],
        };
        assert!(!unknown.met(&both), "no type implements it");
    }
}
