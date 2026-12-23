//! Parquet on the object store (pipelines.md D569): a sink that streams a
//! file through a multipart upload while hashing it, and a reader by byte range.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::types::TimestampMicrosecondType;
use arrow_array::{BooleanArray, RecordBatch};
use arrow_cast::display::{ArrayFormatter, FormatOptions};
use bytes::Bytes;
use futures_util::future::BoxFuture;
use futures_util::{FutureExt, TryStreamExt};
use parquet::arrow::arrow_reader::{
    ArrowPredicate, ArrowPredicateFn, ArrowReaderOptions, RowFilter,
};
use parquet::arrow::async_reader::{AsyncFileReader, ParquetRecordBatchStreamBuilder};
use parquet::arrow::async_writer::{AsyncArrowWriter, AsyncFileWriter};
use parquet::arrow::ProjectionMask;
use parquet::basic::{Compression, ZstdLevel};
use parquet::errors::{ParquetError, Result as ParquetResult};
use parquet::file::metadata::{ParquetMetaData, ParquetMetaDataReader};
use parquet::file::properties::WriterProperties;
use pnex_core::datasets::SAMPLE_VALUE_MAX;
use pnex_pipeline_read::erased::{matches, without, Targets};
use sha2::{Digest, Sha256};

use crate::services::artifact_store::S3Store;

const SAMPLE_BATCH_ROWS: usize = 8;

/// Streams a Parquet file to one object.
pub struct S3Sink {
    writer: opendal::Writer,
    hash: Sha256,
    pub bytes: u64,
}

impl S3Sink {
    pub fn new(writer: opendal::Writer) -> Self {
        Self {
            writer,
            hash: Sha256::new(),
            bytes: 0,
        }
    }

    /// Hex sha256 of what went through.
    pub fn sha256(self) -> String {
        hex::encode(self.hash.finalize())
    }

    /// Drops the multipart upload of a failed write.
    pub async fn abort(mut self) {
        if let Err(e) = self.writer.abort().await {
            tracing::debug!("dataset upload not aborted: {e}");
        }
    }
}

impl AsyncFileWriter for S3Sink {
    fn write(&mut self, bs: Bytes) -> BoxFuture<'_, ParquetResult<()>> {
        self.hash.update(&bs);
        self.bytes += bs.len() as u64;
        async move {
            self.writer
                .write(bs)
                .await
                .map_err(|e| ParquetError::External(Box::new(e)))
        }
        .boxed()
    }

    fn complete(&mut self) -> BoxFuture<'_, ParquetResult<()>> {
        async move {
            self.writer
                .close()
                .await
                .map(|_| ())
                .map_err(|e| ParquetError::External(Box::new(e)))
        }
        .boxed()
    }
}

/// Reads a Parquet object by byte range.
struct S3Reader {
    store: S3Store,
    key: String,
    size: u64,
}

impl AsyncFileReader for S3Reader {
    fn get_bytes(&mut self, range: Range<u64>) -> BoxFuture<'_, ParquetResult<Bytes>> {
        async move {
            self.store
                .get_range(&self.key, range)
                .await
                .map_err(ParquetError::General)
        }
        .boxed()
    }

    fn get_metadata<'a>(
        &'a mut self,
        _options: Option<&'a ArrowReaderOptions>,
    ) -> BoxFuture<'a, ParquetResult<Arc<ParquetMetaData>>> {
        async move {
            let size = self.size;
            let metadata = ParquetMetaDataReader::new()
                .load_and_finish(self, size)
                .await?;
            Ok(Arc::new(metadata))
        }
        .boxed()
    }
}

/// Rows [`read_time_range`] keeps.
pub struct RowsWanted<'a> {
    /// Text columns and the value each must hold.
    pub equals: &'a [(&'a str, &'a str)],
    /// Read in [`from_us`, `to_us`).
    pub time_column: &'a str,
    pub from_us: i64,
    pub to_us: i64,
}

#[derive(Debug)]
pub enum RangeError {
    /// The row groups to read hold more bytes than the budget has left.
    TooLarge,
    Parquet(ParquetError),
}

impl From<ParquetError> for RangeError {
    fn from(e: ParquetError) -> Self {
        Self::Parquet(e)
    }
}

