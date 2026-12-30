//! Datasets (pipelines.md D569): tables as Parquet files on S3, versioned
//! by transactions, with the catalogue in PostgreSQL. The current view is the
//! latest committed snapshot, then the appends committed after it.

pub mod compaction;
pub mod csv;
pub mod erasure;
pub mod parquet;
pub mod uploads;
mod versions;
pub use versions::{readable_since, snapshot_at};

use std::time::{Duration, Instant};

use ::parquet::arrow::async_writer::AsyncArrowWriter;
use ::parquet::basic::{Compression, ZstdLevel};
use ::parquet::file::properties::WriterProperties;
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use pnex_core::datasets::{
    Dataset, DatasetColumn, DatasetSample, DatasetTransaction, DatasetTransactionKind,
    DatasetTransactionState, NAME_MAX, SAMPLE_ROWS_MAX,
};
use pnex_core::err_codes;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use self::csv::{CsvBatches, CsvError};
use self::parquet::S3Sink;
use crate::services::artifact_store::{S3Config, S3Store};
use crate::services::pipeline_engine::raw;

/// Parquet bytes an org holds in its datasets, unless a platform admin set
/// another value for it (D821).
// shortcut: a per-org platform setting, move it to the tier (D569) when tiers sell storage.
pub const QUOTA_BYTES: u64 = 20 * 1024 * 1024 * 1024;
/// Bytes of a run for each byte of the quota.
const RUN_PER_QUOTA: u64 = 4;
/// A transaction with no heartbeat for this long is dead (same as D345).
const DEAD_AFTER_MINUTES: i64 = 10;
const HEARTBEAT_EVERY: Duration = Duration::from_secs(60);
/// A row group past this size goes to the store, whatever its row count.
const ROW_GROUP_BYTES: usize = 64 * 1024 * 1024;
/// How long a replaced version stays readable through `as_of`, unless the transform
/// writing the dataset sets its own (`datasets.retain_days`).
const RETAIN_DAYS: u16 = pnex_core::pipelines::RETAIN_DAYS_DEFAULT;
const PURGE_EVERY: Duration = Duration::from_secs(600);
const PURGE_BATCH: i64 = 500;
/// No upload lasts this long, media or table: one this old lost its process.
const UPLOAD_ABANDONED_AFTER: Duration = Duration::from_secs(24 * 3600);
/// An unreferenced file younger than this may belong to a write in progress.
const ORPHAN_GRACE_DAYS: i64 = 7;
const ORPHANS_EVERY: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug)]
pub enum DatasetError {
    Invalid {
        field: String,
        token: String,
    },
    NotFound,
    NameTaken,
    /// Another load of this dataset is running.
    TransactionOpen,
    /// The load lost its heartbeat before it could commit.
    TransactionAborted,
    Csv(CsvError),
    /// A Parquet file no Table can hold, and the column at fault.
    Parquet {
        reason: &'static str,
        column: Option<String>,
    },
    /// An append whose columns are not those of the dataset.
    SchemaMismatch {
        columns: Vec<String>,
    },
    QuotaExceeded,
    /// Over the bytes an org may send, given here.
    SourceTooLarge(u64),
    /// The body stopped before its end.
    SourceInterrupted,
    /// The version asked for has left its retention.
    VersionPurged,
    /// The table of an import: its steps alone load it.
    Reserved,
    UploadNotFound,
    /// The upload no longer takes parts.
    UploadClosed,
    PartTooLarge,
    PartsMissing {
        missing: Vec<i32>,
        count: i32,
    },
    TooManyUploads,
    /// Its conversion killed its server too many times.
    UploadLost,
    /// Deleting it would lose the erasure: its rows could come back.
    ErasurePending,
    /// A compaction of this dataset is running (D1116).
    CompactionOpen,
    /// No run of small files to gather.
    CompactionNotNeeded,
    Storage(String),
    Db(DbErr),
}

impl From<DbErr> for DatasetError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

