//! The `sql` step of a pipeline (pipelines.md D936, D943). The server
//! stages the working tables a query reads and queues it; this runs it with
//! the transforms' session, allow list and limits, and writes the result
//! back as one Parquet file. User SQL stays out of the server.

use std::time::Duration;

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::datasource::MemTable;
use datafusion::parquet::arrow::async_writer::AsyncArrowWriter;
use datafusion::parquet::basic::{Compression, ZstdLevel};
use datafusion::parquet::file::properties::WriterProperties;
use datafusion::prelude::{ParquetReadOptions, SessionContext};
use futures::StreamExt;
use object_store::aws::AmazonS3;
use object_store::buffered::BufWriter;
use object_store::path::Path as StorePath;
use object_store::ObjectStoreExt;
use pnex_core::err_codes;
use pnex_core::functions::FunctionLanguage;
use pnex_pipeline_read as reader;
use pnex_pipeline_read::erased::{without, Targets};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use super::{cut, engine, Failure, Sink, Worker};

/// A row group past this size goes to the store: memory stays bounded.
const ROW_GROUP_BYTES: usize = 64 * 1024 * 1024;
/// How long a step that only moves bytes may run: its size is bounded already,
/// by the budget of the run.
const MOVE_TIMEOUT: Duration = Duration::from_secs(24 * 3600);
/// A running step says it is alive this often.
const BEAT: Duration = Duration::from_secs(20);
/// Silent for this long, its worker is gone: another takes the step.
const LOST_AFTER: &str = "2 minutes";
/// Workers a step may lose before it fails: one that kills them all stops.
const ATTEMPTS_MAX: i32 = 3;
/// Any value: identifies the claim of steps among advisory locks.
const COMPACT_LOCK: i64 = 0x7063_6d70;
/// What a step wrote: no byte, no file.
pub(crate) struct Written {
    pub rows: u64,
    pub bytes: u64,
    pub sha256: Option<String>,
    /// What else the server reads of it: where a slice ended, the entries of
    /// an archive.
    pub result: Option<Value>,
}

impl Written {
    pub fn of(rows: u64, sink: Sink) -> Self {
        Written {
            rows,
            bytes: sink.bytes,
            sha256: Some(hex::encode(sink.hash.finalize())),
            result: None,
        }
    }
}

/// A step the server queued.
pub(crate) struct Queued {
    pub id: Uuid,
    pub org_id: i64,
    pub sql: String,
    pub staged: Map<String, Value>,
    pub tables: Map<String, Value>,
    pub output_key: String,
    pub attempts: i32,
    /// `sql`, or `call` / `call_luau` (the text is the code reading the staged `input`).
    pub kind: String,
    pub settings: Map<String, Value>,
}

impl Queued {
    /// Where this attempt writes.
    pub fn output(&self, n: usize) -> StorePath {
        StorePath::from(reader::output(&self.output_key, self.attempts, n))
    }
}

/// One of the files a step wrote.
#[derive(Serialize)]
struct OutFile {
    rows: u64,
    bytes: u64,
}

/// The typed rows of a step as Parquet files of [`reader::OUTPUT_BYTES`] at
/// most, the first one opened with the first batch.
pub(crate) struct Files<'a> {
    q: &'a Queued,
    store: std::sync::Arc<AmazonS3>,
    writer: Option<AsyncArrowWriter<Sink>>,
    rows: u64,
    done: Vec<OutFile>,
    max: u64,
    /// Bytes of them all.
    total: u64,
}

impl<'a> Files<'a> {
    pub fn new(worker: &Worker, q: &'a Queued) -> Self {
        let set = |k: &str| q.settings.get(k).and_then(Value::as_u64);
        Files {
            q,
            store: worker.store.clone(),
            writer: None,
            rows: 0,
            done: Vec::new(),
            max: set("file_bytes").unwrap_or(reader::OUTPUT_BYTES),
            total: set("max_bytes").unwrap_or(reader::OUTPUT_BYTES),
        }
    }

