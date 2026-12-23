//! Write-back validated on PneX data (ontology.md D1069). Accepting a proposal on a type
//! that a consumer's write mapping covers leaves one row per consumer, in the transaction
//! of the write, with the accepted values. A background task sends each row once through
//! the consumer's `rest` connector and keeps its state: written, conflict or failed, with
//! a machine code. Only an accepted proposal writes to a tool: an import from the tool
//! never comes back to it.

use std::collections::HashMap;
use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::err_codes;
use pnex_core::ontology::write_back::{
    DeclaredCall, Marks, TypeMapping, WriteBack, WriteBackState, WriteBackView, WriteMethod,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::changes;
use crate::services::connectors::{self, RestTarget, Target};
use crate::services::external_calls::{Ended, Leaving};

/// Rows sent per pass.
const BATCH: u64 = 20;
/// A row left `sending` this long lost its answer (a server stopped mid-call).
const SENDING_STALE_SECS: i64 = 600;

use err_codes::{
    WRITE_BACK_CONFLICT as CONFLICT, WRITE_BACK_NO_EXTERNAL_ID,
    WRITE_BACK_NO_VERSION as NO_VERSION, WRITE_BACK_OBJECT_GONE as OBJECT_GONE,
    WRITE_BACK_OUTCOME_UNKNOWN as OUTCOME_UNKNOWN, WRITE_BACK_UNMAPPED as UNMAPPED,
};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The consumers of the org that carry a write mapping.
pub async fn mappings<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<Vec<(String, WriteBack)>, DbErr> {
    Ok(db
        .query_all_raw(stmt(
            "SELECT key, write_back FROM ontology_outbox_consumers \
             WHERE org_id = $1 AND write_back IS NOT NULL ORDER BY key",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .filter_map(|r| {
            let key: String = r.try_get("", "key").ok()?;
            let w = serde_json::from_value(r.try_get::<Value>("", "write_back").ok()?).ok()?;
            Some((key, w))
        })
        .collect())
}

/// The systems where `object_id` has an outside identity.
pub async fn systems_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    object_id: Option<Uuid>,
) -> Result<Vec<String>, DbErr> {
    let Some(id) = object_id else {
        return Ok(Vec::new());
    };
    Ok(db
        .query_all_raw(stmt(
            "SELECT system FROM external_ids WHERE org_id = $1 AND object_id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .iter()
        .filter_map(|r| r.try_get("", "system").ok())
        .collect())
}

/// Whether a type mapping writes these values: an update of a mapped field on a known
/// record, or a creation the mapping declares for a record the tool does not have.
fn writes(m: &TypeMapping, known: bool, values: &Map<String, Value>) -> bool {
    match known {
        true => m.update.is_some() && values.keys().any(|k| m.fields.contains_key(k)),
        false => m.create.is_some(),
    }
}

/// `(consumer, system)` each write-back these values would make.
pub async fn plan<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    type_key: &str,
    object_id: Option<Uuid>,
    values: &Map<String, Value>,
) -> Result<Vec<(String, String)>, DbErr> {
    let all = mappings(db, org_id).await?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let known = systems_of(db, org_id, object_id).await?;
    Ok(targets(&all, type_key, &known, values))
}

/// [`plan`] on mappings and identities already read.
pub fn targets(
    all: &[(String, WriteBack)],
    type_key: &str,
    known: &[String],
    values: &Map<String, Value>,
) -> Vec<(String, String)> {
    all.iter()
        .filter(|(_, w)| {
            w.types
                .get(type_key)
                .is_some_and(|m| writes(m, known.contains(&w.system), values))
        })
        .map(|(k, w)| (k.clone(), w.system.clone()))
        .collect()
}

/// Leaves one `waiting` row per write-back of an accepted proposal, in the caller's
/// transaction: the write and its write-back commit together or not at all.
pub async fn enqueue<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    proposal_id: Uuid,
    type_key: &str,
    object_id: Uuid,
    values: &Map<String, Value>,
) -> Result<(), DbErr> {
    for (consumer, system) in plan(db, org_id, type_key, Some(object_id), values).await? {
        db.execute_raw(stmt(
            "INSERT INTO proposal_write_backs \
               (org_id, proposal_id, consumer_key, system, object_id, vals) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
            vec![
                org_id.into(),
                proposal_id.into(),
                consumer.into(),
                system.into(),
                object_id.into(),
                Value::Object(values.clone()).into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

/// The write-backs of these proposals, by proposal.
pub async fn of<C: ConnectionTrait>(
    db: &C,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<WriteBackView>>, DbErr> {
    let mut out: HashMap<Uuid, Vec<WriteBackView>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let rows = db
        .query_all_raw(stmt(
            "SELECT proposal_id, consumer_key, system, state, reason, updated_at \
             FROM proposal_write_backs WHERE proposal_id = ANY($1) ORDER BY id",
            vec![ids.to_vec().into()],
        ))
        .await?;
    for r in rows {
        let (Ok(id), Ok(at)) = (
            r.try_get::<Uuid>("", "proposal_id"),
            r.try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", "updated_at"),
        ) else {
            continue;
        };
        out.entry(id).or_default().push(WriteBackView {
            consumer: r.try_get("", "consumer_key").unwrap_or_default(),
            system: r.try_get("", "system").unwrap_or_default(),
            state: r
                .try_get::<String>("", "state")
                .ok()
                .and_then(|s| WriteBackState::parse(&s))
                .unwrap_or_default(),
            reason: r.try_get::<Option<String>>("", "reason").ok().flatten(),
            updated_at: at.to_rfc3339(),
        });
    }
    Ok(out)
}

/// Sends the waiting rows, every 5 s.
pub fn spawn(ctx: &AppContext) {
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            if let Err(e) = drain(&db).await {
                tracing::warn!(error = %e, "write-back pass stopped");
            }
        }
    });
}

/// One pass: rows left `sending` by a stopped server fail with an unknown outcome, then
/// up to [`BATCH`] waiting rows are claimed and sent. Returns the rows sent.
pub async fn drain(db: &DatabaseConnection) -> Result<usize, DbErr> {
    db.execute_raw(stmt(
        "UPDATE proposal_write_backs SET state = 'failed', reason = $1, updated_at = now() \
         WHERE state = 'sending' AND updated_at < now() - make_interval(secs => $2::float8)",
        vec![OUTCOME_UNKNOWN.into(), (SENDING_STALE_SECS as f64).into()],
    ))
    .await?;
    // Claimed in one statement: another server skips these rows, and a row is never sent
    // twice, even if this server stops before it records the answer.
    let rows = db
        .query_all_raw(stmt(
            "UPDATE proposal_write_backs SET state = 'sending', updated_at = now() \
             WHERE id IN (SELECT id FROM proposal_write_backs WHERE state = 'waiting' \
               ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, org_id, consumer_key, system, object_id, vals",
            vec![(BATCH as i64).into()],
        ))
        .await?;
    for r in &rows {
        let id: i64 = r.try_get("", "id")?;
        let (state, reason) = match send(db, r).await {
            Ok(()) => (WriteBackState::Written, None),
            Err(Outcome::Conflict) => (WriteBackState::Conflict, Some(CONFLICT)),
            Err(Outcome::Failed(code)) => (WriteBackState::Failed, Some(code)),
            Err(Outcome::Db(e)) => {
                tracing::warn!(error = %e, id, "write-back failed on the database");
                (WriteBackState::Failed, Some(OUTCOME_UNKNOWN))
            }
        };
        db.execute_raw(stmt(
            "UPDATE proposal_write_backs SET state = $2, reason = $3, updated_at = now() \
             WHERE id = $1",
            vec![id.into(), state.as_str().into(), reason.into()],
        ))
        .await?;
    }
    Ok(rows.len())
}

enum Outcome {
    Conflict,
    Failed(&'static str),
    Db(DbErr),
}

impl From<DbErr> for Outcome {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

/// The outside id and version of an object in a system.
async fn identity<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    object_id: Uuid,
    system: &str,
) -> Result<Option<(String, Option<String>)>, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT external_id, version FROM external_ids \
             WHERE org_id = $1 AND object_id = $2 AND system = $3",
            vec![org_id.into(), object_id.into(), system.into()],
        ))
        .await?
        .and_then(|r| {
            Some((
                r.try_get("", "external_id").ok()?,
                r.try_get::<Option<String>>("", "version").ok()?,
            ))
        }))
}

async fn send(db: &DatabaseConnection, r: &QueryResult) -> Result<(), Outcome> {
    let org_id: i64 = r.try_get("", "org_id")?;
    let consumer: String = r.try_get("", "consumer_key")?;
    let system: String = r.try_get("", "system")?;
    let object_id: Uuid = r.try_get("", "object_id")?;
    let vals: Map<String, Value> = r
        .try_get::<Value>("", "vals")?
        .as_object()
        .cloned()
        .unwrap_or_default();
    let w = mappings(db, org_id)
        .await?
        .into_iter()
        .find(|(k, w)| *k == consumer && w.system == system)
        .map(|(_, w)| w)
        .ok_or(Outcome::Failed(UNMAPPED))?;
    let object = super::objects::find(db, org_id, object_id)
        .await
        .ok()
        .filter(|o| o.valid_to.is_none())
        .ok_or(Outcome::Failed(OBJECT_GONE))?;
    let m = w
        .types
        .get(&object.type_key)
        .ok_or(Outcome::Failed(UNMAPPED))?;
    let mut marks = Marks {
        fields: vals
            .iter()
            .filter_map(|(k, v)| Some((m.fields.get(k)?.clone(), v.clone())))
            .collect(),
        title: object.title.clone(),
        props: object.properties.as_object().cloned().unwrap_or_default(),
        ..Default::default()
    };
    let connector = Uuid::parse_str(&w.connector).map_err(|_| Outcome::Failed(UNMAPPED))?;
    let ring = crate::services::markets::keyring()
        .ok_or(Outcome::Failed(err_codes::CONNECTOR_UNREACHABLE))?;
    let mut target = match connectors::target(db, ring, org_id, None, Some(connector)).await {
        Ok(Target::Rest(t)) => t,
        Ok(_) => return Err(Outcome::Failed(UNMAPPED)),
        Err(code) => return Err(Outcome::Failed(code)),
    };
    let out = Out {
        db,
        org_id,
        source: format!("write_back:{consumer}"),
        system: target.host(),
    };
    match identity(db, org_id, object_id, &system).await? {
        Some((id, known)) => {
            let (Some(update), Some(version)) = (&m.update, &m.version) else {
                return Err(Outcome::Failed(UNMAPPED));
            };
            if marks.fields.is_empty() {
                return Err(Outcome::Failed(UNMAPPED));
            }
            marks.id = Some(id);
            let read = |a: Value| {
                a.pointer(&version.pointer)
                    .and_then(|v| match v {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .ok_or(Outcome::Failed(NO_VERSION))
            };
            let now = read(call(&out, &mut target, &version.call, &marks, false).await?)?;
            // The record moved since PneX last wrote or read it: the proposal no longer
            // holds (D1069). Without a known version the first write sets it.
            if known.is_some_and(|k| k != now) {
                conflict(db, org_id, &object, &consumer).await?;
                return Err(Outcome::Conflict);
            }
            call(&out, &mut target, update, &marks, true).await?;
            let after = read(call(&out, &mut target, &version.call, &marks, false).await?)?;
            db.execute_raw(stmt(
                "UPDATE external_ids SET version = $4, synced_at = now(), updated_at = now() \
                 WHERE org_id = $1 AND object_id = $2 AND system = $3",
                vec![
                    org_id.into(),
                    object_id.into(),
                    system.clone().into(),
                    after.into(),
                ],
            ))
            .await?;
            Ok(())
        }
        None => {
            let create = m.create.as_ref().ok_or(Outcome::Failed(UNMAPPED))?;
            let by_type = match &create.link {
                Some(link) => {
                    let (linked, linked_type) = linked(db, org_id, object_id, link)
                        .await?
                        .ok_or(Outcome::Failed(WRITE_BACK_NO_EXTERNAL_ID))?;
                    marks.linked_id = identity(db, org_id, linked, &system)
                        .await?
                        .map(|(id, _)| id);
                    linked_type
                }
                None => object.type_key.clone(),
            };
            let c = create
                .calls
                .get(&by_type)
                .ok_or(Outcome::Failed(UNMAPPED))?;
            let answer = call(&out, &mut target, c, &marks, true).await?;
            if let Some(p) = &create.id_pointer {
                let id = match answer.pointer(p) {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    // Written, but its id is not where the mapping says: the next write
                    // would create a second record, so the row says so.
                    _ => return Err(Outcome::Failed(err_codes::CONNECTOR_REST_NOT_JSON)),
                };
                super::external_ids::written_back(db, org_id, object_id, &system, &id)
                    .await
                    .map_err(|_| Outcome::Failed(err_codes::ONTOLOGY_EXTERNAL_ID_TAKEN))?;
            }
            Ok(())
        }
    }
}

/// The object at the other end of the newest open link of this type, and its type.
async fn linked<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    object_id: Uuid,
    link: &str,
) -> Result<Option<(Uuid, String)>, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT o.id, o.type_key FROM resource_edges e JOIN objects o ON o.id = \
               CASE WHEN e.source_object_id = $2 THEN e.target_object_id ELSE e.source_object_id END \
             WHERE e.org_id = $1 AND e.relation = $3 AND e.valid_to IS NULL \
               AND $2 IN (e.source_object_id, e.target_object_id) AND o.valid_to IS NULL \
             ORDER BY e.valid_from DESC LIMIT 1",
            vec![org_id.into(), object_id.into(), link.into()],
        ))
        .await?
        .and_then(|r| Some((r.try_get("", "id").ok()?, r.try_get("", "type_key").ok()?))))
}

