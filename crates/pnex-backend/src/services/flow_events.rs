//! Durable flow events (flow-engine.md §3.12, D1294). A producer records an event in its
//! own transaction. [`publish`] then numbers the events of the org and wakes its triggers.
//! Each trigger reads after its cursor and acknowledges what its flow finished, so a
//! runtime that stops loses nothing.

use std::time::Duration;

use pnex_core::agent_chains::AgentRunFinishedEvent;
use pnex_core::flow::FlowNodeKind;
use pnex_core::flow_events::{
    wake_channel, FlowEvent, FlowEventsAck, FlowEventsReply, FlowEventsRequest, IN_FLIGHT_MAX,
};
use pnex_core::ontology::flow::FlowNodeRef;
use pnex_core::ontology::trigger::OntologyEvent;
use pnex_core::pipelines::{DatasetEvent, PipelineEvent};
use redis::aio::ConnectionManager;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement, TransactionTrait,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::services::db_lock::{ns, xact_lock};
use crate::services::ontology::flow_nodes::{deployed, NodeError};
use crate::services::ontology::OntologyError;

pub const DATASET: &str = "dataset";
pub const PIPELINE: &str = "pipeline";
pub const AGENT_RUN: &str = "agent_run";
pub const ONTOLOGY: &str = "ontology";
pub const API_CALL: &str = "api_call";

/// An event older than this is neither delivered nor kept.
const KEPT: &str = "7 days";
/// Stops of the runtime an unfinished event survives (requirement 38).
const ATTEMPTS_MAX: i32 = 5;
/// Rows looked at by one read, matching or not.
const SCAN: i64 = 500;
const VALKEY_TIMEOUT: Duration = Duration::from_secs(5);

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// Keeps one event. Call it in the transaction of what it tells, then [`publish`].
pub async fn record<T: serde::Serialize>(
    db: &impl ConnectionTrait,
    org_id: i64,
    kind: &str,
    event: &T,
) -> Result<(), DbErr> {
    let payload = serde_json::to_value(event).map_err(|e| DbErr::Custom(e.to_string()))?;
    db.execute_raw(stmt(
        "INSERT INTO flow_events (org_id, kind, payload) VALUES ($1, $2, $3)",
        vec![org_id.into(), kind.into(), payload.into()],
    ))
    .await?;
    Ok(())
}

/// [`record`] for many events, in their order.
pub async fn record_many(
    db: &impl ConnectionTrait,
    org_id: i64,
    kind: &str,
    events: Vec<Value>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "INSERT INTO flow_events (org_id, kind, payload) \
         SELECT $1, $2, e FROM jsonb_array_elements($3) WITH ORDINALITY AS t(e, n) ORDER BY n",
        vec![org_id.into(), kind.into(), Value::Array(events).into()],
    ))
    .await?;
    Ok(())
}

/// Those of `types` that an ontology trigger of the org follows, with what it follows:
/// the type itself or an interface the type implements (ontology-evolution.md D1443).
pub async fn followed_types(
    db: &impl ConnectionTrait,
    org_id: i64,
    types: Vec<String>,
) -> Result<Vec<(String, String)>, DbErr> {
    db.query_all_raw(stmt(
        "SELECT DISTINCT t.key, c.object_type FROM flow_cursors c, unnest($2::text[]) AS t(key) \
         WHERE c.org_id = $1 AND (c.object_type = t.key OR EXISTS ( \
           SELECT 1 FROM object_types o JOIN object_type_versions v \
             ON v.object_type_id = o.id AND v.version = o.current_version \
           WHERE o.org_id = $1 AND o.key = t.key AND v.definition->'implements' ? c.object_type))",
        vec![org_id.into(), types.into()],
    ))
    .await?
    .iter()
    .map(|r| Ok((r.try_get("", "key")?, r.try_get("", "object_type")?)))
    .collect()
}

/// Numbers the waiting events of an org, then wakes its triggers. A wake-up that does not
/// leave loses nothing: a trigger also reads on its own every 30 s.
pub async fn publish(
    db: &DatabaseConnection,
    valkey: Option<ConnectionManager>,
    org_id: i64,
) -> Result<(), DbErr> {
    let txn = db.begin().await?;
    // One publisher at a time per org: positions become visible in their order.
    xact_lock(&txn, ns::FLOW_EVENTS, org_id).await?;
    let numbered = txn
        .execute_raw(stmt(
            "UPDATE flow_events e SET position = n.position FROM \
           (SELECT id, nextval('flow_event_position') AS position FROM \
             (SELECT id FROM flow_events WHERE org_id = $1 AND position IS NULL ORDER BY id) w) n \
         WHERE e.id = n.id",
            vec![org_id.into()],
        ))
        .await?;
    txn.commit().await?;
    let Some(mut conn) = valkey.filter(|_| numbered.rows_affected() > 0) else {
        return Ok(());
    };
    let wake = redis::AsyncCommands::publish::<_, _, i64>(&mut conn, wake_channel(org_id), "");
    match tokio::time::timeout(VALKEY_TIMEOUT, wake).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => tracing::warn!(org_id, error = %e, "flow triggers not woken"),
        Err(_) => tracing::warn!(org_id, "flow triggers not woken: valkey timeout"),
    }
    Ok(())
}