impl DatasetError {
    /// Machine code journaled on an aborted transaction.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Csv(_) => err_codes::DATASET_CSV_INVALID,
            Self::Parquet { .. } => err_codes::DATASET_PARQUET_INVALID,
            Self::SchemaMismatch { .. } => err_codes::DATASET_SCHEMA_MISMATCH,
            Self::QuotaExceeded => err_codes::DATASET_QUOTA,
            Self::SourceTooLarge(_) => err_codes::DATASET_SOURCE_TOO_LARGE,
            Self::SourceInterrupted => err_codes::DATASET_SOURCE_INTERRUPTED,
            Self::Reserved => err_codes::DATASET_RESERVED,
            Self::UploadLost => err_codes::DATASET_UPLOAD_LOST,
            _ => err_codes::DATASET_STORAGE_UNAVAILABLE,
        }
    }

    /// Arguments of the error message, for an answer or a journaled failure.
    pub fn args(&self) -> Option<serde_json::Value> {
        use serde_json::json;
        Some(match self {
            Self::Csv(CsvError::Empty) => json!({ "reason": "empty" }),
            Self::Csv(CsvError::RecordTooLarge { line }) => {
                json!({ "reason": "record_too_large", "line": line })
            }
            Self::Csv(CsvError::TooManyColumns { line }) => {
                json!({ "reason": "too_many_columns", "line": line })
            }
            Self::Csv(CsvError::ColumnNameTooLong) => json!({ "reason": "column_name_too_long" }),
            Self::Csv(CsvError::DuplicateColumn { name }) => {
                json!({ "reason": "duplicate_column", "column": name })
            }
            Self::Csv(CsvError::FieldCount {
                line,
                expected,
                got,
            }) => {
                json!({ "reason": "field_count", "line": line, "expected": expected, "got": got })
            }
            Self::Parquet { reason, column } => json!({ "reason": reason, "column": column }),
            Self::SchemaMismatch { columns } => json!({ "columns": columns }),
            Self::SourceTooLarge(max) => json!({ "max": max }),
            _ => return None,
        })
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn storage<E: std::fmt::Display>(e: E) -> DatasetError {
    DatasetError::Storage(e.to_string())
}

/// The object store, or why not.
pub fn store_of(config: &loco_rs::config::Config) -> Result<S3Store, DatasetError> {
    S3Config::from_config(config).store().map_err(storage)
}

/// Prefix of everything a dataset wrote.
fn dataset_prefix(org_id: i64, dataset_id: Uuid) -> String {
    format!("org_{org_id}/datasets/{dataset_id}/")
}

/// Prefix of everything a transaction wrote: an aborted one is removed whole,
/// even a file it wrote and never recorded.
fn transaction_prefix(org_id: i64, dataset_id: Uuid, transaction_id: Uuid) -> String {
    format!("{}{transaction_id}/", dataset_prefix(org_id, dataset_id))
}

const DATASET_COLUMNS: &str = "\
    d.id, d.name, d.schema, d.max_age_hours, \
    (d.max_age_hours IS NOT NULL AND coalesce(v.committed_at, d.created_at) \
      < now() - make_interval(hours => d.max_age_hours)) AS stale, \
    to_char(d.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at, \
    d.rows, d.bytes, \
    to_char(v.committed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS committed_at, \
    d.files, d.small_files, \
    to_char(v.compacted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS compacted_at, \
    coalesce(d.compact_sort, '[]'::jsonb) AS compact_sort, \
    coalesce((SELECT jsonb_agg(jsonb_build_object('column', i.column_name, 'type_key', i.type_key, \
      'property', i.property) ORDER BY i.column_name, i.type_key) \
      FROM dataset_identity_columns i WHERE i.dataset_id = d.id), '[]'::jsonb) AS identity, \
    coalesce((SELECT jsonb_agg(m.key ORDER BY m.key) FROM dataset_markings dm \
      JOIN markings m ON m.id = dm.marking_id WHERE dm.dataset_id = d.id), '[]'::jsonb) AS markings";

fn dataset_select() -> String {
    // A compaction is not a new version (D1118): the date stays the last write's.
    format!(
        "SELECT {DATASET_COLUMNS} FROM datasets d LEFT JOIN LATERAL ( \
           SELECT max(t.committed_at) FILTER (WHERE t.kind <> 'compact') AS committed_at, \
             max(t.committed_at) FILTER (WHERE t.kind = 'compact') AS compacted_at \
           FROM dataset_transactions t WHERE t.dataset_id = d.id AND t.state = 'committed' \
         ) v ON true"
    )
}

fn dataset_of(row: &QueryResult) -> Result<Dataset, DbErr> {
    let schema: serde_json::Value = row.try_get("", "schema")?;
    let identity: serde_json::Value = row.try_get("", "identity")?;
    Ok(Dataset {
        id: row.try_get::<Uuid>("", "id")?.to_string(),
        name: row.try_get("", "name")?,
        columns: serde_json::from_value(schema).unwrap_or_default(),
        identity: serde_json::from_value(identity).unwrap_or_default(),
        rows: row.try_get("", "rows")?,
        bytes: row.try_get("", "bytes")?,
        committed_at: row.try_get("", "committed_at")?,
        max_age_hours: row.try_get("", "max_age_hours")?,
        stale: row.try_get("", "stale")?,
        files: row.try_get("", "files")?,
        small_files: row.try_get("", "small_files")?,
        compacted_at: row.try_get("", "compacted_at")?,
        readable_since: None,
        compact_sort: serde_json::from_value(row.try_get("", "compact_sort")?).unwrap_or_default(),
        markings: serde_json::from_value(row.try_get("", "markings")?).unwrap_or_default(),
        created_at: row.try_get("", "created_at")?,
    })
}

// Commit times keep the precision of the column: `as_of` reads a version by its commit
// time, and a rounded time falls before the commit it names.
const TRANSACTION_SELECT: &str = "\
    SELECT id, kind, state, rows, bytes, code, checks, pipeline_ref, pipeline_version, run_id, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at, \
    to_char(committed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS committed_at \
    FROM dataset_transactions";

fn transaction_of(row: &QueryResult) -> Result<DatasetTransaction, DbErr> {
    let kind: String = row.try_get("", "kind")?;
    let state: String = row.try_get("", "state")?;
    Ok(DatasetTransaction {
        id: row.try_get::<Uuid>("", "id")?.to_string(),
        kind: match kind.as_str() {
            "append" => DatasetTransactionKind::Append,
            "compact" => DatasetTransactionKind::Compact,
            _ => DatasetTransactionKind::Snapshot,
        },
        state: match state.as_str() {
            "open" => DatasetTransactionState::Open,
            "committed" => DatasetTransactionState::Committed,
            _ => DatasetTransactionState::Aborted,
        },
        rows: row.try_get("", "rows")?,
        bytes: row.try_get("", "bytes")?,
        code: row.try_get("", "code")?,
        checks: serde_json::from_value(row.try_get("", "checks")?).unwrap_or_default(),
        pipeline: row
            .try_get::<Option<String>>("", "pipeline_ref")?
            .map(|pipeline_ref| -> Result<_, DbErr> {
                Ok(pnex_core::datasets::TransactionWriter {
                    pipeline_ref,
                    version: row
                        .try_get::<Option<String>>("", "pipeline_version")?
                        .unwrap_or_default(),
                    run_id: row
                        .try_get::<Option<Uuid>>("", "run_id")?
                        .map(|id| id.to_string()),
                })
            })
            .transpose()?,
        created_at: row.try_get("", "created_at")?,
        committed_at: row.try_get("", "committed_at")?,
    })
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    name: &str,
) -> Result<Dataset, DatasetError> {
    let name = name.trim();
    let invalid = |token: String| DatasetError::Invalid {
        field: "name".into(),
        token,
    };
    if name.is_empty() {
        return Err(invalid("required".into()));
    }
    if name.chars().count() > NAME_MAX {
        return Err(invalid(format!("max_length:{NAME_MAX}")));
    }
    let row = db
        .query_one_raw(stmt(
            "INSERT INTO datasets (org_id, name) VALUES ($1, $2) \
             ON CONFLICT (org_id, name) DO NOTHING RETURNING id",
            vec![org_id.into(), name.into()],
        ))
        .await?
        .ok_or(DatasetError::NameTaken)?;
    get(db, org_id, row.try_get("", "id")?).await
}

pub async fn get(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<Dataset, DatasetError> {
    let sql = format!("{} WHERE d.org_id = $1 AND d.id = $2", dataset_select());
    let row = db
        .query_one_raw(stmt(&sql, vec![org_id.into(), id.into()]))
        .await?
        .ok_or(DatasetError::NotFound)?;
    Ok(dataset_of(&row)?)
}

/// How long a dataset may wait for a new version (D576). Setting it starts a new
/// watch: an old warning does not hide the next one.
pub async fn set_freshness(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    max_age_hours: Option<i32>,
) -> Result<Dataset, DatasetError> {
    use pnex_core::datasets::FRESHNESS_HOURS_MAX;
    if max_age_hours.is_some_and(|h| !(1..=FRESHNESS_HOURS_MAX).contains(&h)) {
        return Err(DatasetError::Invalid {
            field: "max_age_hours".into(),
            token: "invalid".into(),
        });
    }
    let done = db
        .execute_raw(stmt(
            "UPDATE datasets SET max_age_hours = $3, stale_notified_at = NULL \
             WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into(), max_age_hours.into()],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(DatasetError::NotFound);
    }
    get(db, org_id, id).await
}

/// The columns a Table sorts its compacted files by (D1125): each must be a
/// column of the Table, once.
pub async fn set_compact_sort(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    columns: &[String],
) -> Result<Dataset, DatasetError> {
    use pnex_core::datasets::COMPACT_SORT_MAX;
    let dataset = get(db, org_id, id).await?;
    if columns.len() > COMPACT_SORT_MAX {
        return Err(DatasetError::Invalid {
            field: "columns".into(),
            token: format!("max_items:{COMPACT_SORT_MAX}"),
        });
    }
    for (i, c) in columns.iter().enumerate() {
        let known = dataset.columns.iter().any(|d| d.name == *c);
        if !known || columns[..i].contains(c) {
            return Err(DatasetError::Invalid {
                field: format!("columns.{i}"),
                token: "invalid".into(),
            });
        }
    }
    let value = (!columns.is_empty()).then(|| serde_json::json!(columns));
    db.execute_raw(stmt(
        "UPDATE datasets SET compact_sort = $3 WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into(), value.into()],
    ))
    .await?;
    get(db, org_id, id).await
}

/// A page of the org's datasets by name, and their total.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    only: Option<Vec<Uuid>>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<Dataset>), DatasetError> {
    let total = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM datasets WHERE org_id = $1 AND ($2::uuid[] IS NULL OR id = ANY($2))",
            vec![org_id.into(), only.clone().into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let sql = format!(
        "{} WHERE d.org_id = $1 AND ($4::uuid[] IS NULL OR d.id = ANY($4)) ORDER BY d.name LIMIT $2 OFFSET $3",
        dataset_select()
    );
    let rows = db
        .query_all_raw(stmt(
            &sql,
            vec![org_id.into(), limit.into(), offset.into(), only.into()],
        ))
        .await?;
    let items = rows.iter().map(dataset_of).collect::<Result<_, _>>()?;
    Ok((total, items))
}

/// A page of a dataset's transactions, newest first, and their total.
pub async fn transactions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<DatasetTransaction>), DatasetError> {
    get(db, org_id, id).await?;
    let total = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM dataset_transactions WHERE org_id = $1 AND dataset_id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let sql = format!(
        "{TRANSACTION_SELECT} WHERE org_id = $1 AND dataset_id = $2 \
         ORDER BY created_at DESC, id LIMIT $3 OFFSET $4"
    );
    let rows = db
        .query_all_raw(stmt(
            &sql,
            vec![org_id.into(), id.into(), limit.into(), offset.into()],
        ))
        .await?;
    let items = rows.iter().map(transaction_of).collect::<Result<_, _>>()?;
    Ok((total, items))
}

/// Removes a dataset and its files. Files first: a failure leaves a dataset the
/// caller can delete again, never objects nothing points at.
pub async fn delete(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
) -> Result<(), DatasetError> {
    get(db, org_id, id).await?;
    // Recreated at the next run, without what erasures left behind.
    check_loadable(db, org_id, id).await?;
    let pending = db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM dataset_erasures WHERE dataset_id = $1 AND done_at IS NULL",
            vec![id.into()],
        ))
        .await?;
    if pending.is_some() {
        return Err(DatasetError::ErasurePending);
    }
    let running = db
        .query_one_raw(stmt(
            &format!(
                "SELECT 1 AS x FROM dataset_transactions WHERE dataset_id = $1 AND state = 'open' \
                 AND heartbeat_at > now() - interval '{DEAD_AFTER_MINUTES} minutes'"
            ),
            vec![id.into()],
        ))
        .await?;
    if running.is_some() {
        return Err(DatasetError::TransactionOpen);
    }
    remove_prefix(store, &dataset_prefix(org_id, id)).await?;
    crate::services::resources::purge_for(
        db,
        org_id,
        pnex_core::resources::KIND_DATASET,
        &id.to_string(),
    )
    .await?;
    // Its object stays in the history: it keeps the markings of the Table (SEC-110).
    db.execute_raw(stmt(
        "WITH kept AS (INSERT INTO object_markings (object_id, marking_id) \
           SELECT d.object_id, m.marking_id FROM dataset_markings m \
             JOIN datasets d ON d.id = m.dataset_id WHERE d.org_id = $1 AND d.id = $2 \
           ON CONFLICT DO NOTHING) \
         DELETE FROM datasets WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    Ok(())
}

async fn remove_prefix(store: &S3Store, prefix: &str) -> Result<usize, DatasetError> {
    let objects = store.list_prefix(prefix).await.map_err(storage)?;
    for (key, _, _) in &objects {
        store.delete_key(key).await.map_err(storage)?;
    }
    Ok(objects.len())
}

/// First rows of the current view, or of the view at `as_of` (RFC 3339).
pub async fn sample(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    limit: usize,
    as_of: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<DatasetSample, DatasetError> {
    let dataset = get(db, org_id, id).await?;
    let files = versions::files(db, store, id, as_of).await?;
    let mut names = Vec::new();
    let mut rows = Vec::new();
    let limit = limit.clamp(1, SAMPLE_ROWS_MAX);
    for file in &files {
        if rows.len() >= limit {
            break;
        }
        let (file_names, file_rows) =
            parquet::sample(store, &file.key, file.bytes, limit - rows.len())
                .await
                .map_err(storage)?;
        names = file_names;
        rows.extend(file_rows);
    }
    if names.is_empty() {
        names = dataset.columns.into_iter().map(|c| c.name).collect();
    }
    Ok(DatasetSample {
        columns: names,
        rows,
    })
}

/// How full each column of the current view is, from the footers of its files.
pub async fn profile(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
) -> Result<pnex_core::datasets::DatasetProfile, DatasetError> {
    use pnex_core::datasets::{DatasetColumnProfile, DatasetProfile};
    let dataset = get(db, org_id, id).await?;
    let mut columns: Vec<DatasetColumnProfile> = dataset
        .columns
        .iter()
        .map(|c| DatasetColumnProfile {
            name: c.name.clone(),
            data_type: c.data_type.clone(),
            nulls: Some(0),
        })
        .collect();
    for file in current_files(db, store, org_id, id).await? {
        let counts = parquet::null_counts(store, &file.key, file.bytes)
            .await
            .map_err(storage)?;
        for column in &mut columns {
            let found = counts.iter().find(|(name, _)| *name == column.name);
            // A file without this column has nothing but empty values, which its row
            // count alone could tell: unknown is the honest answer.
            let nulls = found.and_then(|(_, n)| *n);
            column.nulls = column.nulls.zip(nulls).map(|(a, b)| a + b);
        }
    }
    Ok(DatasetProfile {
        rows: dataset.rows,
        columns,
    })
}

/// A file of a view.
pub struct ViewFile {
    pub transaction: Uuid,
    /// When its transaction was committed: no row of a price table is newer.
    pub committed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub key: String,
    pub bytes: u64,
    pub rows: u64,
}

/// Files of the current view of a dataset of the org, in commit order.
pub async fn current_files(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
) -> Result<Vec<ViewFile>, DatasetError> {
    view_files(db, store, org_id, id, None).await
}

/// Files of the view of a dataset of the org, current or at `as_of`, in
/// commit order.
pub async fn view_files(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    as_of: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Vec<ViewFile>, DatasetError> {
    get(db, org_id, id).await?;
    versions::files(db, store, id, as_of).await
}

/// Files of the version made of these transactions of a dataset of the org, in
/// commit order, or `None` when it can no longer be read.
pub async fn files_of_transactions(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    transactions: &[Uuid],
) -> Result<Option<Vec<ViewFile>>, DatasetError> {
    use std::collections::HashSet;
    // The version the latest of them made.
    let last = db
        .query_one_raw(stmt(
            "SELECT snapshot_id FROM dataset_transactions WHERE org_id = $1 AND dataset_id = $2 \
             AND state = 'committed' AND id = ANY($3) ORDER BY seq DESC LIMIT 1",
            vec![org_id.into(), id.into(), transactions.to_vec().into()],
        ))
        .await?
        .map(|r| r.try_get::<Option<i64>>("", "snapshot_id"))
        .transpose()?
        .flatten();
    let (Some(snapshot), Some((_, table))) = (last, versions::current(db, store, id).await?) else {
        return Ok(None);
    };
    let files = match versions::at(db, store, &table, snapshot).await {
        Ok(f) => f,
        Err(DatasetError::VersionPurged) => return Ok(None),
        Err(e) => return Err(e),
    };
    let made: HashSet<Uuid> = files.iter().map(|f| f.transaction).collect();
    Ok((made == transactions.iter().copied().collect()).then_some(files))
}

/// Files of the version `snapshot` of a dataset, by key. An erasure forgets every former
/// version: the files left are then those of the current one.
pub(crate) async fn files_at(
    db: &DatabaseConnection,
    store: &S3Store,
    id: Uuid,
    snapshot: Option<i64>,
) -> Result<Vec<ViewFile>, DatasetError> {
    let Some((_, table)) = versions::current(db, store, id).await? else {
        return Ok(Vec::new());
    };
    let found = match snapshot {
        Some(s) => versions::at(db, store, &table, s).await,
        None => Err(DatasetError::VersionPurged),
    };
    let mut files = match (found, table.snapshot()) {
        (Err(DatasetError::VersionPurged), Some(now)) => {
            versions::at(db, store, &table, now).await?
        }
        (found, _) => found?,
    };
    files.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(files)
}

/// Bytes of the org's committed files still in storage.
pub async fn used_bytes(db: &DatabaseConnection, org_id: i64) -> Result<u64, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT coalesce(sum(bytes), 0)::bigint AS b FROM dataset_transactions \
             WHERE org_id = $1 AND state = 'committed' AND purged_at IS NULL",
            vec![org_id.into()],
        ))
        .await?;
    Ok(row.map_or(Ok(0), |r| r.try_get::<i64>("", "b"))?.max(0) as u64)
}

fn quota_key(org_id: i64) -> String {
    format!("dataset_quota_bytes:{org_id}")
}

/// The quota a platform admin set for the org, `None` = [`QUOTA_BYTES`].
pub async fn quota_override(db: &DatabaseConnection, org_id: i64) -> Result<Option<u64>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT value FROM system_settings WHERE key = $1",
            vec![quota_key(org_id).into()],
        ))
        .await?;
    Ok(row
        .and_then(|r| r.try_get::<String>("", "value").ok())
        .and_then(|v| v.parse().ok()))
}

