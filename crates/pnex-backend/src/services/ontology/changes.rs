//! Provenance journal (D184): every object and link change lands in the
//! org's O2 `object_changes` stream (before / after, `source_ref`). No
//! audit table in the database; retention is O2's (D72).
//!
//! Writes are best effort and queued (`notify_journal` school): a journal
//! failure never fails the write it describes. The events the flows follow are kept in the
//! database instead, in the same transaction ([`write`], flow-engine.md D1294).
//! Reads never provision O2.
//! A transaction wraps its work in [`deferred`] so its changes are queued
//! only once it committed (pipelines.md D350).

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use loco_rs::prelude::*;
use pnex_core::ontology::api::{ChangeView, LinkView, ObjectView};
use pnex_core::ontology::interface::Implements;
use pnex_core::ontology::system_object_types;
use pnex_core::ontology::trigger::{OntologyEvent, ON_LINK, ON_OBJECT, ON_PROPOSAL};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::services::flow_events;
use crate::services::openobserve::{ensure_org_credentials, provisioned_credentials, Client};

pub const OBJECT_CHANGES_STREAM: &str = "object_changes";
/// One row per change of a property with a history (crm.md
/// D722): `before` and `after` of the journal are text, not to be grouped.
pub const OBJECT_TRANSITIONS_STREAM: &str = "object_transitions";
const WINDOW_US: i64 = 365 * 24 * 3600 * 1_000_000;

/// One change. `object_id` is the object, or each end for a link change
/// (a link change is journaled once per end so both histories show it).
#[derive(Debug, Clone)]
pub struct Change {
    pub org_id: i64,
    pub action: String,
    pub object_id: String,
    pub type_key: String,
    pub source_ref: String,
    pub before: Doc,
    pub after: Doc,
}

/// A change document kept as JSON text: an import holds thousands of them
/// until it commits, and a `Value` tree costs several times its text.
#[derive(Debug, Clone)]
pub struct Doc(Arc<str>);

impl Doc {
    pub fn of<T: serde::Serialize>(v: &T) -> Self {
        Self(
            serde_json::to_string(v)
                .unwrap_or_else(|_| "null".into())
                .into(),
        )
    }
}

impl From<Value> for Doc {
    fn from(v: Value) -> Self {
        Self(v.to_string().into())
    }
}

impl std::fmt::Display for Doc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Change {
    pub fn object(
        org_id: i64,
        action: &str,
        source_ref: &str,
        before: Value,
        after: &ObjectView,
    ) -> Self {
        Self {
            org_id,
            action: action.into(),
            object_id: after.id.clone(),
            type_key: after.type_key.clone(),
            source_ref: source_ref.into(),
            before: before.into(),
            after: Doc::of(after),
        }
    }

    /// The two entries of a link change, one per end.
    pub fn link(org_id: i64, action: &str, source_ref: &str, link: &LinkView) -> [Self; 2] {
        // Both ends share one document.
        let (before, after) = (
            Doc::from(Value::Null),
            Doc::from(super::links::document(link.clone())),
        );
        [&link.source, &link.target].map(|end| Self {
            org_id,
            action: action.into(),
            object_id: end.id.clone(),
            type_key: end.type_key.clone(),
            source_ref: source_ref.into(),
            before: before.clone(),
            after: after.clone(),
        })
    }
}

pub fn document_of(c: &Change, ts_us: i64) -> Value {
    serde_json::json!({
        "_timestamp": ts_us,
        "action": c.action,
        "object_id": c.object_id,
        "type_key": c.type_key,
        "source_ref": c.source_ref,
        // Stored as text: O2 flattens nested objects into columns.
        "before": c.before.to_string(),
        "after": c.after.to_string(),
    })
}