/// What the journal writes of every call of one write-back (connectors.md D1238).
struct Out<'a> {
    db: &'a DatabaseConnection,
    org_id: i64,
    source: String,
    system: String,
}

async fn call(
    out: &Out<'_>,
    t: &mut RestTarget,
    c: &DeclaredCall,
    marks: &Marks,
    writes: bool,
) -> Result<Value, Outcome> {
    let path = marks.path(&c.path).map_err(Outcome::Failed)?;
    let body = marks.body(&c.body).map_err(Outcome::Failed)?;
    let method = match c.method {
        WriteMethod::Post => reqwest::Method::POST,
        WriteMethod::Put => reqwest::Method::PUT,
        WriteMethod::Patch => reqwest::Method::PATCH,
    };
    let line = Leaving {
        org_id: out.org_id,
        source: &out.source,
        system: &out.system,
        request: "",
        request_id: "",
        collection: "",
        version: None,
        writes,
        method: method.as_str(),
    };
    let line = line.open(out.db).await?;
    let done = t.send(method.clone(), t.url(&path), &body).await;
    let end = Ended {
        error: done.as_ref().err().copied(),
        ..Default::default()
    };
    line.close(out.db, end).await;
    done.map_err(Outcome::Failed)
}

/// Tells the flows following the object that its write-back met a conflict: one of them
/// proposes again from the tool's current state (D1069).
async fn conflict(
    db: &impl ConnectionTrait,
    org_id: i64,
    object: &crate::models::_entities::objects::Model,
    consumer: &str,
) -> Result<(), DbErr> {
    let change = changes::Change {
        org_id,
        action: "proposal.write_conflict".into(),
        object_id: object.id.to_string(),
        type_key: object.type_key.clone(),
        source_ref: format!("write_back:{consumer}"),
        before: Value::Null.into(),
        after: serde_json::json!({ "consumer": consumer, "code": CONFLICT }).into(),
    };
    changes::write(db, vec![change]).await?;
    changes::flush();
    Ok(())
}