/// Sets (or with `None` drops) the org's quota. Platform admin only (D821):
/// every member owns a personal org, an org admin never raises its own.
pub async fn set_quota(
    db: &DatabaseConnection,
    org_id: i64,
    bytes: Option<u64>,
    by: i64,
) -> Result<(), DbErr> {
    let key = quota_key(org_id);
    match bytes {
        Some(b) => db.execute_raw(stmt(
            "INSERT INTO system_settings (key, value, updated_by, created_at, updated_at) \
             VALUES ($1, $2, $3, now(), now()) ON CONFLICT (key) DO UPDATE SET \
               value = EXCLUDED.value, updated_by = EXCLUDED.updated_by, updated_at = now()",
            vec![key.into(), b.to_string().into(), by.into()],
        )),
        None => db.execute_raw(stmt(
            "DELETE FROM system_settings WHERE key = $1",
            vec![key.into()],
        )),
    }
    .await?;
    Ok(())
}

/// Bytes one run of the org's pipelines may collect, unpack, and write in a
/// step, and bytes its members may send: several times its quota, a source being larger than its Table.
pub async fn run_bytes(db: &DatabaseConnection, org_id: i64) -> Result<u64, DbErr> {
    let quota = quota_override(db, org_id).await?.unwrap_or(QUOTA_BYTES);
    Ok(quota.saturating_mul(RUN_PER_QUOTA))
}