    pub async fn write(&mut self, b: &RecordBatch) -> Result<(), Failure> {
        let w = match &mut self.writer {
            Some(w) => w,
            None => {
                let properties = WriterProperties::builder()
                    .set_compression(Compression::ZSTD(ZstdLevel::default()))
                    .build();
                let to = self.q.output(self.done.len());
                let sink = Sink {
                    writer: BufWriter::new(self.store.clone(), to),
                    hash: Sha256::new(),
                    bytes: 0,
                };
                self.writer.insert(
                    AsyncArrowWriter::try_new(sink, b.schema(), Some(properties))
                        .map_err(Failure::storage)?,
                )
            }
        };
        w.write(b).await.map_err(Failure::storage)?;
        self.rows += b.num_rows() as u64;
        if w.in_progress_size().max(w.memory_size()) > ROW_GROUP_BYTES {
            w.flush().await.map_err(Failure::storage)?;
        }
        if (w.bytes_written() + w.in_progress_size()) as u64 > self.max {
            self.close().await?;
        }
        Ok(())
    }

    async fn close(&mut self) -> Result<(), Failure> {
        let Some(mut w) = self.writer.take() else {
            return Ok(());
        };
        w.finish().await.map_err(Failure::storage)?;
        self.done.push(OutFile {
            rows: std::mem::take(&mut self.rows),
            bytes: w.into_inner().bytes,
        });
        if self.done.iter().map(|f| f.bytes).sum::<u64>() > self.total {
            return Err(Failure::new(
                "budget_exceeded",
                json!({ "max": self.total }),
            ));
        }
        Ok(())
    }

    /// What was written, `result` completed with the files.
    pub async fn finish(mut self, mut result: Value) -> Result<Written, Failure> {
        self.close().await?;
        result["files"] = json!(self.done);
        Ok(Written {
            rows: self.done.iter().map(|f| f.rows).sum(),
            bytes: self.done.iter().map(|f| f.bytes).sum(),
            sha256: None,
            result: Some(result),
        })
    }

    /// Leaves nothing of a step that failed.
    pub async fn abort(self) {
        if let Some(w) = self.writer {
            if let Err(e) = w.into_inner().writer.abort().await {
                tracing::debug!("pipeline step upload not aborted: {e}");
            }
        }
        for n in 0..self.done.len() {
            if let Err(e) = self.store.delete(&self.q.output(n)).await {
                tracing::debug!("pipeline step file not deleted: {e}");
            }
        }
    }
}

/// How long a `call` may run, and the most rows it reads or writes.
const CALL_TIMEOUT_MS: u64 = 5 * 60 * 1000;
const CALL_ROWS_MAX: usize = 200_000;

/// The rows of batches as a call reads them: values as text, a null absent.
fn records(batches: &[RecordBatch]) -> Result<Vec<Value>, String> {
    use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
    let mut out = Vec::new();
    for b in batches {
        let options = FormatOptions::default();
        let formatters = b
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &options))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for r in 0..b.num_rows() {
            let mut row = Map::new();
            for ((f, c), fmt) in b.schema().fields().iter().zip(b.columns()).zip(&formatters) {
                if !c.is_null(r) {
                    row.insert(f.name().clone(), Value::String(fmt.value(r).to_string()));
                }
            }
            out.push(Value::Object(row));
            if out.len() > CALL_ROWS_MAX {
                return Err(format!("more than {CALL_ROWS_MAX} rows"));
            }
        }
    }
    Ok(out)
}

