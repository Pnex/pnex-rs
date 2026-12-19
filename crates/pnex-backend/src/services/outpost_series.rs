//! The series an outpost adds up at the client (live-monitoring.md D1392, D1393): each
//! finished step becomes rows of the Table a person chose, once, then points of the
//! metrics. The Table holds the names; the metrics only an identifier of the org, since
//! nothing can be erased from them.

use std::collections::BTreeMap;
use std::sync::Arc;

use arrow_array::{ArrayRef, Float64Array, RecordBatch, StringArray, TimestampMicrosecondArray};
use arrow_schema::{DataType, Field, Schema, TimeUnit};
use chrono::{DateTime, Utc};
use loco_rs::app::AppContext;
use pnex_core::outposts::{
    OutpostSeries, OutpostSeriesStart, OutpostSubscription, SERIES_COLUMNS, SERIES_MAX,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement, TransactionTrait,
};
use serde_json::json;
use uuid::Uuid;

use crate::services::build_cache::hmac_sha256;
use crate::services::datasets::{self, DatasetError, Read};
use crate::services::media_ingest::health::ingest_points;
use crate::services::openobserve::promwrite::LabelledPoint;
use crate::services::outposts::OutpostPrincipal;

const ENTITY_MAX: usize = 256;

#[derive(Debug)]
pub enum SeriesError {
    /// Not announced by this outpost.
    Unknown,
    Invalid(&'static str),
    /// Nobody chose its Table yet.
    NoTable,
    Table(DatasetError),
}

impl<E: Into<DatasetError>> From<E> for SeriesError {
    fn from(e: E) -> Self {
        Self::Table(e.into())
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// Keeps what an outpost announces. One it no longer names keeps its Table and its
/// position, for the day it comes back.
pub async fn announce(
    db: &DatabaseConnection,
    outpost: Uuid,
    subscriptions: &[OutpostSubscription],
) -> Result<(), DbErr> {
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "UPDATE series_subscriptions SET announced = false WHERE outpost_id = $1",
        vec![outpost.into()],
    ))
    .await?;
    for s in subscriptions {
        txn.execute_raw(stmt(
            "INSERT INTO series_subscriptions (outpost_id, name, spec) VALUES ($1, $2, $3) \
             ON CONFLICT (outpost_id, name) DO UPDATE SET spec = EXCLUDED.spec, announced = true",
            vec![outpost.into(), s.name.as_str().into(), json!(s).into()],
        ))
        .await?;
    }
    txn.commit().await
}

#[derive(Debug)]
pub enum BindError {
    Unknown,
    Table(DatasetError),
    /// More series than an org may follow.
    TooMany,
}

impl From<DbErr> for BindError {
    fn from(e: DbErr) -> Self {
        Self::Table(e.into())
    }
}

/// Gives subscriptions their Table, empty for none: all of them or nothing.
pub async fn bind(
    db: &DatabaseConnection,
    org_id: i64,
    outpost: Uuid,
    tables: &BTreeMap<String, String>,
) -> Result<(), BindError> {
    let mut chosen = Vec::new();
    for (name, table) in tables {
        let id = match table.as_str() {
            "" => None,
            id => {
                let missing = BindError::Table(DatasetError::NotFound);
                let id = Uuid::parse_str(id).map_err(|_| missing)?;
                datasets::check_loadable(db, org_id, id)
                    .await
                    .map_err(BindError::Table)?;
                Some(id)
            }
        };
        chosen.push((name, id));
    }
    let txn = db.begin().await?;
    for (name, id) in chosen {
        let done = txn
            .execute_raw(stmt(
                "UPDATE series_subscriptions s SET dataset_id = $4, error = NULL \
                 FROM outposts o WHERE o.id = s.outpost_id AND o.org_id = $1 \
                   AND o.revoked_at IS NULL AND s.outpost_id = $2 AND s.name = $3",
                vec![
                    org_id.into(),
                    outpost.into(),
                    name.as_str().into(),
                    id.into(),
                ],
            ))
            .await?;
        if done.rows_affected() == 0 {
            return Err(BindError::Unknown);
        }
    }
    let total = followed(&txn, org_id).await?;
    if total > SERIES_MAX as i64 {
        return Err(BindError::TooMany);
    }
    txn.commit().await?;
    Ok(())
}

/// Series the subscriptions of an org with a Table add up to.
pub async fn followed(db: &impl ConnectionTrait, org_id: i64) -> Result<i64, DbErr> {
    db.query_one_raw(stmt(
        "SELECT coalesce(sum(jsonb_array_length(s.spec->'measures') \
           * (s.spec->>'max_entities')::bigint), 0)::bigint AS n \
         FROM series_subscriptions s LEFT JOIN outposts o ON o.id = s.outpost_id \
           LEFT JOIN connectors c ON c.id = s.connector_id \
         WHERE (c.org_id = $1 OR (o.org_id = $1 AND o.revoked_at IS NULL)) AND s.announced \
           AND s.dataset_id IS NOT NULL",
        vec![org_id.into()],
    ))
    .await?
    .map_or(Ok(0), |r| r.try_get("", "n"))
}

/// The identifier of an entity in the metrics: the same for the same names of the org,
/// and nothing to read back without its key.
fn identifier(key: &str, by: &[String], entity: &[String]) -> String {
    let said = json!([by, entity]).to_string();
    let mac = hmac_sha256(key.as_bytes(), said.as_bytes());
    let hex: String = mac[..10].iter().map(|b| format!("{b:02x}")).collect();
    format!("s-{hex}")
}

async fn key_of(db: &DatabaseConnection, org_id: i64) -> Result<String, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "INSERT INTO series_keys (org_id) VALUES ($1) \
             ON CONFLICT (org_id) DO UPDATE SET key = series_keys.key RETURNING key",
            vec![org_id.into()],
        ))
        .await?;
    let row = row.ok_or_else(|| DbErr::RecordNotFound("series key".into()))?;
    row.try_get("", "key")
}