pub fn change_of(hit: &Value) -> ChangeView {
    let s = |k: &str| {
        hit.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let doc = |k: &str| {
        hit.get(k)
            .and_then(Value::as_str)
            .and_then(|t| serde_json::from_str(t).ok())
            .unwrap_or(Value::Null)
    };
    let at = hit
        .get("_timestamp")
        .and_then(Value::as_i64)
        .and_then(chrono::DateTime::from_timestamp_micros)
        .map(|t| t.to_rfc3339())
        .unwrap_or_default();
    ChangeView {
        at,
        action: s("action"),
        source_ref: s("source_ref"),
        before: doc("before"),
        after: doc("after"),
    }
}

/// Queue bound: past it changes are dropped (counted, logged), never
/// blocking the write they describe.
const QUEUE_MAX: usize = 100_000;
/// One O2 request carries up to this many documents...
const BATCH_MAX: usize = 1_000;
/// ...or what arrived within this window.
const BATCH_WINDOW: Duration = Duration::from_secs(1);

/// A change with the instant it was queued (µs), i.e. after its commit.
type Queued = (Change, i64);

static WRITER: LazyLock<Mutex<Option<mpsc::Sender<Queued>>>> = LazyLock::new(|| Mutex::new(None));
static DROPPED: AtomicU64 = AtomicU64::new(0);

tokio::task_local! {
    static PENDING: RefCell<Vec<Change>>;
    /// Set by [`discarded`] and [`held`]: a [`flush`] inside waits for the end of the scope.
    static HOLD: Hold;
}

/// Runs `work` (which opens and commits a transaction) holding back the
/// changes it submits: queued when it returns `Ok`, discarded on `Err`
/// (rolled back, nothing to journal). Nests: an inner scope hands its
/// changes to the outer one.
pub async fn deferred<T, E, F>(work: F) -> std::result::Result<T, E>
where
    F: Future<Output = std::result::Result<T, E>>,
{
    let (out, held) = PENDING
        .scope(RefCell::new(Vec::new()), async {
            let out = work.await;
            (out, PENDING.with(|p| p.take()))
        })
        .await;
    if out.is_ok() {
        held.into_iter().for_each(submit);
    }
    out
}

/// Queues a change for the background writer, or holds it until the
/// enclosing [`deferred`] scope commits.
/// The transitions a change holds, for the properties with a history. A value
/// the journal does not show as changed is no transition.
pub fn transitions_of(
    c: &Change,
    defs: &[pnex_core::ontology::schema::PropertyDef],
    ts_us: i64,
) -> Vec<Value> {
    if !matches!(c.action.as_str(), "object.create" | "object.update") {
        return Vec::new();
    }
    let tracked: Vec<_> = defs.iter().filter(|d| d.history.is_some()).collect();
    if tracked.is_empty() {
        return Vec::new();
    }
    let read = |d: &Doc| serde_json::from_str::<Value>(&d.to_string()).unwrap_or_default();
    let (before, after) = (read(&c.before), read(&c.after));
    tracked
        .iter()
        .filter_map(|d| {
            let of = |v: &Value| v["properties"][&d.key].as_str().map(str::to_string);
            let (from, to) = (of(&before), of(&after));
            (from != to).then(|| {
                serde_json::json!({
                    "_timestamp": ts_us,
                    "object_id": c.object_id,
                    "type_key": c.type_key,
                    "property": d.key,
                    "from_value": from.unwrap_or_default(),
                    "to_value": to.unwrap_or_default(),
                })
            })
        })
        .collect()
}

pub fn submit(change: Change) {
    let mut change = Some(change);
    if PENDING
        .try_with(|p| {
            let mut p = p.borrow_mut();
            // The writer's queue takes no more than this at once: a large
            // import drops the rest now instead of holding it to its commit.
            match change.take() {
                Some(c) if p.len() < QUEUE_MAX => p.push(c),
                Some(_) => dropped(),
                None => {}
            }
        })
        .is_ok()
    {
        return;
    }
    if let Some(change) = change {
        queue(change);
    }
}

/// Runs `work` and drops every change it submits: what a scenario replays in a transaction
/// it rolls back never reaches the journal nor a flow (ontology-evolution.md D1448).
/// A [`deferred`] scope or a [`flush`] inside drops its changes too.
pub async fn discarded<T, F: Future<Output = T>>(work: F) -> T {
    HOLD.scope(Hold::Discard, PENDING.scope(RefCell::new(Vec::new()), work))
        .await
}

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    Discard,
    UntilEnd,
}

