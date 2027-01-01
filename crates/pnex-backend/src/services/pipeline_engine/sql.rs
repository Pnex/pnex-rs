//! The steps the pipeline worker runs (pipelines.md D936, D943, large-volume.md §3.18): `sql`,
//! `call`, `read`, `extract` and `unpack`. The server queues them and waits; it decodes no
//! file, and user SQL never runs in it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{StreamExt, TryStreamExt};
use parquet::arrow::AsyncArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use pnex_core::pipeline::doc::{Extract, Read, Unpack};
use pnex_core::pipeline::glob_match;
use pnex_pipeline_read::{self as reader, Done, Entry, File, Part, Slice, UnpackJob};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::blob::{Batches, Blob, Stored};
use super::raw::{Budget, LOST};
use super::{blocking, fail, Failure, Row};
use crate::services::artifact_store::S3Store;
use crate::services::datasets::parquet::{self as pq, S3Sink};

/// A step fails when no step of any run moved for this long: no worker is left.
const WAIT: &str = "15 minutes";
const WAIT_SECS: u64 = 15 * 60;
const POLL: Duration = Duration::from_millis(500);
/// Bytes of a slice: what a worker decodes again when it is lost.
const SLICE_BYTES: u64 = 256 * 1024 * 1024;
/// Small files read or unpacked by one job at most.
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

    /// A `call`: the code of `function` over the rows of `input` (none: an empty
    /// list), with the pack settings it may read.
    async fn call(
        &self,
        function: &super::Callable,
        settings: &Map<String, Value>,
        input: Vec<Arc<Batches>>,
    ) -> Result<Vec<Arc<Batches>>, Failure>;

    /// The typed rows of every file of the rows that matches `entry`.
    async fn read(&self, r: &Read, input: Vec<Row>) -> Result<Vec<Arc<Batches>>, Failure>;

    /// The rows drawn from the files of the rows.
    async fn extract(&self, e: &Extract, input: Vec<Row>) -> Result<Vec<Row>, Failure>;

    /// One row per entry kept of each archive.
    async fn unpack(&self, u: &Unpack, input: Vec<Row>) -> Result<Vec<Row>, Failure>;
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

/// The rows `extract` jobs gave, a JSON text each, as the step gives them.
fn extracted(e: &Extract, files: &[Arc<Batches>]) -> Result<Vec<Row>, Failure> {
    use arrow_array::cast::AsArray;
    let mut rows = Vec::new();
    for f in files {
        for b in f.read()? {
            let b = b?;
            let texts = b
                .columns()
                .first()
                .and_then(|c| c.as_string_opt::<i32>())
                .ok_or_else(|| storage("no row column"))?;
            for text in texts.iter().flatten() {
                rows.push(serde_json::from_str(text).map_err(storage)?);
            }
        }
    }
    Ok(rows_of(reader::latest(e, rows)))
}

