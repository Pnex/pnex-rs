//! The events a webhook receives, added up on receipt (live-monitoring.md D1393): each
//! call adds its sums to the open steps, then its body is dropped. A step that is over
//! leaves as the series of an outpost do: once to a Table, then to the metrics.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use loco_rs::app::AppContext;
use pnex_aggregate::{Aggregator, Found, Partial};
use pnex_core::connectors::WebhookSeries;
use pnex_core::detection::{DetectionFinding, EVENT_MAX_BYTES};
use pnex_core::err_codes;
use pnex_core::outposts::{OutpostSeries, OutpostSeriesRow, CHAINS_MAX_BYTES, SERIES_MAX};
use pnex_detect::stream::{named, Kept, RuleSet, Unseen};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, DbErr, Statement,
    TransactionTrait,
};
use serde_json::value::RawValue;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::services::hooks::HookRefusal;
use crate::services::outpost_series::{self, Follow, SeriesError};
use crate::services::{rule_turn, stream_detection};

const TICK_EVERY: Duration = Duration::from_secs(5);
/// How long a step may wait for a Table that refuses it before calls are refused, so that
/// the sender keeps its events.
const STUCK_SECS: i64 = 3600;
/// What the rules may take on the events of one call.
const RULES_MAX: Duration = Duration::from_secs(5);
/// What one pass gives the webhooks of an org, and the orgs it serves at once: a Table slow
/// to write holds its own org only.
const ORG_SHARE: Duration = Duration::from_secs(20);
const ORGS_AT_ONCE: usize = 8;
/// Findings of an open step that keep their entity; past them, the rule still tells.
const FOUND_MAX: i64 = 10_000;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[derive(Debug)]
pub enum SaveError {
    Invalid(&'static str, String),
    Db(DbErr),
}

impl From<DbErr> for SaveError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

/// Keeps what a webhook adds up, or forgets it. `changed`: the open steps were added up
/// another way, so the following starts again at the next step.
pub async fn save(
    txn: &DatabaseTransaction,
    org_id: i64,
    connector: Uuid,
    series: Option<&WebhookSeries>,
    changed: bool,
) -> Result<(), SaveError> {
    if changed {
        txn.execute_raw(stmt(
            "DELETE FROM series_subscriptions WHERE connector_id = $1",
            vec![connector.into()],
        ))
        .await?;
    }
    let Some(s) = series else { return Ok(()) };
    let table: Option<Uuid> = txn
        .query_one_raw(stmt(
            "SELECT id FROM datasets WHERE org_id = $1 AND name = $2 AND import_id IS NULL",
            vec![org_id.into(), s.table.as_str().into()],
        ))
        .await?
        .map(|r| r.try_get("", "id"))
        .transpose()?;
    let Some(table) = table else {
        return Err(SaveError::Invalid("webhook.series.table", "invalid".into()));
    };
    let step = i64::from(s.spec.step_secs);
    // The step under way was not followed from its start: its counts would be short.
    let first = (now().div_euclid(step) + 1) * step;
    txn.execute_raw(stmt(
        "INSERT INTO series_subscriptions (connector_id, name, spec, dataset_id, closed_until) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (connector_id) DO UPDATE SET dataset_id = $4, error = NULL",
        vec![
            connector.into(),
            s.name.as_str().into(),
            json!(s.subscription()).into(),
            table.into(),
            first.into(),
        ],
    ))
    .await?;
    let findings = match &s.detection {
        None => None,
        Some(d) => {
            let found = stream_detection::table_of(txn, org_id, d).await?;
            let at = "webhook.series.detection.table";
            Some(found.ok_or_else(|| SaveError::Invalid(at, "invalid".into()))?)
        }
    };
    let which = "connector_id = $1 AND name = $2";
    let d = s.detection.as_ref();
    stream_detection::set(txn, which, connector, &s.name, d, findings).await?;
    if outpost_series::followed(txn, org_id).await? > SERIES_MAX as i64 {
        return Err(SaveError::Invalid(
            "webhook.series.spec.max_entities",
            format!("max:{SERIES_MAX}"),
        ));
    }
    Ok(())
}

/// The events of a body: one, a list, or one per line.
fn events(body: &[u8]) -> Option<Vec<&RawValue>> {
    let mut out = Vec::new();
    for v in serde_json::Deserializer::from_slice(body).into_iter::<&RawValue>() {
        let v = v.ok()?;
        if v.get().starts_with('[') {
            out.extend(serde_json::from_str::<Vec<&RawValue>>(v.get()).ok()?);
        } else {
            out.push(v);
        }
    }
    Some(out)
}

/// The names a rule found in one event, and what its chains keep of it.
type Tried = (Vec<String>, Option<Kept>);

/// Tries the rules on the events of a body: what was found in each, and the fields still
/// unseen. Before any connection to the database is taken, as it may last.
async fn tried(
    org_id: i64,
    set: Arc<RuleSet>,
    body: Vec<u8>,
) -> Result<(Vec<Tried>, Unseen), HookRefusal> {
    let done = rule_turn::run(org_id, move || {
        let start = Instant::now();
        let mut unseen = set.unseen();
        let mut found = Vec::new();
        for e in events(&body).unwrap_or_default() {
            let event = e.get().as_bytes();
            if event.len() > EVENT_MAX_BYTES || start.elapsed() > RULES_MAX {
                return None;
            }
            let (names, kept) = set.find_kept(event, &mut unseen);
            found.push((names.into_iter().map(str::to_string).collect(), kept));
        }
        Some((found, unseen))
    });
    done.await.flatten().ok_or(HookRefusal::Slow)
}

/// Says on the subscription why the events of a call do not count.
async fn refused(db: &impl ConnectionTrait, connector: Uuid, code: &str) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE series_subscriptions SET error = $2 WHERE connector_id = $1",
        vec![connector.into(), code.into()],
    ))
    .await
    .map(drop)
}