/// One round of the background sweep: drops the old events and publishes what waits,
/// after a pod lost between a commit and [`publish`] or a commit of the pipeline worker.
pub async fn sweep(
    db: &DatabaseConnection,
    valkey: Option<ConnectionManager>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        &format!("DELETE FROM flow_events WHERE created_at < now() - interval '{KEPT}'"),
        vec![],
    ))
    .await?;
    let orgs = db
        .query_all_raw(stmt(
            "SELECT DISTINCT org_id FROM flow_events WHERE position IS NULL",
            vec![],
        ))
        .await?;
    for row in &orgs {
        publish(db, valkey.clone(), row.try_get("", "org_id")?).await?;
    }
    Ok(())
}

/// What a deployed trigger takes: the kind of its events and its filter.
struct Wanted {
    kind: &'static str,
    /// Set for an ontology trigger.
    object_type: Option<String>,
    /// The first read takes what came before it: a call is never lost (requirement 1).
    from_start: bool,
    matches: Box<dyn Fn(&Value) -> bool + Send + Sync>,
}

fn wanted<T: DeserializeOwned>(
    kind: &'static str,
    matches: impl Fn(&T) -> bool + Send + Sync + 'static,
) -> Wanted {
    Wanted {
        kind,
        object_type: None,
        from_start: false,
        matches: Box::new(move |v| T::deserialize(v).is_ok_and(|e| matches(&e))),
    }
}

/// From the deployed version, never from the request (the runtime is untrusted).
async fn wanted_by(db: &DatabaseConnection, node: &FlowNodeRef) -> Result<Wanted, NodeError> {
    Ok(match deployed(db, node).await? {
        FlowNodeKind::DatasetTrigger { config } => {
            wanted(DATASET, move |e: &DatasetEvent| config.matches(e))
        }
        FlowNodeKind::PipelineTrigger { config } => {
            wanted(PIPELINE, move |e: &PipelineEvent| config.matches(e))
        }
        FlowNodeKind::AgentRunFinished { config } => {
            let flow_id = node.flow_id;
            wanted(AGENT_RUN, move |e: &AgentRunFinishedEvent| {
                e.matches_in(&config, flow_id)
            })
        }
        FlowNodeKind::ApiIn { .. } => {
            let (flow_id, node_id) = (node.flow_id, node.node_id.clone());
            Wanted {
                from_start: true,
                ..wanted(API_CALL, move |e: &pnex_core::flow_api::ApiCallEvent| {
                    e.flow_id == flow_id && e.node_id == node_id
                })
            }
        }
        FlowNodeKind::OntologyTrigger { config } => Wanted {
            object_type: Some(config.object_type.clone()),
            ..{
                // The flow's own writes carry this source (`skip_own`).
                let own = format!("flow:{}@", node.flow_id);
                wanted(ONTOLOGY, move |e: &OntologyEvent| config.matches(e, &own))
            }
        },
        _ => return Err(NodeError::NotDeployed),
    })
}

fn db_err(e: DbErr) -> NodeError {
    NodeError::Onto(OntologyError::Db(e))
}

/// The events after `after` that match, with the last position looked at.
async fn scan(
    db: &DatabaseConnection,
    org_id: i64,
    wanted: &Wanted,
    after: i64,
    up_to: i64,
    limit: usize,
) -> Result<FlowEventsReply, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT position, payload FROM flow_events WHERE org_id = $1 AND kind = $2 \
                 AND position > $3 AND position <= $4 AND created_at > now() - interval '{KEPT}' \
                 ORDER BY position LIMIT {SCAN}"
            ),
            vec![
                org_id.into(),
                wanted.kind.into(),
                after.into(),
                up_to.into(),
            ],
        ))
        .await?;
    let mut reply = FlowEventsReply {
        next: after,
        more: rows.len() as i64 == SCAN,
        ..Default::default()
    };
    for row in &rows {
        let mut payload: Value = row.try_get("", "payload")?;
        let matches = (wanted.matches)(&payload);
        // A flow reads the values of an object back: its event names it only.
        if let Some(p) = payload.as_object_mut() {
            p.remove("entered");
            p.remove("implements");
        }
        if matches && reply.events.len() == limit {
            reply.more = true;
            break;
        }
        reply.next = row.try_get("", "position")?;
        if matches {
            reply.events.push(FlowEvent {
                position: reply.next,
                payload,
            });
        }
    }
    Ok(reply)
}

