//! The steps the pipeline worker runs (pipelines.md D936, D943, §3.18): `sql`,
//! `call`, `read` and `unpack`. The server queues them and waits; it decodes no
//! file, and user SQL never runs in it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{StreamExt, TryStreamExt};
use parquet::arrow::AsyncArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use pnex_core::pipeline::doc::{Read, Unpack};
use pnex_core::pipeline::glob_match;
use pnex_pipeline_read::{self as reader, Done, Entry, File, Part, ReadJob, Slice, UnpackJob};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::blob::{Batches, Blob, Stored};
use super::{blocking, fail, Failure, Row};
use crate::services::artifact_store::S3Store;
use crate::services::datasets::parquet::{self as pq, S3Sink};

/// A step fails when no step of any run moved for this long: no worker is left.
const WAIT: &str = "15 minutes";
const WAIT_SECS: u64 = 15 * 60;
const POLL: Duration = Duration::from_millis(500);
/// Bytes of a slice: what a worker decodes again when it is lost.
const SLICE_BYTES: u64 = 256 * 1024 * 1024;
/// Small files read by one job at most.
const GROUP_FILES: usize = 2_000;
/// Jobs of one step in the queue at once: another org's step waits behind few.
const WINDOW: usize = 8;

/// Where a query runs.
#[allow(async_fn_in_trait)]
pub trait SqlRunner {
    /// `staged`: working tables by SQL name, each its files; `tables`: SQL name
    /// → table of the org. Empty when the query gave no row.
    async fn run(
        &self,
        sql: &str,
        staged: Vec<(String, Vec<Arc<Batches>>)>,
        tables: &BTreeMap<String, String>,
    ) -> Result<Vec<Arc<Batches>>, Failure>;

    /// A `call`: Starlark `code` over the rows of `input` (none: an empty
    /// list), with the pack settings it may read.
    async fn call(
        &self,
        code: &str,
        settings: &Map<String, Value>,
        input: Vec<Arc<Batches>>,
    ) -> Result<Vec<Arc<Batches>>, Failure>;

    /// The typed rows of every file of the rows that matches `entry`.
    async fn read(&self, r: &Read, input: Vec<Row>) -> Result<Vec<Arc<Batches>>, Failure>;

    /// One row per entry kept of each archive, `max` unpacked bytes at most in
    /// each.
    async fn unpack(&self, u: &Unpack, input: Vec<Row>, max: u64) -> Result<Vec<Row>, Failure>;
}

fn storage(e: impl std::fmt::Display) -> Failure {
    tracing::warn!(error = %e, "pipeline step staging failed");
    fail("storage", json!({ "what": "step" }))
}

/// The rows a `read` step takes: those with a file, of the entries asked.
pub fn files_of(r: &Read, input: Vec<Row>) -> Vec<(Row, Arc<Blob>)> {
    input
        .into_iter()
        .filter_map(|mut row| {
            let file = row.file.take()?;
            let kept = r
                .entry
                .as_ref()
                .is_none_or(|glob| row.text("entry").is_some_and(|e| glob_match(glob, &e)));
            kept.then_some((row, file))
        })
        .collect()
}

/// The name an archive goes by: the last segment of its address.
pub fn archive_name(row: &Row) -> String {
    row.text("url")
        .and_then(|s| s.rsplit('/').next().map(str::to_string))
        .unwrap_or_default()
}

/// The row of an entry: its archive's, with the entry's name and file.
pub fn entry_row(archive: &Row, name: String, file: Blob) -> Row {
    let mut cols = archive.cols.clone();
    cols.insert("entry".into(), Value::String(name));
    Row {
        cols,
        file: Some(Arc::new(file)),
    }
}

/// What one job reads: a slice of a large file, or whole files together.
#[derive(Debug, Clone, PartialEq)]
enum Unit {
    Slice(usize, Part),
    Files(Vec<(usize, Part)>),
}

