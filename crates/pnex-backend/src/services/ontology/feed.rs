//! Change feed of the ontology (external-apps.md D435): what changed in an
//! org since a cursor, for applications that keep a copy.
//!
//! Rows come from statement-level triggers on `objects` and
//! `resource_edges` (migration 000054). Order is (transaction id,
//! sequence), and a page only reads transactions older than every one
//! still running: a transaction that commits late has a larger id than
//! anything already served, so no row is ever skipped.
//!
//! The log is compacted: only the latest row of each object or link is
//! kept, and close or delete rows go after the retention. Cursor `0` is
//! therefore a full copy; a cursor behind a removed close is expired.

use std::collections::HashMap;
use std::time::Duration;

use pnex_core::ontology::api::{ChangeFeed, FeedAction, FeedEntry, FeedKind};
use sea_orm::{
    AccessMode, ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait,
    FromQueryResult, IsolationLevel, QueryFilter, Statement, TransactionTrait,
};
use uuid::Uuid;

use crate::models::_entities::{objects, resource_edges};

/// Most entries per page.
pub const PAGE_MAX: u64 = 1_000;
/// Close and delete rows older than this are compacted away.
pub const RETENTION: Duration = Duration::from_secs(30 * 24 * 3600);
const COMPACT_EVERY: Duration = Duration::from_secs(3600);

#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    #[error("invalid cursor")]
    InvalidCursor,
    #[error("cursor expired")]
    Expired,
    #[error(transparent)]
    Db(#[from] DbErr),
}

/// A feed position: (transaction id, sequence). `0` is the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Cursor {
    pub txid: u64,
    pub seq: i64,
    /// The org's mark when the full copy this cursor belongs to began: closes purged
    /// before are not in the copy, so it is not late on them.
    begun: Option<(u64, i64)>,
}

impl Cursor {
    pub fn parse(raw: &str) -> Result<Self, FeedError> {
        let raw = raw.trim();
        if raw.is_empty() || raw == "0" {
            return Ok(Self::default());
        }
        let position = |raw: &str| -> Result<(u64, i64), FeedError> {
            let (t, s) = raw.split_once('.').ok_or(FeedError::InvalidCursor)?;
            Ok((
                t.parse().map_err(|_| FeedError::InvalidCursor)?,
                s.parse().map_err(|_| FeedError::InvalidCursor)?,
            ))
        };
        let (at, begun) = match raw.split_once('~') {
            Some((at, begun)) => (at, Some(position(begun)?)),
            None => (raw, None),
        };
        let (txid, seq) = position(at)?;
        Ok(Self { txid, seq, begun })
    }

    fn position(&self) -> (u64, i64) {
        (self.txid, self.seq)
    }

    /// The position alone, for a reader whose copy the server tracks itself.
    pub fn plain(self) -> Self {
        Self {
            begun: None,
            ..self
        }
    }
}

impl std::fmt::Display for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if *self == Self::default() {
            f.write_str("0")
        } else {
            write!(f, "{}.{}", self.txid, self.seq)?;
            match self.begun {
                Some((t, s)) => write!(f, "~{t}.{s}"),
                None => Ok(()),
            }
        }
    }
}

/// What to read: `None` = every type, `Some` = only these (none if empty).
#[derive(Debug, Default)]
pub struct Filter {
    pub types: Option<Vec<String>>,
    pub link_types: Option<Vec<String>>,
    /// The reader is copying from `0`, begun after the purge: the mark does not apply.
    pub copying: bool,
}

#[derive(FromQueryResult)]
struct Row {
    seq: i64,
    txid: String,
    at: chrono::DateTime<chrono::FixedOffset>,
    kind: String,
    id: String,
    type_key: String,
    action: String,
    keys: Vec<String>,
}