/// Adds the events of one signed call. `signed`: what its signature covers.
// shortcut: the calls of one webhook are added one after the other; shard the sums if the
// limit of 600 calls a minute and address is raised far above.
pub async fn receive(
    db: &DatabaseConnection,
    org_id: i64,
    connector: Uuid,
    of: &WebhookSeries,
    signed: &[u8],
    body: &[u8],
) -> Result<(), HookRefusal> {
    let events = events(body).ok_or(HookRefusal::Body)?;
    let failed = |e: DbErr| {
        tracing::warn!(error = %e, "webhook events not added up");
        HookRefusal::Unavailable
    };
    let mut ready = match &of.detection {
        Some(d) => {
            let ready = stream_detection::ready(db, org_id, connector, d).await;
            let tried = match ready.map_err(failed)? {
                Some((digest, set)) => tried(org_id, set.clone(), body.to_vec())
                    .await
                    .map(|(found, unseen)| (digest, found, unseen, set)),
                None => Err(HookRefusal::Slow),
            };
            match tried {
                Ok(done) => Some(done),
                Err(e) => {
                    if matches!(e, HookRefusal::Slow) {
                        let code = err_codes::HOOK_RULES_SLOW;
                        refused(db, connector, code).await.map_err(failed)?;
                    }
                    return Err(e);
                }
            }
        }
        None => None,
    };
    let txn = db.begin().await.map_err(failed)?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT id, closed_until, (dataset_id IS NULL \
               OR (detection IS NOT NULL AND findings_dataset_id IS NULL) \
               OR EXISTS (SELECT 1 FROM webhook_sums w \
                 WHERE w.subscription_id = s.id AND w.at < s.closed_until - $2) \
               OR EXISTS (SELECT 1 FROM webhook_findings w \
                 WHERE w.subscription_id = s.id AND w.at < s.closed_until - $2)) AS full \
             FROM series_subscriptions s WHERE connector_id = $1 FOR UPDATE",
            vec![connector.into(), STUCK_SECS.into()],
        ))
        .await
        .map_err(failed)?
        .ok_or(HookRefusal::Unavailable)?;
    if row.try_get("", "full").map_err(failed)? {
        return Err(HookRefusal::Full);
    }
    let id: Uuid = row.try_get("", "id").map_err(failed)?;
    let closed: i64 = row.try_get("", "closed_until").map_err(failed)?;
    let mut sums =
        Aggregator::new(of.spec.clone(), closed).map_err(|_| HookRefusal::Unavailable)?;
    // The chains go on from the state the last call left, under the lock of the subscription.
    let mut chains = ready.as_ref().and_then(|(_, _, _, set)| set.fresh_chains());
    if let Some(c) = chains.as_mut() {
        let held = stream_detection::chains_at(&txn, id, i64::MAX).await;
        if let Some(state) = held.map_err(failed)? {
            c.restore(state);
        }
    }
    let at = now();
    let mut pending = Vec::new();
    let mut found = ready.as_mut().map(|(_, found, _, _)| found.iter_mut());
    for e in &events {
        let time = sums.push(e.get().as_bytes(), at);
        let Some((rules, kept)) = found.as_mut().and_then(Iterator::next) else {
            continue;
        };
        for rule in rules.iter() {
            sums.found(rule);
        }
        if let (Some(time), Some(kept), Some(event)) = (time, kept.take(), sums.last_event()) {
            pending.push((time, kept, event));
        }
    }
    pending.sort_by_key(|p| p.0);
    if let Some(c) = chains.as_mut() {
        for (time, kept, event) in pending {
            for chain in c.feed(time, kept) {
                sums.found_in(&chain, &event);
            }
        }
    }
    let found = sums.take();
    let findings = sums.take_found();
    let stats = sums.stats();
    if !events.is_empty() && findings.is_empty() && stats.unreadable == events.len() as u64 {
        // The form names fields these events do not have: said to the org too.
        let code = err_codes::HOOK_EVENTS_UNREADABLE;
        refused(&txn, connector, code).await.map_err(failed)?;
        txn.commit().await.map_err(failed)?;
        return Err(HookRefusal::Events);
    }
    let steps = found.iter().map(|p| p.at);
    let Some(last) = steps.chain(findings.iter().map(|f| f.at)).max() else {
        return Ok(());
    };
    let digest = Sha256::digest(signed).to_vec();
    let first_time = txn
        .execute_raw(stmt(
            "INSERT INTO webhook_calls (subscription_id, digest, until) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
            vec![
                id.into(),
                digest.into(),
                (last + i64::from(of.spec.step_secs)).into(),
            ],
        ))
        .await
        .map_err(failed)?;
    if first_time.rows_affected() > 0 {
        add(&txn, id, &found, of.spec.max_entities)
            .await
            .map_err(failed)?;
        add_found(&txn, id, &findings).await.map_err(failed)?;
        if let Some((digest, _, unseen, _)) = &ready {
            stream_detection::unseen(&txn, id, Some(digest), &unseen.fields)
                .await
                .map_err(failed)?;
        }
        if let Some(c) = &chains {
            let state = c.state();
            if state.to_string().len() <= CHAINS_MAX_BYTES {
                stream_detection::keep_chains(&txn, id, 0, &state, true)
                    .await
                    .map_err(failed)?;
            }
        }
    }
    txn.commit().await.map_err(failed)
}

