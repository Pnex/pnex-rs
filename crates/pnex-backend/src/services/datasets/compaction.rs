//! Table compaction (pipelines.md §3.17, D1116–D1118). The small files of a
//! run of appends are rewritten by the pipeline worker as fewer files, sorted
//! by the Table's key, holding the same rows. The `data_builds` tick plans one
//! and commits it once its jobs end; nothing downstream sees it.

use std::collections::BTreeSet;

use pnex_core::datasets::{
    DatasetTransaction, COMPACT_MIN_FILES, COMPACT_SMALL_BYTES, COMPACT_TARGET_BYTES,
};
use pnex_core::err_codes;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, TransactionTrait};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{dataset_prefix, get, stmt, transaction_by_id, DatasetError};

/// A compaction whose jobs have not all ended by then is given up: while it
/// is open, erasures of its Table wait.
const GIVE_UP_AFTER: &str = "1 hour";
/// Tables looked at per tick before one is planned.
const CANDIDATES: i64 = 20;

/// A transaction of the view, in commit order.
#[derive(Debug, Clone)]
struct ViewTx {
    seq: i64,
    /// An append still in storage whose files are all small.
    eligible: bool,
    files: Vec<(String, i64)>,
}

/// The run of consecutive eligible transactions with the most files. A range
/// never spans another transaction of the view: `seq BETWEEN` would hide it.
fn best_run(view: &[ViewTx]) -> &[ViewTx] {
    let (mut best, mut start) = (0..0, 0);
    let files = |r: &[ViewTx]| r.iter().map(|t| t.files.len()).sum::<usize>();
    for (i, t) in view.iter().enumerate() {
        if !t.eligible {
            start = i + 1;
            continue;
        }
        if files(&view[start..=i]) > files(&view[best.clone()]) {
            best = start..i + 1;
        }
    }
    &view[best]
}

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

