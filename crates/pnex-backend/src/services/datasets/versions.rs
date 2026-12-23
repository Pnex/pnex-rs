//! The Iceberg table of each Table (large-volume.md D1311–D1313): its pointer in
//! PostgreSQL, its files at a version, and the end of those nothing reads.
//! Every change of the pointer holds the row of the Table from the read of the
//! current version to the commit: two writers take turns.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use pnex_core::datasets::COMPACT_SMALL_BYTES;
use pnex_iceberg::{Catalog, Commit, Committed, File, Objects, Table};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, QueryResult, TransactionTrait};
use uuid::Uuid;

use super::{dataset_prefix, stmt, storage, DatasetError, ViewFile, RETAIN_DAYS};
use crate::services::artifact_store::S3Store;

/// A metadata file younger than this may belong to a commit in progress, or be
/// read by someone who took the pointer just before it moved.
const METADATA_GRACE_HOURS: i64 = 24;
/// Tables whose old versions leave in one pass.
const EXPIRE_BATCH: i64 = 50;

#[derive(Debug)]
struct Bucket(S3Store);

#[async_trait::async_trait]
impl Objects for Bucket {
    async fn get(&self, key: &str) -> Result<Bytes, String> {
        match self.0.get_bytes(key).await? {
            Some(b) => Ok(b.into()),
            None => Err(format!("{key} is gone")),
        }
    }
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), String> {
        self.0.put_bytes(key, bytes).await
    }
}

pub(super) fn catalog(store: &S3Store) -> Catalog {
    Catalog::new(Arc::new(Bucket(store.clone())), store.bucket())
}

/// The transaction that wrote a file: its folder.
pub(super) fn transaction_of_key(key: &str) -> Option<Uuid> {
    key.split('/').nth(3).and_then(|t| Uuid::parse_str(t).ok())
}

/// The current version, `None` for a Table with no file.
pub(super) async fn current(
    db: &impl ConnectionTrait,
    store: &S3Store,
    id: Uuid,
) -> Result<Option<(String, Table)>, DatasetError> {
    pointer(db, store, id, "").await
}

/// [`current`], kept from any other change until the end of `db`'s transaction.
pub(super) async fn locked(
    db: &impl ConnectionTrait,
    store: &S3Store,
    id: Uuid,
) -> Result<Option<(String, Table)>, DatasetError> {
    pointer(db, store, id, "FOR NO KEY UPDATE").await
}

async fn pointer(
    db: &impl ConnectionTrait,
    store: &S3Store,
    id: Uuid,
    lock: &str,
) -> Result<Option<(String, Table)>, DatasetError> {
    let key: Option<String> = db
        .query_one_raw(stmt(
            &format!("SELECT metadata FROM datasets WHERE id = $1 {lock}"),
            vec![id.into()],
        ))
        .await?
        .ok_or(DatasetError::NotFound)?
        .try_get("", "metadata")?;
    let Some(key) = key else { return Ok(None) };
    let table = catalog(store).load(&key).await.map_err(storage)?;
    Ok(Some((key, table)))
}

/// Writes the next version and points the Table at it. `db` is the transaction
/// that holds [`locked`].
pub(super) async fn commit(
    db: &impl ConnectionTrait,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    current: Option<&Table>,
    change: Commit,
) -> Result<Committed, DatasetError> {
    let done = catalog(store)
        .commit(&dataset_prefix(org_id, id), current, change)
        .await
        .map_err(storage)?;
    let sum = |of: fn(&File) -> u64| done.files.iter().map(of).sum::<u64>() as i64;
    let small = |f: &&File| f.bytes < COMPACT_SMALL_BYTES as u64;
    db.execute_raw(stmt(
        "UPDATE datasets SET metadata = $2, rows = $3, bytes = $4, files = $5, \
           small_files = $6 WHERE id = $1",
        vec![
            id.into(),
            done.metadata.clone().into(),
            sum(|f| f.rows).into(),
            sum(|f| f.bytes).into(),
            (done.files.len() as i64).into(),
            (done.files.iter().filter(small).count() as i64).into(),
        ],
    ))
    .await?;
    Ok(done)
}

const LAST_WRITE: &str = "SELECT snapshot_id FROM dataset_transactions \
    WHERE dataset_id = $1 AND state = 'committed' \
    AND ($2::timestamptz IS NULL OR committed_at <= $2) ORDER BY seq DESC LIMIT 1";

