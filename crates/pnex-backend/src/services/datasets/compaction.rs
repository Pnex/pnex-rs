//! Table compaction (large-volume.md §3.17, D1116–D1118). The small files of a
//! Table are rewritten by the pipeline worker as fewer files, sorted by the
//! Table's key, holding the same rows: an Iceberg `replace`. The `data_builds`
//! tick plans one and commits it once its jobs end; nothing downstream sees it.

use std::collections::HashSet;

use pnex_core::datasets::{
    DatasetTransaction, COMPACT_MIN_FILES, COMPACT_SMALL_BYTES, COMPACT_TARGET_BYTES,
};
use pnex_core::err_codes;
use pnex_iceberg::{Change, Commit, File};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, TransactionTrait};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{dataset_prefix, get, stmt, transaction_by_id, versions, DatasetError};
use crate::services::artifact_store::S3Store;

/// A compaction whose jobs have not all ended by then is given up: while it
/// is open, erasures of its Table wait.
const GIVE_UP_AFTER: &str = "1 hour";
/// Tables looked at per tick before one is planned.
const CANDIDATES: i64 = 20;

/// Files in commit order, cut into batches of at most `target` bytes (a file
/// alone may pass it).
fn batches(files: Vec<(String, i64)>, target: i64) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut size = 0;
    for (key, bytes) in files {
        match out.last_mut() {
            Some(batch) if size + bytes <= target => batch.push(key),
            _ => {
                out.push(vec![key]);
                size = 0;
            }
        }
        size += bytes;
    }
    out
}

/// Opens a compaction of the dataset if it has at least `min_files` small
/// files. `Ok(None)`: nothing worth it.
async fn plan(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    min_files: i64,
) -> Result<Option<Uuid>, DatasetError> {
    let files: Vec<(String, i64)> = versions::files(db, store, id, None)
        .await?
        .into_iter()
        .map(|f| (f.key, f.bytes as i64))
        .filter(|(_, bytes)| *bytes < COMPACT_SMALL_BYTES)
        .collect();
    if (files.len() as i64) < min_files.max(2) {
        return Ok(None);
    }
    let sort: Value = db
        .query_one_raw(stmt(
            "SELECT coalesce(compact_sort, '[]'::jsonb) AS s FROM datasets WHERE id = $1",
            vec![id.into()],
        ))
        .await?
        .map_or(Ok(Value::Null), |r| r.try_get("", "s"))?;
    let tx = db.begin().await?;
    let Some(opened) = tx
        .query_one_raw(stmt(
            "INSERT INTO dataset_transactions (org_id, dataset_id, kind) \
             VALUES ($1, $2, 'compact') \
             ON CONFLICT (dataset_id) WHERE state = 'open' AND kind = 'compact' \
             DO NOTHING RETURNING id",
            vec![org_id.into(), id.into()],
        ))
        .await?
    else {
        return Err(DatasetError::CompactionOpen);
    };
    let compaction: Uuid = opened.try_get("", "id")?;
    let prefix = format!("{}{compaction}/", dataset_prefix(org_id, id));
    for (n, keys) in batches(files, COMPACT_TARGET_BYTES).into_iter().enumerate() {
        tx.execute_raw(stmt(
            "INSERT INTO pipeline_step_jobs (id, org_id, sql, output_key, kind, settings, \
               compaction_id) VALUES ($1, $2, '', $3, 'compact', $4, $5)",
            vec![
                Uuid::new_v4().into(),
                org_id.into(),
                format!("{prefix}{n}.parquet").into(),
                json!({ "files": keys, "sort": sort }).into(),
                compaction.into(),
            ],
        ))
        .await?;
    }
    tx.commit().await?;
    Ok(Some(compaction))
}

/// « Compact now » (D1117): two small files or more, at once.
pub async fn request(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
) -> Result<DatasetTransaction, DatasetError> {
    get(db, org_id, id).await?;
    if erasure_pending(db, id).await? {
        return Err(DatasetError::ErasurePending);
    }
    match plan(db, store, org_id, id, 2).await? {
        Some(compaction) => transaction_by_id(db, compaction).await,
        None => Err(DatasetError::CompactionNotNeeded),
    }
}