/// Groups the small files that follow each other; `parts`: those of each file.
fn units(parts: Vec<(u64, Vec<Part>)>) -> Vec<Unit> {
    let mut out: Vec<Unit> = Vec::new();
    let mut held = 0;
    for (i, (bytes, mut parts)) in parts.into_iter().enumerate() {
        if parts.len() > 1 {
            out.extend(parts.into_iter().map(|p| Unit::Slice(i, p)));
            continue;
        }
        let Some(part) = parts.pop() else { continue };
        match out.last_mut() {
            Some(Unit::Files(files))
                if files.len() < GROUP_FILES && held + bytes <= SLICE_BYTES =>
            {
                files.push((i, part));
                held += bytes;
            }
            _ => {
                out.push(Unit::Files(vec![(i, part)]));
                held = bytes;
            }
        }
    }
    out
}

/// How a step ended in the queue.
struct Ended {
    rows: u64,
    bytes: u64,
    result: Value,
}

/// The pipeline worker, through its queue.
pub struct WorkerSql<'a> {
    pub db: &'a DatabaseConnection,
    pub store: &'a S3Store,
    pub org: i64,
    /// Bytes of a slice ([`SLICE_BYTES`], fewer in a test).
    pub slice_bytes: u64,
}

impl<'a> WorkerSql<'a> {
    pub fn new(db: &'a DatabaseConnection, store: &'a S3Store, org: i64) -> Self {
        WorkerSql {
            db,
            store,
            org,
            slice_bytes: SLICE_BYTES,
        }
    }
}