/// The files of the Table now, or at `as_of`.
pub(super) async fn files(
    db: &DatabaseConnection,
    store: &S3Store,
    id: Uuid,
    as_of: Option<DateTime<Utc>>,
) -> Result<Vec<ViewFile>, DatasetError> {
    let last = db
        .query_one_raw(stmt(LAST_WRITE, vec![id.into(), as_of.into()]))
        .await?;
    let Some(last) = last else {
        // The move to Iceberg (migration 226) emptied the Tables and forgot
        // their writes: before it, an existing Table cannot be told from an
        // empty one.
        let emptied = db
            .query_one_raw(stmt(
                "SELECT 1 AS x FROM datasets d, seaql_migrations m \
                 WHERE d.id = $1 AND m.version = 'm20261216_000226_iceberg_tables' \
                 AND $2::timestamptz >= d.created_at \
                 AND $2::timestamptz < to_timestamp(m.applied_at)",
                vec![id.into(), as_of.into()],
            ))
            .await?;
        return match emptied {
            Some(_) => Err(DatasetError::VersionPurged),
            None => Ok(Vec::new()),
        };
    };
    // Written, then emptied by an erasure upstream: not an empty Table.
    let (_, table) = current(db, store, id)
        .await?
        .ok_or(DatasetError::VersionPurged)?;
    let snapshot = match as_of {
        None => table.snapshot(),
        Some(_) => last.try_get("", "snapshot_id")?,
    };
    at(
        db,
        store,
        &table,
        snapshot.ok_or(DatasetError::VersionPurged)?,
    )
    .await
}

/// The snapshot current at `as_of`; `None` before the first write.
pub async fn snapshot_at(
    db: &DatabaseConnection,
    id: Uuid,
    as_of: DateTime<Utc>,
) -> Result<Option<i64>, DbErr> {
    let last = db
        .query_one_raw(stmt(LAST_WRITE, vec![id.into(), Some(as_of).into()]))
        .await?;
    last.map(|r| r.try_get("", "snapshot_id"))
        .transpose()
        .map(Option::flatten)
}

/// The earliest date `as_of` still answers: the first write whose version is
/// kept. `None` for a Table with no file.
pub async fn readable_since(
    db: &DatabaseConnection,
    store: &S3Store,
    id: Uuid,
) -> Result<Option<String>, DatasetError> {
    let Some((_, table)) = current(db, store, id).await? else {
        return Ok(None);
    };
    Ok(db
        .query_one_raw(stmt(
            "SELECT to_char(min(committed_at) AT TIME ZONE 'UTC', \
               'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS at FROM dataset_transactions \
             WHERE dataset_id = $1 AND state = 'committed' AND snapshot_id = ANY($2)",
            vec![id.into(), table.snapshots().into()],
        ))
        .await?
        .map(|r| r.try_get::<Option<String>>("", "at"))
        .transpose()?
        .flatten())
}

/// The files of one version, with the date of the write that gave each.
pub(super) async fn at(
    db: &impl ConnectionTrait,
    store: &S3Store,
    table: &Table,
    snapshot: i64,
) -> Result<Vec<ViewFile>, DatasetError> {
    let files = catalog(store)
        .files(table, snapshot)
        .await
        .map_err(storage)?
        .ok_or(DatasetError::VersionPurged)?;
    let by: BTreeSet<Uuid> = files
        .iter()
        .filter_map(|f| transaction_of_key(&f.key))
        .collect();
    let mut dates: HashMap<Uuid, DateTime<Utc>> = HashMap::new();
    for r in db
        .query_all_raw(stmt(
            "SELECT id, committed_at FROM dataset_transactions \
             WHERE id = ANY($1) AND committed_at IS NOT NULL",
            vec![by.into_iter().collect::<Vec<_>>().into()],
        ))
        .await?
    {
        dates.insert(r.try_get("", "id")?, r.try_get("", "committed_at")?);
    }
    Ok(files
        .into_iter()
        .map(|f| {
            let transaction = transaction_of_key(&f.key).unwrap_or_default();
            ViewFile {
                transaction,
                committed_at: dates.get(&transaction).copied(),
                key: f.key,
                bytes: f.bytes,
                rows: f.rows,
            }
        })
        .collect())
}

/// Versions replaced for longer than the retention of their Table stop being
/// readable, and their files leave. Returns the objects removed.
pub(super) async fn expire(
    db: &DatabaseConnection,
    store: &S3Store,
) -> Result<usize, DatasetError> {
    // A snapshot or a compaction is what makes older files useless.
    let due = db
        .query_all_raw(stmt(
            &format!(
                "SELECT d.id, d.org_id, c.seq, c.snapshot_id FROM datasets d \
                 JOIN LATERAL (SELECT t.seq, t.snapshot_id FROM dataset_transactions t \
                   WHERE t.dataset_id = d.id AND t.state = 'committed' \
                   AND t.kind IN ('snapshot', 'compact') AND t.committed_at < now() \
                     - interval '1 day' * coalesce(d.retain_days, {RETAIN_DAYS}) \
                   ORDER BY t.seq DESC LIMIT 1) c ON true \
                 WHERE d.metadata IS NOT NULL AND c.seq > d.expired_seq \
                 ORDER BY random() LIMIT {EXPIRE_BATCH}"
            ),
            vec![],
        ))
        .await?;
    let mut removed = 0;
    for row in &due {
        let id: Uuid = row.try_get("", "id")?;
        // One Table that cannot be read leaves the others their turn.
        match expire_one(db, store, id, row).await {
            Ok(n) => removed += n,
            Err(e) => tracing::warn!(dataset = %id, "old versions not removed: {e:?}"),
        }
    }
    Ok(removed)
}

