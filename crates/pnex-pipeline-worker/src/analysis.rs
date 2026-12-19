//! Read-only SQL queries (analysis.md D825–D827), taken before pipeline runs. The
//! server fixed what a query may read; this module registers only that, runs the
//! query with the transforms' guards plus a deadline, and keeps its first rows.

use std::sync::Arc;
use std::time::Duration;

use datafusion::arrow::array::{cast::AsArray, Array, RecordBatch};
use datafusion::arrow::compute::{can_cast_types, cast};
use datafusion::arrow::datatypes::{DataType, Schema};
use datafusion::catalog::MemorySchemaProvider;
use datafusion::error::DataFusionError;
#[allow(deprecated)]
use datafusion::parquet::arrow::async_reader::ParquetObjectReader;
use datafusion::parquet::arrow::ParquetRecordBatchStreamBuilder;
use datafusion::parquet::errors::ParquetError;
use datafusion::prelude::{DataFrame, SessionContext};
use futures::TryStreamExt;
use pnex_core::analysis::{OBJECTS_SCHEMA, ROWS_MAX};
use pnex_core::err_codes;
use pnex_core::notebook::plan::Rows;
use serde_json::{json, Map, Value};
use sqlx::Row;
use uuid::Uuid;

use super::{cut, engine, Failure, Input, Worker};

/// D826: how long a query may run, and how heavy its rows may be.
pub(crate) const QUERY_TIMEOUT: Duration = Duration::from_secs(60);
/// D1241: rows of a page of a Table, and how heavy they are.
const PAGE_ROWS: usize = 500;
const PAGE_BYTES: usize = 1024 * 1024;
const RESULT_MAX_BYTES: usize = 10 * 1024 * 1024;

/// A query the server queued, with what it may read.
pub(crate) struct Queued {
    pub id: Uuid,
    pub org_id: i64,
    pub sql: String,
    pub tables: Map<String, Value>,
    pub refused: Vec<String>,
    pub objects: Map<String, Value>,
    pub attempts: i32,
    /// The plans of a notebook cell, run instead of `sql`.
    pub job: Option<Value>,
}

fn sql_invalid(e: &DataFusionError) -> Failure {
    Failure::new(
        err_codes::ANALYSIS_SQL_INVALID,
        json!({ "reason": cut(&e.find_root().to_string()) }),
    )
}

impl Worker {
    /// The oldest queued query, now running: of a person, or sent in the `background`
    /// by a flow (pipelines.md D1240).
    pub(crate) async fn claim_query(
        &self,
        background: bool,
    ) -> Result<Option<Queued>, sqlx::Error> {
        // A worker killed mid-query would block its author for good (one query each).
        sqlx::query(
            "UPDATE analysis_queries SET state = 'failed', code = $1, finished_at = now() \
             WHERE state = 'running' AND started_at < now() - interval '5 minutes'",
        )
        .bind(err_codes::ANALYSIS_TIMEOUT)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query(
            "UPDATE analysis_queries SET state = 'running', attempts = attempts + 1, \
               started_at = now() \
             WHERE id = (SELECT id FROM analysis_queries WHERE state = 'queued' \
               AND background = $1 ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, org_id, sql, tables, refused, objects, attempts, job",
        )
        .bind(background)
        .fetch_optional(&self.pool)
        .await?;
        let Some(r) = row else {
            return Ok(None);
        };
        let obj = |v: Value| v.as_object().cloned().unwrap_or_default();
        Ok(Some(Queued {
            id: r.try_get("id")?,
            org_id: r.try_get("org_id")?,
            sql: r.try_get("sql")?,
            tables: obj(r.try_get("tables")?),
            refused: serde_json::from_value(r.try_get("refused")?).unwrap_or_default(),
            objects: obj(r.try_get("objects")?),
            attempts: r.try_get("attempts")?,
            job: r.try_get("job")?,
        }))
    }