fn violation(of: &OutpostSubscription, step: &OutpostSeries) -> Option<&'static str> {
    let width = i64::from(of.step_secs);
    if step.at < 0 || step.at % width != 0 || step.at > Utc::now().timestamp() {
        return Some("at");
    }
    let wrong = |r: &pnex_core::outposts::OutpostSeriesRow| {
        r.entity.len() != of.by.len()
            || r.values.len() != of.measures.len()
            || r.entity.iter().any(|e| e.len() > ENTITY_MAX)
    };
    let full = step.rows.len() > of.max_entities as usize;
    (step.rows.is_empty() || full || step.rows.iter().any(wrong)).then_some("rows")
}

/// The step as the rows of a Table: when, the identifier, the names, the measures.
fn batch(
    of: &OutpostSubscription,
    step: &OutpostSeries,
    ids: &[String],
) -> Result<RecordBatch, arrow_schema::ArrowError> {
    let n = step.rows.len();
    let at = TimestampMicrosecondArray::from(vec![step.at * 1_000_000; n]).with_timezone("+00:00");
    let [at_column, id_column] = SERIES_COLUMNS;
    let when = DataType::Timestamp(TimeUnit::Microsecond, Some("+00:00".into()));
    let mut fields = vec![
        Field::new(at_column, when, true),
        Field::new(id_column, DataType::Utf8, true),
    ];
    let mut columns: Vec<ArrayRef> = vec![Arc::new(at), Arc::new(StringArray::from(ids.to_vec()))];
    for (i, name) in of.by.iter().enumerate() {
        fields.push(Field::new(name, DataType::Utf8, true));
        let of = step.rows.iter().map(|r| Some(r.entity[i].as_str()));
        columns.push(Arc::new(of.collect::<StringArray>()));
    }
    for (i, name) in of.measures.iter().enumerate() {
        fields.push(Field::new(name, DataType::Float64, true));
        columns.push(Arc::new(
            step.rows
                .iter()
                .map(|r| r.values[i])
                .collect::<Float64Array>(),
        ));
    }
    RecordBatch::try_new(Arc::new(Schema::new(fields)), columns)
}

fn points(
    of: &OutpostSubscription,
    environment: &str,
    step: &OutpostSeries,
    ids: &[String],
) -> Vec<LabelledPoint> {
    let metrics: Vec<String> = of
        .measures
        .iter()
        .map(|m| format!("{}_{m}", of.name))
        .collect();
    let rows = step.rows.iter().zip(ids);
    rows.flat_map(|(r, id)| {
        metrics.iter().zip(&r.values).filter_map(move |(name, v)| {
            Some(LabelledPoint {
                name: name.clone().into(),
                // Rules and dashboards find a series by its metric and this label.
                labels: vec![
                    ("device_id", id.clone()),
                    ("environment", environment.to_string()),
                ],
                value: (*v)?,
                timestamp_ms: step.at * 1000,
            })
        })
    })
    .collect()
}

/// A subscription as its steps are kept.
pub struct Follow {
    id: Uuid,
    of: OutpostSubscription,
    table: Option<Uuid>,
    kept: Option<DateTime<Utc>>,
}

const FOLLOW: &str = "SELECT id, spec, dataset_id, kept_until FROM series_subscriptions";

impl Follow {
    fn read(row: &sea_orm::QueryResult) -> Result<Self, DbErr> {
        let spec: serde_json::Value = row.try_get("", "spec")?;
        Ok(Self {
            id: row.try_get("", "id")?,
            of: serde_json::from_value(spec).map_err(|e| DbErr::Custom(format!("spec: {e}")))?,
            table: row.try_get("", "dataset_id")?,
            kept: row.try_get("", "kept_until")?,
        })
    }