async fn expire_one(
    db: &DatabaseConnection,
    store: &S3Store,
    id: Uuid,
    row: &QueryResult,
) -> Result<usize, DatasetError> {
    let org_id: i64 = row.try_get("", "org_id")?;
    let first: Option<i64> = row.try_get("", "snapshot_id")?;
    let tx = db.begin().await?;
    let Some((mut key, table)) = locked(&tx, store, id).await? else {
        return Ok(0);
    };
    // Not there: an erasure has already forgotten what came before.
    let versions = table.snapshots();
    let old = versions.iter().position(|s| Some(*s) == first).unwrap_or(0);
    if old > 0 {
        key = catalog(store)
            .expire(&dataset_prefix(org_id, id), &table, &versions[..old])
            .await
            .map_err(storage)?;
    }
    tx.execute_raw(stmt(
        "UPDATE datasets SET metadata = $2, expired_seq = $3 WHERE id = $1",
        vec![id.into(), key.into(), row.try_get::<i64>("", "seq")?.into()],
    ))
    .await?;
    tx.commit().await?;
    clean(db, store, org_id, id, false).await
}

/// Deletes the files of the Table no readable version names, and marks the
/// writes that have none left. In this order: the store is listed, then the
/// writes are read, then the pointer. A file committed meanwhile is named.
/// An erasure writes into folders already committed: unless the caller is the
/// one `erasing`, a Table with one pending waits.
pub(super) async fn clean(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    erasing: bool,
) -> Result<usize, DatasetError> {
    let listed = store
        .list_prefix(&dataset_prefix(org_id, id))
        .await
        .map_err(storage)?;
    if !erasing && super::compaction::erasure_pending(db, id).await? {
        return Ok(0);
    }
    let mut committed = BTreeSet::new();
    for r in db
        .query_all_raw(stmt(
            "SELECT id FROM dataset_transactions \
             WHERE dataset_id = $1 AND state = 'committed' AND purged_at IS NULL",
            vec![id.into()],
        ))
        .await?
    {
        committed.insert(r.try_get::<Uuid>("", "id")?);
    }
    let Some((key, table)) = current(db, store, id).await? else {
        return Ok(0);
    };
    let named = catalog(store).named(&table, &key).await.map_err(storage)?;
    let young = Utc::now() - chrono::Duration::hours(METADATA_GRACE_HOURS);
    let metadata = format!("{}metadata/", dataset_prefix(org_id, id));
    let mut removed = 0;
    for (key, _, at) in listed.iter().filter(|(k, ..)| !named.contains(k)) {
        let useless = match transaction_of_key(key) {
            // An open or aborted write is its writer's, or the purge's.
            Some(t) => committed.contains(&t),
            None => key.starts_with(&metadata) && at.is_some_and(|t| t < young),
        };
        if useless {
            store.delete_key(key).await.map_err(storage)?;
            removed += 1;
        }
    }
    let alive: BTreeSet<Uuid> = named.iter().filter_map(|k| transaction_of_key(k)).collect();
    db.execute_raw(stmt(
        "UPDATE dataset_transactions SET purged_at = now() WHERE id = ANY($1)",
        vec![committed
            .difference(&alive)
            .copied()
            .collect::<Vec<_>>()
            .into()],
    ))
    .await?;
    Ok(removed)
}

/// An erasure, in one version: each file of `rewritten` (former key → the file
/// without the person, if any row is left to keep, and the rows it lost) is
/// replaced, and no earlier version stays readable (D1313).
pub(super) async fn forget(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    rewritten: &BTreeMap<String, (File, u64)>,
    erasures: &[Uuid],
) -> Result<(), DatasetError> {
    let tx = db.begin().await?;
    let Some((_, table)) = locked(&tx, store, id).await? else {
        return Ok(());
    };
    let change = Commit {
        schema: None,
        change: pnex_iceberg::Change::Replace(rewritten.keys().cloned().collect()),
        add: rewritten.values().map(|(f, _)| f.clone()).collect(),
        forget: true,
    };
    let done = commit(&tx, store, org_id, id, Some(&table), change).await?;
    for (file, lost) in rewritten.values() {
        tx.execute_raw(stmt(
            "UPDATE dataset_transactions SET rows = rows - $2, sha256 = NULL WHERE id = $1",
            vec![transaction_of_key(&file.key).into(), (*lost as i64).into()],
        ))
        .await?;
    }
    tx.execute_raw(stmt(
        "UPDATE dataset_transactions SET snapshot_id = $2 WHERE id = ( \
           SELECT id FROM dataset_transactions WHERE dataset_id = $1 AND state = 'committed' \
           ORDER BY seq DESC LIMIT 1)",
        vec![id.into(), done.snapshot.into()],
    ))
    .await?;
    tx.execute_raw(stmt(
        "UPDATE dataset_erasures SET hit = true WHERE id = ANY($1)",
        vec![erasures.to_vec().into()],
    ))
    .await?;
    tx.commit().await?;
    Ok(())
}