    /// Runs one query and records its rows or why it stopped.
    pub(crate) async fn run_query(&self, q: Queued) -> Result<(), sqlx::Error> {
        self.empty_spill_dir();
        let outcome = match &q.job {
            Some(job) if job.get("file").is_some() => self.file_rows(job).await,
            Some(job) => self.cell_results(&q, job).await,
            None => self.query_rows(&q).await,
        };
        let (state, result, code, args) = match outcome {
            Ok(result) => ("done", Some(result), None, None),
            Err(f) => {
                tracing::info!(query = %q.id, code = f.code, "analysis query failed");
                ("failed", None, Some(f.code), Some(f.args))
            }
        };
        sqlx::query(
            "UPDATE analysis_queries SET state = $2, result = $3, code = $4, args = $5, \
               finished_at = now() WHERE id = $1 AND state = 'running' AND attempts = $6",
        )
        .bind(q.id)
        .bind(state)
        .bind(result)
        .bind(code)
        .bind(args)
        .bind(q.attempts)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// A page of one file of a Table (pipelines.md D1241): the rows from `row`, in the
    /// order of the file, so that the next page starts where this one ends.
    async fn file_rows(&self, job: &Value) -> Result<Value, Failure> {
        let (Some(file), Some(row)) = (job["file"].as_str(), job["row"].as_u64()) else {
            return Err(Failure::storage("a page names its file and its first row"));
        };
        // shortcut: deprecated without a replacement in parquet; implement
        // `AsyncFileReader` when a DataFusion upgrade removes it.
        #[allow(deprecated)]
        let object = ParquetObjectReader::new(self.store.clone(), file.into());
        let run = async {
            let reader = ParquetRecordBatchStreamBuilder::new(object)
                .await?
                .with_batch_size(PAGE_ROWS)
                .with_offset(row as usize)
                .with_limit(PAGE_ROWS)
                .build()?;
            let schema = reader.schema().clone();
            let batches: Vec<RecordBatch> = reader.try_collect().await?;
            Ok::<_, ParquetError>(rows_of(&schema, &batches))
        };
        let mut page = tokio::time::timeout(QUERY_TIMEOUT, run)
            .await
            .map_err(|_| Failure::new(err_codes::ANALYSIS_TIMEOUT, Value::Null))?
            .map_err(Failure::storage)?;
        // Always one row at least: the cursor must move.
        let names: usize = page.columns.iter().map(|c| c.len() + 6).sum();
        let mut bytes = 0;
        let light = page.rows.iter().take_while(|r| {
            bytes += names + r.iter().flatten().map(String::len).sum::<usize>();
            bytes <= PAGE_BYTES
        });
        let keep = light.count().max(1);
        page.rows.truncate(keep);
        bounded(json!(page))
    }

    async fn query_rows(&self, q: &Queued) -> Result<Value, Failure> {
        let ctx = self
            .session(q.org_id, &[], engine::Joins::Hash)
            .await
            .map_err(Failure::storage)?;
        self.register_named(&ctx, q, &q.sql).await?;
        let run = async {
            let frame = ctx.sql_with_options(&q.sql, engine::read_only()).await?;
            first_rows(frame).await
        };
        match tokio::time::timeout(QUERY_TIMEOUT, run).await {
            Err(_) => Err(Failure::new(err_codes::ANALYSIS_TIMEOUT, Value::Null)),
            Ok(Err(e)) => Err(query_failure(e)),
            Ok(Ok(rows)) => bounded(json!(rows)),
        }
    }

    /// Makes readable the tables `sql` names, among those the server fixed.
    pub(crate) async fn register_named(
        &self,
        ctx: &SessionContext,
        q: &Queued,
        sql: &str,
    ) -> Result<(), Failure> {
        if let Some(catalog) = ctx.catalog("datafusion") {
            if catalog.schema(OBJECTS_SCHEMA).is_none() {
                let objects = Arc::new(MemorySchemaProvider::new());
                let _ = catalog.register_schema(OBJECTS_SCHEMA, objects);
            }
        }
        let state = ctx.state();
        let statement = state
            .sql_to_statement(sql, &Default::default())
            .map_err(|e| sql_invalid(&e))?;
        let refs = state
            .resolve_table_references(&statement)
            .map_err(|e| sql_invalid(&e))?;
        for r in refs {
            // Another query of the same cell read it.
            if ctx.table_exist(r.clone()).unwrap_or(false) {
                continue;
            }
            let table = r.table().to_string();
            let input = match r.schema() {
                None => self.table_input(q, &table, None).await?,
                Some(OBJECTS_SCHEMA) => objects_input(q, &table)?,
                _ => return Err(unknown_table(&r.to_string())),
            };
            let frame = self.read(ctx, &input).await.map_err(Failure::storage)?;
            // Under the name as the query wrote it: a dot in it is no schema.
            ctx.register_table(r, frame.into_view())
                .map_err(Failure::storage)?;
        }
        Ok(())
    }

    /// A table the server let the author read.
    pub(crate) async fn table_input(
        &self,
        q: &Queued,
        table: &str,
        version: Option<i64>,
    ) -> Result<Input, Failure> {
        if q.refused.iter().any(|r| r == table) {
            return Err(Failure::new(
                err_codes::MARKING_REQUIRED,
                json!({ "table": table }),
            ));
        }
        if !q.tables.contains_key(table) {
            return Err(unknown_table(table));
        }
        self.input_at(q.org_id, table, table, version).await
    }
}

fn unknown_table(name: &str) -> Failure {
    Failure::new(err_codes::ANALYSIS_TABLE_UNKNOWN, json!({ "table": name }))
}

/// The objects of a type, frozen by the server as the author sees them.
pub(crate) fn objects_input(q: &Queued, type_key: &str) -> Result<Input, Failure> {
    let alias = format!("{OBJECTS_SCHEMA}.{type_key}");
    let key = q.objects.get(type_key).and_then(Value::as_str);
    match key {
        Some(key) => Ok(Input {
            alias,
            files: vec![key.to_string()],
        }),
        None => Err(unknown_table(&alias)),
    }
}

/// The first [`ROWS_MAX`] rows of a frame.
pub(crate) async fn first_rows(frame: DataFrame) -> Result<Rows, DataFusionError> {
    let schema = frame.schema().as_arrow().clone();
    let batches = frame.limit(0, Some(ROWS_MAX + 1))?.collect().await?;
    Ok(rows_of(&schema, &batches))
}

/// A result light enough to be kept and read back (D826).
pub(crate) fn bounded(result: Value) -> Result<Value, Failure> {
    if result.to_string().len() > RESULT_MAX_BYTES {
        return Err(Failure::new(
            err_codes::ANALYSIS_RESULT_TOO_LARGE,
            Value::Null,
        ));
    }
    Ok(result)
}
/// An error met while running: only one about the query itself is shown.
pub(crate) fn query_failure(e: DataFusionError) -> Failure {
    match e.find_root() {
        DataFusionError::ResourcesExhausted(_) => {
            Failure::new(err_codes::PIPELINE_MEMORY_EXCEEDED, Value::Null)
        }
        DataFusionError::ObjectStore(_)
        | DataFusionError::IoError(_)
        | DataFusionError::ParquetError(_)
        | DataFusionError::External(_) => Failure::storage(&e),
        _ => sql_invalid(&e),
    }
}

/// What a column holds, for a reader that wants more than text (D1240).
pub(crate) fn type_of(t: &DataType) -> &'static str {
    match t {
        t if t.is_integer() => "integer",
        t if t.is_floating() => "number",
        DataType::Boolean => "boolean",
        DataType::Date32 | DataType::Date64 => "date",
        DataType::Timestamp(..) => "timestamp",
        _ => "text",
    }
}

/// The rows as text, at most [`ROWS_MAX`], `truncated` past it.
fn rows_of(schema: &Schema, batches: &[RecordBatch]) -> Rows {
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    'all: for b in batches {
        let text: Vec<Option<Arc<dyn Array>>> = b
            .columns()
            .iter()
            .map(|c| {
                can_cast_types(c.data_type(), &DataType::Utf8)
                    .then(|| cast(c, &DataType::Utf8).ok())
                    .flatten()
            })
            .collect();
        for i in 0..b.num_rows() {
            if rows.len() == ROWS_MAX {
                break 'all;
            }
            rows.push(
                text.iter()
                    .map(|c| {
                        let a = c.as_ref()?.as_string::<i32>();
                        (!a.is_null(i)).then(|| a.value(i).to_string())
                    })
                    .collect(),
            );
        }
    }
    let fields = schema.fields();
    Rows {
        columns: fields.iter().map(|f| f.name().clone()).collect(),
        types: fields
            .iter()
            .map(|f| type_of(f.data_type()).to_string())
            .collect(),
        rows,
        truncated: batches.iter().map(|b| b.num_rows()).sum::<usize>() > ROWS_MAX,
    }
}
