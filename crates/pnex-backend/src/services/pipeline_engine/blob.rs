//! Files and tables of a run (pipelines.md D935, large-volume.md §3.18). A body is in memory
//! while small, else objects of the store: nothing goes to the server's disk.
//! A file goes with the last row that holds it.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use arrow_array::{ArrayRef, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use pnex_pipeline_read::{Chunks, Object, Segment, Source};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::raw::RawFile;
use super::{fail, Failure, Row};
use crate::services::artifact_store::S3Store;

const HASH_BYTES: u64 = 8 * 1024 * 1024;

fn unread(e: impl std::fmt::Display) -> Failure {
    tracing::warn!(error = %e, "pipeline file not read");
    fail("storage", json!({ "what": "file" }))
}

/// An object a step wrote for the next ones, under the org's
/// `pipeline-steps/`. Gone with its last holder.
pub struct Stored {
    store: S3Store,
    pub key: String,
    runtime: tokio::runtime::Handle,
}

impl std::fmt::Debug for Stored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Stored({})", self.key)
    }
}

impl Stored {
    /// Takes charge of `key`, written or about to be.
    pub fn new(store: &S3Store, key: String) -> Self {
        Stored {
            store: store.clone(),
            key,
            runtime: tokio::runtime::Handle::current(),
        }
    }

    fn range(&self, range: Range<u64>) -> std::io::Result<Bytes> {
        self.runtime
            .block_on(self.store.get_range(&self.key, range))
            .map_err(std::io::Error::other)
    }
}

impl Drop for Stored {
    fn drop(&mut self) {
        let (store, key) = (self.store.clone(), std::mem::take(&mut self.key));
        self.runtime.spawn(async move {
            if let Err(e) = store.delete_key(&key).await {
                tracing::debug!(key, error = %e, "pipeline step file not deleted");
            }
        });
    }
}

/// The file of a row. Its bytes are read on a blocking thread, unless it is in
/// memory.
#[derive(Debug, Clone)]
pub enum Blob {
    Mem(Bytes),
    /// A fetched body kept in the object store.
    Raw(Arc<RawFile>),
    /// An entry of an unpacked archive: `len` bytes at `at`.
    Entry {
        object: Arc<Stored>,
        at: u64,
        len: u64,
    },
    /// A file published in parts.
    Joined(Vec<Blob>),
}

impl Blob {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        match self {
            Blob::Mem(b) => b.len() as u64,
            Blob::Raw(f) => f.len(),
            Blob::Entry { len, .. } => *len,
            Blob::Joined(parts) => parts.iter().map(Blob::len).sum(),
        }
    }

    /// The whole file, refused past `cap` bytes (a page, a JSON document).
    pub fn bytes(&self, cap: u64) -> Result<Bytes, Failure> {
        if self.len() > cap {
            return Err(fail("too_large", json!({ "max": cap })));
        }
        self.range(0, self.len()).map_err(unread)
    }

    /// Tells two files apart without reading a raw one again (D1305).
    pub fn fingerprint(&self) -> Result<String, Failure> {
        match self {
            Blob::Raw(f) => Ok(f.fingerprint.clone()),
            _ => self.sha256(),
        }
    }

    pub fn sha256(&self) -> Result<String, Failure> {
        let (mut h, mut at) = (Sha256::new(), 0);
        while at < self.len() {
            let b = self.range(at, HASH_BYTES).map_err(unread)?;
            if b.is_empty() {
                return Err(unread("short file"));
            }
            h.update(&b);
            at += b.len() as u64;
        }
        Ok(hex::encode(h.finalize()))
    }

    /// Names the bytes of this file: two files of one name hold the same.
    pub fn identity(&self) -> Result<String, Failure> {
        Ok(match self {
            Blob::Entry { object, at, len } => format!("{}:{at}:{len}", object.key),
            Blob::Joined(parts) => parts
                .iter()
                .map(Blob::identity)
                .collect::<Result<Vec<_>, _>>()?
                .join("+"),
            _ => self.fingerprint()?,
        })
    }

    /// Where a worker finds the bytes `needs` of this file. What is in memory
    /// is added to `inline`, an object the caller writes at `key`.
    pub async fn segments(
        &self,
        needs: &[Range<u64>],
        key: &str,
        inline: &mut Vec<u8>,
    ) -> Result<Vec<Segment>, Failure> {
        let whole = std::slice::from_ref(self);
        let parts = match self {
            Blob::Joined(parts) => parts.as_slice(),
            _ => whole,
        };
        let (mut out, mut from) = (Vec::new(), 0);
        for p in parts {
            let asked = |r: &Range<u64>| needs.iter().any(|n| n.start < r.end && r.start < n.end);
            let here = from..from + p.len();
            match p {
                _ if here.is_empty() || !asked(&here) => {}
                Blob::Mem(b) => {
                    out.push(Segment {
                        from,
                        bytes: b.len() as u64,
                        at: inline.len() as u64,
                        object: Object::Key(key.to_string()),
                    });
                    inline.extend_from_slice(b);
                }
                Blob::Entry { object, at, len } => out.push(Segment {
                    from,
                    bytes: *len,
                    at: *at,
                    object: Object::Key(object.key.clone()),
                }),
                Blob::Raw(f) => {
                    for mut r in f.places() {
                        r = from + r.start..from + r.end;
                        if asked(&r) {
                            out.push(Segment {
                                from: r.start,
                                bytes: r.end - r.start,
                                at: 0,
                                object: Object::Url(f.signed(r.start - from).await?),
                            });
                        }
                    }
                }
                Blob::Joined(_) => return Err(unread("parts of parts")),
            }
            from = here.end;
        }
        Ok(out)
    }
}

impl Source for Blob {
    fn len(&self) -> u64 {
        Blob::len(self)
    }

