//! The `read`, `extract` and `unpack` steps (large-volume.md §3.18, D1299): the server says
//! where the bytes of a file are, this decodes them and writes a working file.
//! The decoders block: they run on their own thread, fed by ranges and emptied
//! through a channel, so that neither side holds more than a few batches.

use std::io::{Error, Result as IoResult, Write};
use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use datafusion::arrow::array::{ArrayRef, RecordBatch, StringArray};
use object_store::aws::AmazonS3;
use object_store::buffered::BufWriter;
use object_store::path::Path as StorePath;
use object_store::ObjectStoreExt;
use pnex_pipeline_read::{
    self as reader, Done, Emit, ExtractJob, File, Object, ReadJob, Source, UnpackJob,
};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use super::step::{Files, Queued, Written};
use super::{Failure, Worker};

/// Tries of one range before the step stops.
const TRIES: u32 = 4;
/// A signed address that sends nothing for this long is cut.
const STALL: Duration = Duration::from_secs(60);
/// Part of the multipart upload of an unpacked archive.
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

/// Rows as JSON texts in one column.
fn json_rows(rows: Vec<reader::Cols>) -> Result<RecordBatch, reader::Failure> {
    let texts = rows.into_iter().map(|r| Value::Object(r).to_string());
    let column: ArrayRef = Arc::new(StringArray::from_iter_values(texts));
    RecordBatch::try_from_iter([("row", column)])
        .map_err(|_| reader::fail("unreadable", json!({ "what": "batch" })))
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
        let step = job.read;
        self.decoded(q, job.files, move |files, out| {
            let mut done = Vec::new();
            for f in files {
                let mut out = |b| out(b);
                let read = reader::read(&step, &f.file.cols, f, f.file.slice, &mut out)?;
                done.push(read);
            }
            Ok(done)
        })
        .await
    }

    /// The rows drawn from the job's pages and documents.
    pub(crate) async fn extract_rows(&self, q: &Queued) -> Result<Written, Failure> {
        let job: ExtractJob =
            serde_json::from_value(Value::Object(q.settings.clone())).map_err(Failure::storage)?;
        let step = job.extract;
        self.decoded(q, job.files, move |files, out| {
            let mut best = Vec::new();
            for f in files {
                let rows = reader::extract(&step, &f.file.cols, f)?;
                if step.latest_by.is_some() {
                    best.extend(rows);
                    best = reader::latest(&step, best);
                } else if !rows.is_empty() {
                    out(json_rows(rows)?)?;
                }
            }
            if !best.is_empty() {
                out(json_rows(best)?)?;
            }
            Ok(Vec::new())
        })
        .await
    }

    /// What `decode` gives of `files`, on its own thread, as working files.
    async fn decoded<F>(&self, q: &Queued, files: Vec<File>, decode: F) -> Result<Written, Failure>
    where
        F: FnOnce(&[Remote], &mut Emit) -> Result<Vec<Done>, reader::Failure> + Send + 'static,
    {
        let files = files
            .into_iter()
            .map(|f| self.remote(f))
            .collect::<Result<Vec<_>, _>>()?;
        let (tx, mut rx) = mpsc::channel::<RecordBatch>(2);
        let decode = tokio::task::spawn_blocking(move || {
            decode(&files, &mut |b| {
                // The other side stopped first: its failure is the cause.
                tx.blocking_send(b)
                    .map_err(|_| reader::fail("storage", json!({ "what": "batches" })))
            })
        });
        let mut out = Files::new(self, q);
        let mut wrote = Ok(());
        while let (true, Some(b)) = (wrote.is_ok(), rx.recv().await) {
            wrote = out.write(&b).await;
        }
        drop(rx);
        let decoded = decode.await.map_err(Failure::storage)?.map_err(of);
        match wrote.and(decoded) {
            Ok(done) => out.finish(json!({ "done": done })).await,
            Err(f) => {
                out.abort().await;
                Err(f)
            }
        }
    }

    /// The entries of the archives, one after the other in objects of `part`
    /// bytes. Its result says the place of each, as if they were one, by archive.
    pub(crate) async fn unpack_entries(&self, q: &Queued) -> Result<Written, Failure> {
        let job: UnpackJob =
            serde_json::from_value(Value::Object(q.settings.clone())).map_err(Failure::storage)?;
        let archives = job
            .archives
            .into_iter()
            .map(|(name, f)| Ok((name, self.remote(f)?)))
            .collect::<Result<Vec<_>, Failure>>()?;
        let part = job.part.max(1);
        let (tx, mut rx) = mpsc::channel::<Bytes>(16);
        let unpacked = tokio::task::spawn_blocking(move || {
            let (mut all, mut at) = (Vec::with_capacity(archives.len()), 0);
            let mut out = Pipe(tx);
            for (name, file) in &archives {
                let mut entries = reader::unpack(&job.unpack, name, file, job.max - at, &mut out)?;
                let start = at;
                for e in &mut entries {
                    e.at += start;
                    at = e.at + e.bytes;
                }
                all.push(entries);
            }
            Ok::<_, reader::Failure>(all)
        });
        let open =
            |n: usize| BufWriter::with_capacity(self.store.clone(), q.output(n), UPLOAD_PART);
        let (mut up, mut n) = (open(0), 0);
        let (mut bytes, mut held) = (0u64, 0u64);
        let sent = async {
            while let Some(mut b) = rx.recv().await {
                while !b.is_empty() {
                    if held == part {
                        up.shutdown().await.map_err(Failure::storage)?;
                        n += 1;
                        (up, held) = (open(n), 0);
                    }
                    let here = b.split_to(b.len().min((part - held) as usize));
                    up.write_all(&here).await.map_err(Failure::storage)?;
                    held += here.len() as u64;
                    bytes += here.len() as u64;
                }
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
                for n in 0..n {
                    if let Err(e) = self.store.delete(&q.output(n)).await {
                        tracing::debug!("archive object not deleted: {e}");
                    }
                }
                return Err(f);
            }
        };
        up.shutdown().await.map_err(Failure::storage)?;
        Ok(Written {
            rows: entries.iter().map(Vec::len).sum::<usize>() as u64,
            bytes,
            sha256: None,
            result: Some(json!({ "entries": entries })),
        })
    }
}