/// Bytes the org may still write, refused when none.
async fn room(db: &DatabaseConnection, org_id: i64) -> Result<u64, DatasetError> {
    let quota = quota_override(db, org_id).await?.unwrap_or(QUOTA_BYTES);
    quota
        .checked_sub(used_bytes(db, org_id).await?)
        .filter(|n| *n > 0)
        .ok_or(DatasetError::QuotaExceeded)
}

/// Opens a transaction, after retiring a dead one of this dataset. `by`:
/// the member who writes it, `None` for a pack or the system (SEC-93).
async fn begin(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    kind: DatasetTransactionKind,
    by: Option<i64>,
) -> Result<Uuid, DatasetError> {
    db.execute_raw(stmt(
        &format!(
            "UPDATE dataset_transactions SET state = 'aborted', code = $2 \
             WHERE dataset_id = $1 AND state = 'open' \
             AND heartbeat_at < now() - interval '{DEAD_AFTER_MINUTES} minutes'"
        ),
        vec![id.into(), err_codes::DATASET_TRANSACTION_ABORTED.into()],
    ))
    .await?;
    let row = db
        .query_one_raw(stmt(
            "INSERT INTO dataset_transactions (org_id, dataset_id, kind, created_by) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (dataset_id) WHERE state = 'open' AND kind <> 'compact' \
             DO NOTHING RETURNING id",
            vec![org_id.into(), id.into(), kind.as_str().into(), by.into()],
        ))
        .await?
        .ok_or(DatasetError::TransactionOpen)?;
    Ok(row.try_get("", "id")?)
}

/// What a load wrote.
struct Written {
    schema: pnex_iceberg::Schema,
    files: Vec<pnex_iceberg::File>,
    /// Of the one file of a load: the same file again is no new version.
    sha256: Option<String>,
}

/// The columns of the next files of a Table, for these Arrow ones.
async fn schema_for(
    db: &DatabaseConnection,
    store: &S3Store,
    id: Uuid,
    arrow: &arrow_schema::Schema,
) -> Result<pnex_iceberg::Schema, DatasetError> {
    let current = versions::current(db, store, id).await?;
    pnex_iceberg::schema_for(current.as_ref().map(|(_, t)| t), arrow).map_err(|e| {
        DatasetError::Invalid {
            field: format!("columns.{}", e.column),
            token: "unsupported_type".into(),
        }
    })
}

/// Streams a CSV body into Parquet objects of `file_bytes` under `prefix`.
#[allow(clippy::too_many_arguments)]
async fn write_csv<S, E>(
    db: &DatabaseConnection,
    store: &S3Store,
    id: Uuid,
    prefix: &str,
    transaction_id: Uuid,
    expected: Option<&[DatasetColumn]>,
    room: u64,
    max: u64,
    file_bytes: u64,
    delimiter: Option<u8>,
    erased: &pnex_pipeline_read::erased::Targets,
    mut body: S,
) -> Result<Written, DatasetError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let mut csv = CsvBatches::new(delimiter);
    let mut writer: Option<AsyncArrowWriter<S3Sink>> = None;
    let mut table = None;
    let mut files: Vec<pnex_iceberg::File> = Vec::new();
    let mut hashes = Vec::new();
    let out = async {
        let (mut read, mut rows) = (0u64, 0u64);
        let mut beat = Instant::now();
        let mut ended = false;
        while !ended {
            let batches = match body.next().await {
                Some(Ok(chunk)) => {
                    read += chunk.len() as u64;
                    if read > max {
                        return Err(DatasetError::SourceTooLarge(max));
                    }
                    csv.push(&chunk).map_err(DatasetError::Csv)?
                }
                Some(Err(_)) => return Err(DatasetError::SourceInterrupted),
                None => {
                    ended = true;
                    csv.finish().map_err(DatasetError::Csv)?
                }
            };
            if table.is_none() {
                if let Some(schema) = csv.schema() {
                    if let Some(want) = expected {
                        let got: Vec<&String> = schema.fields().iter().map(|f| f.name()).collect();
                        let same = got.len() == want.len()
                            && got.iter().zip(want).all(|(g, w)| **g == w.name);
                        if !same {
                            return Err(DatasetError::SchemaMismatch {
                                columns: want.iter().map(|c| c.name.clone()).collect(),
                            });
                        }
                    }
                    let columns = schema_for(db, store, id, &schema).await?;
                    let schema = pnex_iceberg::arrow_of(&columns);
                    table = Some((columns, schema));
                }
            }
            if let Some((_, schema)) = &table {
                // A file without a row keeps its columns.
                let none = [arrow_array::RecordBatch::new_empty(schema.clone())];
                let first = writer.is_none() && files.is_empty();
                for batch in none.iter().filter(|_| first).chain(&batches) {
                    let w = match &mut writer {
                        Some(w) => w,
                        None => {
                            let key = format!("{prefix}part-{}.parquet", files.len());
                            let sink = S3Sink::new(store.writer(&key).await.map_err(storage)?);
                            let properties = WriterProperties::builder()
                                .set_compression(Compression::ZSTD(ZstdLevel::default()))
                                .build();
                            files.push(pnex_iceberg::File {
                                key,
                                bytes: 0,
                                rows: 0,
                            });
                            writer.insert(
                                AsyncArrowWriter::try_new(sink, schema.clone(), Some(properties))
                                    .map_err(storage)?,
                            )
                        }
                    };
                    let batch = &pnex_iceberg::conform(batch, schema).map_err(storage)?;
                    let kept;
                    let batch = if erased.is_empty() {
                        batch
                    } else {
                        kept =
                            pnex_pipeline_read::erased::without(batch, erased).map_err(storage)?;
                        &kept
                    };
                    rows += batch.num_rows() as u64;
                    w.write(batch).await.map_err(storage)?;
                    // The encoded estimate misses unencoded buffers and dictionaries.
                    if w.in_progress_size().max(w.memory_size()) > ROW_GROUP_BYTES {
                        w.flush().await.map_err(storage)?;
                    }
                    let written = w.bytes_written() as u64;
                    if files.iter().map(|f| f.bytes).sum::<u64>() + written > room {
                        return Err(DatasetError::QuotaExceeded);
                    }
                    if written >= file_bytes {
                        end_file(&mut writer, &mut files, &mut rows, &mut hashes).await?;
                    }
                }
            }
            if beat.elapsed() > HEARTBEAT_EVERY {
                beat = Instant::now();
                db.execute_raw(stmt(
                    "UPDATE dataset_transactions SET heartbeat_at = now() WHERE id = $1",
                    vec![transaction_id.into()],
                ))
                .await?;
            }
        }
        end_file(&mut writer, &mut files, &mut rows, &mut hashes).await
    }
    .await;
    if let Err(e) = out {
        if let Some(w) = writer {
            w.into_inner().abort().await;
        }
        return Err(e);
    }
    let Some((schema, _)) = table else {
        return Err(DatasetError::Csv(CsvError::Empty));
    };
    Ok(Written {
        schema,
        files,
        sha256: Some(match hashes.len() {
            1 => hashes.remove(0),
            _ => hex::encode(Sha256::digest(hashes.concat())),
        }),
    })
}