    fn range(&self, from: u64, len: u64) -> std::io::Result<Bytes> {
        match self {
            Blob::Mem(b) => b.range(from, len),
            Blob::Raw(f) => f.range_blocking(from, len),
            Blob::Entry { object, at, len: n } => {
                let end = (*n).min(from.saturating_add(len));
                if from >= end {
                    return Ok(Bytes::new());
                }
                object.range(at + from..at + end)
            }
            Blob::Joined(parts) => {
                // Cut at the end of a part: the reader asks for the rest.
                let mut start = 0;
                for p in parts {
                    if from < start + p.len() {
                        let first = p.range(from - start, len)?;
                        let got = first.len() as u64;
                        if got == len || from + got == self.len() || got == 0 {
                            return Ok(first);
                        }
                        let rest = Source::range(self, from + got, len - got)?;
                        return Ok([first, rest].concat().into());
                    }
                    start += p.len();
                }
                Ok(Bytes::new())
            }
        }
    }
}

/// Typed rows: a file the worker wrote, or a few batches in memory.
#[derive(Debug)]
pub struct Batches {
    pub schema: SchemaRef,
    pub rows: u64,
    body: Body,
}

#[derive(Debug)]
enum Body {
    Mem(Vec<RecordBatch>),
    Stored(Blob),
}

impl Batches {
    pub fn of(schema: SchemaRef, batches: Vec<RecordBatch>) -> Arc<Batches> {
        Arc::new(Batches {
            schema,
            rows: batches.iter().map(|b| b.num_rows() as u64).sum(),
            body: Body::Mem(batches),
        })
    }

    /// A Parquet file the worker wrote.
    pub fn stored(object: Stored, schema: SchemaRef, rows: u64, bytes: u64) -> Arc<Batches> {
        Arc::new(Batches {
            schema,
            rows,
            body: Body::Stored(Blob::Entry {
                object: Arc::new(object),
                at: 0,
                len: bytes,
            }),
        })
    }

    /// The key of its file, when the worker can read it there.
    pub fn key(&self) -> Option<&str> {
        match &self.body {
            Body::Stored(Blob::Entry { object, .. }) => Some(&object.key),
            _ => None,
        }
    }

    /// The batches, one at a time. On a blocking thread.
    pub fn read(
        &self,
    ) -> Result<Box<dyn Iterator<Item = Result<RecordBatch, Failure>> + Send>, Failure> {
        Ok(match &self.body {
            Body::Mem(b) => Box::new(b.clone().into_iter().map(Ok)),
            Body::Stored(f) => Box::new(
                ParquetRecordBatchReaderBuilder::try_new(Chunks(f.clone()))
                    .and_then(|b| b.build())
                    .map_err(unread)?
                    .map(|b| b.map_err(unread)),
            ),
        })
    }
}

/// The batches of a table in memory; none without a batch.
pub fn table(batches: Vec<RecordBatch>) -> Vec<Arc<Batches>> {
    match batches.first() {
        Some(b) => vec![Batches::of(b.schema(), batches)],
        None => Vec::new(),
    }
}

/// A table of rows as it is: every column as text.
pub fn rows_batch(rows: &[Row]) -> Result<Vec<Arc<Batches>>, Failure> {
    let mut names: Vec<&String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for k in rows.iter().flat_map(|r| r.cols.keys()) {
        if seen.insert(k) {
            names.push(k);
        }
    }
    if rows.is_empty() || names.is_empty() {
        return Ok(Vec::new());
    }
    let fields: Vec<Field> = names
        .iter()
        .map(|n| Field::new(n.as_str(), DataType::Utf8, true))
        .collect();
    let arrays = names
        .iter()
        .map(|n| {
            let cells: Vec<Option<String>> = rows.iter().map(|r| r.text(n)).collect();
            Arc::new(StringArray::from(cells)) as ArrayRef
        })
        .collect();
    let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays)
        .map_err(|_| fail("unreadable", json!({ "what": "batch" })))?;
    Ok(table(vec![batch]))
}

/// The start of a file as text, for a probe.
pub fn head(file: &Blob, bytes: usize) -> Result<Cow<'static, str>, Failure> {
    let got = file.range(0, bytes as u64).map_err(unread)?;
    Ok(String::from_utf8_lossy(&got).into_owned().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_in_parts_reads_as_one() {
        let f = Blob::Joined(
            ["ab", "", "cde", "f"]
                .map(|t| Blob::Mem(Bytes::from_static(t.as_bytes())))
                .to_vec(),
        );
        assert_eq!(f.bytes(6).unwrap(), "abcdef");
        assert_eq!(f.range(1, 3).unwrap(), "bcd");
        assert_eq!(f.range(4, 50).unwrap(), "ef");
        assert!(f.range(6, 1).unwrap().is_empty());
        assert_eq!(f.bytes(5).unwrap_err().code, "too_large");
        let whole = Blob::Mem(Bytes::from_static(b"abcdef"));
        assert_eq!(f.sha256().unwrap(), whole.sha256().unwrap());
    }

    #[tokio::test]
    async fn a_worker_gets_only_the_parts_it_needs() {
        let f = Blob::Joined(
            ["ab", "cde", "f"]
                .map(|t| Blob::Mem(Bytes::from_static(t.as_bytes())))
                .to_vec(),
        );
        let mut inline = b"--".to_vec();
        let got = f.segments(&[0..1, 5..6], "k", &mut inline).await.unwrap();
        let places: Vec<_> = got.iter().map(|s| (s.from, s.bytes, s.at)).collect();
        assert_eq!(
            (places, &*inline),
            (vec![(0, 2, 2), (5, 1, 4)], &b"--abf"[..])
        );
    }
}