/// The view must not change under an erasure: a compaction would copy rows it
/// is removing.
pub(super) async fn erasure_pending(db: &DatabaseConnection, id: Uuid) -> Result<bool, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM dataset_erasures WHERE dataset_id = $1 AND done_at IS NULL",
            vec![id.into()],
        ))
        .await?
        .is_some())
}

/// Gives a compaction up: its jobs still queued never run, its files go
/// with the purge of aborted transactions.
async fn abort(db: &impl ConnectionTrait, id: Uuid, code: &str) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE dataset_transactions SET state = 'aborted', code = $2 \
         WHERE id = $1 AND state = 'open'",
        vec![id.into(), code.into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "UPDATE pipeline_step_jobs SET state = 'failed', code = $2, finished_at = now() \
         WHERE compaction_id = $1 AND state = 'queued'",
        vec![id.into(), code.into()],
    ))
    .await?;
    Ok(())
}

/// Commits a compaction whose jobs all ended, or aborts it on a failed job or
/// a conflict (§3.17).
async fn finish(db: &DatabaseConnection, store: &S3Store, id: Uuid) -> Result<(), DatasetError> {
    let failed = db
        .query_one_raw(stmt(
            "SELECT code FROM pipeline_step_jobs WHERE compaction_id = $1 AND state = 'failed' \
             LIMIT 1",
            vec![id.into()],
        ))
        .await?;
    if let Some(f) = failed {
        let code: Option<String> = f.try_get("", "code")?;
        let code = code.unwrap_or_else(|| err_codes::DATASET_STORAGE_UNAVAILABLE.into());
        return Ok(abort(db, id, &code).await?);
    }
    let tx = db.begin().await?;
    let Some(c) = tx
        .query_one_raw(stmt(
            "SELECT org_id, dataset_id FROM dataset_transactions WHERE id = $1 AND state = 'open'",
            vec![id.into()],
        ))
        .await?
    else {
        return Ok(());
    };
    let (org_id, dataset): (i64, Uuid) = (c.try_get("", "org_id")?, c.try_get("", "dataset_id")?);
    // Same lock as a commit of the Table: nothing commits while this checks.
    let current = versions::locked(&tx, store, dataset).await?;
    let jobs = tx
        .query_all_raw(stmt(
            "SELECT output_key, attempts, rows, bytes, settings->'files' AS files \
             FROM pipeline_step_jobs WHERE compaction_id = $1 ORDER BY output_key",
            vec![id.into()],
        ))
        .await?;
    let (mut read, mut add) = (HashSet::new(), Vec::new());
    for j in &jobs {
        let files: Vec<String> =
            serde_json::from_value(j.try_get("", "files")?).unwrap_or_default();
        read.extend(files);
        let count = |c: &str| Ok::<_, DbErr>(j.try_get::<Option<i64>>("", c)?.unwrap_or(0) as u64);
        add.push(File {
            key: pnex_pipeline_read::output(
                &j.try_get::<String>("", "output_key")?,
                j.try_get("", "attempts")?,
                0,
            ),
            bytes: count("bytes")?,
            rows: count("rows")?,
        });
    }
    let (rows, bytes) = add
        .iter()
        .fold((0, 0), |(r, b), f| (r + f.rows as i64, b + f.bytes as i64));
    // Replaced, erased or emptied meanwhile: its files are no longer the Table's.
    let mut covered = Vec::new();
    if let Some((_, table)) = &current {
        if let Some(now) = table.snapshot() {
            covered = versions::at(&tx, store, table, now).await?;
            covered.retain(|f| read.contains(&f.key));
        }
    }
    let same =
        covered.len() == read.len() && covered.iter().map(|f| f.rows as i64).sum::<i64>() == rows;
    let (Some((_, table)), true) = (&current, same) else {
        abort(&tx, id, err_codes::DATASET_COMPACTION_CONFLICT).await?;
        return Ok(tx.commit().await?);
    };
    let change = Commit {
        schema: None,
        change: Change::Replace(read),
        add,
        forget: false,
    };
    let version = versions::commit(&tx, store, org_id, dataset, Some(table), change).await?;
    // `published_at` set: a compaction is no new version (D1118).
    tx.execute_raw(stmt(
        "UPDATE dataset_transactions SET state = 'committed', seq = nextval('dataset_commit_seq'), \
           committed_at = now(), published_at = now(), rows = $2, bytes = $3, \
           snapshot_id = $4 WHERE id = $1 AND state = 'open'",
        vec![
            id.into(),
            rows.into(),
            bytes.into(),
            version.snapshot.into(),
        ],
    ))
    .await?;
    tx.commit().await?;
    Ok(())
}