/// Opens a compaction of the dataset if a run of at least `min_files` small
/// files exists. `Ok(None)`: nothing worth it.
async fn plan(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    min_files: i64,
) -> Result<Option<Uuid>, DatasetError> {
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT t.seq, t.kind = 'append' AND t.purged_at IS NULL \
                   AND bool_and(f.bytes < {COMPACT_SMALL_BYTES}) AS eligible, \
                   jsonb_agg(jsonb_build_array(f.key, f.bytes) ORDER BY f.key) AS files \
                 FROM dataset_view($1, NULL) t JOIN dataset_files f ON f.transaction_id = t.id \
                 GROUP BY t.seq, t.kind, t.purged_at ORDER BY t.seq"
            ),
            vec![id.into()],
        ))
        .await?;
    let mut view = Vec::new();
    for r in &rows {
        let files: Vec<(String, i64)> =
            serde_json::from_value(r.try_get("", "files")?).unwrap_or_default();
        view.push(ViewTx {
            seq: r.try_get("", "seq")?,
            eligible: r.try_get("", "eligible")?,
            files,
        });
    }
    let run = best_run(&view);
    let count: usize = run.iter().map(|t| t.files.len()).sum();
    let (Some(first), Some(last)) = (run.first(), run.last()) else {
        return Ok(None);
    };
    if (count as i64) < min_files.max(2) {
        return Ok(None);
    }
    let sort: Value = db
        .query_one_raw(stmt(
            "SELECT coalesce(compact_sort, '[]'::jsonb) AS s FROM datasets WHERE id = $1",
            vec![id.into()],
        ))
        .await?
        .map_or(Ok(Value::Null), |r| r.try_get("", "s"))?;
    let files = run.iter().flat_map(|t| t.files.clone()).collect();
    let tx = db.begin().await?;
    let Some(opened) = tx
        .query_one_raw(stmt(
            "INSERT INTO dataset_transactions (org_id, dataset_id, kind, from_seq, to_seq) \
             VALUES ($1, $2, 'compact', $3, $4) \
             ON CONFLICT (dataset_id) WHERE state = 'open' AND kind = 'compact' \
             DO NOTHING RETURNING id",
            vec![org_id.into(), id.into(), first.seq.into(), last.seq.into()],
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

/// « Compact now » (D1117): any run of two small files or more, at once.
pub async fn request(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<DatasetTransaction, DatasetError> {
    get(db, org_id, id).await?;
    if erasure_pending(db, id).await? {
        return Err(DatasetError::ErasurePending);
    }
    match plan(db, org_id, id, 2).await? {
        Some(compaction) => transaction_by_id(db, compaction).await,
        None => Err(DatasetError::CompactionNotNeeded),
    }
}

/// The view must not change under an erasure: a compaction would copy rows it
/// is removing.
async fn erasure_pending(db: &DatabaseConnection, id: Uuid) -> Result<bool, DbErr> {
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
async fn finish(db: &DatabaseConnection, id: Uuid) -> Result<(), DbErr> {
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
        return abort(db, id, &code).await;
    }
    let tx = db.begin().await?;
    // Same lock as a commit of the Table: nothing commits while this checks.
    let Some(c) = tx
        .query_one_raw(stmt(
            "SELECT c.dataset_id, c.from_seq, c.to_seq FROM dataset_transactions c \
             JOIN datasets d ON d.id = c.dataset_id \
             WHERE c.id = $1 AND c.state = 'open' FOR UPDATE OF d",
            vec![id.into()],
        ))
        .await?
    else {
        return Ok(());
    };
    let dataset: Uuid = c.try_get("", "dataset_id")?;
    let (from, to): (i64, i64) = (c.try_get("", "from_seq")?, c.try_get("", "to_seq")?);
    let covered = tx
        .query_one_raw(stmt(
            "SELECT coalesce(sum(t.rows), 0)::bigint AS rows, bool_or(t.purged_at IS NOT NULL) \
               AS purged, \
               (SELECT coalesce(jsonb_agg(f.key), '[]'::jsonb) FROM dataset_files f \
                JOIN dataset_transactions u ON u.id = f.transaction_id \
                WHERE u.dataset_id = $1 AND u.state = 'committed' AND u.kind = 'append' \
                AND u.seq BETWEEN $2 AND $3) AS keys, \
               EXISTS (SELECT 1 FROM dataset_transactions s WHERE s.dataset_id = $1 \
                 AND s.state = 'committed' AND s.kind = 'snapshot' AND s.seq > $3) AS replaced \
             FROM dataset_transactions t WHERE t.dataset_id = $1 AND t.state = 'committed' \
             AND t.kind = 'append' AND t.seq BETWEEN $2 AND $3",
            vec![dataset.into(), from.into(), to.into()],
        ))
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("covered range".into()))?;
    let jobs = tx
        .query_all_raw(stmt(
            "SELECT output_key, rows, bytes, sha256, settings->'files' AS files \
             FROM pipeline_step_jobs WHERE compaction_id = $1 ORDER BY output_key",
            vec![id.into()],
        ))
        .await?;
    let keys_now: BTreeSet<String> =
        serde_json::from_value(covered.try_get("", "keys")?).unwrap_or_default();
    let mut keys_read = BTreeSet::new();
    let (mut rows, mut bytes) = (0i64, 0i64);
    for j in &jobs {
        let files: Vec<String> =
            serde_json::from_value(j.try_get("", "files")?).unwrap_or_default();
        keys_read.extend(files);
        rows += j.try_get::<Option<i64>>("", "rows")?.unwrap_or(0);
        bytes += j.try_get::<Option<i64>>("", "bytes")?.unwrap_or(0);
    }
    let conflict = covered
        .try_get::<Option<bool>>("", "purged")?
        .unwrap_or(true)
        || covered.try_get::<bool>("", "replaced")?
        || keys_now != keys_read
        || covered.try_get::<i64>("", "rows")? != rows;
    if conflict {
        abort(&tx, id, err_codes::DATASET_COMPACTION_CONFLICT).await?;
        return tx.commit().await;
    }
    // `published_at` set: a compaction is no new version (D1118).
    tx.execute_raw(stmt(
        "UPDATE dataset_transactions SET state = 'committed', seq = nextval('dataset_commit_seq'), \
           committed_at = now(), published_at = now(), rows = $2, bytes = $3 \
         WHERE id = $1 AND state = 'open'",
        vec![id.into(), rows.into(), bytes.into()],
    ))
    .await?;
    for j in &jobs {
        tx.execute_raw(stmt(
            "INSERT INTO dataset_files (transaction_id, key, bytes, rows, sha256) \
             VALUES ($1, $2, $3, $4, $5)",
            vec![
                id.into(),
                j.try_get::<String>("", "output_key")?.into(),
                j.try_get::<Option<i64>>("", "bytes")?.unwrap_or(0).into(),
                j.try_get::<Option<i64>>("", "rows")?.unwrap_or(0).into(),
                j.try_get::<Option<String>>("", "sha256")?
                    .unwrap_or_default()
                    .into(),
            ],
        ))
        .await?;
    }
    tx.commit().await
}

/// One round, from the `data_builds` tick: ends the compactions whose jobs
/// ended, keeps the others alive, then plans at most one.
pub async fn tick(db: &DatabaseConnection) -> Result<(), DbErr> {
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
        if let Err(e) = finish(db, id).await {
            tracing::warn!(compaction = %id, error = %e, "compaction not finished");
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
            &format!(
                "SELECT d.id, d.org_id FROM datasets d \
                 CROSS JOIN LATERAL ( \
                   SELECT count(*) AS n FROM dataset_view(d.id, NULL) t \
                   JOIN dataset_files f ON f.transaction_id = t.id \
                   WHERE t.kind = 'append' AND f.bytes < {COMPACT_SMALL_BYTES}) s \
                 WHERE s.n >= $1 \
                 AND NOT EXISTS (SELECT 1 FROM dataset_transactions o WHERE o.dataset_id = d.id \
                   AND o.state = 'open' AND o.kind = 'compact') \
                 AND NOT EXISTS (SELECT 1 FROM dataset_erasures e WHERE e.dataset_id = d.id \
                   AND e.done_at IS NULL) \
                 ORDER BY s.n DESC LIMIT $2"
            ),
            vec![COMPACT_MIN_FILES.into(), CANDIDATES.into()],
        ))
        .await?;
    for r in &candidates {
        let id: Uuid = r.try_get("", "id")?;
        match plan(db, r.try_get("", "org_id")?, id, COMPACT_MIN_FILES).await {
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

    fn tx(seq: i64, eligible: bool, files: &[i64]) -> ViewTx {
        ViewTx {
            seq,
            eligible,
            files: files
                .iter()
                .enumerate()
                .map(|(i, b)| (format!("{seq}-{i}"), *b))
                .collect(),
        }
    }

    #[test]
    fn the_run_with_most_files_never_spans_an_other_transaction() {
        let view = [
            tx(1, false, &[1]),
            tx(2, true, &[1]),
            tx(3, true, &[1]),
            tx(4, false, &[1]),
            tx(5, true, &[1, 1]),
            tx(6, true, &[1]),
            tx(7, true, &[1]),
        ];
        let run: Vec<i64> = best_run(&view).iter().map(|t| t.seq).collect();
        assert_eq!(run, [5, 6, 7]);
        assert!(best_run(&[tx(1, false, &[1])]).is_empty());
        assert!(best_run(&[]).is_empty());
    }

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