impl Row {
    fn cursor(&self) -> Cursor {
        Cursor {
            txid: self.txid.parse().unwrap_or_default(),
            seq: self.seq,
            begun: None,
        }
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// Rows a reader may see: from transactions older than every running one.
const SETTLED: &str = "txid < pg_snapshot_xmin(pg_current_snapshot())";

/// One page after `since`, at most `limit` entries.
pub async fn page(
    db: &DatabaseConnection,
    org_id: i64,
    since: Cursor,
    filter: &Filter,
    limit: u64,
) -> Result<ChangeFeed, FeedError> {
    let limit = limit.clamp(1, PAGE_MAX);
    // One snapshot for the rows, the head and the states joined to them.
    let txn = db
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    let mark = mark_in(&txn, org_id).await?.position();
    // A copy from `0` is only late on what was purged since it began.
    let begun = match since == Cursor::default() {
        true => Some(mark),
        false => since.begun,
    };
    let known = since.position().max(begun.unwrap_or_default());
    if mark > known && !filter.copying {
        return Err(FeedError::Expired);
    }
    let rows = Row::find_by_statement(stmt(
        &format!(
            "SELECT seq, txid::text AS txid, at, kind, id, type_key, action, keys \
             FROM ontology_changes \
             WHERE org_id = $1 AND (txid, seq) > ($2::text::xid8, $3) AND {SETTLED} \
               AND (kind <> 'object' OR $7 OR type_key = ANY($4)) \
               AND (kind <> 'link' OR $8 OR type_key = ANY($5)) \
             ORDER BY txid, seq LIMIT $6"
        ),
        vec![
            org_id.into(),
            since.txid.to_string().into(),
            since.seq.into(),
            filter.types.clone().unwrap_or_default().into(),
            filter.link_types.clone().unwrap_or_default().into(),
            (limit as i64 + 1).into(),
            filter.types.is_none().into(),
            filter.link_types.is_none().into(),
        ],
    ))
    .all(&txn)
    .await?;
    let more = rows.len() as u64 > limit;
    let rows = &rows[..rows.len().min(limit as usize)];
    let next = match rows.last() {
        Some(r) if more => {
            let at = r.cursor();
            Cursor {
                begun: begun.filter(|b| *b > at.position()),
                ..at
            }
        }
        // A short page: skip past the rows the filter left out too.
        _ => head_in(&txn, org_id).await?.max(since).plain(),
    };
    let changes = entries(&txn, org_id, rows).await?;
    txn.commit().await?;
    Ok(ChangeFeed {
        changes,
        next: next.to_string(),
        more,
    })
}

/// Settled changes after `since` that `filter` keeps, counted up to `cap`.
pub async fn pending(
    db: &DatabaseConnection,
    org_id: i64,
    since: Cursor,
    filter: &Filter,
    cap: i64,
) -> Result<i64, FeedError> {
    let row = db
        .query_one_raw(stmt(
            &format!(
                "SELECT count(*) AS n FROM (SELECT 1 FROM ontology_changes \
                 WHERE org_id = $1 AND (txid, seq) > ($2::text::xid8, $3) AND {SETTLED} \
                   AND (kind <> 'object' OR $7 OR type_key = ANY($4)) \
                   AND (kind <> 'link' OR $8 OR type_key = ANY($5)) \
                 LIMIT $6) s"
            ),
            vec![
                org_id.into(),
                since.txid.to_string().into(),
                since.seq.into(),
                filter.types.clone().unwrap_or_default().into(),
                filter.link_types.clone().unwrap_or_default().into(),
                cap.into(),
                filter.types.is_none().into(),
                filter.link_types.is_none().into(),
            ],
        ))
        .await?;
    Ok(row.and_then(|r| r.try_get("", "n").ok()).unwrap_or(0))
}

/// The newest settled position of the org (`0` when the feed is empty).
pub async fn head(db: &DatabaseConnection, org_id: i64) -> Result<Cursor, FeedError> {
    head_in(db, org_id).await
}

async fn head_in<C: ConnectionTrait>(db: &C, org_id: i64) -> Result<Cursor, FeedError> {
    let row = Row::find_by_statement(stmt(
        &format!(
            "SELECT seq, txid::text AS txid, at, kind, id, type_key, action, keys \
             FROM ontology_changes WHERE org_id = $1 AND {SETTLED} \
             ORDER BY txid DESC, seq DESC LIMIT 1"
        ),
        vec![org_id.into()],
    ))
    .one(db)
    .await?;
    let head = row.map(|r| r.cursor()).unwrap_or_default();
    // A purged close can be newer than every kept row: the head is never behind the mark,
    // or a reader at the head would expire forever.
    Ok(head.max(mark_in(db, org_id).await?))
}

/// The newest close or delete purged from the org's feed (`0` when none).
async fn mark_in<C: ConnectionTrait>(db: &C, org_id: i64) -> Result<Cursor, FeedError> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT txid::text AS txid, seq FROM ontology_change_marks WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .map(|r| Cursor {
            txid: r
                .try_get::<String>("", "txid")
                .ok()
                .and_then(|t| t.parse().ok())
                .unwrap_or_default(),
            seq: r.try_get("", "seq").unwrap_or_default(),
            begun: None,
        })
        .unwrap_or_default())
}

