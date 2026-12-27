//! Outbox consumers (ontology.md D1061): a named reader of the org's change feed (D435)
//! whose cursor the server keeps. It reads the changes of the types it follows after its
//! cursor, then acknowledges them; a cursor never moves back. The HTTP routes and the
//! flow node share this service.

use pnex_core::ontology::api::{OutboxConsumer, OutboxConsumerInput, OutboxPage};
use pnex_core::ontology::write_back::WriteBack;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbErr, QueryResult, Statement, TransactionTrait,
};

use super::feed::{self, Cursor, FeedError, Filter};

/// Most consumers per org.
const MAX_CONSUMERS: i64 = 50;
/// Most types a consumer follows, per kind.
const MAX_TYPES: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum OutboxError {
    /// Field error: `(field, machine token)`.
    #[error("invalid {0}")]
    Invalid(&'static str, String),
    /// Field error of the write mapping: `(field, machine token)`.
    #[error("invalid {0}")]
    Mapping(String, String),
    #[error("consumer not found")]
    NotFound,
    #[error("consumer exists")]
    Taken,
    #[error(transparent)]
    Feed(#[from] FeedError),
    #[error(transparent)]
    Db(#[from] DbErr),
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

fn valid_key(k: &str) -> bool {
    (1..=64).contains(&k.len())
        && k.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn check_types(field: &'static str, types: &[String]) -> Result<Vec<String>, OutboxError> {
    if types.len() > MAX_TYPES {
        return Err(OutboxError::Invalid(
            field,
            format!("max_items:{MAX_TYPES}"),
        ));
    }
    let mut out: Vec<String> = types.iter().map(|t| t.trim().to_string()).collect();
    if out.iter().any(|t| !valid_key(t)) {
        return Err(OutboxError::Invalid(field, "invalid".into()));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn view(r: &QueryResult) -> Result<OutboxConsumer, DbErr> {
    let (objects, links): (Vec<String>, Vec<String>) =
        (r.try_get("", "object_types")?, r.try_get("", "link_types")?);
    let write_back: Option<serde_json::Value> = r.try_get("", "write_back")?;
    Ok(OutboxConsumer {
        revision: crate::services::item_revision::of(&(&objects, &links, &write_back)),
        key: r.try_get("", "key")?,
        object_types: objects,
        link_types: links,
        cursor: r.try_get("", "cursor")?,
        pending: 0,
        write_back: write_back.and_then(|v| serde_json::from_value(v).ok()),
        updated_at: r
            .try_get::<chrono::DateTime<chrono::FixedOffset>>("", "updated_at")?
            .to_rfc3339(),
    })
}

const COLUMNS: &str = "key, object_types, link_types, cursor, write_back, updated_at";

/// A write mapping, checked: a `rest` connector of the org, and calls that cannot leave
/// its base path (ontology.md D1069).
async fn check_write_back<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    w: &Option<WriteBack>,
) -> Result<Option<serde_json::Value>, OutboxError> {
    let Some(w) = w else { return Ok(None) };
    if let Some((field, token)) = w.violation() {
        return Err(OutboxError::Mapping(field, token));
    }
    let rest = db
        .query_one_raw(stmt(
            "SELECT 1 FROM connectors WHERE org_id = $1 AND id = $2::uuid AND kind = 'rest'",
            vec![org_id.into(), w.connector.clone().into()],
        ))
        .await?;
    if rest.is_none() {
        return Err(OutboxError::Mapping(
            "write_back.connector".into(),
            "invalid".into(),
        ));
    }
    Ok(Some(serde_json::to_value(w).unwrap_or_default()))
}

/// Most pending changes counted for a consumer.
const PENDING_CAP: i64 = 10_000;

/// The consumers with their pending changes.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
) -> Result<Vec<OutboxConsumer>, OutboxError> {
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {COLUMNS} FROM ontology_outbox_consumers WHERE org_id = $1 ORDER BY key"
            ),
            vec![org_id.into()],
        ))
        .await?;
    let mut out: Vec<OutboxConsumer> = rows.iter().map(view).collect::<Result<_, _>>()?;
    for c in &mut out {
        let filter = Filter {
            types: Some(c.object_types.clone()),
            link_types: Some(c.link_types.clone()),
            copying: false,
        };
        let since = Cursor::parse(&c.cursor).unwrap_or_default();
        c.pending = feed::pending(db, org_id, since, &filter, PENDING_CAP).await?;
    }
    Ok(out)
}

pub async fn get<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
) -> Result<OutboxConsumer, OutboxError> {
    let row = db
        .query_one_raw(stmt(
            &format!(
                "SELECT {COLUMNS} FROM ontology_outbox_consumers WHERE org_id = $1 AND key = $2"
            ),
            vec![org_id.into(), key.into()],
        ))
        .await?
        .ok_or(OutboxError::NotFound)?;
    Ok(view(&row)?)
}

/// Declares a consumer. It starts at the head: it receives the changes made from now on
/// (a full copy is read through `GET /ontology/changes` from `0`).
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    input: &OutboxConsumerInput,
) -> Result<OutboxConsumer, OutboxError> {
    let key = input.key.trim();
    if !valid_key(key) {
        return Err(OutboxError::Invalid("key", "invalid".into()));
    }
    let objects = check_types("object_types", &input.object_types)?;
    let links = check_types("link_types", &input.link_types)?;
    let write_back = check_write_back(db, org_id, &input.write_back).await?;
    let count: i64 = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM ontology_outbox_consumers WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .and_then(|r| r.try_get("", "n").ok())
        .unwrap_or(0);
    if count >= MAX_CONSUMERS {
        return Err(OutboxError::Invalid(
            "key",
            format!("max_items:{MAX_CONSUMERS}"),
        ));
    }
    let head = feed::head(db, org_id).await?;
    let done = db
        .execute_raw(stmt(
            "INSERT INTO ontology_outbox_consumers \
               (org_id, key, object_types, link_types, cursor, write_back) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
            vec![
                org_id.into(),
                key.into(),
                objects.into(),
                links.into(),
                head.to_string().into(),
                write_back.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(OutboxError::Taken);
    }
    get(db, org_id, key).await
}

/// Changes the types a consumer follows and its write mapping; its cursor stays.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    input: &OutboxConsumerInput,
) -> Result<OutboxConsumer, OutboxError> {
    let objects = check_types("object_types", &input.object_types)?;
    let links = check_types("link_types", &input.link_types)?;
    let write_back = check_write_back(db, org_id, &input.write_back).await?;
    let done = db
        .execute_raw(stmt(
            "UPDATE ontology_outbox_consumers SET object_types = $3, link_types = $4, \
               write_back = $5, updated_at = now() WHERE org_id = $1 AND key = $2",
            vec![
                org_id.into(),
                key.into(),
                objects.into(),
                links.into(),
                write_back.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(OutboxError::NotFound);
    }
    get(db, org_id, key).await
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<(), OutboxError> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM ontology_outbox_consumers WHERE org_id = $1 AND key = $2",
            vec![org_id.into(), key.into()],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(OutboxError::NotFound);
    }
    Ok(())
}

/// The object and link types an application may read (D433); `None` = no limit.
pub type Scope<'a> = Option<(&'a [String], &'a [String])>;

/// The changes after the consumer's cursor, of the types it follows within `scope`, each
/// with its current state. A cursor behind purged changes reads from the start with
/// `resync`.
pub async fn read(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    limit: u64,
    scope: Scope<'_>,
) -> Result<OutboxPage, OutboxError> {
    let c = get(db, org_id, key).await?;
    let copying = copying(db, org_id, key).await?;
    let (mut types, mut links) = (c.object_types, c.link_types);
    if let Some((t, l)) = scope {
        types.retain(|k| t.contains(k));
        links.retain(|k| l.contains(k));
    }
    let mut filter = Filter {
        types: Some(types),
        link_types: Some(links),
        copying,
    };
    let since = Cursor::parse(&c.cursor)?;
    let (page, resync) = match feed::page(db, org_id, since, &filter, limit).await {
        Err(FeedError::Expired) => {
            // Changes were purged unread: a full copy starts from 0.
            db.execute_raw(stmt(
                "UPDATE ontology_outbox_consumers SET cursor = '0', copying = true, \
                   updated_at = now() WHERE org_id = $1 AND key = $2",
                vec![org_id.into(), key.into()],
            ))
            .await?;
            filter.copying = true;
            (
                feed::page(db, org_id, Cursor::default(), &filter, limit).await?,
                true,
            )
        }
        other => (other?, copying),
    };
    Ok(OutboxPage {
        changes: page.changes,
        next: page.next,
        more: page.more,
        resync,
    })
}

async fn copying<C: ConnectionTrait>(db: &C, org_id: i64, key: &str) -> Result<bool, OutboxError> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT copying FROM ontology_outbox_consumers WHERE org_id = $1 AND key = $2",
            vec![org_id.into(), key.into()],
        ))
        .await?
        .and_then(|r| r.try_get("", "copying").ok())
        .unwrap_or(false))
}