/// Closes the file being written, if any: the last of `files`.
async fn end_file(
    writer: &mut Option<AsyncArrowWriter<S3Sink>>,
    files: &mut [pnex_iceberg::File],
    rows: &mut u64,
    hashes: &mut Vec<String>,
) -> Result<(), DatasetError> {
    let (Some(mut w), Some(file)) = (writer.take(), files.last_mut()) else {
        return Ok(());
    };
    if let Err(e) = w.finish().await {
        w.into_inner().abort().await;
        return Err(storage(e));
    }
    let sink = w.into_inner();
    (file.bytes, file.rows) = (sink.bytes, std::mem::take(rows));
    hashes.push(sink.sha256());
    Ok(())
}

/// The tables of the org a write comes from, and the pipeline that read
/// them: kept as the transaction's inputs (lineage, D574).
#[derive(Debug, Clone, Copy, Default)]
pub struct Read<'a> {
    pub tables: &'a [String],
    /// An org's pipeline and its version (D934).
    pub pipeline: Option<(Uuid, i32)>,
    /// `<pack>/<key>` of a pack's pipeline.
    pub key: Option<&'a str>,
    /// The installed version of that pipeline's pack (D1085).
    pub pack_version: Option<&'a str>,
    /// The run that writes (D1229).
    pub run: Option<Uuid>,
    /// The tracked items the rows come from (D1535).
    pub items: &'a [String],
    /// The member who sent the file, when no pipeline writes.
    pub by: Option<i64>,
    /// The subscription of an outpost, with the start and the end of the step (Unix
    /// seconds): its position moves with the rows, or neither does.
    pub step: Option<(Uuid, i64, i64)>,
    /// The same, for what the detection rules found in the step.
    pub found_step: Option<(Uuid, i64, i64)>,
    /// The results of a continuous pipeline: its position moves with them (D1610).
    pub landing: Option<crate::services::pipeline_stream::Landing<'a>>,
}