/// The `wanted` rows of a file, only `columns`. The footer statistics skip row
/// groups, and the other rows are dropped as they are decoded: a file that
/// mixes every instrument never stands in memory. What is read is taken from
/// `budget` (compressed bytes) first.
pub async fn read_time_range(
    store: &S3Store,
    key: &str,
    size: u64,
    columns: &[&str],
    wanted: &RowsWanted<'_>,
    budget: &AtomicU64,
) -> Result<Vec<RecordBatch>, RangeError> {
    use parquet::file::statistics::Statistics;
    let (from_us, to_us) = (wanted.from_us, wanted.to_us);
    let reader = S3Reader {
        store: store.clone(),
        key: key.to_string(),
        size,
    };
    // Types from the Parquet schema, not from the Arrow one a writer left: a
    // compacted file declares its text as views, which the callers and the
    // filter below do not read (O101).
    let options = ArrowReaderOptions::new().with_skip_arrow_metadata(true);
    let builder = ParquetRecordBatchStreamBuilder::new_with_options(reader, options).await?;
    let schema = builder.parquet_schema();
    let index = |name: &str| (0..schema.num_columns()).find(|i| schema.column(*i).name() == name);
    let Some(time) = index(wanted.time_column) else {
        return Ok(Vec::new());
    };
    let mut equals = Vec::new();
    for (name, value) in wanted.equals {
        let Some(i) = index(name) else {
            return Ok(Vec::new());
        };
        equals.push((i, value.to_string()));
    }
    let projected: Vec<usize> = columns.iter().filter_map(|c| index(c)).collect();
    let groups: Vec<usize> = builder
        .metadata()
        .row_groups()
        .iter()
        .enumerate()
        .filter(|(_, g)| match g.column(time).statistics() {
            Some(Statistics::Int64(st)) => match (st.min_opt(), st.max_opt()) {
                (Some(min), Some(max)) => *max >= from_us && *min < to_us,
                _ => true,
            },
            // No statistics: the group is read.
            _ => true,
        })
        // A truncated bound still holds the values: it is only wider.
        .filter(|(_, g)| {
            equals.iter().all(|(i, value)| {
                let st = g.column(*i).statistics();
                let (min, max) = (
                    st.and_then(|s| s.min_bytes_opt()),
                    st.and_then(|s| s.max_bytes_opt()),
                );
                min.is_none_or(|m| m <= value.as_bytes())
                    && max.is_none_or(|m| m >= value.as_bytes())
            })
        })
        .map(|(i, _)| i)
        .collect();
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let mut read: HashSet<usize> = projected.iter().copied().collect();
    read.insert(time);
    read.extend(equals.iter().map(|(i, _)| *i));
    let cost: u64 = groups
        .iter()
        .map(|g| builder.metadata().row_group(*g))
        .flat_map(|g| read.iter().map(move |c| g.column(*c).compressed_size()))
        .map(|bytes| bytes.max(0) as u64)
        .sum();
    budget
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
            left.checked_sub(cost)
        })
        .map_err(|_| RangeError::TooLarge)?;

    let mut filters: Vec<Box<dyn ArrowPredicate>> = Vec::new();
    for (i, value) in equals {
        filters.push(Box::new(ArrowPredicateFn::new(
            ProjectionMask::leaves(schema, [i]),
            move |b: RecordBatch| {
                Ok(match b.column(0).as_string_opt::<i32>() {
                    Some(c) => c
                        .iter()
                        .map(|v| Some(v == Some(value.as_str())))
                        .collect::<BooleanArray>(),
                    None => BooleanArray::from(vec![false; b.num_rows()]),
                })
            },
        )));
    }
    filters.push(Box::new(ArrowPredicateFn::new(
        ProjectionMask::leaves(schema, [time]),
        move |b: RecordBatch| {
            Ok(
                match b.column(0).as_primitive_opt::<TimestampMicrosecondType>() {
                    Some(c) => c
                        .iter()
                        .map(|v| Some(v.is_some_and(|t| t >= from_us && t < to_us)))
                        .collect::<BooleanArray>(),
                    // Another unit: left to the caller.
                    None => BooleanArray::from(vec![true; b.num_rows()]),
                },
            )
        },
    )));
    let mask = ProjectionMask::leaves(schema, projected);
    Ok(builder
        .with_row_groups(groups)
        .with_projection(mask)
        .with_row_filter(RowFilter::new(filters))
        .build()?
        .try_collect()
        .await?)
}

/// Column names and the first `limit` rows of a file, values as text cut to
/// [`SAMPLE_VALUE_MAX`] characters.
/// Empty values per column of a file, from its footer: no row is read. `None` when a
/// row group does not record them.
pub async fn null_counts(
    store: &S3Store,
    key: &str,
    size: u64,
) -> ParquetResult<Vec<(String, Option<i64>)>> {
    let reader = S3Reader {
        store: store.clone(),
        key: key.to_string(),
        size,
    };
    let builder = ParquetRecordBatchStreamBuilder::new(reader).await?;
    let names: Vec<String> = builder
        .schema()
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect();
    let groups = builder.metadata().row_groups();
    Ok(names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let nulls = groups
                .iter()
                .map(|g| {
                    g.columns()
                        .get(i)?
                        .statistics()?
                        .null_count_opt()
                        .map(|n| n as i64)
                })
                .sum::<Option<i64>>();
            (name, nulls)
        })
        .collect())
}