impl SqlRunner for WorkerSql<'_> {
    async fn call(
        &self,
        code: &str,
        settings: &Map<String, Value>,
        input: Vec<Arc<Batches>>,
    ) -> Result<Vec<Arc<Batches>>, Failure> {
        let staged = match input.is_empty() {
            true => Vec::new(),
            false => vec![("input".to_string(), input)],
        };
        self.query("call", code, settings, staged, &BTreeMap::new())
            .await
    }

    async fn run(
        &self,
        sql: &str,
        staged: Vec<(String, Vec<Arc<Batches>>)>,
        tables: &BTreeMap<String, String>,
    ) -> Result<Vec<Arc<Batches>>, Failure> {
        self.query("sql", sql, &Map::new(), staged, tables).await
    }

    async fn read(&self, r: &Read, input: Vec<Row>) -> Result<Vec<Arc<Batches>>, Failure> {
        let files = files_of(r, input);
        // A Parquet file is cut by its footer, read here.
        let (step, all, size) = (r.clone(), files.clone(), self.slice_bytes);
        let parts = blocking(move || {
            all.iter()
                .map(|(_, f)| {
                    reader::parts(&step, f.as_ref(), size)
                        .map(|p| (f.len(), p))
                        .map_err(Failure::from)
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .await?;
        let units = units(parts);
        let mut jobs = futures_util::stream::iter(units.iter().cloned())
            .map(|u| {
                let files = &files;
                async move {
                    let out = self.read_unit(r, files, &u).await;
                    (u, out)
                }
            })
            .buffered(WINDOW);
        let mut out = Vec::new();
        // The file being read in slices, where its next record starts, and the
        // records before it.
        let (mut of, mut at, mut records) = (usize::MAX, 0, 0);
        while let Some((unit, read)) = jobs.next().await {
            let Unit::Slice(i, part) = unit else {
                out.extend(read?.0);
                continue;
            };
            let Some(slice) = part.slice else {
                return Err(storage("slice without bounds"));
            };
            if of != i {
                (of, at, records) = (i, 0, 0);
            }
            // A record that started before this slice covers it whole.
            if at >= slice.end {
                continue;
            }
            let right =
                matches!(&read, Ok((_, done)) if done.first().is_some_and(|d| d.first == at));
            let read = match read {
                read if right || (slice.exact && slice.start == at) => read,
                // It started inside quotes: read again from where it must.
                _ => {
                    let slice = Slice {
                        start: at,
                        exact: true,
                        ..slice
                    };
                    let part = Part {
                        needs: reader::needs(slice, files[i].1.len()),
                        slice: Some(slice),
                    };
                    self.read_unit(r, &files, &Unit::Slice(i, part)).await
                }
            };
            let (batches, done) = read.map_err(|mut f| {
                // The line in the slice, counted from the start of the file.
                if let Some(line) = f.args.get("line").and_then(Value::as_u64) {
                    f.args["line"] = json!(line + records);
                }
                f
            })?;
            let done = done.first().copied().ok_or_else(|| storage("no result"))?;
            at = done.end;
            records += done.records;
            out.extend(batches);
        }
        Ok(out)
    }

    async fn unpack(&self, u: &Unpack, input: Vec<Row>, max: u64) -> Result<Vec<Row>, Failure> {
        let found: Vec<Vec<Row>> = futures_util::stream::iter(input)
            .map(|row| self.unpack_one(u, row, max))
            .buffered(WINDOW)
            .try_collect()
            .await?;
        Ok(found.into_iter().flatten().collect())
    }
}

impl WorkerSql<'_> {
    fn prefix(&self, id: Uuid) -> String {
        // The org's prefix first (R18), as its staging.
        format!("org_{}/pipeline-steps/{id}/", self.org)
    }

    async fn stage(&self, key: String, file: &Batches) -> Result<Stored, Failure> {
        let kept = Stored::new(self.store, key);
        let upload = self.store.writer(&kept.key).await.map_err(storage)?;
        let properties = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::default()))
            .build();
        let mut writer =
            AsyncArrowWriter::try_new(S3Sink::new(upload), file.schema.clone(), Some(properties))
                .map_err(storage)?;
        // In memory: reading it blocks nothing.
        for b in file.read()? {
            writer.write(&b?).await.map_err(storage)?;
        }
        writer.close().await.map_err(storage)?;
        Ok(kept)
    }

    async fn wait(&self, id: Uuid) -> Result<Ended, Failure> {
        let started = Instant::now();
        loop {
            let row = self
                .db
                .query_one_raw(Statement::from_sql_and_values(
                    sea_orm::DatabaseBackend::Postgres,
                    "SELECT state, code, args, rows, bytes, result FROM pipeline_step_jobs \
                     WHERE id = $1",
                    vec![id.into()],
                ))
                .await
                .map_err(storage)?
                .ok_or_else(|| storage("step gone"))?;
            let state: String = row.try_get("", "state").map_err(storage)?;
            if state == "done" {
                let n = |k: &str| row.try_get::<Option<i64>>("", k).map_err(storage);
                return Ok(Ended {
                    rows: n("rows")?.unwrap_or(0).max(0) as u64,
                    bytes: n("bytes")?.unwrap_or(0).max(0) as u64,
                    result: row
                        .try_get::<Option<Value>>("", "result")
                        .map_err(storage)?
                        .unwrap_or_default(),
                });
            }
            if state == "failed" {
                let code: Option<String> = row.try_get("", "code").map_err(storage)?;
                let args: Option<Value> = row.try_get("", "args").map_err(storage)?;
                let of_reader = code
                    .as_deref()
                    .and_then(|c| reader::failure(c, args.clone().unwrap_or_default()));
                return Err(match of_reader {
                    Some(f) => f.into(),
                    None => fail("sql_failed", json!({ "code": code, "args": args })),
                });
            }
            if started.elapsed().as_secs() > WAIT_SECS && !self.moving().await? {
                return Err(fail("sql_timeout", Value::Null));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Whether a worker took or ended a step lately: ours only waits its turn.
    async fn moving(&self) -> Result<bool, Failure> {
        self.db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT 1 AS x FROM pipeline_step_jobs \
                     WHERE greatest(started_at, finished_at) > now() - interval '{WAIT}' LIMIT 1"
                ),
            ))
            .await
            .map(|r| r.is_some())
            .map_err(storage)
    }

    /// Queues a job and waits for it.
    #[allow(clippy::too_many_arguments)]
    async fn job(
        &self,
        id: Uuid,
        kind: &str,
        text: &str,
        settings: Value,
        staged: Value,
        tables: Value,
        output: &str,
    ) -> Result<Ended, Failure> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "INSERT INTO pipeline_step_jobs (id, org_id, sql, staged, tables, output_key, \
                   kind, settings) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                vec![
                    id.into(),
                    self.org.into(),
                    text.into(),
                    staged.into(),
                    tables.into(),
                    output.into(),
                    kind.into(),
                    settings.into(),
                ],
            ))
            .await
            .map_err(storage)?;
        self.wait(id).await
    }

    /// The file a job wrote, as a table; none when it wrote nothing.
    async fn written(&self, out: Stored, ended: &Ended) -> Result<Vec<Arc<Batches>>, Failure> {
        if ended.bytes == 0 {
            return Ok(Vec::new());
        }
        let schema = pq::schema(self.store, &out.key, ended.bytes)
            .await
            .map_err(storage)?;
        Ok(vec![Batches::stored(out, schema, ended.rows, ended.bytes)])
    }

    /// Stages the working tables in memory, queues the step, gives its result.
    async fn query(
        &self,
        kind: &str,
        text: &str,
        settings: &Map<String, Value>,
        staged: Vec<(String, Vec<Arc<Batches>>)>,
        tables: &BTreeMap<String, String>,
    ) -> Result<Vec<Arc<Batches>>, Failure> {
        let id = Uuid::new_v4();
        let prefix = self.prefix(id);
        let (mut held, mut keys) = (Vec::new(), Map::new());
        for (alias, files) in &staged {
            let mut of = Vec::new();
            for (n, f) in files.iter().enumerate() {
                match f.key() {
                    Some(k) => of.push(k.to_string()),
                    None => {
                        let s = self
                            .stage(format!("{prefix}{alias}-{n}.parquet"), f)
                            .await?;
                        of.push(s.key.clone());
                        held.push(s);
                    }
                }
            }
            keys.insert(alias.clone(), json!(of));
        }
        let out = Stored::new(self.store, format!("{prefix}out.parquet"));
        let ended = self
            .job(
                id,
                kind,
                text,
                Value::Object(settings.clone()),
                Value::Object(keys),
                json!(tables),
                &out.key,
            )
            .await?;
        self.written(out, &ended).await
    }

    /// Has the worker write the files of a Table under `prefix`, one for each of
    /// `files`, with the columns and the erasures `settings` gives.
    pub async fn table_files(
        &self,
        files: Vec<Arc<Batches>>,
        prefix: &str,
        settings: &Value,
    ) -> Result<Vec<pnex_iceberg::File>, Failure> {
        futures_util::stream::iter(files.into_iter().enumerate())
            .map(|(n, f)| async move {
                let id = Uuid::new_v4();
                let mut held = None;
                let from = match f.key() {
                    Some(k) => k.to_string(),
                    None => {
                        let key = format!("{}in.parquet", self.prefix(id));
                        held.insert(self.stage(key, &f).await?).key.clone()
                    }
                };
                let mut settings = settings.clone();
                settings["files"] = json!([from]);
                let key = format!("{prefix}part-{n}.parquet");
                let none = json!({});
                let ended = self
                    .job(id, "write", "", settings, none.clone(), none, &key)
                    .await?;
                Ok(pnex_iceberg::File {
                    key,
                    bytes: ended.bytes,
                    rows: ended.rows,
                })
            })
            .buffered(WINDOW)
            .try_collect()
            .await
    }

    /// Writes what the files of a job hold in memory, where they say it is.
    async fn inline(&self, key: String, bytes: Vec<u8>) -> Result<Option<Stored>, Failure> {
        if bytes.is_empty() {
            return Ok(None);
        }
        let kept = Stored::new(self.store, key);
        self.store
            .put_bytes(&kept.key, bytes.into())
            .await
            .map_err(storage)?;
        Ok(Some(kept))
    }

    async fn read_unit(
        &self,
        r: &Read,
        files: &[(Row, Arc<Blob>)],
        unit: &Unit,
    ) -> Result<(Vec<Arc<Batches>>, Vec<Done>), Failure> {
        let id = Uuid::new_v4();
        let prefix = self.prefix(id);
        let key = format!("{prefix}in");
        let one;
        let parts = match unit {
            Unit::Slice(i, part) => {
                one = [(*i, part.clone())];
                one.as_slice()
            }
            Unit::Files(parts) => parts,
        };
        let (mut asked, mut inline) = (Vec::new(), Vec::new());
        for (i, part) in parts {
            let (row, file) = &files[*i];
            asked.push(File {
                cols: row.cols.clone(),
                bytes: file.len(),
                segments: file.segments(&part.needs, &key, &mut inline).await?,
                slice: part.slice,
            });
        }
        let _held = self.inline(key, inline).await?;
        let job = serde_json::to_value(ReadJob {
            read: r.clone(),
            files: asked,
        })
        .map_err(storage)?;
        let out = Stored::new(self.store, format!("{prefix}out.parquet"));
        let ended = self
            .job(id, "read", "", job, json!({}), json!({}), &out.key)
            .await?;
        let done = serde_json::from_value(ended.result["done"].clone()).map_err(storage)?;
        Ok((self.written(out, &ended).await?, done))
    }

    async fn unpack_one(&self, u: &Unpack, row: Row, max: u64) -> Result<Vec<Row>, Failure> {
        let Some(file) = &row.file else {
            return Ok(Vec::new());
        };
        let id = Uuid::new_v4();
        let prefix = self.prefix(id);
        let key = format!("{prefix}in");
        let mut inline = Vec::new();
        let whole = std::iter::once(0..file.len()).collect::<Vec<_>>();
        let segments = file.segments(&whole, &key, &mut inline).await?;
        let _held = self.inline(key, inline).await?;
        let job = serde_json::to_value(UnpackJob {
            unpack: u.clone(),
            name: archive_name(&row),
            file: File {
                cols: Map::new(),
                bytes: file.len(),
                segments,
                slice: None,
            },
            max,
        })
        .map_err(storage)?;
        let out = Arc::new(Stored::new(self.store, format!("{prefix}out")));
        let ended = self
            .job(id, "unpack", "", job, json!({}), json!({}), &out.key)
            .await?;
        let entries: Vec<Entry> =
            serde_json::from_value(ended.result["entries"].clone()).map_err(storage)?;
        Ok(entries
            .into_iter()
            .map(|e| {
                let file = Blob::Entry {
                    object: out.clone(),
                    at: e.at,
                    len: e.bytes,
                };
                entry_row(&row, e.name, file)
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_files_share_a_job_and_a_slice_has_its_own() {
        let whole = || Part {
            slice: None,
            needs: vec![],
        };
        let half = SLICE_BYTES / 2;
        let got = units(vec![
            (1, vec![whole()]),
            (half, vec![whole()]),
            (half, vec![whole()]),
            (9, vec![whole(), whole()]),
            (1, vec![whole()]),
        ]);
        let shape: Vec<Vec<usize>> = got
            .iter()
            .map(|u| match u {
                Unit::Slice(i, _) => vec![*i],
                Unit::Files(f) => f.iter().map(|(i, _)| *i).collect(),
            })
            .collect();
        assert_eq!(shape, [vec![0, 1], vec![2], vec![3], vec![3], vec![4]]);
    }
}