/// [`deferred`] over writes that commit their own transactions inside one outer
/// transaction: what they flush waits for `work` to succeed (a branch merge, D1449).
pub async fn held<T, E, F>(work: F) -> std::result::Result<T, E>
where
    F: Future<Output = std::result::Result<T, E>>,
{
    deferred(HOLD.scope(Hold::UntilEnd, work)).await
}

/// Queues what the enclosing [`deferred`] scope holds, right after its
/// transaction committed: later errors of the same call (a read after the
/// commit) no longer discard it.
pub fn flush() {
    if HOLD.try_with(|_| ()).is_ok() {
        return;
    }
    let held = PENDING.try_with(|p| p.take()).unwrap_or_default();
    held.into_iter().for_each(queue);
}

fn queue(change: Change) {
    if HOLD.try_with(|h| *h == Hold::Discard).unwrap_or(false) {
        return;
    }
    let tx = WRITER.lock().expect("object changes writer").clone();
    let Some(tx) = tx else {
        tracing::debug!("object changes writer not running, change dropped");
        return;
    };
    let at = chrono::Utc::now().timestamp_micros();
    if tx.try_send((change, at)).is_err() {
        dropped();
    }
}

fn dropped() {
    let n = DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
    if n == 1 || n.is_multiple_of(10_000) {
        tracing::warn!(dropped = n, "object changes queue full, changes dropped");
    }
}

/// The flow event of a change (operational-platform.md D998): `None` for what
/// a flow does not follow (an action invocation).
pub fn event_of(c: &Change, at_us: i64) -> Option<OntologyEvent> {
    let parse = |d: &Doc| serde_json::from_str::<Value>(&d.0).unwrap_or(Value::Null);
    let (kind, rest) = c.action.split_once('.')?;
    let mut ev = OntologyEvent {
        event: String::new(),
        action: c.action.clone(),
        object_id: c.object_id.clone(),
        object_type: c.type_key.clone(),
        changed: Vec::new(),
        entered: Default::default(),
        implements: Default::default(),
        link_type: String::new(),
        other_id: String::new(),
        origin: String::new(),
        proposal_id: String::new(),
        source_ref: c.source_ref.clone(),
        ts_ms: at_us / 1000,
    };
    let after = parse(&c.after);
    match kind {
        "object" => {
            ev.event = ON_OBJECT.into();
            let before = parse(&c.before);
            let props = |v: &Value| v.get("properties").and_then(Value::as_object).cloned();
            let (b, a) = (
                props(&before).unwrap_or_default(),
                props(&after).unwrap_or_default(),
            );
            let mut changed: Vec<String> = a
                .iter()
                .filter(|(k, v)| b.get(*k) != Some(*v))
                .map(|(k, _)| k.clone())
                .chain(b.keys().filter(|k| !a.contains_key(*k)).cloned())
                .collect();
            changed.sort();
            ev.changed = changed;
        }
        "link" => {
            ev.event = ON_LINK.into();
            ev.link_type = after["link_type"].as_str().unwrap_or_default().into();
            let (src, dst) = (
                after["source"]["id"].as_str(),
                after["target"]["id"].as_str(),
            );
            let other = if src == Some(c.object_id.as_str()) {
                dst
            } else {
                src
            };
            ev.other_id = other.unwrap_or_default().into();
        }
        "proposal" => {
            ev.event = ON_PROPOSAL.into();
            ev.action = rest.into();
            ev.link_type = after["type_key"].as_str().unwrap_or_default().into();
            ev.other_id = after["other_id"].as_str().unwrap_or_default().into();
            ev.origin = after["origin"].as_str().unwrap_or_default().into();
            ev.proposal_id = after["proposal_id"].as_str().unwrap_or_default().into();
        }
        _ => return None,
    }
    Some(ev)
}

/// The enum properties of each of `types` whose values are not personal, and the
/// interfaces it implements (D1443), by type key.
async fn enums_of(
    db: &impl sea_orm::ConnectionTrait,
    org_id: i64,
    types: &[String],
) -> std::result::Result<HashMap<String, (Vec<String>, Implements)>, DbErr> {
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT v.definition FROM object_types t JOIN object_type_versions v \
               ON v.object_type_id = t.id AND v.version = t.current_version \
             WHERE t.org_id = $1 AND t.key = ANY($2::text[])",
            vec![org_id.into(), types.to_vec().into()],
        ))
        .await?;
    let mut defs = system_object_types();
    for r in &rows {
        defs.extend(serde_json::from_value(r.try_get("", "definition")?).ok());
    }
    let mut out: HashMap<String, (Vec<String>, Implements)> = HashMap::new();
    for d in defs {
        let keys = d.properties.iter().filter(|p| p.is_state());
        let entry = out.entry(d.key.clone()).or_default();
        entry.0.extend(keys.map(|p| p.key.clone()));
        entry.1.extend(d.implements);
    }
    Ok(out)
}