/// The rows as entries: the last one of each object or link, with its
/// current state.
async fn entries<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    rows: &[Row],
) -> Result<Vec<FeedEntry>, FeedError> {
    let mut last: HashMap<(&str, &str), usize> = HashMap::new();
    // The keys of every row of an object or link, given to its last one.
    let mut keys: HashMap<(&str, &str), std::collections::BTreeSet<String>> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        last.insert((r.kind.as_str(), r.id.as_str()), i);
        keys.entry((r.kind.as_str(), r.id.as_str()))
            .or_default()
            .extend(r.keys.iter().cloned());
    }
    let kept: Vec<&Row> = rows
        .iter()
        .enumerate()
        .filter(|(i, r)| last.get(&(r.kind.as_str(), r.id.as_str())) == Some(i))
        .map(|(_, r)| r)
        .collect();
    let object_ids: Vec<Uuid> = kept
        .iter()
        .filter(|r| r.kind == "object")
        .filter_map(|r| Uuid::parse_str(&r.id).ok())
        .collect();
    let link_ids: Vec<i64> = kept
        .iter()
        .filter(|r| r.kind == "link")
        .filter_map(|r| r.id.parse().ok())
        .collect();
    let mut objects_by_id = HashMap::new();
    if !object_ids.is_empty() {
        let s = super::schema(db, org_id).await?;
        for o in objects::Entity::find()
            .filter(objects::Column::OrgId.eq(org_id))
            .filter(objects::Column::Id.is_in(object_ids))
            .all(db)
            .await?
        {
            objects_by_id.insert(o.id.to_string(), super::objects::view(&o, &s));
        }
    }
    let mut links_by_id = HashMap::new();
    if !link_ids.is_empty() {
        let edges = resource_edges::Entity::find()
            .filter(resource_edges::Column::OrgId.eq(org_id))
            .filter(resource_edges::Column::Id.is_in(link_ids))
            .all(db)
            .await?;
        for l in super::links::views(db, org_id, &edges).await? {
            links_by_id.insert(l.id.to_string(), l);
        }
    }
    Ok(kept
        .into_iter()
        .map(|r| {
            let kind = if r.kind == "link" {
                FeedKind::Link
            } else {
                FeedKind::Object
            };
            let action = match r.action.as_str() {
                "create" => FeedAction::Create,
                "close" => FeedAction::Close,
                "delete" => FeedAction::Delete,
                _ => FeedAction::Update,
            };
            FeedEntry {
                cursor: r.cursor().to_string(),
                at: r.at.to_rfc3339(),
                kind,
                action,
                object: (kind == FeedKind::Object)
                    .then(|| objects_by_id.remove(&r.id))
                    .flatten(),
                link: (kind == FeedKind::Link)
                    .then(|| links_by_id.remove(&r.id))
                    .flatten(),
                keys: keys
                    .remove(&(r.kind.as_str(), r.id.as_str()))
                    .map(|k| k.into_iter().collect())
                    .unwrap_or_default(),
                id: r.id.clone(),
                type_key: r.type_key.clone(),
            }
        })
        .collect())
}

