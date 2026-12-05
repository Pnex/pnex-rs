//! In-app notices (notifications.md D1067): a member's notices in one org, written by
//! any source, read by the bell.

use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::notice::NoticeView;
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, QueryResult, Statement};
use serde_json::{Map, Value};
use uuid::Uuid;

/// A notice is kept this long, read or not.
const KEEP_DAYS: i32 = 90;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// Tells each of `users` who is a member of the org; others are skipped. Returns the
/// users told.
pub async fn notify<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    users: &[i64],
    kind: &str,
    args: &Map<String, Value>,
    link: Option<&str>,
    subject: Option<&str>,
) -> Result<Vec<i64>, DbErr> {
    if users.is_empty() {
        return Ok(Vec::new());
    }
    let rows = db
        .query_all_raw(stmt(
            "INSERT INTO user_notices (id, org_id, user_id, kind, args, link, subject) \
             SELECT gen_random_uuid(), $1, m.user_id, $3, $4, $5, $6 FROM organization_members m \
             WHERE m.org_id = $1 AND m.user_id = ANY($2) \
             RETURNING user_id",
            vec![
                org_id.into(),
                users.to_vec().into(),
                kind.into(),
                Value::Object(args.clone()).into(),
                link.map(str::to_string).into(),
                subject.map(str::to_string).into(),
            ],
        ))
        .await?;
    Ok(rows
        .iter()
        .filter_map(|r| r.try_get::<i64>("", "user_id").ok())
        .collect())
}

/// The caller's notices, newest first, with their count (unread ones only when asked).
pub async fn list<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    user_id: i64,
    unread: bool,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<NoticeView>), DbErr> {
    const WHERE: &str = "WHERE org_id = $1 AND user_id = $2 AND ($3 = false OR read_at IS NULL)";
    let args = || vec![org_id.into(), user_id.into(), unread.into()];
    let count = db
        .query_one_raw(stmt(
            &format!("SELECT count(*) AS n FROM user_notices {WHERE}"),
            args(),
        ))
        .await?
        .and_then(|r| r.try_get::<i64>("", "n").ok())
        .unwrap_or(0);
    let mut values = args();
    values.extend([limit.into(), offset.into()]);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT id, kind, args, link, created_at, read_at FROM user_notices {WHERE} \
                 ORDER BY created_at DESC, id LIMIT $4 OFFSET $5"
            ),
            values,
        ))
        .await?;
    Ok((count, rows.iter().filter_map(view).collect()))
}

fn view(r: &QueryResult) -> Option<NoticeView> {
    let at = |c: &str| {
        r.try_get::<Option<sea_orm::prelude::DateTimeWithTimeZone>>("", c)
            .ok()
            .flatten()
            .map(|t| t.to_rfc3339())
    };
    Some(NoticeView {
        id: r.try_get::<Uuid>("", "id").ok()?.to_string(),
        kind: r.try_get("", "kind").ok()?,
        args: match r.try_get::<Value>("", "args").ok()? {
            Value::Object(m) => m,
            _ => Map::new(),
        },
        link: r.try_get("", "link").ok().flatten(),
        created_at: at("created_at")?,
        read_at: at("read_at"),
    })
}

/// Marks one of the caller's notices read, or all of them (`id` = None). Idempotent.
pub async fn read<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    user_id: i64,
    id: Option<Uuid>,
) -> Result<u64, DbErr> {
    Ok(db
        .execute_raw(stmt(
            "UPDATE user_notices SET read_at = now() \
             WHERE org_id = $1 AND user_id = $2 AND read_at IS NULL AND ($3::uuid IS NULL OR id = $3)",
            vec![org_id.into(), user_id.into(), id.into()],
        ))
        .await?
        .rows_affected())
}

/// Drops the notices older than `KEEP_DAYS`, once an hour.
pub fn spawn(ctx: &AppContext) {
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            if let Err(e) = purge(&db).await {
                tracing::warn!(error = %e, "notice purge failed");
            }
        }
    });
}

/// Deletes the notices and finished sends older than `KEEP_DAYS`. One statement per
/// call: a prepared statement refuses two.
pub async fn purge<C: ConnectionTrait>(db: &C) -> Result<(), DbErr> {
    for sql in [
        "DELETE FROM user_notices WHERE created_at < now() - make_interval(days => $1)",
        "DELETE FROM notice_sends WHERE state <> 'pending' \
           AND created_at < now() - make_interval(days => $1)",
    ] {
        db.execute_raw(stmt(sql, vec![KEEP_DAYS.into()])).await?;
    }
    Ok(())
}