/// Makes the transaction visible: the next version of the Iceberg table, then its
/// pointer and the transaction as one PostgreSQL write.
/// A snapshot gives the dataset its columns; so does a first append. The
/// inputs of `read` are kept with their current versions.
#[allow(clippy::too_many_arguments)]
async fn commit(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    dataset_id: Uuid,
    transaction_id: Uuid,
    kind: DatasetTransactionKind,
    written: Written,
    read: Read<'_>,
) -> Result<(), DatasetError> {
    let tx = db.begin().await?;
    let current = versions::locked(&tx, store, dataset_id).await?;
    let sum = |of: fn(&pnex_iceberg::File) -> u64| written.files.iter().map(of).sum::<u64>() as i64;
    let done = tx
        .execute_raw(stmt(
            "UPDATE dataset_transactions SET state = 'committed', \
             seq = nextval('dataset_commit_seq'), committed_at = now(), rows = $2, bytes = $3 \
             WHERE id = $1 AND state = 'open'",
            vec![
                transaction_id.into(),
                sum(|f| f.rows).into(),
                sum(|f| f.bytes).into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(DatasetError::TransactionAborted);
    }
    let columns = columns_of(&pnex_iceberg::arrow_of(&written.schema));
    let columns = serde_json::to_value(&columns).unwrap_or_default();
    let snapshot = kind == DatasetTransactionKind::Snapshot;
    tx.execute_raw(stmt(
        "UPDATE datasets SET schema = $2 WHERE id = $1 AND ($3 OR schema = '[]'::jsonb)",
        vec![dataset_id.into(), columns.into(), snapshot.into()],
    ))
    .await?;
    let change = pnex_iceberg::Commit {
        schema: Some(written.schema),
        change: match snapshot {
            true => pnex_iceberg::Change::Overwrite,
            false => pnex_iceberg::Change::Append,
        },
        add: written.files,
        forget: false,
    };
    let table = current.as_ref().map(|(_, t)| t);
    let version = versions::commit(&tx, store, org_id, dataset_id, table, change).await?;
    tx.execute_raw(stmt(
        "UPDATE dataset_transactions SET snapshot_id = $2, sha256 = $3 WHERE id = $1",
        vec![
            transaction_id.into(),
            version.snapshot.into(),
            written.sha256.into(),
        ],
    ))
    .await?;
    // The pipeline that wrote it, inputs or not (D1085).
    let writer = match (read.pipeline, read.key) {
        (Some((id, v)), _) => Some((id.to_string(), v.to_string())),
        (None, Some(k)) => Some((
            k.to_string(),
            read.pack_version.unwrap_or_default().to_string(),
        )),
        (None, None) => None,
    };
    if let Some((pipeline, version)) = writer {
        tx.execute_raw(stmt(
            "UPDATE dataset_transactions SET pipeline_ref = $2, pipeline_version = $3, run_id = $4, \
             items = NULLIF($5, '{}'::text[]) WHERE id = $1",
            vec![
                transaction_id.into(),
                pipeline.into(),
                version.into(),
                read.run.into(),
                read.items.to_vec().into(),
            ],
        ))
        .await?;
    }
    if !read.tables.is_empty() {
        let (pipeline, version) = read.pipeline.unzip();
        tx.execute_raw(stmt(
            "INSERT INTO dataset_transaction_inputs \
             (transaction_id, input_transaction_id, pipeline_id, pipeline_version, pipeline_key) \
             SELECT $1, t.id, $4, coalesce($5, 0), $6 FROM datasets o \
             JOIN datasets d ON d.org_id = o.org_id AND d.name = ANY($3) AND d.id <> o.id \
             CROSS JOIN LATERAL dataset_view(d.id) t \
             WHERE o.id = $2 \
             ON CONFLICT DO NOTHING",
            vec![
                transaction_id.into(),
                dataset_id.into(),
                read.tables.to_vec().into(),
                pipeline.into(),
                version.into(),
                read.key.into(),
            ],
        ))
        .await?;
    }
    let positions = [
        ("kept_until", read.step),
        ("findings_until", read.found_step),
    ];
    for (column, step) in positions {
        let Some((subscription, start, end)) = step else {
            continue;
        };
        let moved = tx
            .execute_raw(stmt(
                &format!(
                    "UPDATE series_subscriptions SET {column} = to_timestamp($3), error = NULL \
                     WHERE id = $1 AND ({column} IS NULL OR {column} <= to_timestamp($2))"
                ),
                vec![subscription.into(), start.into(), end.into()],
            ))
            .await?;
        // The same step, sent twice at once, is already kept.
        if moved.rows_affected() == 0 {
            return Err(DatasetError::TransactionAborted);
        }
    }
    if let Some(l) = &read.landing {
        if !crate::services::pipeline_stream::landed(&tx, l).await? {
            return Err(DatasetError::TransactionAborted);
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Refuses what a person or a run may not load: the table an import's steps fill
/// feeds a sync written with the role of the import's author.
pub async fn check_loadable(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<(), DatasetError> {
    let owned = db
        .query_one_raw(stmt(
            "SELECT import_id IS NOT NULL AS owned FROM datasets WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(DatasetError::NotFound)?;
    match owned.try_get("", "owned")? {
        true => Err(DatasetError::Reserved),
        false => Ok(()),
    }
}

/// Loads a CSV body as a new transaction: written in a stream, in memory bounded
/// by the row group, and visible only once committed. `by`: the member who loads it.
/// `file_bytes`: about the size of each file written ([`OUTPUT_BYTES`]).
#[allow(clippy::too_many_arguments)]
pub async fn load_csv<S, E>(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    kind: DatasetTransactionKind,
    delimiter: Option<u8>,
    by: Option<i64>,
    file_bytes: u64,
    body: S,
) -> Result<DatasetTransaction, DatasetError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let dataset = get(db, org_id, id).await?;
    let room = room(db, org_id).await?;
    let max = run_bytes(db, org_id).await?;
    // In this order: an erasure queued after `begin` waits for this transaction,
    // one queued before is read here.
    let transaction_id = begin(db, org_id, id, kind, by).await?;
    let erased = erasure::targets_of(db, id).await?;
    let prefix = transaction_prefix(org_id, id, transaction_id);
    let expected = (kind == DatasetTransactionKind::Append && !dataset.columns.is_empty())
        .then_some(dataset.columns.as_slice());
    let result: Result<Option<Uuid>, DatasetError> = async {
        let written = write_csv(
            db,
            store,
            id,
            &prefix,
            transaction_id,
            expected,
            room,
            max,
            file_bytes,
            delimiter,
            &erased,
            body,
        )
        .await?;
        if kind == DatasetTransactionKind::Snapshot {
            if let Some(same) = current_snapshot_with(db, id, written.sha256.as_deref()).await? {
                return Ok(Some(same));
            }
        }
        commit(
            db,
            store,
            org_id,
            id,
            transaction_id,
            kind,
            written,
            Read::default(),
        )
        .await?;
        Ok(None)
    }
    .await;
    // The same file night after night is not a new version: without this, a
    // daily source fills the quota with copies during the retention.
    if let Ok(Some(same)) = result {
        db.execute_raw(stmt(
            "UPDATE dataset_transactions SET state = 'aborted', code = $2 \
             WHERE id = $1 AND state = 'open'",
            vec![transaction_id.into(), err_codes::DATASET_UNCHANGED.into()],
        ))
        .await?;
        return transaction_by_id(db, same).await;
    }
    if let Err(e) = result {
        // The purge removes what the transaction wrote.
        db.execute_raw(stmt(
            "UPDATE dataset_transactions SET state = 'aborted', code = $2 \
             WHERE id = $1 AND state = 'open'",
            vec![transaction_id.into(), e.code().into()],
        ))
        .await?;
        return Err(e);
    }
    transaction_by_id(db, transaction_id).await
}

/// Appends rows our own code typed (a decoded price file, D809) as one
/// transaction: one Parquet file, visible only once committed. The first
/// append gives the dataset its columns; a later one must have the same.
pub async fn append_batch(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    batch: &arrow_array::RecordBatch,
) -> Result<DatasetTransaction, DatasetError> {
    append_read(db, store, org_id, id, batch, Read::default()).await
}

/// [`append_batch`], saying what the rows come from.
pub(crate) async fn append_read(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    batch: &arrow_array::RecordBatch,
    read: Read<'_>,
) -> Result<DatasetTransaction, DatasetError> {
    let (tx, rx) = tokio::sync::mpsc::channel(2);
    // The receiver is alive and has room: the sends cannot fail.
    let _ = tx.send(Some(batch.clone())).await;
    let _ = tx.send(None).await;
    let kind = DatasetTransactionKind::Append;
    write_stream(db, store, org_id, id, kind, rx, read)
        .await?
        .ok_or(DatasetError::NotFound)
}

fn columns_of(schema: &arrow_schema::Schema) -> Vec<DatasetColumn> {
    use arrow_schema::DataType;
    schema
        .fields()
        .iter()
        .map(|f| DatasetColumn {
            name: f.name().clone(),
            // Same names as the pipeline worker's.
            data_type: match f.data_type() {
                DataType::Utf8 => "text".into(),
                DataType::Timestamp(..) => "timestamp".into(),
                DataType::Decimal128(..) => "decimal".into(),
                other => format!("{other:?}").to_lowercase(),
            },
        })
        .collect()
}

/// [`append_batch`] for a file too large to hold: the batches arrive on
/// `batches` while it is read (a day of AIS positions, MK23) and all go to
/// one Parquet file of one transaction. The reader sends `None` once the
/// file is read whole: only then is it committed; a channel closed before
/// (a cut download, an unreadable line) aborts it. `None` when the file had
/// no row. The quota is checked as it grows. A snapshot is the whole table
/// from its commit on.
pub async fn write_stream(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    kind: DatasetTransactionKind,
    mut batches: tokio::sync::mpsc::Receiver<Option<arrow_array::RecordBatch>>,
    read: Read<'_>,
) -> Result<Option<DatasetTransaction>, DatasetError> {
    let cut = || DatasetError::Storage("the source stopped before its end".into());
    let first = match batches.recv().await {
        Some(Some(b)) => b,
        Some(None) => return Ok(None),
        None => return Err(cut()),
    };
    let arrow = first.schema();
    let Opened {
        table,
        columns,
        room,
        transaction_id,
    } = open(db, store, org_id, id, kind, &arrow, &read).await?;
    let schema = pnex_iceberg::arrow_of(&table);
    let key = format!(
        "{}part-0.parquet",
        transaction_prefix(org_id, id, transaction_id)
    );
    let result = async {
        let erased = erasure::targets_of(db, id).await?;
        let properties = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::default()))
            .build();
        let sink = S3Sink::new(store.writer(&key).await.map_err(storage)?);
        let mut w =
            AsyncArrowWriter::try_new(sink, schema.clone(), Some(properties)).map_err(storage)?;
        let mut rows = 0u64;
        let mut beat = Instant::now();
        let written = async {
            let mut next = Some(first);
            while let Some(batch) = next {
                if batch.schema().fields() != arrow.fields() {
                    return Err(DatasetError::SchemaMismatch {
                        columns: columns.iter().map(|c| c.name.clone()).collect(),
                    });
                }
                let batch = pnex_iceberg::conform(&batch, &schema).map_err(storage)?;
                let batch = if erased.is_empty() {
                    batch
                } else {
                    pnex_pipeline_read::erased::without(&batch, &erased).map_err(storage)?
                };
                rows += batch.num_rows() as u64;
                w.write(&batch).await.map_err(storage)?;
                // Same bounds as the CSV path: memory by row group, and a
                // transaction of several minutes kept alive for the purge.
                if w.in_progress_size().max(w.memory_size()) > ROW_GROUP_BYTES {
                    w.flush().await.map_err(storage)?;
                }
                if w.bytes_written() as u64 > room {
                    return Err(DatasetError::QuotaExceeded);
                }
                if beat.elapsed() > HEARTBEAT_EVERY {
                    beat = Instant::now();
                    db.execute_raw(stmt(
                        "UPDATE dataset_transactions SET heartbeat_at = now() WHERE id = $1",
                        vec![transaction_id.into()],
                    ))
                    .await?;
                }
                next = match batches.recv().await {
                    Some(b) => b,
                    None => return Err(cut()),
                };
            }
            w.flush().await.map_err(storage)?;
            if w.bytes_written() as u64 > room {
                return Err(DatasetError::QuotaExceeded);
            }
            Ok(())
        }
        .await;
        if let Err(e) = written.and(w.finish().await.map(|_| ()).map_err(storage)) {
            w.into_inner().abort().await;
            return Err(e);
        }
        let sink = w.into_inner();
        let written = Written {
            schema: table,
            files: vec![pnex_iceberg::File {
                key: key.clone(),
                bytes: sink.bytes,
                rows,
            }],
            sha256: None,
        };
        commit(db, store, org_id, id, transaction_id, kind, written, read).await
    }
    .await;
    close(db, transaction_id, result).await.map(Some)
}

/// Writes files the pipeline worker reads: `convert` has them written under a
/// prefix, with the settings of its jobs, and gives what they are. No row
/// passes here.
#[allow(clippy::too_many_arguments)]
pub async fn write_files<F>(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    kind: DatasetTransactionKind,
    arrow: &arrow_schema::Schema,
    read: Read<'_>,
    convert: impl FnOnce(String, serde_json::Value) -> F,
) -> Result<Option<DatasetTransaction>, DatasetError>
where
    F: std::future::Future<Output = Result<Vec<pnex_iceberg::File>, DatasetError>>,
{
    let Opened {
        table,
        room,
        transaction_id,
        ..
    } = open(db, store, org_id, id, kind, arrow, &read).await?;
    let result = async {
        let erased: Vec<_> = erasure::targets_of(db, id).await?.into_iter().collect();
        let settings = serde_json::json!({ "schema": table, "erased": erased });
        let convert = convert(transaction_prefix(org_id, id, transaction_id), settings);
        // Polled together: jobs left waiting while the beat waits for a
        // connection would keep the one it needs.
        let beat = async {
            loop {
                tokio::time::sleep(HEARTBEAT_EVERY).await;
                let beat = stmt(
                    "UPDATE dataset_transactions SET heartbeat_at = now() WHERE id = $1",
                    vec![transaction_id.into()],
                );
                if let Err(e) = db.execute_raw(beat).await {
                    break DatasetError::Db(e);
                }
            }
        };
        let files = tokio::select! {
            files = convert => files?,
            e = beat => return Err(e),
        };
        if files.iter().map(|f| f.bytes).sum::<u64>() > room {
            return Err(DatasetError::QuotaExceeded);
        }
        let written = Written {
            schema: table,
            files,
            sha256: None,
        };
        commit(db, store, org_id, id, transaction_id, kind, written, read).await
    }
    .await;
    close(db, transaction_id, result).await.map(Some)
}

/// A transaction ready for its files.
struct Opened {
    table: pnex_iceberg::Schema,
    columns: Vec<DatasetColumn>,
    /// Bytes it may write.
    room: u64,
    transaction_id: Uuid,
}

async fn open(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    kind: DatasetTransactionKind,
    arrow: &arrow_schema::Schema,
    read: &Read<'_>,
) -> Result<Opened, DatasetError> {
    let dataset = get(db, org_id, id).await?;
    let table = schema_for(db, store, id, arrow).await?;
    let columns = columns_of(&pnex_iceberg::arrow_of(&table));
    if !dataset.columns.is_empty() && dataset.columns != columns {
        return Err(DatasetError::SchemaMismatch {
            columns: dataset.columns.iter().map(|c| c.name.clone()).collect(),
        });
    }
    let room = room(db, org_id).await?;
    // An org pipeline writes as its version's author; a pack's, as nobody.
    let by = match read.pipeline {
        Some((pipeline, version)) => db
            .query_one_raw(stmt(
                "SELECT source_ref FROM pipeline_versions WHERE pipeline_id = $1 AND version = $2",
                vec![pipeline.into(), version.into()],
            ))
            .await?
            .and_then(|r| r.try_get::<String>("", "source_ref").ok())
            .and_then(|s| pnex_core::provenance::user_of(&s)),
        None => read.by,
    };
    let transaction_id = begin(db, org_id, id, kind, by).await?;
    Ok(Opened {
        table,
        columns,
        room,
        transaction_id,
    })
}

/// The transaction written, or its failure recorded: the purge removes its files.
async fn close(
    db: &DatabaseConnection,
    transaction_id: Uuid,
    result: Result<(), DatasetError>,
) -> Result<DatasetTransaction, DatasetError> {
    if let Err(e) = result {
        db.execute_raw(stmt(
            "UPDATE dataset_transactions SET state = 'aborted', code = $2 \
             WHERE id = $1 AND state = 'open'",
            vec![transaction_id.into(), e.code().into()],
        ))
        .await?;
        return Err(e);
    }
    transaction_by_id(db, transaction_id).await
}

async fn transaction_by_id(
    db: &DatabaseConnection,
    id: Uuid,
) -> Result<DatasetTransaction, DatasetError> {
    let row = db
        .query_one_raw(stmt(
            &format!("{TRANSACTION_SELECT} WHERE id = $1"),
            vec![id.into()],
        ))
        .await?
        .ok_or(DatasetError::NotFound)?;
    Ok(transaction_of(&row)?)
}

/// The latest write when it is a snapshot made of this one file.
async fn current_snapshot_with(
    db: &DatabaseConnection,
    id: Uuid,
    sha256: Option<&str>,
) -> Result<Option<Uuid>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT t.id FROM ( \
               SELECT id, kind, sha256 FROM dataset_transactions \
               WHERE dataset_id = $1 AND state = 'committed' AND purged_at IS NULL \
               AND kind <> 'compact' ORDER BY seq DESC LIMIT 1) t \
             WHERE t.kind = 'snapshot' AND t.sha256 = $2",
            vec![id.into(), sha256.into()],
        ))
        .await?;
    row.map(|r| r.try_get("", "id")).transpose()
}

/// One pass: retires dead transactions, removes the files of aborted ones, and
/// of replaced versions past their retention. Returns the objects removed.
pub async fn purge(db: &DatabaseConnection, store: &S3Store) -> Result<usize, DatasetError> {
    db.execute_raw(stmt(
        &format!(
            "UPDATE dataset_transactions SET state = 'aborted', code = $1 \
             WHERE state = 'open' AND heartbeat_at < now() - interval '{DEAD_AFTER_MINUTES} minutes'"
        ),
        vec![err_codes::DATASET_TRANSACTION_ABORTED.into()],
    ))
    .await?;
    let due = db
        .query_all_raw(stmt(
            "SELECT id, org_id, dataset_id FROM dataset_transactions \
             WHERE purged_at IS NULL AND state = 'aborted' LIMIT $1",
            vec![PURGE_BATCH.into()],
        ))
        .await?;
    let mut removed = uploads::sweep(db, store).await? + versions::expire(db, store).await?;
    for row in &due {
        let id: Uuid = row.try_get("", "id")?;
        let prefix = transaction_prefix(
            row.try_get("", "org_id")?,
            row.try_get("", "dataset_id")?,
            id,
        );
        removed += remove_prefix(store, &prefix).await?;
        db.execute_raw(stmt(
            "UPDATE dataset_transactions SET purged_at = now() WHERE id = $1",
            vec![id.into()],
        ))
        .await?;
    }
    Ok(removed)
}

/// What the catalogue of an org says about the files under its datasets.
#[derive(Default)]
struct Catalogue {
    datasets: std::collections::HashSet<Uuid>,
    /// Transaction → still has files to keep (not purged).
    transactions: std::collections::HashMap<Uuid, TxFiles>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TxFiles {
    /// Open, or aborted and not yet purged: the purge or the writer owns them.
    Pending,
    /// Committed: [`versions::clean`] knows which of its files are read.
    Committed,
    Purged,
}

/// `org_<n>/datasets/<dataset>/<transaction>/<file>`: no row will ever read
/// it. Upload parts and unknown shapes are left to their own sweep.
fn orphan(key: &str, known: &Catalogue) -> bool {
    let mut parts = key.split('/').skip(2);
    let Some(Ok(dataset)) = parts.next().map(Uuid::parse_str) else {
        return false;
    };
    if !known.datasets.contains(&dataset) {
        return true;
    }
    let Some(Ok(transaction)) = parts.next().map(Uuid::parse_str) else {
        return false;
    };
    match known.transactions.get(&transaction) {
        None | Some(TxFiles::Purged) => true,
        Some(TxFiles::Committed | TxFiles::Pending) => false,
    }
}

/// Removes the dataset files of every org that no row reads, once older than
/// [`ORPHAN_GRACE_DAYS`]: a writer that died after its upload, a step that
/// wrote after its compaction was given up. Returns the objects removed.
pub async fn sweep_orphans(
    db: &DatabaseConnection,
    store: &S3Store,
) -> Result<usize, DatasetError> {
    let orgs = db
        .query_all_raw(stmt("SELECT id FROM organizations", vec![]))
        .await?;
    let mut removed = 0;
    for org in &orgs {
        let org_id: i64 = org.try_get("", "id")?;
        match sweep_org(db, store, org_id).await {
            Ok(n) => removed += n,
            Err(e) => tracing::warn!(org_id, "files without a Table not removed: {e:?}"),
        }
    }
    Ok(removed)
}

async fn sweep_org(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
) -> Result<usize, DatasetError> {
    let grace = chrono::Utc::now() - chrono::Duration::days(ORPHAN_GRACE_DAYS);
    let mut removed = 0;
    let old: Vec<String> = store
        .list_prefix(&format!("org_{org_id}/datasets/"))
        .await
        .map_err(storage)?
        .into_iter()
        .filter(|(_, _, at)| at.is_some_and(|t| t < grace))
        .map(|(key, _, _)| key)
        .collect();
    if old.is_empty() {
        return Ok(0);
    }
    // Read after the listing: a file written in between is young, never taken.
    let mut known = Catalogue::default();
    for r in db
        .query_all_raw(stmt(
            "SELECT id FROM datasets WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
    {
        known.datasets.insert(r.try_get("", "id")?);
    }
    for r in db
        .query_all_raw(stmt(
            "SELECT id, state, purged_at IS NOT NULL AS purged FROM dataset_transactions \
             WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
    {
        let state: String = r.try_get("", "state")?;
        let files = match (r.try_get::<bool>("", "purged")?, state.as_str()) {
            (true, _) => TxFiles::Purged,
            (false, "committed") => TxFiles::Committed,
            _ => TxFiles::Pending,
        };
        known.transactions.insert(r.try_get("", "id")?, files);
    }
    for key in old.iter().filter(|k| orphan(k, &known)) {
        store.delete_key(key).await.map_err(storage)?;
        removed += 1;
    }
    // Each commit leaves the metadata file it replaced.
    for id in &known.datasets {
        removed += versions::clean(db, store, org_id, *id, false).await?;
    }
    Ok(removed)
}

pub fn spawn_purge(ctx: &loco_rs::app::AppContext) {
    let db = ctx.db.clone();
    let config = ctx.config.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(300)).await;
        loop {
            if crate::services::singleton::my_turn(&db, "dataset-purge", PURGE_EVERY).await {
                match store_of(&config) {
                    Ok(store) => match purge(&db, &store).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(deleted = n, "dataset purge"),
                        Err(e) => tracing::warn!("dataset purge failed: {e:?}"),
                    },
                    Err(e) => tracing::debug!("dataset purge skipped: {e:?}"),
                }
                match S3Config::from_config(&config)
                    .abort_stale_uploads("org_", UPLOAD_ABANDONED_AFTER)
                    .await
                {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(aborted = n, "uploads left behind"),
                    Err(e) => tracing::warn!("uploads not swept: {e}"),
                }
            }
            if crate::services::singleton::my_turn(&db, "dataset-orphans", ORPHANS_EVERY).await {
                if let Ok(store) = store_of(&config) {
                    match raw::sweep(&db, &store).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(removed = n, "raw files left behind"),
                        Err(e) => tracing::warn!("raw files not swept: {e}"),
                    }
                    let age = chrono::Duration::hours(raw::ABANDONED_HOURS.into());
                    match raw::sweep_steps(&db, &store, age).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(removed = n, "working files left behind"),
                        Err(e) => tracing::warn!("working files not swept: {e}"),
                    }
                    match sweep_orphans(&db, &store).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(deleted = n, "dataset orphans"),
                        Err(e) => tracing::warn!("dataset orphans not swept: {e:?}"),
                    }
                }
            }
            tokio::time::sleep(PURGE_EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_no_row_reads_are_orphans() {
        let (d, gone, tx, open, purged) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let mut known = Catalogue::default();
        known.datasets.insert(d);
        known.transactions.insert(tx, TxFiles::Committed);
        known.transactions.insert(open, TxFiles::Pending);
        known.transactions.insert(purged, TxFiles::Purged);
        let kept = format!("org_1/datasets/{d}/{tx}/part-0.parquet");
        assert!(!orphan(&kept, &known));
        assert!(!orphan(
            &format!("org_1/datasets/{d}/metadata/00001-a.metadata.json"),
            &known
        ));
        assert!(!orphan(
            &format!("org_1/datasets/{d}/{open}/0.parquet"),
            &known
        ));
        assert!(orphan(
            &format!("org_1/datasets/{d}/{purged}/0.parquet"),
            &known
        ));
        assert!(orphan(
            &format!("org_1/datasets/{d}/{}/0.parquet", Uuid::new_v4()),
            &known
        ));
        assert!(orphan(&format!("org_1/datasets/{gone}/{tx}/x"), &known));
        assert!(!orphan(
            &format!("org_1/datasets/{d}/uploads/{tx}/00001"),
            &known
        ));
        assert!(!orphan("org_1/datasets/readme", &known));
    }
}
