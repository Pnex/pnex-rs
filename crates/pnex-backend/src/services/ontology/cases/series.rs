//! An unusual series, proposed as a case event (live-monitoring.md D1399). The flow node
//! `case_detection` names the entity the series is about; the object it stands for says which
//! open cases the detection goes to. Without one, the proposal is a new case. An episode (one
//! entity, one start) is proposed once: a rejection holds for that episode only.

use pnex_core::ontology::api::ObjectInput;
use pnex_core::ontology::flow::{CaseDetectionConfig, FlowDetectionAck, FlowDetectionRequest};
use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
use pnex_core::ontology::{roles, CASE_STATUS, KIND_CASE, KIND_EVENT, REL_INVOLVES, REL_IN_CASE};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::super::{external_ids, invalid, links, objects, proposals, schema, Actor};
use super::super::{OntologyError, OrgSchema, Result};
use super::has_role;
use crate::models::_entities::objects as object_rows;
use pnex_core::err_codes::FIELD_INVALID;

pub(super) const SERIES_ANOMALY: &str = "series_anomaly@1";
const ENTITY_MAX: usize = 256;

pub(super) fn one_line(text: &str) -> String {
    let plain = |c: char| if c.is_control() { ' ' } else { c };
    text.trim().chars().map(plain).take(ENTITY_MAX).collect()
}

pub(super) fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The live object of this type the entity names, through `key`; `None` when the org has none.
pub(super) async fn object_of(
    db: &DatabaseConnection,
    org_id: i64,
    s: &OrgSchema,
    object_type: &str,
    key: &str,
    entity: &str,
) -> Result<Option<object_rows::Model>> {
    if let Some(system) = pnex_core::ontology::external::external_system(key) {
        let Some(eid) = pnex_core::ontology::external::external_id_of(entity) else {
            return Ok(None);
        };
        let id = match external_ids::resolve(db, org_id, system, &eid, false).await {
            Ok(x) => x.object_id.and_then(|i| Uuid::parse_str(&i).ok()),
            Err(OntologyError::NotFound) => None,
            Err(e) => return Err(e),
        };
        let Some(id) = id else { return Ok(None) };
        let o = objects::find(db, org_id, id).await?;
        return Ok((o.type_key == object_type && o.valid_to.is_none()).then_some(o));
    }
    let def = s
        .object_type(object_type)
        .ok_or_else(|| invalid("object_type", FIELD_INVALID))?;
    let p = def
        .properties
        .iter()
        .find(|p| p.key == key)
        .ok_or_else(|| invalid("key", FIELD_INVALID))?;
    let mut props = Map::new();
    props.insert(p.key.clone(), entity.into());
    // A value the key refuses names no object.
    match pnex_core::ontology::schema::check_values(std::slice::from_ref(p), &props) {
        Ok(checked) => objects::find_by_natural_key(db, org_id, def, p, &checked).await,
        Err(_) => Ok(None),
    }
}

/// The open cases that hold an object, as a piece or through an event.
pub(super) async fn open_cases_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    object: Uuid,
) -> Result<Vec<Uuid>> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT DISTINCT c.target_object_id AS id FROM resource_edges c \
               JOIN objects o ON o.id = c.target_object_id AND o.valid_to IS NULL \
                 AND coalesce(o.properties ->> $5, 'open') = 'open' \
             WHERE c.org_id = $1 AND c.relation = $3 AND c.valid_to IS NULL \
               AND (c.source_object_id = $2 OR c.source_object_id IN ( \
                 SELECT i.source_object_id FROM resource_edges i WHERE i.org_id = $1 \
                   AND i.relation = $4 AND i.valid_to IS NULL AND i.target_object_id = $2)) \
             ORDER BY id",
            vec![
                org_id.into(),
                object.into(),
                REL_IN_CASE.into(),
                REL_INVOLVES.into(),
                CASE_STATUS.into(),
            ],
        ))
        .await?;
    rows.iter().map(|r| Ok(r.try_get("", "id")?)).collect()
}

