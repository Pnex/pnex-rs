//! The journal of the calls to outside systems (pipelines.md D1238): one line per call,
//! written before it leaves, so that a call without a line cannot happen. It holds no
//! value, no row, no address beyond the host and no secret (R4).

use std::time::{Duration, Instant};

use loco_rs::app::AppContext;
use pnex_core::external_calls::ExternalCall;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, QueryResult, Statement};
use uuid::Uuid;

const KEEP_DAYS: i32 = 90;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// What is about to leave.
pub struct Leaving<'a> {
    pub org_id: i64,
    /// `flow:12@3:node`, `pipeline:<key>`, `user:<id>`, `write_back:<consumer>`.
    pub source: &'a str,
    /// Name of the connector, or host of an address written by hand.
    pub system: &'a str,
    /// Name of the saved request, the step or the operation.
    pub request: &'a str,
    pub version: Option<i32>,
    pub writes: bool,
    /// `sql`, `GET`, `POST`…
    pub method: &'a str,
}

/// A line waiting for how its call ended.
pub struct Entry {
    id: Uuid,
    started: Instant,
}

impl Leaving<'_> {
    /// Writes the line. No line, no call: the caller gives up on an error.
    pub async fn open(&self, db: &DatabaseConnection) -> Result<Entry, DbErr> {
        let id = Uuid::new_v4();
        let short = |s: &str| s.chars().take(255).collect::<String>();
        db.execute_raw(stmt(
            "INSERT INTO external_calls (id, org_id, source, system, request, version, writes, method) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            vec![
                id.into(),
                self.org_id.into(),
                self.source.into(),
                short(self.system).into(),
                short(self.request).into(),
                self.version.into(),
                self.writes.into(),
                self.method.into(),
            ],
        ))
        .await?;
        Ok(Entry {
            id,
            started: Instant::now(),
        })
    }
}

/// How a call ended.
#[derive(Default)]
pub struct Ended {
    pub status: Option<u16>,
    pub rows: Option<u64>,
    pub error: Option<&'static str>,
}

impl Entry {
    /// Completes the line. The call is over: a failure here is logged, not returned.
    pub async fn close(self, db: &DatabaseConnection, end: Ended) {
        let done = db
            .execute_raw(stmt(
                "UPDATE external_calls SET status = $2, rows = $3, error = $4, duration_ms = $5 \
                 WHERE id = $1",
                vec![
                    self.id.into(),
                    end.status.map(i32::from).into(),
                    end.rows.map(|n| n as i64).into(),
                    end.error.into(),
                    (self.started.elapsed().as_millis() as i64).into(),
                ],
            ))
            .await;
        if let Err(e) = done {
            tracing::error!(error = %e, "outside call not completed in the journal");
        }
    }
}

fn view(r: &QueryResult) -> Result<ExternalCall, DbErr> {
    Ok(ExternalCall {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        at: r
            .try_get::<chrono::DateTime<chrono::Utc>>("", "at")?
            .to_rfc3339(),
        source: r.try_get("", "source")?,
        source_name: r.try_get("", "source_name")?,
        system: r.try_get("", "system")?,
        request: r.try_get("", "request")?,
        version: r.try_get("", "version")?,
        writes: r.try_get("", "writes")?,
        method: r.try_get("", "method")?,
        status: r.try_get("", "status")?,
        error: r.try_get("", "error")?,
        rows: r.try_get("", "rows")?,
        duration_ms: r.try_get("", "duration_ms")?,
    })
}

/// The calls of the org, the latest first.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    writes: Option<bool>,
    system: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<ExternalCall>), DbErr> {
    let values = || -> Vec<sea_orm::Value> { vec![org_id.into(), writes.into(), system.into()] };
    let kept = "c.org_id = $1 AND ($2::boolean IS NULL OR c.writes = $2) \
                AND ($3::text IS NULL OR c.system = $3)";
    let count = db
        .query_one_raw(stmt(
            &format!("SELECT count(*) AS n FROM external_calls c WHERE {kept}"),
            values(),
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get::<i64>("", "n"))?;
    let mut page = values();
    page.extend([limit.into(), offset.into()]);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT c.*, COALESCE(f.name, NULLIF(u.full_name, ''), u.email) AS source_name \
                 FROM external_calls c \
                 LEFT JOIN flows f ON c.source LIKE 'flow:%' AND f.org_id = c.org_id \
                   AND f.id::text = split_part(split_part(c.source, ':', 2), '@', 1) \
                 LEFT JOIN users u ON c.source LIKE 'user:%' \
                   AND u.id::text = split_part(c.source, ':', 2) \
                 WHERE {kept} ORDER BY c.at DESC, c.id LIMIT $4 OFFSET $5"
            ),
            page,
        ))
        .await?;
    Ok((count, rows.iter().map(view).collect::<Result<_, _>>()?))
}

pub async fn purge(db: &DatabaseConnection) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "DELETE FROM external_calls WHERE at < now() - make_interval(days => $1)",
        vec![KEEP_DAYS.into()],
    ))
    .await?;
    Ok(())
}

/// Drops the lines older than `KEEP_DAYS`, once an hour.
pub fn spawn(ctx: &AppContext) {
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            if let Err(e) = purge(&db).await {
                tracing::warn!(error = %e, "outside call purge failed");
            }
        }
    });
}