/// Adds what the rules found to the open steps.
async fn add_found(txn: &DatabaseTransaction, id: Uuid, findings: &[Found]) -> Result<(), DbErr> {
    if findings.is_empty() {
        return Ok(());
    }
    txn.execute_raw(stmt(
        "INSERT INTO webhook_findings AS t (subscription_id, at, rule, key, entity, count) \
         SELECT $1, at, rule, encode(sha256(convert_to(entity::text, 'UTF8')), 'hex'), entity, sum(count) \
         FROM (SELECT r.at, r.rule, r.count, CASE \
                 WHEN row_number() OVER (PARTITION BY r.at) + (SELECT count(*) FROM webhook_findings w \
                       WHERE w.subscription_id = $1 AND w.at = r.at) <= $3 THEN r.entity \
                 ELSE (SELECT jsonb_agg(''::text) FROM jsonb_array_elements(r.entity)) END AS entity \
               FROM jsonb_to_recordset($2) \
                 AS r(at bigint, rule text, entity jsonb, count bigint)) q \
         GROUP BY at, rule, entity \
         ON CONFLICT (subscription_id, at, rule, key) DO UPDATE SET count = t.count + excluded.count",
        vec![id.into(), json!(findings).into(), FOUND_MAX.into()],
    ))
    .await
    .map(drop)
}