/// Journals changes and keeps their events for the flows that follow their type
/// (flow-engine.md D1294), on the connection that made them: with a transaction, a flow
/// hears a change if and only if it is committed. One call is one org.
pub async fn write(
    db: &impl sea_orm::ConnectionTrait,
    changes: Vec<Change>,
) -> std::result::Result<(), DbErr> {
    let Some(org_id) = changes.first().map(|c| c.org_id) else {
        return Ok(());
    };
    let mut types: Vec<String> = changes.iter().map(|c| c.type_key.clone()).collect();
    types.sort();
    types.dedup();
    let follows = flow_events::followed_types(db, org_id, types).await?;
    let mut followed: Vec<String> = follows.iter().map(|(t, _)| t.clone()).collect();
    followed.sort();
    followed.dedup();
    let enums = if followed.is_empty() {
        HashMap::new()
    } else {
        enums_of(db, org_id, &followed).await?
    };
    let at = chrono::Utc::now().timestamp_micros();
    let events: Vec<Value> = changes
        .iter()
        .filter(|c| followed.contains(&c.type_key))
        .filter_map(|c| {
            let mut ev = event_of(c, at)?;
            let (keys, implements) = enums.get(&c.type_key).cloned().unwrap_or_default();
            // Only the interfaces a trigger follows travel with the event.
            ev.implements = implements
                .into_iter()
                .filter(|(i, _)| follows.iter().any(|(t, f)| t == &c.type_key && f == i))
                .collect();
            if ev.event == ON_OBJECT {
                let after: Value = serde_json::from_str(&c.after.0).unwrap_or_default();
                ev.entered = keys
                    .iter()
                    .filter(|k| ev.changed.contains(k))
                    .filter_map(|k| Some((k.clone(), after["properties"][k].as_str()?.into())))
                    .collect();
            }
            Some(ev)
        })
        .filter_map(|e| serde_json::to_value(e).ok())
        .collect();
    if !events.is_empty() {
        flow_events::record_many(db, org_id, flow_events::ONTOLOGY, events).await?;
    }
    changes.into_iter().for_each(submit);
    Ok(())
}

/// Runs one write of the ontology in its own transaction, for a caller that has none:
/// `committed!(db, |txn| links::close(txn, org_id, actor, id, None))`.
macro_rules! committed {
    ($db:expr, |$txn:ident| $write:expr) => {
        $crate::services::ontology::changes::deferred(async {
            let txn = sea_orm::TransactionTrait::begin($db).await?;
            let $txn = &txn;
            let written = $write.await?;
            txn.commit().await?;
            $crate::services::ontology::changes::flush();
            Ok::<_, $crate::services::ontology::OntologyError>(written)
        })
        .await
    };
}
pub(crate) use committed;

/// Hands the committed events of the batch to the flows. What fails here leaves with the
/// next sweep.
async fn publish_events(ctx: &AppContext, batch: &[Queued]) {
    let orgs: std::collections::BTreeSet<i64> = batch.iter().map(|(c, _)| c.org_id).collect();
    let valkey = crate::services::shared_valkey::conn(&ctx.config).await;
    for org_id in orgs {
        if let Err(e) = flow_events::publish(&ctx.db, valkey.clone(), org_id).await {
            tracing::warn!(org_id, error = %e, "ontology events not published");
        }
    }
}