    pub async fn of(db: &DatabaseConnection, id: Uuid) -> Result<Option<Self>, DbErr> {
        let row = db
            .query_one_raw(stmt(&format!("{FOLLOW} WHERE id = $1"), vec![id.into()]))
            .await?;
        row.as_ref().map(Self::read).transpose()
    }
}

/// Start of the first step of a subscription not kept yet. `ask.first` is taken once, when
/// the subscription has no position.
pub async fn start(
    db: &DatabaseConnection,
    who: &OutpostPrincipal,
    ask: &OutpostSeriesStart,
) -> Result<Option<i64>, SeriesError> {
    let row = db
        .query_one_raw(stmt(
            &format!("{FOLLOW} WHERE outpost_id = $1 AND name = $2 AND announced"),
            vec![who.id.into(), ask.name.as_str().into()],
        ))
        .await?
        .ok_or(SeriesError::Unknown)?;
    let follow = Follow::read(&row)?;
    let (Some(first), None) = (ask.first, follow.kept) else {
        return Ok(follow.kept.map(|k| k.timestamp()));
    };
    let width = i64::from(follow.of.step_secs);
    // At most the step after the one under way.
    if first < 0 || first % width != 0 || first > Utc::now().timestamp() + width {
        return Err(SeriesError::Invalid("first"));
    }
    let row = db
        .query_one_raw(stmt(
            "UPDATE series_subscriptions SET kept_until = coalesce(kept_until, to_timestamp($2)) \
             WHERE id = $1 RETURNING kept_until",
            vec![follow.id.into(), (first as f64).into()],
        ))
        .await?
        .ok_or(SeriesError::Unknown)?;
    let kept: DateTime<Utc> = row.try_get("", "kept_until")?;
    Ok(Some(kept.timestamp()))
}

/// Keeps one step an outpost sends.
pub async fn keep(
    ctx: &AppContext,
    who: &OutpostPrincipal,
    step: &OutpostSeries,
) -> Result<(), SeriesError> {
    let row = ctx
        .db
        .query_one_raw(stmt(
            &format!("{FOLLOW} WHERE outpost_id = $1 AND name = $2 AND announced"),
            vec![who.id.into(), step.name.as_str().into()],
        ))
        .await?
        .ok_or(SeriesError::Unknown)?;
    write(
        ctx,
        who.org_id,
        &who.environment,
        &Follow::read(&row)?,
        step,
    )
    .await
}

/// Writes one step. A step already kept changes nothing and is no error: the sender sends
/// again what it has no answer for.
pub async fn write(
    ctx: &AppContext,
    org_id: i64,
    environment: &str,
    follow: &Follow,
    step: &OutpostSeries,
) -> Result<(), SeriesError> {
    let (db, of) = (&ctx.db, &follow.of);
    if let Some(field) = violation(of, step) {
        return Err(SeriesError::Invalid(field));
    }
    let Some(table) = follow.table else {
        return Err(SeriesError::NoTable);
    };
    if follow.kept.is_some_and(|k| step.at < k.timestamp()) {
        return Ok(());
    }
    let id = follow.id;
    let key = key_of(db, org_id).await?;
    let ids: Vec<String> = step
        .rows
        .iter()
        .map(|r| identifier(&key, &of.by, &r.entity))
        .collect();
    let written = async {
        let batch = batch(of, step, &ids).map_err(|e| DatasetError::Storage(e.to_string()))?;
        let store = datasets::store_of(&ctx.config)?;
        let read = Read {
            step: Some((id, step.at, step.at + i64::from(of.step_secs))),
            ..Read::default()
        };
        datasets::append_read(db, &store, org_id, table, &batch, read).await
    }
    .await;
    if let Err(e) = written {
        db.execute_raw(stmt(
            "UPDATE series_subscriptions SET error = $2 WHERE id = $1",
            vec![id.into(), e.code().into()],
        ))
        .await?;
        return Err(SeriesError::Table(e));
    }
    // The Table is the reference: a point the metrics refuse is not sent again.
    let points = points(of, environment, step, &ids);
    let ctx = ctx.clone();
    tokio::spawn(async move { ingest_points(&ctx, org_id, &points).await });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identifier_holds_for_an_org_and_tells_nothing() {
        let one = |s: &str| vec![s.to_string()];
        let of = |key: &str, by: &str, who: &str| identifier(key, &one(by), &one(who));
        let ada = of("k1", "account", "ada");
        assert_eq!(ada, of("k1", "account", "ada"));
        assert!(pnex_core::valid_device_label(&ada) && !ada.contains("ada"));
        assert_ne!(ada, of("k2", "account", "ada"));
        assert_ne!(ada, of("k1", "host", "ada"));
        assert_ne!(ada, of("k1", "account", "bob"));
    }
}