pub async fn sample(
    store: &S3Store,
    key: &str,
    size: u64,
    limit: usize,
) -> ParquetResult<(Vec<String>, Vec<Vec<Option<String>>>)> {
    let reader = S3Reader {
        store: store.clone(),
        key: key.to_string(),
        size,
    };
    let builder = ParquetRecordBatchStreamBuilder::new(reader).await?;
    let names = builder
        .schema()
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect();
    // A cell may be 16 MB and compresses to nothing: few rows decoded at a time, and
    // each batch dropped once cut, or 200 such rows would hold 3 GB in the API.
    let mut stream = builder
        .with_limit(limit)
        .with_batch_size(SAMPLE_BATCH_ROWS)
        .build()?;
    let options = FormatOptions::default();
    let mut rows = Vec::new();
    while let Some(batch) = stream.try_next().await? {
        let formatters = batch
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).map(|f| (c, f)))
            .collect::<Result<Vec<_>, _>>()?;
        for r in 0..batch.num_rows() {
            rows.push(
                formatters
                    .iter()
                    .map(|(column, f)| {
                        (!column.is_null(r)).then(|| {
                            f.value(r)
                                .to_string()
                                .chars()
                                .take(SAMPLE_VALUE_MAX)
                                .collect()
                        })
                    })
                    .collect(),
            );
        }
    }
    Ok((names, rows))
}

/// What a rewrite left.
pub struct Rewritten {
    pub bytes: u64,
    pub rows: u64,
    pub removed: u64,
    pub sha256: String,
}

/// Whether a file holds a target row. Reads the target columns only.
pub async fn has_match(
    store: &S3Store,
    key: &str,
    size: u64,
    targets: &Targets,
) -> ParquetResult<bool> {
    let reader = S3Reader {
        store: store.clone(),
        key: key.to_string(),
        size,
    };
    let builder = ParquetRecordBatchStreamBuilder::new(reader).await?;
    let mut needed = HashSet::new();
    for reader in targets.keys() {
        needed.extend(reader.columns()?);
    }
    let roots: Vec<usize> = builder
        .schema()
        .fields()
        .iter()
        .enumerate()
        .filter(|(_, f)| needed.contains(f.name()))
        .map(|(i, _)| i)
        .collect();
    if roots.is_empty() {
        return Ok(false);
    }
    let mask = ProjectionMask::roots(builder.parquet_schema(), roots);
    let mut stream = builder.with_projection(mask).build()?;
    while let Some(batch) = stream.try_next().await? {
        if matches(&batch, targets)?.contains(&true) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Copies a file to `new_key` without its target rows, in a stream.
pub async fn rewrite_without(
    store: &S3Store,
    key: &str,
    size: u64,
    new_key: &str,
    targets: &Targets,
) -> ParquetResult<Rewritten> {
    let reader = S3Reader {
        store: store.clone(),
        key: key.to_string(),
        size,
    };
    let builder = ParquetRecordBatchStreamBuilder::new(reader).await?;
    let schema = builder.schema().clone();
    let mut stream = builder.build()?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::default()))
        .build();
    let upload = store
        .writer(new_key)
        .await
        .map_err(|e| ParquetError::General(e.to_string()))?;
    let mut writer = AsyncArrowWriter::try_new(S3Sink::new(upload), schema, Some(properties))?;
    let (mut rows, mut removed) = (0u64, 0u64);
    let copied: ParquetResult<()> = async {
        while let Some(batch) = stream.try_next().await? {
            let kept = without(&batch, targets)?;
            rows += kept.num_rows() as u64;
            removed += (batch.num_rows() - kept.num_rows()) as u64;
            writer.write(&kept).await?;
            if writer.in_progress_size() > super::ROW_GROUP_BYTES {
                writer.flush().await?;
            }
        }
        writer.finish().await?;
        Ok(())
    }
    .await;
    let sink = writer.into_inner();
    if let Err(e) = copied {
        sink.abort().await;
        return Err(e);
    }
    let bytes = sink.bytes;
    Ok(Rewritten {
        bytes,
        rows,
        removed,
        sha256: sink.sha256(),
    })
}

/// The columns of a file, from its footer.
pub async fn schema(
    store: &S3Store,
    key: &str,
    size: u64,
) -> ParquetResult<arrow_schema::SchemaRef> {
    let reader = S3Reader {
        store: store.clone(),
        key: key.to_string(),
        size,
    };
    Ok(ParquetRecordBatchStreamBuilder::new(reader)
        .await?
        .schema()
        .clone())
}

/// The batches of a file, in a stream.
pub async fn batches(
    store: &S3Store,
    key: &str,
    size: u64,
) -> ParquetResult<impl futures_util::Stream<Item = ParquetResult<RecordBatch>> + Unpin> {
    let reader = S3Reader {
        store: store.clone(),
        key: key.to_string(),
        size,
    };
    ParquetRecordBatchStreamBuilder::new(reader).await?.build()
}

/// Records of a batch as an import reads them: values as text, a null absent.
pub fn records(batch: &RecordBatch) -> ParquetResult<Vec<serde_json::Value>> {
    let options = FormatOptions::default();
    let schema = batch.schema();
    let formatters = batch
        .columns()
        .iter()
        .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).map(|f| (c, f)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((0..batch.num_rows())
        .map(|r| {
            let mut row = serde_json::Map::with_capacity(formatters.len());
            for (field, (column, f)) in schema.fields().iter().zip(&formatters) {
                if !column.is_null(r) {
                    row.insert(field.name().clone(), f.value(r).to_string().into());
                }
            }
            serde_json::Value::Object(row)
        })
        .collect())
}