/// Rows without a file.
pub fn rows_of(rows: Vec<reader::Cols>) -> Vec<Row> {
    rows.into_iter()
        .map(|cols| Row { cols, file: None })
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

/// A file a job wrote.
#[derive(serde::Deserialize)]
struct Out {
    rows: u64,
    bytes: u64,
}

fn files_written(ended: &Ended) -> Result<Vec<Out>, Failure> {
    Ok(match ended.result.get("files") {
        Some(f) => serde_json::from_value(f.clone()).map_err(storage)?,
        None if ended.bytes == 0 => Vec::new(),
        None => vec![Out {
            rows: ended.rows,
            bytes: ended.bytes,
        }],
    })
}

/// How a step ended in the queue.
struct Ended {
    /// The attempt that ended it: it says where it wrote.
    attempt: i32,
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
    /// Bytes of a file a job writes ([`reader::OUTPUT_BYTES`], fewer in a test).
    pub output_bytes: u64,
    /// What the run may unpack, and write in one step.
    pub budget: Arc<Budget>,
    /// The run of these steps: what a lost one did is not done again (D1303).
    pub run: Option<Uuid>,
}

impl<'a> WorkerSql<'a> {
    pub fn new(
        db: &'a DatabaseConnection,
        store: &'a S3Store,
        org: i64,
        budget: &Arc<Budget>,
    ) -> Self {
        WorkerSql {
            db,
            store,
            org,
            slice_bytes: SLICE_BYTES,
            output_bytes: reader::OUTPUT_BYTES,
            budget: budget.clone(),
            run: None,
        }
    }
}

impl SqlRunner for WorkerSql<'_> {
    async fn call(
        &self,
        (language, code): &super::Callable,
        settings: &Map<String, Value>,
        input: Vec<Arc<Batches>>,
    ) -> Result<Vec<Arc<Batches>>, Failure> {
        let staged = match input.is_empty() {
            true => Vec::new(),
            false => vec![("input".to_string(), input)],
        };
        let kind = match language {
            pnex_core::FunctionLanguage::Luau => "call_luau",
            _ => "call",
        };
        self.query(kind, code, settings, staged, &BTreeMap::new())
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
        self.budget.slices(units.len() as u64, 0);
        let mut jobs = futures_util::stream::iter(units.iter().cloned())
            .map(|u| {
                let files = &files;
                async move {
                    let out = self.read_unit("read", r, files, &u).await;
                    self.budget.slices(0, 1);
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
                    self.read_unit("read", r, &files, &Unit::Slice(i, part))
                        .await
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

    async fn extract(&self, e: &Extract, input: Vec<Row>) -> Result<Vec<Row>, Failure> {
        let files: Vec<(Row, Arc<Blob>)> = input
            .into_iter()
            .filter_map(|mut row| row.file.take().map(|f| (row, f)))
            .collect();
        let whole = |f: &Blob| Part {
            slice: None,
            needs: std::iter::once(0..f.len()).collect(),
        };
        let units = units(
            files
                .iter()
                .map(|(_, f)| (f.len(), vec![whole(f)]))
                .collect(),
        );
        let got: Vec<_> = futures_util::stream::iter(units)
            .map(|u| {
                let files = &files;
                async move { self.read_unit("extract", e, files, &u).await }
            })
            .buffered(WINDOW)
            .try_collect()
            .await?;
        let e = e.clone();
        blocking(move || {
            let files: Vec<_> = got.into_iter().flat_map(|(f, _)| f).collect();
            extracted(&e, &files)
        })
        .await
    }

    async fn unpack(&self, u: &Unpack, input: Vec<Row>) -> Result<Vec<Row>, Failure> {
        let mut groups: Vec<Vec<(Row, Arc<Blob>)>> = Vec::new();
        let mut held = 0;
        for mut row in input {
            let Some(file) = row.file.take() else {
                continue;
            };
            match groups.last_mut() {
                Some(g) if g.len() < GROUP_FILES && held + file.len() <= SLICE_BYTES => {
                    held += file.len();
                    g.push((row, file));
                }
                _ => {
                    held = file.len();
                    groups.push(vec![(row, file)]);
                }
            }
        }
        let found: Vec<Vec<Row>> = futures_util::stream::iter(groups)
            .map(|archives| self.unpack_unit(u, archives))
            .buffered(WINDOW)
            .try_collect()
            .await?;
        Ok(found.into_iter().flatten().collect())
    }
}

/// `len` bytes at `at` of what `objects` hold one after the other, `part`
/// bytes each.
fn entry_of(objects: &[Arc<Stored>], part: u64, at: u64, len: u64) -> Option<Blob> {
    let end = at.checked_add(len)?;
    let mut pieces = Vec::new();
    for n in at / part..end.div_ceil(part) {
        let (from, to) = (at.max(n * part), end.min((n + 1) * part));
        if from < to {
            pieces.push(Blob::Entry {
                object: objects.get(n as usize)?.clone(),
                at: from - n * part,
                len: to - from,
            });
        }
    }
    Some(match pieces.len() {
        1 => pieces.remove(0),
        _ => Blob::Joined(pieces),
    })
}

impl WorkerSql<'_> {
    /// What Arroyo runs for the query of a continuous pipeline (D1609).
    pub async fn stream_check(&self, settings: Value) -> Result<Value, Failure> {
        let none = json!({});
        let id = Uuid::new_v4();
        let ended = self
            .job(
                id,
                "stream_check",
                "",
                settings,
                none.clone(),
                none,
                "",
                None,
            )
            .await?;
        Ok(ended.result)
    }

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
                    "SELECT state, code, args, rows, bytes, result, attempts FROM pipeline_step_jobs \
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
                    attempt: row.try_get("", "attempts").map_err(storage)?,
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
                     WHERE greatest(heartbeat_at, finished_at) > now() - interval '{WAIT}' LIMIT 1"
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
        reuse: Option<&str>,
    ) -> Result<Ended, Failure> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "INSERT INTO pipeline_step_jobs (id, org_id, sql, staged, tables, output_key, \
                   kind, settings, run_id, reuse) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                vec![
                    id.into(),
                    self.org.into(),
                    text.into(),
                    staged.into(),
                    tables.into(),
                    output.into(),
                    kind.into(),
                    settings.into(),
                    self.run.into(),
                    reuse.into(),
                ],
            ))
            .await
            .map_err(storage)?;
        self.wait(id).await
    }

    /// Names a job by what it does to which bytes.
    fn reuse(&self, kind: &str, what: &Value) -> String {
        let of = json!([kind, what, self.output_bytes]).to_string();
        hex::encode(Sha256::digest(of.as_bytes()))
    }

    /// The same job of a run lost with its server, done or still with a worker,
    /// and where it writes: it becomes this run's.
    async fn adopt(&self, reuse: &str) -> Result<Option<(String, Ended)>, Failure> {
        let Some(run) = self.run else {
            return Ok(None);
        };
        let Some(row) = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "UPDATE pipeline_step_jobs SET run_id = $3 WHERE id = ( \
                       SELECT j.id FROM pipeline_step_jobs j JOIN pipeline_runs r ON r.id = j.run_id \
                       WHERE j.org_id = $1 AND j.reuse = $2 AND j.state <> 'failed' AND {LOST} \
                       ORDER BY j.created_at DESC LIMIT 1 FOR UPDATE OF j SKIP LOCKED) \
                     RETURNING id, output_key"
                ),
                vec![self.org.into(), reuse.into(), run.into()],
            ))
            .await
            .map_err(storage)?
        else {
            return Ok(None);
        };
        let key: String = row.try_get("", "output_key").map_err(storage)?;
        // It failed after all: done again as any other.
        let Ok(ended) = self.wait(row.try_get("", "id").map_err(storage)?).await else {
            return Ok(None);
        };
        // The lost run may have deleted what it had already used.
        for (n, bytes) in self.sizes(&ended)?.into_iter().enumerate() {
            let at = reader::output(&key, ended.attempt, n);
            if self.store.size(&at).await.map_err(storage)? != Some(bytes) {
                return Ok(None);
            }
        }
        tracing::info!(step = %key, "pipeline step taken from a lost run");
        Ok(Some((key, ended)))
    }

    /// The bytes of each object a job wrote.
    fn sizes(&self, ended: &Ended) -> Result<Vec<u64>, Failure> {
        if ended.result.get("entries").is_none() {
            return Ok(files_written(ended)?.iter().map(|f| f.bytes).collect());
        }
        let n = ended.bytes.div_ceil(self.output_bytes).max(1);
        Ok((0..n)
            .map(|n| (ended.bytes - n * self.output_bytes).min(self.output_bytes))
            .collect())
    }

    /// The files a job wrote, as a table; none when it wrote nothing.
    async fn written(&self, key: &str, ended: &Ended) -> Result<Vec<Arc<Batches>>, Failure> {
        // Taken charge of at once: one that does not read leaves none behind.
        let held: Vec<(Stored, Out)> = files_written(ended)?
            .into_iter()
            .enumerate()
            .map(|(n, f)| {
                let key = reader::output(key, ended.attempt, n);
                (Stored::new(self.store, key), f)
            })
            .collect();
        let mut out = Vec::new();
        for (object, f) in held {
            let schema = pq::schema(self.store, &object.key, f.bytes)
                .await
                .map_err(storage)?;
            out.push(Batches::stored(object, schema, f.rows, f.bytes));
        }
        Ok(out)
    }

    /// The version each table is at: another one is another question.
    async fn versions(&self, tables: &BTreeMap<String, String>) -> Result<Vec<String>, Failure> {
        let names: Vec<String> = tables.values().cloned().collect();
        self.db
            .query_all_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT coalesce(metadata, '') AS m FROM datasets \
                 WHERE org_id = $1 AND name = ANY($2) ORDER BY name",
                vec![self.org.into(), names.into()],
            ))
            .await
            .map_err(storage)?
            .into_iter()
            .map(|r| r.try_get("", "m").map_err(storage))
            .collect()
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
        // Rows in memory are staged under a new key each time.
        let stored: Option<Vec<(&String, Vec<&str>)>> = staged
            .iter()
            .map(|(a, f)| Some((a, f.iter().map(|f| f.key()).collect::<Option<_>>()?)))
            .collect();
        let reuse = match stored {
            Some(stored) => {
                let versions = self.versions(tables).await?;
                Some(self.reuse(kind, &json!([text, settings, stored, tables, versions])))
            }
            None => None,
        };
        if let Some(reuse) = &reuse {
            if let Some((out, ended)) = self.adopt(reuse).await? {
                return self.written(&out, &ended).await;
            }
        }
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
        let out = format!("{prefix}out.parquet");
        let mut settings = Value::Object(settings.clone());
        if kind == "sql" {
            settings["file_bytes"] = json!(self.output_bytes);
            settings["max_bytes"] = json!(self.budget.max());
        }
        let ended = self
            .job(
                id,
                kind,
                text,
                settings,
                Value::Object(keys),
                json!(tables),
                &out,
                reuse.as_deref(),
            )
            .await?;
        self.written(&out, &ended).await
    }

    /// Has the worker write the files of a Table under `prefix`, one job for each
    /// of `files`, with the columns and the erasures `settings` gives.
    pub async fn table_files(
        &self,
        files: Vec<Arc<Batches>>,
        prefix: &str,
        settings: &Value,
    ) -> Result<Vec<pnex_iceberg::File>, Failure> {
        let written: Vec<Vec<_>> = futures_util::stream::iter(files.into_iter().enumerate())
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
                settings["file_bytes"] = json!(self.output_bytes);
                settings["max_bytes"] = json!(self.budget.max());
                let key = format!("{prefix}part-{n}.parquet");
                let none = json!({});
                let ended = self
                    .job(id, "write", "", settings, none.clone(), none, &key, None)
                    .await?;
                let files = files_written(&ended)?.into_iter().enumerate();
                Ok::<Vec<_>, Failure>(
                    files
                        .map(|(n, f)| pnex_iceberg::File {
                            key: reader::output(&key, ended.attempt, n),
                            bytes: f.bytes,
                            rows: f.rows,
                        })
                        .collect(),
                )
            })
            .buffered(WINDOW)
            .try_collect()
            .await?;
        Ok(written.into_iter().flatten().collect())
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

    /// One `read` or `extract` job: `step` is the step it plays.
    async fn read_unit(
        &self,
        kind: &str,
        step: &impl serde::Serialize,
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
        let named: Vec<_> = parts
            .iter()
            .map(|(i, p)| (files[*i].0.cols.clone(), files[*i].1.clone(), p.slice))
            .collect();
        let of = blocking(move || {
            named
                .iter()
                .map(|(cols, file, slice)| Ok(json!([cols, file.identity()?, slice])))
                .collect::<Result<Vec<_>, Failure>>()
        })
        .await?;
        let reuse = self.reuse(kind, &json!([step, of]));
        if let Some((out, ended)) = self.adopt(&reuse).await? {
            return self.read_by(&out, &ended).await;
        }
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
        // A `ReadJob` or an `ExtractJob`: its step goes under its kind.
        let job = json!({
            kind: step,
            "files": asked,
            "file_bytes": self.output_bytes,
            "max_bytes": self.budget.max(),
        });
        let out = format!("{prefix}out.parquet");
        let ended = self
            .job(id, kind, "", job, json!({}), json!({}), &out, Some(&reuse))
            .await?;
        self.read_by(&out, &ended).await
    }

    /// What a `read` or an `extract` job gave.
    async fn read_by(
        &self,
        out: &str,
        ended: &Ended,
    ) -> Result<(Vec<Arc<Batches>>, Vec<Done>), Failure> {
        let done = serde_json::from_value(ended.result["done"].clone()).map_err(storage)?;
        Ok((self.written(out, ended).await?, done))
    }

    async fn unpack_job(
        &self,
        u: &Unpack,
        archives: &[(Row, Arc<Blob>)],
        reuse: &str,
    ) -> Result<(String, Ended), Failure> {
        // shortcut: archives unpacked together each see the whole rest, reserve a share each if a run packs many large ones.
        let max = self.budget.left();
        let id = Uuid::new_v4();
        let prefix = self.prefix(id);
        let key = format!("{prefix}in");
        let (mut asked, mut inline) = (Vec::new(), Vec::new());
        for (row, file) in archives {
            let whole = std::iter::once(0..file.len()).collect::<Vec<_>>();
            let file = File {
                cols: Map::new(),
                bytes: file.len(),
                segments: file.segments(&whole, &key, &mut inline).await?,
                slice: None,
            };
            asked.push((archive_name(row), file));
        }
        let _held = self.inline(key, inline).await?;
        let job = serde_json::to_value(UnpackJob {
            unpack: u.clone(),
            archives: asked,
            max,
            part: self.output_bytes,
        })
        .map_err(storage)?;
        let out = format!("{prefix}out");
        let ended = self
            .job(
                id,
                "unpack",
                "",
                job,
                json!({}),
                json!({}),
                &out,
                Some(reuse),
            )
            .await?;
        Ok((out, ended))
    }

    async fn unpack_unit(
        &self,
        u: &Unpack,
        archives: Vec<(Row, Arc<Blob>)>,
    ) -> Result<Vec<Row>, Failure> {
        let named: Vec<_> = archives
            .iter()
            .map(|(row, file)| (archive_name(row), file.clone()))
            .collect();
        let of = blocking(move || {
            named
                .iter()
                .map(|(name, file)| Ok(json!([name, file.identity()?])))
                .collect::<Result<Vec<_>, Failure>>()
        })
        .await?;
        let reuse = self.reuse("unpack", &json!([u, of]));
        let (out, ended) = match self.adopt(&reuse).await? {
            Some(done) => done,
            None => self.unpack_job(u, &archives, &reuse).await?,
        };
        let entries: Vec<Vec<Entry>> =
            serde_json::from_value(ended.result["entries"].clone()).map_err(storage)?;
        // Before its size is believed.
        self.budget.take(ended.bytes)?;
        // One object is written even for an empty archive.
        let objects: Vec<Arc<Stored>> = (0..self.sizes(&ended)?.len())
            .map(|n| {
                let key = reader::output(&out, ended.attempt, n);
                Arc::new(Stored::new(self.store, key))
            })
            .collect();
        let mut rows = Vec::new();
        for ((row, _), entries) in archives.iter().zip(entries) {
            for e in entries {
                let file = entry_of(&objects, self.output_bytes, e.at, e.bytes)
                    .ok_or_else(|| storage("an entry outside its archive"))?;
                rows.push(entry_row(row, e.name, file));
            }
        }
        Ok(rows)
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