/// Proposes one episode, unless it was proposed before, whatever was decided.
pub(crate) async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    config: &CaseDetectionConfig,
    req: &FlowDetectionRequest,
) -> Result<FlowDetectionAck> {
    // PostgreSQL refuses a NUL, and a title is one line.
    let entity = one_line(&req.entity);
    if entity.is_empty() {
        return Err(invalid("entity", FIELD_INVALID));
    }
    let tomorrow = chrono::Utc::now().timestamp_millis() + 86_400_000;
    if !(0..tomorrow).contains(&req.since_ms) {
        return Err(invalid("since_ms", FIELD_INVALID));
    }
    let key = hex::encode(Sha256::digest(
        json!([
            SERIES_ANOMALY,
            req.node.flow_id,
            req.node.node_id,
            entity,
            req.since_ms
        ])
        .to_string(),
    ));
    let s = schema(db, org_id).await?;
    let object = object_of(db, org_id, &s, &config.object_type, &config.key, &entity).await?;
    let mut ack = FlowDetectionAck {
        object_id: object.as_ref().map(|o| o.id.to_string()),
        ..Default::default()
    };
    // All its cases or none: a message sent again finds the episode done.
    let txn = db.begin().await?;
    if txn
        .query_one_raw(stmt(
            "SELECT 1 AS one FROM proposals WHERE org_id = $1 AND kind = 'case_event' \
               AND vals ->> 'key' = $2 LIMIT 1",
            vec![org_id.into(), key.clone().into()],
        ))
        .await?
        .is_some()
    {
        return Ok(ack);
    }
    let cases = match &object {
        Some(o) => open_cases_of(&txn, org_id, o.id).await?,
        None => Vec::new(),
    };
    let targets: Vec<Option<Uuid>> = match cases.is_empty() {
        true => vec![None],
        false => cases.into_iter().map(Some).collect(),
    };
    let label = match config.label.trim() {
        "" => "Anomaly",
        l => l,
    };
    // A known object is named by its reference alone, which each reader sees as their rights
    // allow: the entity may be a hidden property of it (SEC-133).
    let (title, mut payload) = match &object {
        Some(o) => (label.to_string(), json!({ "object_id": o.id.to_string() })),
        None => (format!("{label}: {entity}"), json!({ "entity": entity })),
    };
    payload["measures"] = json!(req.measures);
    for case in targets {
        let input = ProposalInput {
            kind: Some(ProposalKind::CaseEvent),
            type_key: KIND_EVENT.into(),
            target_id: case.map(|c| c.to_string()),
            title: Some(title.clone()),
            values: json!({
                "key": key,
                "detector": SERIES_ANOMALY,
                "params": {},
                "members": object.iter().map(|o| o.id.to_string()).collect::<Vec<_>>(),
                "from_ms": req.since_ms,
                "new_case": case.is_none(),
                "payload": payload,
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            origin: actor.source_ref.clone(),
            routing: config.routing.clone(),
            ..Default::default()
        };
        if let Some(id) = proposals::propose(&txn, org_id, &input).await? {
            ack.new_case |= case.is_none();
            ack.proposals.push(id.to_string());
        }
    }
    txn.commit().await?;
    Ok(ack)
}

/// What the event of the detection says: the measures that made it.
pub(super) fn note(vals: &Map<String, Value>) -> String {
    let payload = vals.get("payload").cloned().unwrap_or_default();
    let measures: Vec<String> = payload["measures"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| v.is_number())
        .map(|(k, v)| format!("{k} {v}"))
        .collect();
    format!(
        "{SERIES_ANOMALY} on {}: {}",
        payload["entity"]
            .as_str()
            .or(payload["object_id"].as_str())
            .unwrap_or_default(),
        measures.join(", ")
    )
}

/// The case an accepted detection without one opens, and the detection with the members that
/// may enter it: a new case has no processing basis, so a person stays out of it (K38).
pub(crate) async fn new_case<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    vals: &Map<String, Value>,
    title: &str,
) -> Result<(Uuid, Map<String, Value>)> {
    let mut props = Map::new();
    props.insert(CASE_STATUS.into(), "open".into());
    let case = objects::create(
        db,
        org_id,
        actor,
        &ObjectInput {
            type_key: KIND_CASE.into(),
            title: title.to_string(),
            properties: props,
            expected_version: None,
        },
    )
    .await?;
    let case = Uuid::parse_str(&case.id).map_err(|_| OntologyError::NotFound)?;
    let ids: Vec<Uuid> = vals
        .get("members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| Uuid::parse_str(m.as_str()?).ok())
        .collect();
    let s = schema(db, org_id).await?;
    let members: Vec<String> = links::refs(db, org_id, ids)
        .await?
        .values()
        .filter(|o| !has_role(&s, &o.type_key, roles::PERSON))
        .map(|o| o.id.to_string())
        .collect();
    let mut vals = vals.clone();
    vals.insert("members".into(), json!(members));
    Ok((case, vals))
}