/// Adds sums to the open steps. Past `max` entities in a step, the new ones are left out.
async fn add(
    txn: &DatabaseTransaction,
    id: Uuid,
    found: &[Partial],
    max: usize,
) -> Result<(), DbErr> {
    let rows: Vec<Value> = found
        .iter()
        .map(|p| {
            let mut row = json!(p);
            let entity = row["entity"].to_string();
            row["key"] = hex::encode(Sha256::digest(entity)).into();
            row
        })
        .collect();
    txn.execute_raw(stmt(
        "WITH n AS (SELECT r.*, w.at IS NOT NULL AS known, \
             row_number() OVER (PARTITION BY r.at, w.at IS NOT NULL ORDER BY r.key) AS rank \
           FROM jsonb_to_recordset($2) AS r(at bigint, key text, entity jsonb, \
             counts float8[], sums float8[], mins float8[], maxs float8[]) \
           LEFT JOIN webhook_sums w ON w.subscription_id = $1 AND w.at = r.at AND w.key = r.key) \
         INSERT INTO webhook_sums AS t \
           (subscription_id, at, key, entity, counts, sums, mins, maxs) \
         SELECT $1, at, key, entity, counts, sums, mins, maxs FROM n \
         WHERE known OR rank <= $3 - (SELECT count(*) FROM webhook_sums w \
           WHERE w.subscription_id = $1 AND w.at = n.at) \
         ON CONFLICT (subscription_id, at, key) DO UPDATE SET \
           counts = ARRAY(SELECT a + b FROM unnest(t.counts, excluded.counts) \
             WITH ORDINALITY u(a, b, i) ORDER BY i), \
           sums = ARRAY(SELECT a + b FROM unnest(t.sums, excluded.sums) \
             WITH ORDINALITY u(a, b, i) ORDER BY i), \
           mins = ARRAY(SELECT least(a, b) FROM unnest(t.mins, excluded.mins) \
             WITH ORDINALITY u(a, b, i) ORDER BY i), \
           maxs = ARRAY(SELECT greatest(a, b) FROM unnest(t.maxs, excluded.maxs) \
             WITH ORDINALITY u(a, b, i) ORDER BY i)",
        vec![id.into(), Value::Array(rows).into(), (max as i64).into()],
    ))
    .await?;
    Ok(())
}

/// Sends the steps that are over at `now` to their Tables.
pub async fn close_due(ctx: &AppContext, now: i64) -> Result<(), DbErr> {
    let rows = ctx
        .db
        .query_all_raw(stmt(
            "SELECT s.id, s.closed_until, c.org_id, c.settings->'series' AS series \
             FROM series_subscriptions s JOIN connectors c ON c.id = s.connector_id \
             ORDER BY random()",
            vec![],
        ))
        .await?;
    // In no fixed order: the share of an org does not always go to the same webhooks.
    let mut orgs: HashMap<i64, Vec<(Uuid, i64, WebhookSeries)>> = HashMap::new();
    for r in rows {
        let Ok(of) = serde_json::from_value(r.try_get("", "series")?) else {
            continue;
        };
        let due = (r.try_get("", "id")?, r.try_get("", "closed_until")?, of);
        orgs.entry(r.try_get("", "org_id")?).or_default().push(due);
    }
    futures_util::stream::iter(orgs)
        .for_each_concurrent(ORGS_AT_ONCE, |(org_id, due)| async move {
            let until = Instant::now() + ORG_SHARE;
            for (id, closed, of) in &due {
                // One webhook failing does not hold the others.
                if let Err(e) = close(ctx, org_id, *id, of, *closed, now, until).await {
                    tracing::warn!(subscription = %id, error = ?e, "webhook step not kept");
                }
            }
        })
        .await;
    Ok(())
}

