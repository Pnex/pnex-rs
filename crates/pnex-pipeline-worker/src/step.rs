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
use object_store::buffered::BufWriter;
use object_store::path::Path as StorePath;
use pnex_core::err_codes;
use pnex_pipeline_read::erased::{without, Targets};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use super::{cut, engine, Failure, Sink, Worker};

/// A row group past this size goes to the store: memory stays bounded.
const ROW_GROUP_BYTES: usize = 64 * 1024 * 1024;
/// How long one step may run.
const STEP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Any value: identifies the claim of steps among advisory locks.
const COMPACT_LOCK: i64 = 0x7063_6d70;
/// Largest result of one step.
pub(crate) const RESULT_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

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
    /// `sql`, or `call` (the text is Starlark code reading the staged `input`).
    pub kind: String,
    pub settings: Map<String, Value>,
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
    code: &str,
    settings: &Map<String, Value>,
    input: &[RecordBatch],
) -> Result<Vec<RecordBatch>, String> {
    call_via(
        pnex_core::starlark_sandbox::call_rows,
        code,
        settings,
        input,
    )
}

type CallRows =
    fn(&str, &[Value], &Map<String, Value>, u64) -> anyhow::Result<Vec<Map<String, Value>>>;

/// `call_in_memory` with the user code in a child process: what the worker runs.
fn call_isolated(
    code: &str,
    settings: &Map<String, Value>,
    input: &[RecordBatch],
) -> Result<Vec<RecordBatch>, String> {
    call_via(
        pnex_core::starlark_isolated::call_rows,
        code,
        settings,
        input,
    )
}

fn call_via(
    run: CallRows,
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
        E::ResourcesExhausted(_) => Failure::new(err_codes::PIPELINE_MEMORY_EXCEEDED, Value::Null),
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
    ctx.sql_with_options(sql, engine::read_only())
        .await
        .map_err(|e| e.find_root().to_string())?
        .collect()
        .await
        .map_err(|e| e.find_root().to_string())
}

impl Worker {
    /// The oldest queued step, now running.
    pub(crate) async fn claim_step(&self) -> Result<Option<Queued>, sqlx::Error> {
        // A worker killed mid-step leaves it running: failed after its deadline.
        sqlx::query(
            "UPDATE pipeline_step_jobs SET state = 'failed', code = $1, finished_at = now() \
             WHERE state = 'running' AND started_at < now() - interval '15 minutes'",
        )
        .bind(err_codes::PIPELINE_TIMEOUT)
        .execute(&self.pool)
        .await?;
        // A compaction comes after every other step, and only a few run at once
        // over the fleet (pipelines.md requirements 4.4.5, 4.4.6): the count and
        // the claim happen under one lock.
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(COMPACT_LOCK)
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query(
            "UPDATE pipeline_step_jobs SET state = 'running', attempts = attempts + 1, \
               started_at = now() \
             WHERE id = (SELECT id FROM pipeline_step_jobs WHERE state = 'queued' \
               AND (kind <> 'compact' OR (SELECT count(*) FROM pipeline_step_jobs r \
                 WHERE r.kind = 'compact' AND r.state = 'running') < $1) \
               ORDER BY (kind = 'compact'), created_at LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, org_id, sql, staged, tables, output_key, attempts, kind, settings",
        )
        .bind(pnex_core::datasets::COMPACT_MAX_RUNNING)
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
        // The setting may only shorten it: past 15 min a step is taken for dead.
        let limit = self.config.transform_timeout.min(STEP_TIMEOUT);
        let outcome = tokio::time::timeout(limit, self.step_rows(&q))
            .await
            .unwrap_or_else(|_| Err(Failure::new(err_codes::PIPELINE_TIMEOUT, Value::Null)));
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
        let (code, settings) = (q.sql.clone(), q.settings.clone());
        let out = tokio::task::spawn_blocking(move || call_isolated(&code, &settings, &input))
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
            writer: BufWriter::new(self.store.clone(), StorePath::from(q.output_key.as_str())),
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
            "call" => self.call_rows(q).await,
            "read" => self.read_rows(q).await,
            "unpack" => self.unpack_entries(q).await,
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

    /// One file of a Table, from others. `compact` (D1116): small files of the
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
        let properties = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::default()))
            .build();
        let sink = Sink {
            writer: BufWriter::new(self.store.clone(), StorePath::from(q.output_key.as_str())),
            hash: Sha256::new(),
            bytes: 0,
        };
        let schema = columns.clone().unwrap_or_else(|| stream.schema());
        let mut writer =
            AsyncArrowWriter::try_new(sink, schema, Some(properties)).map_err(Failure::storage)?;
        let mut rows = 0u64;
        let out = async {
            while let Some(batch) = stream.next().await {
                let batch = batch.map_err(|e| invalid(&e))?;
                let batch = match &columns {
                    Some(c) => pnex_iceberg::conform(&batch, c).map_err(Failure::storage)?,
                    None => batch,
                };
                let batch = match erased.is_empty() {
                    true => batch,
                    false => without(&batch, &erased).map_err(Failure::storage)?,
                };
                rows += batch.num_rows() as u64;
                writer.write(&batch).await.map_err(Failure::storage)?;
                if writer.in_progress_size().max(writer.memory_size()) > ROW_GROUP_BYTES {
                    writer.flush().await.map_err(Failure::storage)?;
                }
            }
            writer.finish().await.map_err(Failure::storage)?;
            Ok(())
        }
        .await;
        if let Err(f) = out {
            if let Err(e) = writer.into_inner().writer.abort().await {
                tracing::debug!("table upload not aborted: {e}");
            }
            return Err(f);
        }
        Ok(Written::of(rows, writer.into_inner()))
    }

    async fn sql_rows(&self, q: &Queued) -> Result<Written, Failure> {
        let mut inputs = Vec::new();
        for (alias, name) in &q.tables {
            let name = name.as_str().unwrap_or_default();
            inputs.push(self.input(q.org_id, alias, name).await?);
        }
        let ctx: SessionContext = self
            .session(q.org_id, &inputs, engine::Joins::Hash)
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
        let frame = ctx
            .sql_with_options(&q.sql, engine::read_only())
            .await
            .map_err(|e| invalid(&e))?;
        let mut stream = frame.execute_stream().await.map_err(|e| invalid(&e))?;
        let properties = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::default()))
            .build();
        let sink = Sink {
            writer: BufWriter::new(self.store.clone(), StorePath::from(q.output_key.as_str())),
            hash: Sha256::new(),
            bytes: 0,
        };
        let mut writer = AsyncArrowWriter::try_new(sink, stream.schema(), Some(properties))
            .map_err(Failure::storage)?;
        let mut rows = 0u64;
        let out = async {
            while let Some(batch) = stream.next().await {
                let batch = batch.map_err(|e| invalid(&e))?;
                rows += batch.num_rows() as u64;
                writer.write(&batch).await.map_err(Failure::storage)?;
                if writer.bytes_written() as u64 > RESULT_MAX_BYTES {
                    return Err(Failure::new(
                        err_codes::DATASET_QUOTA,
                        json!({ "max": RESULT_MAX_BYTES }),
                    ));
                }
            }
            writer.finish().await.map_err(Failure::storage)?;
            Ok(())
        }
        .await;
        if let Err(f) = out {
            if let Err(e) = writer.into_inner().writer.abort().await {
                tracing::debug!("pipeline step upload not aborted: {e}");
            }
            return Err(f);
        }
        Ok(Written::of(rows, writer.into_inner()))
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