/// Rows a call returned as one batch of text columns, in the order first seen.
fn batch_of(rows: &[Map<String, Value>]) -> Result<Option<RecordBatch>, String> {
    use datafusion::arrow::array::{ArrayRef, StringBuilder};
    use datafusion::arrow::datatypes::{DataType, Field, Schema};
    let mut names: Vec<&String> = Vec::new();
    for r in rows {
        for k in r.keys() {
            if !names.contains(&k) {
                names.push(k);
            }
        }
    }
    if rows.is_empty() || names.is_empty() {
        return Ok(None);
    }
    let columns: Vec<ArrayRef> = names
        .iter()
        .map(|n| {
            let mut b = StringBuilder::new();
            for r in rows {
                match r.get(*n) {
                    None | Some(Value::Null) => b.append_null(),
                    Some(Value::String(t)) => b.append_value(t),
                    Some(v) => b.append_value(v.to_string()),
                }
            }
            std::sync::Arc::new(b.finish()) as ArrayRef
        })
        .collect();
    let fields: Vec<Field> = names
        .iter()
        .map(|n| Field::new(n.as_str(), DataType::Utf8, true))
        .collect();
    RecordBatch::try_new(std::sync::Arc::new(Schema::new(fields)), columns)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// Runs a call over batches: what the replay tests of the shipped pipelines
/// run, and the worker below (D945).
pub fn call_in_memory(
    lang: FunctionLanguage,
    code: &str,
    settings: &Map<String, Value>,
    input: &[RecordBatch],
) -> Result<Vec<RecordBatch>, String> {
    let run = match lang {
        FunctionLanguage::Luau => pnex_core::luau_sandbox::call_rows,
        _ => pnex_core::starlark_sandbox::call_rows,
    };
    call_via(run, code, settings, input)
}

/// `call_in_memory` with the user code in a child process: what the worker runs.
fn call_isolated(
    lang: FunctionLanguage,
    code: &str,
    settings: &Map<String, Value>,
    input: &[RecordBatch],
) -> Result<Vec<RecordBatch>, String> {
    call_via(
        |code, rows, settings, ms| {
            pnex_core::starlark_isolated::call_rows(lang, code, rows, settings, ms)
        },
        code,
        settings,
        input,
    )
}

fn call_via(
    run: impl Fn(&str, &[Value], &Map<String, Value>, u64) -> anyhow::Result<Vec<Map<String, Value>>>,
    code: &str,
    settings: &Map<String, Value>,
    input: &[RecordBatch],
) -> Result<Vec<RecordBatch>, String> {
    let rows = records(input)?;
    let out = run(code, &rows, settings, CALL_TIMEOUT_MS).map_err(|e| cut(&e.to_string()))?;
    if out.len() > CALL_ROWS_MAX {
        return Err(format!("more than {CALL_ROWS_MAX} rows"));
    }
    Ok(batch_of(&out)?.into_iter().collect())
}

/// An error of the engine on a step's query. Only an error about the query
/// itself is shown: one met while running can quote a cell (R4) or name a
/// bucket and a key.
fn invalid(e: &datafusion::error::DataFusionError) -> Failure {
    use datafusion::error::DataFusionError as E;
    match e.find_root() {
        E::ResourcesExhausted(_) => Failure {
            hash_join: engine::hash_join_too_big(e),
            ..Failure::new(err_codes::PIPELINE_MEMORY_EXCEEDED, Value::Null)
        },
        E::ObjectStore(_) | E::IoError(_) | E::ParquetError(_) | E::External(_) => {
            Failure::storage(e)
        }
        root @ (E::Plan(_)
        | E::SQL(..)
        | E::SchemaError(..)
        | E::NotImplemented(_)
        | E::Configuration(_)) => Failure::new(
            err_codes::PIPELINE_SQL_INVALID,
            json!({ "reason": cut(&root.to_string()) }),
        ),
        _ => {
            tracing::info!("pipeline step stopped: {e}");
            Failure::new(err_codes::PIPELINE_SQL_INVALID, Value::Null)
        }
    }
}

/// Runs `sql` over in-memory tables, with the session of a transform: what
/// the replay tests of the shipped pipelines run (D945).
pub async fn run_in_memory(
    limits: &engine::Limits,
    sql: &str,
    tables: Vec<(String, SchemaRef, Vec<RecordBatch>)>,
) -> Result<Vec<RecordBatch>, String> {
    let ctx = engine::session(limits, engine::Joins::Hash).map_err(|e| e.to_string())?;
    for (name, schema, batches) in tables {
        let t = MemTable::try_new(schema, vec![batches]).map_err(|e| e.to_string())?;
        ctx.register_table(name.as_str(), std::sync::Arc::new(t))
            .map_err(|e| e.to_string())?;
    }
    engine::query(&ctx, sql)
        .await
        .map_err(|e| e.find_root().to_string())?
        .collect()
        .await
        .map_err(|e| e.find_root().to_string())
}

impl Worker {
    /// The oldest queued step, now running.
    pub(crate) async fn claim_step(&self) -> Result<Option<Queued>, sqlx::Error> {
        // A worker killed mid-step leaves it running: the next one takes it.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE pipeline_step_jobs SET \
               state = CASE WHEN attempts < $2 THEN 'queued' ELSE 'failed' END, \
               code = CASE WHEN attempts < $2 THEN NULL ELSE $1 END, \
               finished_at = CASE WHEN attempts < $2 THEN NULL ELSE now() END \
             WHERE state = 'running' AND heartbeat_at < now() - interval '{LOST_AFTER}'"
        )))
        .bind(err_codes::PIPELINE_TIMEOUT)
        .bind(ATTEMPTS_MAX)
        .execute(&self.pool)
        .await?;
        // A compaction comes after every other step, and only a few run at once
        // over the fleet (large-volume.md requirements 4.4.5, 4.4.6): the count and
        // the claim happen under one lock.
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(COMPACT_LOCK)
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query(
            "UPDATE pipeline_step_jobs SET state = 'running', attempts = attempts + 1, \
               started_at = now(), heartbeat_at = now() \
             WHERE id = (SELECT id FROM pipeline_step_jobs WHERE state = 'queued' \
               AND (kind <> 'compact' OR (SELECT count(*) FROM pipeline_step_jobs r \
                 WHERE r.kind = 'compact' AND r.state = 'running') < $1) \
               AND (cardinality($2::text[]) = 0 OR kind = ANY($2)) \
               ORDER BY (kind = 'compact'), created_at LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, org_id, sql, staged, tables, output_key, attempts, kind, settings",
        )
        .bind(pnex_core::datasets::COMPACT_MAX_RUNNING)
        .bind(&self.config.kinds)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        let Some(r) = row else { return Ok(None) };
        let obj = |v: Value| v.as_object().cloned().unwrap_or_default();
        Ok(Some(Queued {
            id: r.try_get("id")?,
            org_id: r.try_get("org_id")?,
            sql: r.try_get("sql")?,
            staged: obj(r.try_get("staged")?),
            tables: obj(r.try_get("tables")?),
            output_key: r.try_get("output_key")?,
            attempts: r.try_get("attempts")?,
            kind: r.try_get("kind")?,
            settings: obj(r.try_get("settings")?),
        }))
    }

    /// Runs one step and records its rows or why it stopped.
    pub(crate) async fn run_step(&self, q: Queued) -> Result<(), sqlx::Error> {
        self.empty_spill_dir();
        let limit = match q.kind.as_str() {
            "sql" | "call" | "call_luau" => self.config.transform_timeout,
            _ => MOVE_TIMEOUT,
        };
        let beat = async {
            loop {
                tokio::time::sleep(BEAT).await;
                let alive = sqlx::query(
                    "UPDATE pipeline_step_jobs SET heartbeat_at = now() \
                     WHERE id = $1 AND state = 'running' AND attempts = $2",
                )
                .bind(q.id)
                .bind(q.attempts)
                .execute(&self.pool)
                .await;
                match alive {
                    Ok(r) if r.rows_affected() == 0 => break,
                    Ok(_) => {}
                    Err(e) => tracing::warn!("pipeline step beat: {e}"),
                }
            }
        };
        let outcome = tokio::select! {
            out = tokio::time::timeout(limit, self.step_rows(&q)) => out
                .unwrap_or_else(|_| Err(Failure::new(err_codes::PIPELINE_TIMEOUT, Value::Null))),
            // Given to another worker, or its run is gone: nobody reads it.
            () = beat => return Ok(()),
        };
        let (state, out, code, args) = match outcome {
            Ok(out) => ("done", Some(out), None, None),
            Err(f) => {
                tracing::info!(step = %q.id, code = f.code, "pipeline step failed");
                ("failed", None, Some(f.code), Some(f.args))
            }
        };
        sqlx::query(
            "UPDATE pipeline_step_jobs SET state = $2, rows = $3, code = $4, args = $5, \
               bytes = $7, sha256 = $8, result = $9, finished_at = now() \
             WHERE id = $1 AND state = 'running' AND attempts = $6",
        )
        .bind(q.id)
        .bind(state)
        .bind(out.as_ref().map(|o| o.rows as i64))
        .bind(code)
        .bind(args)
        .bind(q.attempts)
        .bind(out.as_ref().map(|o| o.bytes as i64))
        .bind(out.as_ref().and_then(|o| o.sha256.clone()))
        .bind(out.and_then(|o| o.result))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// A call: the staged `input` read whole, run in the sandbox, its rows written.
    async fn call_rows(&self, q: &Queued) -> Result<Written, Failure> {
        let ctx = SessionContext::new();
        let mut input = Vec::new();
        let files = self.staged(q, "input");
        if !files.is_empty() {
            let bucket = &self.config.s3_bucket;
            let url = format!("s3://{bucket}")
                .parse::<url::Url>()
                .map_err(Failure::storage)?;
            ctx.register_object_store(&url, self.store.clone());
            input = ctx
                .read_parquet(files, ParquetReadOptions::default())
                .await
                .map_err(Failure::storage)?
                .collect()
                .await
                .map_err(Failure::storage)?;
        }
        let lang = match q.kind.as_str() {
            "call_luau" => FunctionLanguage::Luau,
            _ => FunctionLanguage::Starlark,
        };
        let (code, settings) = (q.sql.clone(), q.settings.clone());
        let out =
            tokio::task::spawn_blocking(move || call_isolated(lang, &code, &settings, &input))
                .await
                .map_err(Failure::storage)?
                .map_err(|reason| {
                    Failure::new(err_codes::PIPELINE_SQL_INVALID, json!({ "reason": reason }))
                })?;
        let Some(first) = out.first() else {
            return Ok(Written {
                rows: 0,
                bytes: 0,
                sha256: None,
                result: None,
            });
        };
        let properties = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::default()))
            .build();
        let sink = Sink {
            writer: BufWriter::new(self.store.clone(), q.output(0)),
            hash: Sha256::new(),
            bytes: 0,
        };
        let mut writer = AsyncArrowWriter::try_new(sink, first.schema(), Some(properties))
            .map_err(Failure::storage)?;
        let mut rows = 0u64;
        for b in &out {
            rows += b.num_rows() as u64;
            writer.write(b).await.map_err(Failure::storage)?;
        }
        writer.finish().await.map_err(Failure::storage)?;
        Ok(Written::of(rows, writer.into_inner()))
    }

    async fn step_rows(&self, q: &Queued) -> Result<Written, Failure> {
        match q.kind.as_str() {
            "compact" | "write" => self.table_file(q).await,
            "call" | "call_luau" => self.call_rows(q).await,
            "read" => self.read_rows(q).await,
            "extract" => self.extract_rows(q).await,
            "unpack" => self.unpack_entries(q).await,
            "stream_check" => self.stream_program(q).await,
            _ => self.sql_rows(q).await,
        }
    }

    /// The files staged under `alias`.
    fn staged(&self, q: &Queued, alias: &str) -> Vec<String> {
        let bucket = &self.config.s3_bucket;
        q.staged
            .get(alias)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|key| format!("s3://{bucket}/{key}"))
            .collect()
    }

    /// Files of a Table, from others. `compact` (D1116): small files of the
    /// Table, sorted by its key. `write`: rows a step wrote, in their order,
    /// with the columns of the Table and without the people erased. The server
    /// commits it.
    async fn table_file(&self, q: &Queued) -> Result<Written, Failure> {
        use datafusion::prelude::ident;
        let names = |k: &str| -> Vec<String> {
            q.settings
                .get(k)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        };
        let bucket = &self.config.s3_bucket;
        let paths: Vec<String> = names("files")
            .iter()
            .map(|k| format!("s3://{bucket}/{k}"))
            .collect();
        let ctx = self
            .session(q.org_id, &[], engine::Joins::Hash)
            .await
            .map_err(Failure::storage)?;
        if q.kind == "write" {
            // Several at once would mix the rows.
            ctx.sql("SET datafusion.execution.target_partitions = 1")
                .await
                .map_err(Failure::storage)?;
        }
        let mut frame = ctx
            .read_parquet(
                paths,
                // The field ids of the Table's columns are there.
                ParquetReadOptions::default().skip_metadata(false),
            )
            .await
            .map_err(Failure::storage)?;
        let erased: Targets = match q.settings.get("erased") {
            Some(e) => serde_json::from_value::<Vec<_>>(e.clone())
                .map_err(Failure::storage)?
                .into_iter()
                .collect(),
            None => Targets::new(),
        };
        let columns = match q.settings.get("schema") {
            Some(s) => Some(pnex_iceberg::arrow_of(
                &serde_json::from_value(s.clone()).map_err(Failure::storage)?,
            )),
            None => None,
        };
        let sort: Vec<_> = names("sort")
            .iter()
            .map(|c| ident(c).sort(true, true))
            .collect();
        if !sort.is_empty() {
            frame = frame.sort(sort).map_err(|e| invalid(&e))?;
        }
        let mut stream = frame.execute_stream().await.map_err(|e| invalid(&e))?;
        let schema = columns.clone().unwrap_or_else(|| stream.schema());
        let mut files = Files::new(self, q);
        if q.kind == "compact" {
            // Its inputs bound it, and the server expects one file.
            (files.max, files.total) = (u64::MAX, u64::MAX);
        }
        let out = async {
            // A Table keeps its columns without a row.
            files.write(&RecordBatch::new_empty(schema)).await?;
            while let Some(batch) = stream.next().await {
                let batch = batch.map_err(|e| invalid(&e))?;
                for batch in pnex_iceberg::parts(batch) {
                    let batch = match &columns {
                        Some(c) => pnex_iceberg::conform(&batch, c).map_err(Failure::storage)?,
                        None => batch,
                    };
                    let batch = match erased.is_empty() {
                        true => batch,
                        false => without(&batch, &erased).map_err(Failure::storage)?,
                    };
                    files.write(&batch).await?;
                }
            }
            Ok(())
        }
        .await;
        match out {
            Ok(()) => files.finish(json!({})).await,
            Err(f) => {
                files.abort().await;
                Err(f)
            }
        }
    }

    async fn sql_rows(&self, q: &Queued) -> Result<Written, Failure> {
        let mut inputs = Vec::new();
        for (alias, name) in &q.tables {
            let name = name.as_str().unwrap_or_default();
            inputs.push(self.input(q.org_id, alias, name).await?);
        }
        match self.sql_joined(q, &inputs, engine::Joins::Hash).await {
            // Slower, on disk, but it ends (C6). Its files replace the first ones.
            Err(f) if f.hash_join => {
                tracing::info!("hash join over the pool, sorting instead");
                self.sql_joined(q, &inputs, engine::Joins::SortMerge).await
            }
            done => done,
        }
    }

    async fn sql_joined(
        &self,
        q: &Queued,
        inputs: &[crate::Input],
        joins: engine::Joins,
    ) -> Result<Written, Failure> {
        let ctx: SessionContext = self
            .session(q.org_id, inputs, joins)
            .await
            .map_err(Failure::storage)?;
        for alias in q.staged.keys() {
            let frame = ctx
                .read_parquet(self.staged(q, alias), ParquetReadOptions::default())
                .await
                .map_err(Failure::storage)?;
            ctx.register_table(alias.as_str(), frame.into_view())
                .map_err(Failure::storage)?;
        }
        let frame = engine::query(&ctx, &q.sql).await.map_err(|e| invalid(&e))?;
        let mut stream = frame.execute_stream().await.map_err(|e| invalid(&e))?;
        let mut files = Files::new(self, q);
        // An empty result keeps its columns.
        let mut out = files.write(&RecordBatch::new_empty(stream.schema())).await;
        while out.is_ok() {
            out = match stream.next().await {
                Some(Ok(b)) => files.write(&b).await,
                Some(Err(e)) => Err(invalid(&e)),
                None => break,
            };
        }
        match out {
            Ok(()) => files.finish(json!({})).await,
            Err(f) => {
                files.abort().await;
                Err(f)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::array::{Float64Array, StringArray};
    use datafusion::arrow::datatypes::{DataType, Field, Schema};
    use std::sync::Arc;

    /// One record into several metrics, a derived one: the COT shape in SQL.
    #[tokio::test]
    async fn a_wide_record_becomes_long_rows() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("day", DataType::Utf8, true),
            Field::new("long", DataType::Float64, true),
            Field::new("short", DataType::Float64, true),
        ]));
        let b = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["2024-03-05"])),
                Arc::new(Float64Array::from(vec![10.0])),
                Arc::new(Float64Array::from(vec![4.0])),
            ],
        )
        .unwrap();
        let limits = engine::Limits {
            memory_bytes: 64 * 1024 * 1024,
            partitions: 1,
            spill_dir: std::env::temp_dir(),
            spill_max_bytes: 1024 * 1024 * 1024,
        };
        let sql = "SELECT day, 'long' AS metric, long AS value FROM r \
                   UNION ALL SELECT day, 'net', long - short FROM r ORDER BY metric";
        let out = run_in_memory(&limits, sql, vec![("r".into(), b.schema(), vec![b])])
            .await
            .unwrap();
        assert_eq!(out.iter().map(RecordBatch::num_rows).sum::<usize>(), 2);
        let err = run_in_memory(&limits, "DROP TABLE r", vec![]).await;
        assert!(err.is_err());
    }
}