async fn close(
    ctx: &AppContext,
    org_id: i64,
    id: Uuid,
    of: &WebhookSeries,
    closed: i64,
    now: i64,
    until: Instant,
) -> Result<(), SeriesError> {
    let db = &ctx.db;
    let step = i64::from(of.spec.step_secs);
    let before = (now - i64::from(of.grace_secs)).div_euclid(step) * step;
    if before > closed {
        // Waits for the calls being added; the next ones find their step closed.
        db.execute_raw(stmt(
            "UPDATE series_subscriptions SET closed_until = greatest(closed_until, $2) WHERE id = $1",
            vec![id.into(), before.into()],
        ))
        .await?;
        db.execute_raw(stmt(
            "DELETE FROM webhook_calls WHERE subscription_id = $1 AND until <= $2",
            vec![id.into(), before.into()],
        ))
        .await?;
    }
    let over = db
        .query_all_raw(stmt(
            "SELECT at FROM webhook_sums WHERE subscription_id = $1 AND at < $2 \
             UNION SELECT at FROM webhook_findings WHERE subscription_id = $1 AND at < $2 \
             ORDER BY at",
            vec![id.into(), before.max(closed).into()],
        ))
        .await?;
    for r in over {
        // The steps left wait for the next pass.
        if Instant::now() > until {
            break;
        }
        let at: i64 = r.try_get("", "at")?;
        let step = OutpostSeries {
            name: of.name.clone(),
            at,
            rows: rows(db, id, at, of).await?,
            findings: findings(db, id, at).await?,
            unseen: None,
            chains: None,
        };
        let follow = Follow::of(db, id).await?.ok_or(SeriesError::Unknown)?;
        outpost_series::write(ctx, org_id, &of.environment, &follow, &step).await?;
        for open in ["webhook_sums", "webhook_findings"] {
            db.execute_raw(stmt(
                &format!("DELETE FROM {open} WHERE subscription_id = $1 AND at = $2"),
                vec![id.into(), at.into()],
            ))
            .await?;
        }
    }
    Ok(())
}

async fn findings(
    db: &DatabaseConnection,
    id: Uuid,
    at: i64,
) -> Result<Vec<DetectionFinding>, DbErr> {
    let found = db
        .query_all_raw(stmt(
            "SELECT rule, entity, count FROM webhook_findings \
             WHERE subscription_id = $1 AND at = $2 ORDER BY rule, key",
            vec![id.into(), at.into()],
        ))
        .await?;
    let mut out = Vec::with_capacity(found.len());
    for r in found {
        let rule: String = r.try_get("", "rule")?;
        let entity: Value = r.try_get("", "entity")?;
        let Some((rule, version)) = named(&rule) else {
            continue;
        };
        out.push(DetectionFinding {
            rule: rule.into(),
            version,
            entity: serde_json::from_value(entity).map_err(|e| DbErr::Json(e.to_string()))?,
            count: r.try_get("", "count")?,
        });
    }
    Ok(out)
}

async fn rows(
    db: &DatabaseConnection,
    id: Uuid,
    at: i64,
    of: &WebhookSeries,
) -> Result<Vec<OutpostSeriesRow>, DbErr> {
    let found = db
        .query_all_raw(stmt(
            "SELECT jsonb_build_object('at', at, 'entity', entity, 'counts', to_jsonb(counts), \
               'sums', to_jsonb(sums), 'mins', to_jsonb(mins), 'maxs', to_jsonb(maxs)) AS p \
             FROM webhook_sums WHERE subscription_id = $1 AND at = $2 ORDER BY key",
            vec![id.into(), at.into()],
        ))
        .await?;
    let rows = found.iter().map(|r| {
        let p: Partial =
            serde_json::from_value(r.try_get("", "p")?).map_err(|e| DbErr::Json(e.to_string()))?;
        let row = p.row(&of.spec.measures);
        Ok(OutpostSeriesRow {
            entity: row.entity,
            values: row.values,
        })
    });
    rows.collect()
}

pub fn spawn(ctx: &AppContext) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TICK_EVERY).await;
            if !crate::services::stop::stopping()
                && crate::services::singleton::my_turn(&ctx.db, "webhook-series", TICK_EVERY).await
            {
                if let Err(e) = close_due(&ctx, now()).await {
                    tracing::warn!("webhook steps not closed: {e}");
                }
            }
        }
    });
}

impl From<SaveError> for crate::services::connectors::ConnectorError {
    fn from(e: SaveError) -> Self {
        match e {
            SaveError::Invalid(field, token) => Self::Invalid {
                field: field.into(),
                token,
            },
            SaveError::Db(e) => Self::Db(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::events;

    #[test]
    fn a_body_is_one_event_a_list_or_lines() {
        let read = |b: &str| events(b.as_bytes()).map(|e| e.len());
        assert_eq!(read(r#"{"a":1}"#), Some(1));
        assert_eq!(read(r#" [{"a":1},{"a":2}]"#), Some(2));
        assert_eq!(read("{\"a\":1}\n{\"a\":2}\n"), Some(2));
        assert_eq!(read(""), Some(0));
        assert_eq!(read(r#"{"a":1} no"#), None);
    }
}
