//! Concurrency of pipelines (pipeline-observation.md D1086): what a document allows,
//! the lower value an org sets for a pack pipeline, the org's cap a platform
//! admin sets, and the items a run reserves.

use pnex_core::pipeline::doc::{Concurrency, Document};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, Statement};
use uuid::Uuid;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DbBackend::Postgres, sql, values)
}

/// The cap of an org no platform admin changed.
pub const ORG_DEFAULT: Concurrency = Concurrency { runs: 2, items: 4 };

fn cap_key(org: i64) -> String {
    format!("pipeline_concurrency:{org}")
}

/// The cap a platform admin set for the org, `None` = [`ORG_DEFAULT`].
pub async fn org_cap_set(
    db: &impl ConnectionTrait,
    org: i64,
) -> Result<Option<Concurrency>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT value FROM system_settings WHERE key = $1",
            vec![cap_key(org).into()],
        ))
        .await?;
    Ok(row
        .and_then(|r| r.try_get::<String>("", "value").ok())
        .and_then(|v| serde_json::from_str(&v).ok()))
}

pub async fn org_cap(db: &impl ConnectionTrait, org: i64) -> Result<Concurrency, DbErr> {
    Ok(org_cap_set(db, org).await?.unwrap_or(ORG_DEFAULT))
}

/// Sets (or with `None` drops) the org's cap. Platform admin only: every
/// member owns a personal org and would raise its own (D1086, like SEC-82).
pub async fn set_org_cap(
    db: &DatabaseConnection,
    org: i64,
    cap: Option<Concurrency>,
    by: i64,
) -> Result<(), DbErr> {
    match cap {
        Some(c) => db.execute_raw(stmt(
            "INSERT INTO system_settings (key, value, updated_by, created_at, updated_at) \
             VALUES ($1, $2, $3, now(), now()) ON CONFLICT (key) DO UPDATE SET \
               value = EXCLUDED.value, updated_by = EXCLUDED.updated_by, updated_at = now()",
            vec![
                cap_key(org).into(),
                serde_json::to_string(&c).unwrap_or_default().into(),
                by.into(),
            ],
        )),
        None => db.execute_raw(stmt(
            "DELETE FROM system_settings WHERE key = $1",
            vec![cap_key(org).into()],
        )),
    }
    .await?;
    Ok(())
}

/// The value an org set for a pack pipeline (`<pack>/<key>`), if any.
pub async fn lowered(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
) -> Result<Option<Concurrency>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT runs, items FROM pipeline_pack_concurrency WHERE org_id = $1 AND pipeline = $2",
            vec![org.into(), pipeline.into()],
        ))
        .await?;
    row.map(|r| {
        Ok(Concurrency {
            runs: r.try_get::<i32>("", "runs")?.max(1) as u32,
            items: r.try_get::<i32>("", "items")?.max(1) as u32,
        })
    })
    .transpose()
}

/// Sets (or with `None` drops) the org's value for a pack pipeline; the
/// caller checked it is not above the document.
pub async fn set_lowered(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    value: Option<Concurrency>,
    by: i64,
) -> Result<(), DbErr> {
    match value {
        Some(c) => db.execute_raw(stmt(
            "INSERT INTO pipeline_pack_concurrency (org_id, pipeline, runs, items, updated_by) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (org_id, pipeline) DO UPDATE SET \
               runs = EXCLUDED.runs, items = EXCLUDED.items, \
               updated_by = EXCLUDED.updated_by, updated_at = now()",
            vec![
                org.into(),
                pipeline.into(),
                (c.runs as i32).into(),
                (c.items as i32).into(),
                by.into(),
            ],
        )),
        None => db.execute_raw(stmt(
            "DELETE FROM pipeline_pack_concurrency WHERE org_id = $1 AND pipeline = $2",
            vec![org.into(), pipeline.into()],
        )),
    }
    .await?;
    Ok(())
}

/// What a run of this pipeline may use: the smallest of the document, the
/// org's lower value and the org's cap; and the org's cap.
pub async fn effective(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    doc: &Document,
) -> Result<(Concurrency, Concurrency), DbErr> {
    let cap = org_cap(db, org).await?;
    let mut c = doc.concurrency.unwrap_or_default().min(cap);
    if let Some(low) = lowered(db, org, pipeline).await? {
        c = c.min(low);
    }
    Ok((c, cap))
}

/// Reserves for `run` the keys no live run holds, in their order; the keys
/// kept. A reservation of a run no longer running is taken over (D1086).
pub async fn reserve(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    run: Uuid,
    keys: &[String],
) -> Result<Vec<String>, DbErr> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let rows = db
        .query_all_raw(stmt(
            "INSERT INTO pipeline_reservations (org_id, pipeline, item, run_id) \
             SELECT $1, $2, k, $3 FROM unnest($4::text[]) AS k \
             ON CONFLICT (org_id, pipeline, item) DO UPDATE SET run_id = EXCLUDED.run_id \
               WHERE NOT EXISTS (SELECT 1 FROM pipeline_runs r \
                 WHERE r.id = pipeline_reservations.run_id AND r.state = 'running') \
             RETURNING item",
            vec![
                org.into(),
                pipeline.into(),
                run.into(),
                keys.to_vec().into(),
            ],
        ))
        .await?;
    let kept: std::collections::HashSet<String> = rows
        .iter()
        .filter_map(|r| r.try_get::<String>("", "item").ok())
        .collect();
    Ok(keys.iter().filter(|k| kept.contains(*k)).cloned().collect())
}

/// Frees what a run reserved.
pub async fn release(db: &impl ConnectionTrait, run: Uuid) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "DELETE FROM pipeline_reservations WHERE run_id = $1",
        vec![run.into()],
    ))
    .await?;
    Ok(())
}