/// Compaction: every row superseded by a later one of the same object or
/// link, then close and delete rows past the retention (their position
/// becomes the org's mark). Returns the rows removed.
pub async fn compact(db: &DatabaseConnection) -> Result<u64, DbErr> {
    // The kept row takes the keys of the rows it supersedes (D1061): both steps on one
    // snapshot, so a row committed in between is neither merged nor superseded.
    let snap = db
        .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
        .await?;
    snap.execute_raw(stmt(
        &format!(
            "WITH latest AS ( \
                 SELECT DISTINCT ON (org_id, kind, id) org_id, kind, id, txid, seq \
                 FROM ontology_changes WHERE {SETTLED} \
                 ORDER BY org_id, kind, id, txid DESC, seq DESC \
             ), merged AS ( \
                 SELECT l.seq, array_agg(DISTINCT k ORDER BY k) AS keys FROM latest l \
                 JOIN ontology_changes c ON c.org_id = l.org_id AND c.kind = l.kind \
                   AND c.id = l.id AND (c.txid, c.seq) <= (l.txid, l.seq) \
                 CROSS JOIN LATERAL unnest(c.keys) k GROUP BY l.seq \
             ) \
             UPDATE ontology_changes t SET keys = m.keys FROM merged m \
             WHERE t.seq = m.seq AND t.keys IS DISTINCT FROM m.keys"
        ),
        vec![],
    ))
    .await?;
    let superseded = snap
        .execute_raw(stmt(
            &format!(
                "DELETE FROM ontology_changes c USING ontology_changes d \
                 WHERE d.org_id = c.org_id AND d.kind = c.kind AND d.id = c.id \
                   AND (d.txid, d.seq) > (c.txid, c.seq) AND d.{SETTLED}"
            ),
            vec![],
        ))
        .await?
        .rows_affected();
    snap.commit().await?;
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "WITH gone AS (
             DELETE FROM ontology_changes
             WHERE action IN ('close', 'delete') AND at < now() - make_interval(secs => $1)
             RETURNING org_id, txid, seq
         ), top AS (
             SELECT DISTINCT ON (org_id) org_id, txid, seq FROM gone
             ORDER BY org_id, txid DESC, seq DESC
         )
         INSERT INTO ontology_change_marks (org_id, txid, seq)
         SELECT org_id, txid, seq FROM top
         ON CONFLICT (org_id) DO UPDATE SET txid = EXCLUDED.txid, seq = EXCLUDED.seq
         WHERE (EXCLUDED.txid, EXCLUDED.seq) > (ontology_change_marks.txid, ontology_change_marks.seq)",
        vec![(RETENTION.as_secs() as f64).into()],
    ))
    .await?;
    txn.commit().await?;
    Ok(superseded)
}

pub fn spawn_compactor(ctx: &loco_rs::app::AppContext) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(90)).await;
        loop {
            if crate::services::singleton::my_turn(
                &ctx.db,
                "ontology-changes-compact",
                COMPACT_EVERY,
            )
            .await
            {
                match compact(&ctx.db).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(rows = n, "ontology change feed compacted"),
                    Err(e) => tracing::warn!(error = %e, "ontology change feed compaction failed"),
                }
            }
            tokio::time::sleep(COMPACT_EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip_and_order() {
        assert_eq!(Cursor::parse("0").unwrap(), Cursor::default());
        assert_eq!(Cursor::parse("").unwrap(), Cursor::default());
        let c = Cursor::parse("812.44").unwrap();
        assert_eq!((c.txid, c.seq), (812, 44));
        assert_eq!(c.to_string(), "812.44");
        assert_eq!(Cursor::default().to_string(), "0");
        let copying = Cursor::parse("812.44~900.2").unwrap();
        assert_eq!(copying.to_string(), "812.44~900.2");
        assert!(Cursor::parse("812.44~").is_err());
        assert!(Cursor::parse("812").is_err());
        assert!(Cursor::parse("a.1").is_err());
        assert!(Cursor::parse("9.100").unwrap() < Cursor::parse("10.1").unwrap());
    }
}