/// The next events of a deployed trigger. Its first start only sets the cursor: a new
/// flow gets no history (requirement 35).
pub async fn read(
    db: &DatabaseConnection,
    req: &FlowEventsRequest,
) -> Result<FlowEventsReply, NodeError> {
    let wanted = wanted_by(db, &req.node).await?;
    let n = &req.node;
    let key = || -> Vec<sea_orm::Value> { vec![n.flow_id.into(), n.node_id.clone().into()] };
    let cursor = if req.after.is_none() {
        // What was handed out and not finished goes again, one event at a time: the event
        // that stops the runtime is then the one the cursor waits for.
        db.query_one_raw(stmt(
            "INSERT INTO flow_cursors AS c (flow_id, node_id, org_id, object_type, position, delivered, retry_until) \
             SELECT $1, $2, $3, $4, p, p, p FROM \
               (SELECT CASE WHEN $5 THEN 0 ELSE coalesce(max(position), 0) END AS p \
                FROM flow_events WHERE org_id = $3) m \
             ON CONFLICT (flow_id, node_id) DO UPDATE SET retry_until = c.delivered, updated_at = now(), \
               object_type = excluded.object_type, \
               attempts = CASE WHEN c.delivered > c.position THEN c.attempts + 1 ELSE 0 END \
             RETURNING position, retry_until, attempts",
            vec![
                n.flow_id.into(),
                n.node_id.clone().into(),
                n.org_id.into(),
                wanted.object_type.clone().into(),
                wanted.from_start.into(),
            ],
        ))
        .await
    } else {
        db.query_one_raw(stmt(
            "SELECT position, retry_until, attempts FROM flow_cursors WHERE flow_id = $1 AND node_id = $2",
            key(),
        ))
        .await
    }
    .map_err(db_err)?
    .ok_or(NodeError::NotDeployed)?;
    let get = |c: &str| cursor.try_get::<i64>("", c).map_err(db_err);
    let (mut position, retry_until) = (get("position")?, get("retry_until")?);
    let mut skipped = None;
    if req.after.is_none() && cursor.try_get::<i32>("", "attempts").map_err(db_err)? >= ATTEMPTS_MAX
    {
        let bad = scan(db, n.org_id, &wanted, position, retry_until, 1)
            .await
            .map_err(db_err)?;
        skipped = bad.events.first().map(|e| e.position);
        position = skipped.unwrap_or(bad.next);
        tracing::warn!(org_id = n.org_id, flow_id = n.flow_id, node_id = %n.node_id, position,
            "flow event skipped: unfinished at {ATTEMPTS_MAX} stops of the runtime");
        let mut values = key();
        values.push(position.into());
        db.execute_raw(stmt(
            "UPDATE flow_cursors SET position = $3, attempts = 0, updated_at = now() \
             WHERE flow_id = $1 AND node_id = $2",
            values,
        ))
        .await
        .map_err(db_err)?;
    }
    let after = req.after.unwrap_or(position);
    let mut reply = if after < retry_until {
        if after > position {
            // The event handed out before is not finished yet.
            FlowEventsReply {
                next: after,
                ..Default::default()
            }
        } else {
            scan(db, n.org_id, &wanted, position, retry_until, 1)
                .await
                .map(|mut r| {
                    // The window holds no more event of this node: leave it.
                    if r.events.is_empty() && !r.more {
                        r.next = retry_until;
                        r.more = true;
                    }
                    r
                })
                .map_err(db_err)?
        }
    } else {
        let limit = req.limit.min(IN_FLIGHT_MAX);
        scan(db, n.org_id, &wanted, after, i64::MAX, limit)
            .await
            .map_err(db_err)?
    };
    let mut values = key();
    values.push(reply.next.into());
    db.execute_raw(stmt(
        "UPDATE flow_cursors SET delivered = $3, updated_at = now() \
         WHERE flow_id = $1 AND node_id = $2 AND delivered < $3",
        values,
    ))
    .await
    .map_err(db_err)?;
    reply.skipped = skipped;
    if wanted.kind == API_CALL {
        let ids = reply
            .events
            .iter()
            .filter_map(|e| e.payload["run_id"].as_str()?.parse().ok())
            .collect();
        crate::services::flow_runs::mark_running(db, ids)
            .await
            .map_err(db_err)?;
    }
    Ok(reply)
}

/// Moves the cursor of a deployed trigger, never backwards nor past what it was handed.
pub async fn ack(db: &DatabaseConnection, req: &FlowEventsAck) -> Result<(), NodeError> {
    wanted_by(db, &req.node).await?;
    let n = &req.node;
    db.execute_raw(stmt(
        "UPDATE flow_cursors SET position = $3, attempts = 0, updated_at = now() \
         WHERE flow_id = $1 AND node_id = $2 AND position < $3 AND $3 <= delivered",
        vec![n.flow_id.into(), n.node_id.clone().into(), req.up_to.into()],
    ))
    .await
    .map_err(db_err)?;
    Ok(())
}