/// Moves the consumer's cursor to `up_to`: never back, never past the head. A full copy
/// ends when it reaches the head.
pub async fn ack(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    up_to: &str,
) -> Result<OutboxConsumer, OutboxError> {
    let to = Cursor::parse(up_to)
        .map_err(|_| OutboxError::Invalid("up_to", "invalid".into()))?
        .plain();
    let head = feed::head(db, org_id).await?;
    if to > head {
        return Err(OutboxError::Invalid("up_to", "invalid".into()));
    }
    let txn = db.begin().await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT cursor FROM ontology_outbox_consumers WHERE org_id = $1 AND key = $2 \
             FOR UPDATE",
            vec![org_id.into(), key.into()],
        ))
        .await?
        .ok_or(OutboxError::NotFound)?;
    let current: String = row.try_get("", "cursor")?;
    if to > Cursor::parse(&current).unwrap_or_default() {
        txn.execute_raw(stmt(
            "UPDATE ontology_outbox_consumers SET cursor = $3, updated_at = now(), \
               copying = copying AND $4 WHERE org_id = $1 AND key = $2",
            vec![
                org_id.into(),
                key.into(),
                to.to_string().into(),
                (to < head).into(),
            ],
        ))
        .await?;
    }
    txn.commit().await?;
    get(db, org_id, key).await
}
