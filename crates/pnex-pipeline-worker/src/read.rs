//! The `read` and `unpack` steps (pipelines.md §3.18, D1299): the server says
//! where the bytes of a file are, this decodes them and writes a working file.
//! The decoders block: they run on their own thread, fed by ranges and emptied
//! through a channel, so that neither side holds more than a few batches.

use std::io::{Error, Result as IoResult, Write};
use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use datafusion::arrow::array::RecordBatch;
use datafusion::parquet::arrow::async_writer::AsyncArrowWriter;
use datafusion::parquet::basic::{Compression, ZstdLevel};
use datafusion::parquet::file::properties::WriterProperties;
use object_store::aws::AmazonS3;
use object_store::buffered::BufWriter;
use object_store::path::Path as StorePath;
use object_store::ObjectStoreExt;
use pnex_core::err_codes;
use pnex_pipeline_read::{self as reader, Done, File, Object, ReadJob, Source, UnpackJob};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use super::step::{Queued, Written, RESULT_MAX_BYTES};
use super::{Failure, Sink, Worker};

/// Tries of one range before the step stops.
const TRIES: u32 = 4;
/// A signed address that sends nothing for this long is cut.
const STALL: Duration = Duration::from_secs(60);
/// Part of the multipart upload of an unpacked archive: an object holds 10 000
/// parts at most, so 640 GB.
const UPLOAD_PART: usize = 64 * 1024 * 1024;

/// A reader's failure keeps its code: the server gives it to the run as its
/// own step's.
fn of(f: reader::Failure) -> Failure {
    Failure::new(f.code, f.args)
}

/// Why a range was not read, and whether asking again may help.
struct Cut(String, bool);

/// A file of a job, read by ranges from where its segments are.
#[derive(Clone)]
struct Remote {
    file: Arc<File>,
    store: Arc<AmazonS3>,
    http: reqwest::Client,
    runtime: Handle,
}

impl Remote {
    async fn get(&self, object: &Object, range: std::ops::Range<u64>) -> Result<Bytes, Cut> {
        let url = match object {
            Object::Key(key) => {
                return self
                    .store
                    .get_range(&StorePath::from(key.as_str()), range)
                    .await
                    .map_err(|e| Cut(e.to_string(), false))
            }
            Object::Url(url) => url,
        };
        let sent = self
            .http
            .get(url)
            .header(
                reqwest::header::RANGE,
                format!("bytes={}-{}", range.start, range.end - 1),
            )
            .send()
            .await
            // The address carries its signature: never in a log.
            .map_err(|e| Cut(e.without_url().to_string(), true))?;
        let status = sent.status();
        if status != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(Cut(
                format!("signed address: {status}"),
                status.is_server_error(),
            ));
        }
        sent.bytes()
            .await
            .map_err(|e| Cut(e.without_url().to_string(), true))
    }

    async fn piece(&self, at: u64, len: u64) -> IoResult<Bytes> {
        let (segment, range) = reader::place(&self.file.segments, at, len)?;
        let want = range.end - range.start;
        let mut tried = 0;
        loop {
            tried += 1;
            let cut = match self.get(&segment.object, range.clone()).await {
                Ok(b) if b.len() as u64 == want => return Ok(b),
                Ok(_) => Cut("short read".into(), true),
                Err(c) => c,
            };
            if !cut.1 || tried >= TRIES {
                tracing::warn!("pipeline file not read: {}", cut.0);
                return Err(Error::other("range not read"));
            }
            tokio::time::sleep(Duration::from_millis(250 << tried)).await;
        }
    }
}

impl Source for Remote {
    fn len(&self) -> u64 {
        self.file.bytes
    }

    fn range(&self, from: u64, len: u64) -> IoResult<Bytes> {
        let end = self.file.bytes.min(from.saturating_add(len));
        if from >= end {
            return Ok(Bytes::new());
        }
        self.runtime.block_on(async {
            let first = self.piece(from, end - from).await?;
            if first.len() as u64 == end - from {
                return Ok(first);
            }
            let mut out = BytesMut::from(first);
            while from + (out.len() as u64) < end {
                let at = from + out.len() as u64;
                match self.piece(at, end - at).await {
                    Ok(b) => out.extend_from_slice(&b),
                    // Reading ahead met a segment this job does not have: what
                    // is held may be enough.
                    Err(_) if reader::place(&self.file.segments, at, 1).is_err() => break,
                    Err(e) => return Err(e),
                }
            }
            Ok(out.freeze())
        })
    }
}