/// One round, from the `data_builds` tick: ends the compactions whose jobs
/// ended, keeps the others alive, then plans at most one.
pub async fn tick(db: &DatabaseConnection, store: &S3Store) -> Result<(), DbErr> {
    let ended = db
        .query_all_raw(stmt(
            "SELECT c.id FROM dataset_transactions c WHERE c.kind = 'compact' AND c.state = 'open' \
             AND (EXISTS (SELECT 1 FROM pipeline_step_jobs j WHERE j.compaction_id = c.id \
                    AND j.state = 'failed') \
               OR NOT EXISTS (SELECT 1 FROM pipeline_step_jobs j WHERE j.compaction_id = c.id \
                    AND j.state IN ('queued', 'running')))",
            vec![],
        ))
        .await?;
    for r in &ended {
        let id: Uuid = r.try_get("", "id")?;
        if let Err(e) = finish(db, store, id).await {
            tracing::warn!(compaction = %id, "compaction not finished: {e:?}");
        }
    }
    let late = db
        .query_all_raw(stmt(
            &format!(
                "SELECT id FROM dataset_transactions WHERE kind = 'compact' AND state = 'open' \
                 AND created_at < now() - interval '{GIVE_UP_AFTER}'"
            ),
            vec![],
        ))
        .await?;
    for r in &late {
        abort(db, r.try_get("", "id")?, err_codes::PIPELINE_TIMEOUT).await?;
    }
    db.execute_raw(stmt(
        "UPDATE dataset_transactions SET heartbeat_at = now() \
         WHERE kind = 'compact' AND state = 'open'",
        vec![],
    ))
    .await?;
    let candidates = db
        .query_all_raw(stmt(
            "SELECT d.id, d.org_id FROM datasets d WHERE d.small_files >= $1 \
             AND NOT EXISTS (SELECT 1 FROM dataset_transactions o WHERE o.dataset_id = d.id \
               AND o.state = 'open' AND o.kind = 'compact') \
             AND NOT EXISTS (SELECT 1 FROM dataset_erasures e WHERE e.dataset_id = d.id \
               AND e.done_at IS NULL) \
             ORDER BY d.small_files DESC LIMIT $2",
            vec![COMPACT_MIN_FILES.into(), CANDIDATES.into()],
        ))
        .await?;
    for r in &candidates {
        let id: Uuid = r.try_get("", "id")?;
        match plan(db, store, r.try_get("", "org_id")?, id, COMPACT_MIN_FILES).await {
            Ok(Some(_)) => break,
            Ok(None) | Err(DatasetError::CompactionOpen) => {}
            Err(DatasetError::Db(e)) => return Err(e),
            Err(e) => tracing::warn!(dataset = %id, "compaction not planned: {e:?}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_close_before_the_target() {
        let files = [("a", 3), ("b", 3), ("c", 5), ("d", 9), ("e", 1)]
            .map(|(k, b)| (k.to_string(), b))
            .to_vec();
        assert_eq!(
            batches(files, 6),
            [vec!["a", "b"], vec!["c"], vec!["d"], vec!["e"]]
        );
    }
}