/// Sends a batch, one request per org.
async fn record(ctx: &AppContext, batch: Vec<Queued>) {
    publish_events(ctx, &batch).await;
    let Some(client) = Client::of(ctx) else {
        tracing::debug!(
            "openobserve is not configured, {} change(s) dropped",
            batch.len()
        );
        return;
    };
    let mut by_org: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut transitions: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut schemas: HashMap<i64, Option<super::OrgSchema>> = HashMap::new();
    for (c, at) in &batch {
        by_org
            .entry(c.org_id)
            .or_default()
            .push(document_of(c, *at));
        if let std::collections::hash_map::Entry::Vacant(e) = schemas.entry(c.org_id) {
            e.insert(super::schema(&ctx.db, c.org_id).await.ok());
        }
        let def = schemas
            .get(&c.org_id)
            .and_then(Option::as_ref)
            .and_then(|s| s.object_type(&c.type_key));
        if let Some(def) = def {
            transitions
                .entry(c.org_id)
                .or_default()
                .extend(transitions_of(c, &def.properties, *at));
        }
    }
    for (org_id, docs) in by_org {
        let sent = match ensure_org_credentials(&ctx.db, &client, org_id).await {
            Ok(creds) => {
                let moved = transitions.remove(&org_id).unwrap_or_default();
                if !moved.is_empty() {
                    if let Err(e) = client
                        .ingest_json(
                            &creds.o2_org,
                            OBJECT_TRANSITIONS_STREAM,
                            &moved,
                            &creds.email_passcode,
                        )
                        .await
                    {
                        tracing::warn!(
                            org_id,
                            count = moved.len(),
                            "object transitions write failed: {e}"
                        );
                    }
                }
                client
                    .ingest_json(
                        &creds.o2_org,
                        OBJECT_CHANGES_STREAM,
                        &docs,
                        &creds.email_passcode,
                    )
                    .await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = sent {
            tracing::warn!(
                org_id,
                count = docs.len(),
                "object change journal write failed: {e}"
            );
        }
    }
}

/// Takes what is queued after `first`, up to `BATCH_MAX` or `BATCH_WINDOW`.
async fn batch_after(first: Queued, rx: &mut mpsc::Receiver<Queued>) -> Vec<Queued> {
    let mut batch = vec![first];
    let until = tokio::time::Instant::now() + BATCH_WINDOW;
    while batch.len() < BATCH_MAX {
        match tokio::time::timeout_at(until, rx.recv()).await {
            Ok(Some(q)) => batch.push(q),
            _ => break,
        }
    }
    batch
}

/// Background writer, spawned at boot (`after_routes`).
pub fn spawn_writer(ctx: &AppContext) {
    let (tx, mut rx) = mpsc::channel::<Queued>(QUEUE_MAX);
    *WRITER.lock().expect("object changes writer") = Some(tx);
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let mut drain = crate::services::drain::register();
        loop {
            let first = tokio::select! {
                _ = drain.stopped() => break,
                q = rx.recv() => match q {
                    Some(q) => q,
                    None => break,
                },
            };
            let batch = batch_after(first, &mut rx).await;
            record(&ctx, batch).await;
        }
        let mut rest = Vec::new();
        while let Ok(q) = rx.try_recv() {
            rest.push(q);
        }
        for chunk in rest.chunks(BATCH_MAX) {
            record(&ctx, chunk.to_vec()).await;
        }
    });
}

/// Takes the queued version changes (D1066, table `version_journal` filled
/// by a trigger on every versions table), oldest first, up to `BATCH_MAX`.
/// Removed as read: the journal stays best effort.
pub async fn drain_versions(
    db: &sea_orm::DatabaseConnection,
) -> std::result::Result<Vec<Change>, DbErr> {
    let rows = db
        .query_all_raw(sea_orm::Statement::from_string(
            db.get_database_backend(),
            format!(
                "DELETE FROM version_journal WHERE seq IN (SELECT seq FROM version_journal \
                 ORDER BY seq LIMIT {BATCH_MAX} FOR UPDATE SKIP LOCKED) \
                 RETURNING seq, org_id, kind, object_id, action, source_ref, after"
            ),
        ))
        .await?;
    let mut out = rows
        .iter()
        .map(|r| {
            Ok((
                r.try_get::<i64>("", "seq")?,
                Change {
                    org_id: r.try_get("", "org_id")?,
                    action: r.try_get("", "action")?,
                    object_id: r.try_get("", "object_id")?,
                    type_key: r.try_get("", "kind")?,
                    source_ref: r.try_get("", "source_ref")?,
                    before: Value::Null.into(),
                    after: r.try_get::<Value>("", "after")?.into(),
                },
            ))
        })
        .collect::<std::result::Result<Vec<_>, DbErr>>()?;
    out.sort_by_key(|(seq, _)| *seq);
    Ok(out.into_iter().map(|(_, c)| c).collect())
}