/// The unpacked bytes, handed to the upload.
struct Pipe(mpsc::Sender<Bytes>);

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
        self.0
            .blocking_send(Bytes::copy_from_slice(buf))
            .map_err(|_| Error::other("upload stopped"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> IoResult<()> {
        Ok(())
    }
}

impl Worker {
    fn remote(&self, file: File) -> Result<Remote, Failure> {
        Ok(Remote {
            file: Arc::new(file),
            store: self.store.clone(),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(STALL)
                // A signed address answers itself: nowhere else to go.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(Failure::storage)?,
            runtime: Handle::current(),
        })
    }

    /// The typed rows of the job's files as one working file; none when no row
    /// is kept. Its result says what each file's slice read.
    pub(crate) async fn read_rows(&self, q: &Queued) -> Result<Written, Failure> {
        let job: ReadJob =
            serde_json::from_value(Value::Object(q.settings.clone())).map_err(Failure::storage)?;
        let files = job
            .files
            .into_iter()
            .map(|f| self.remote(f))
            .collect::<Result<Vec<_>, _>>()?;
        let step = job.read;
        let (tx, mut rx) = mpsc::channel::<RecordBatch>(2);
        let decode = tokio::task::spawn_blocking(move || -> Result<Vec<Done>, reader::Failure> {
            let mut done = Vec::new();
            for f in &files {
                let mut out = |b| {
                    // The other side stopped first: its failure is the cause.
                    tx.blocking_send(b)
                        .map_err(|_| reader::fail("storage", json!({ "what": "batches" })))
                };
                done.push(reader::read(
                    &step,
                    &f.file.cols,
                    f,
                    f.file.slice,
                    &mut out,
                )?);
            }
            Ok(done)
        });
        let mut writer: Option<AsyncArrowWriter<Sink>> = None;
        let mut rows = 0u64;
        let wrote = async {
            while let Some(b) = rx.recv().await {
                rows += b.num_rows() as u64;
                let w = match &mut writer {
                    Some(w) => w,
                    None => {
                        let properties = WriterProperties::builder()
                            .set_compression(Compression::ZSTD(ZstdLevel::default()))
                            .build();
                        let sink = Sink {
                            writer: BufWriter::new(
                                self.store.clone(),
                                StorePath::from(q.output_key.as_str()),
                            ),
                            hash: Sha256::new(),
                            bytes: 0,
                        };
                        writer.insert(
                            AsyncArrowWriter::try_new(sink, b.schema(), Some(properties))
                                .map_err(Failure::storage)?,
                        )
                    }
                };
                w.write(&b).await.map_err(Failure::storage)?;
                if w.bytes_written() as u64 > RESULT_MAX_BYTES {
                    return Err(Failure::new(
                        err_codes::DATASET_QUOTA,
                        json!({ "max": RESULT_MAX_BYTES }),
                    ));
                }
            }
            Ok(())
        }
        .await;
        drop(rx);
        let decoded = decode.await.map_err(Failure::storage)?.map_err(of);
        let done = match wrote.and(decoded) {
            Ok(done) => done,
            Err(f) => {
                if let Some(w) = writer {
                    if let Err(e) = w.into_inner().writer.abort().await {
                        tracing::debug!("pipeline step upload not aborted: {e}");
                    }
                }
                return Err(f);
            }
        };
        let result = Some(json!({ "done": done }));
        let Some(mut w) = writer else {
            return Ok(Written {
                rows,
                bytes: 0,
                sha256: None,
                result,
            });
        };
        w.finish().await.map_err(Failure::storage)?;
        Ok(Written {
            result,
            ..Written::of(rows, w.into_inner())
        })
    }

    /// The entries of an archive as one object, one after the other. Its result
    /// says the place of each.
    pub(crate) async fn unpack_entries(&self, q: &Queued) -> Result<Written, Failure> {
        let job: UnpackJob =
            serde_json::from_value(Value::Object(q.settings.clone())).map_err(Failure::storage)?;
        let file = self.remote(job.file)?;
        let (tx, mut rx) = mpsc::channel::<Bytes>(16);
        let unpacked = tokio::task::spawn_blocking(move || {
            reader::unpack(&job.unpack, &job.name, &file, job.max, &mut Pipe(tx))
        });
        let mut up = BufWriter::with_capacity(
            self.store.clone(),
            StorePath::from(q.output_key.as_str()),
            UPLOAD_PART,
        );
        let mut bytes = 0u64;
        let sent = async {
            while let Some(b) = rx.recv().await {
                bytes += b.len() as u64;
                up.write_all(&b).await.map_err(Failure::storage)?;
            }
            Ok(())
        }
        .await;
        drop(rx);
        let entries = match sent.and(unpacked.await.map_err(Failure::storage)?.map_err(of)) {
            Ok(entries) => entries,
            Err(f) => {
                if let Err(e) = up.abort().await {
                    tracing::debug!("archive upload not aborted: {e}");
                }
                return Err(f);
            }
        };
        up.shutdown().await.map_err(Failure::storage)?;
        Ok(Written {
            rows: entries.len() as u64,
            bytes,
            sha256: None,
            result: Some(json!({ "entries": entries })),
        })
    }
}