/// Moves the queued version changes into the journal every 2 s, spawned
/// at boot. Tests call [`drain_versions`].
pub fn spawn_version_drain(ctx: &AppContext) {
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let mut drain = crate::services::drain::register();
        loop {
            tokio::select! {
                _ = drain.stopped() => break,
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            loop {
                match drain_versions(&db).await {
                    Ok(batch) if batch.is_empty() => break,
                    Ok(batch) => {
                        let full = batch.len() == BATCH_MAX;
                        batch.into_iter().for_each(submit);
                        if !full {
                            break;
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "version journal not drained");
                        break;
                    }
                }
            }
        }
    });
}

/// History of an object, newest first. `None` = O2 absent or org never
/// provisioned (the UI says "no history").
pub async fn history(
    ctx: &AppContext,
    org_id: i64,
    object_id: &str,
    limit: i64,
) -> std::result::Result<Option<Vec<ChangeView>>, String> {
    let end = chrono::Utc::now().timestamp_micros();
    Ok(history_of(
        &ctx.db,
        Client::of(ctx).as_ref(),
        org_id,
        &[object_id.to_string()],
        end - WINDOW_US,
        end,
        limit,
    )
    .await?
    .map(|rows| rows.into_iter().map(|(_, c)| c).collect()))
}

/// Changes of several objects between two instants (µs), newest first,
/// each with its object id. `None` = journal unavailable.
pub async fn history_of(
    db: &sea_orm::DatabaseConnection,
    client: Option<&Client>,
    org_id: i64,
    object_ids: &[String],
    start_us: i64,
    end_us: i64,
    limit: i64,
) -> std::result::Result<Option<Vec<(String, ChangeView)>>, String> {
    let Some(client) = client else {
        return Ok(None);
    };
    let Some(creds) = provisioned_credentials(db, org_id).await? else {
        return Ok(None);
    };
    if object_ids.is_empty() {
        return Ok(Some(Vec::new()));
    }
    // Ids are UUIDs parsed by the callers; quotes escaped all the same.
    let ids: Vec<String> = object_ids
        .iter()
        .map(|id| format!("'{}'", id.replace('\'', "''")))
        .collect();
    let sql = format!(
        "SELECT * FROM \"{OBJECT_CHANGES_STREAM}\" WHERE object_id IN ({}) ORDER BY _timestamp DESC",
        ids.join(",")
    );
    match client
        .search_logs(
            &creds.o2_org,
            &sql,
            start_us,
            end_us,
            0,
            limit,
            &creds.email_passcode,
        )
        .await
    {
        Ok(page) => Ok(Some(
            page.hits
                .iter()
                .map(|h| {
                    let id = h
                        .get("object_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    (id, change_of(h))
                })
                .collect(),
        )),
        Err(e) if e.contains("not found") => Ok(Some(Vec::new())),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_transition_is_a_change_of_a_tracked_value_only() {
        use pnex_core::ontology::schema::{PropertyDef, PropertyHistory};
        let mut stage: PropertyDef = serde_json::from_value(serde_json::json!(
            {"key": "stage", "name": "Stage", "kind": "enum", "values": ["a", "b"]}
        ))
        .unwrap();
        stage.history = Some(PropertyHistory::default());
        let of = |action: &str, before: Value, after: Value| {
            let c = Change {
                org_id: 1,
                action: action.into(),
                object_id: "o".into(),
                type_key: "t".into(),
                source_ref: "s".into(),
                before: before.into(),
                after: after.into(),
            };
            transitions_of(&c, std::slice::from_ref(&stage), 5)
        };
        let doc = |v: &str| serde_json::json!({"properties": {"stage": v, "name": "secret"}});
        let moved = of("object.update", doc("a"), doc("b"));
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0]["from_value"], "a");
        assert_eq!(moved[0]["to_value"], "b");
        assert!(!moved[0].to_string().contains("secret"), "only the value");
        assert!(of("object.update", doc("a"), doc("a")).is_empty());
        assert!(of("object.erase", doc("a"), doc("b")).is_empty());
        // A creation enters its first value.
        let new = of("object.create", Value::Null, doc("a"));
        assert_eq!(
            (new.len(), &new[0]["from_value"]),
            (1, &serde_json::json!(""))
        );
    }

    use super::*;

    fn change(id: &str) -> Change {
        Change {
            org_id: 1,
            action: "object.create".into(),
            object_id: id.into(),
            type_key: "pump".into(),
            source_ref: "manual:7".into(),
            before: Value::Null.into(),
            after: Value::Null.into(),
        }
    }

    fn held() -> Vec<String> {
        PENDING
            .try_with(|p| p.borrow().iter().map(|c| c.object_id.clone()).collect())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn deferred_keeps_only_committed_changes() {
        // Outer scope observes what inner scopes hand over.
        PENDING
            .scope(RefCell::new(Vec::new()), async {
                let _: std::result::Result<(), ()> = deferred(async {
                    submit(change("rolled-back"));
                    Err(())
                })
                .await;
                assert!(held().is_empty());
                let _: std::result::Result<(), ()> = deferred(async {
                    submit(change("committed"));
                    assert_eq!(held(), vec!["committed".to_string()]);
                    Ok(())
                })
                .await;
                assert_eq!(held(), vec!["committed".to_string()]);
            })
            .await;
    }

    #[tokio::test]
    async fn batch_stops_at_window() {
        let (tx, mut rx) = mpsc::channel::<Queued>(8);
        tx.send((change("b"), 2)).await.unwrap();
        let batch = batch_after((change("a"), 1), &mut rx).await;
        let ids: Vec<_> = batch.iter().map(|(c, _)| c.object_id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn document_round_trip() {
        let c = Change {
            org_id: 1,
            action: "object.update".into(),
            object_id: "o1".into(),
            type_key: "pump".into(),
            source_ref: "manual:7".into(),
            before: serde_json::json!({"title": "P1"}).into(),
            after: serde_json::json!({"title": "P12"}).into(),
        };
        let v = change_of(&document_of(&c, 1_700_000_000_000_000));
        assert_eq!(v.action, "object.update");
        assert_eq!(v.source_ref, "manual:7");
        assert_eq!(v.after["title"], "P12");
        assert!(v.at.starts_with("2023-11-14"));
    }

    #[test]
    fn events_name_changed_properties_link_ends_and_decisions() {
        let change = |action: &str, before: Value, after: Value| Change {
            org_id: 1,
            action: action.into(),
            object_id: "a".into(),
            type_key: "person".into(),
            source_ref: "manual:1".into(),
            before: before.into(),
            after: after.into(),
        };
        let upd = change(
            "object.update",
            serde_json::json!({"properties": {"city": "Lyon", "name": "Jo", "x": 1}}),
            serde_json::json!({"properties": {"city": "Paris", "name": "Jo", "y": 2}}),
        );
        let ev = event_of(&upd, 5_000).unwrap();
        assert_eq!((ev.event.as_str(), ev.ts_ms), ("object", 5));
        assert_eq!(ev.changed, vec!["city", "x", "y"]);
        let link = change(
            "link.open",
            Value::Null,
            serde_json::json!({"link_type": "employs", "source": {"id": "o"}, "target": {"id": "a"}}),
        );
        let ev = event_of(&link, 0).unwrap();
        assert_eq!(
            (ev.link_type.as_str(), ev.other_id.as_str()),
            ("employs", "o")
        );
        let decided = change(
            "proposal.rejected",
            Value::Null,
            serde_json::json!({"proposal_id": "p", "origin": "pk.m", "type_key": "uses_identifier", "other_id": "i"}),
        );
        let ev = event_of(&decided, 0).unwrap();
        assert_eq!(
            (ev.event.as_str(), ev.action.as_str()),
            ("proposal", "rejected")
        );
        assert_eq!((ev.origin.as_str(), ev.other_id.as_str()), ("pk.m", "i"));
        assert!(event_of(&change("action.invoke", Value::Null, Value::Null), 0).is_none());
    }
}
