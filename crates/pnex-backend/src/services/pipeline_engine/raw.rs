//! Raw files (pipelines.md §3.18, D1297, D1309): the bytes of a source go to
//! the object store as they come, in parts, never decoded nor written to the
//! local disk. A collection cut by the network or a restart goes on from the
//! last part kept, when the source allows it.

use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use reqwest::{header, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::blob::Blob;
use super::{fail, Failure};
use crate::services::artifact_store::S3Store;

/// Bytes of a part: what one collection holds in memory.
pub const PART_BYTES: usize = 64 * 1024 * 1024;
/// A body up to this size stays in memory.
pub const IN_MEMORY: usize = 4 * 1024 * 1024;
/// A collection whose holder is silent this long is free to take: longer than
/// a read may stall (120 s) plus a beat.
const STALE_SECS: i64 = 180;
const BEAT: Duration = Duration::from_secs(30);
/// Cuts in a row without [`PROGRESS`] between them before a collection stops.
const CUTS_MAX: u32 = 5;
const PROGRESS: u64 = 1024 * 1024;
/// Times a collection starts again from zero: a source that changed, or that
/// refuses ranges.
const RESTARTS_MAX: u32 = 2;
/// An object nobody holds any more is removed after this many hours.
// shortcut: also bounds a run that still reads a finished object, tie it to the run's row once one may last over 2 days.
const ABANDONED_HOURS: i32 = 48;

/// Where the raw files of a run go.
#[derive(Clone)]
pub struct Zone {
    pub db: DatabaseConnection,
    pub store: S3Store,
    pub org: i64,
    pub pipeline: String,
    pub part_bytes: usize,
}

impl std::fmt::Debug for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Zone(org {}, {})", self.org, self.pipeline)
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DbBackend::Postgres, sql, values)
}

fn storage(e: impl std::fmt::Display) -> Failure {
    tracing::warn!(error = %e, "raw file not kept or read");
    fail("storage", json!({ "what": "raw file" }))
}

fn part_key(org: i64, id: Uuid, n: usize) -> String {
    format!("org_{org}/datasets/_raw/{id}/{n:06}")
}

#[derive(Debug, Clone, PartialEq)]
struct Part {
    bytes: u64,
    sha256: String,
}

/// A finished raw file. Its objects go with the last row that holds it.
pub struct RawFile {
    zone: Zone,
    id: Uuid,
    part_bytes: u64,
    len: u64,
    /// Sha256 of the parts' sha256 (D1305).
    pub fingerprint: String,
    runtime: tokio::runtime::Handle,
}

impl std::fmt::Debug for RawFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RawFile({}, {} bytes)", self.id, self.len)
    }
}

impl Drop for RawFile {
    fn drop(&mut self) {
        let (zone, id) = (self.zone.clone(), self.id);
        // Lost with the process: the sweep removes it.
        self.runtime.spawn(async move {
            if let Err(e) = remove(&zone.db, &zone.store, zone.org, id).await {
                tracing::warn!(%id, error = %e, "raw file left to the sweep");
            }
        });
    }
}

impl RawFile {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Bytes `from..from + len`, cut at the end of the file.
    pub async fn range(&self, from: u64, len: u64) -> Result<Bytes, String> {
        let end = self.len.min(from.saturating_add(len));
        let mut out = bytes::BytesMut::new();
        let mut at = from;
        while at < end {
            let n = at / self.part_bytes;
            let start = n * self.part_bytes;
            let stop = end.min(start + self.part_bytes);
            let key = part_key(self.zone.org, self.id, n as usize);
            let got = self
                .zone
                .store
                .get_range(&key, at - start..stop - start)
                .await?;
            if got.len() as u64 != stop - at {
                return Err(format!("S3 get {key}: short read"));
            }
            // One part: no copy.
            if at == from && stop == end {
                return Ok(got);
            }
            out.extend_from_slice(&got);
            at = stop;
        }
        Ok(out.freeze())
    }

    /// [`Self::range`] for a decoder, off the async threads.
    pub fn range_blocking(&self, from: u64, len: u64) -> std::io::Result<Bytes> {
        self.runtime
            .block_on(self.range(from, len))
            .map_err(std::io::Error::other)
    }

    pub fn reader(self: &Arc<Self>) -> RawReader {
        RawReader {
            file: self.clone(),
            at: 0,
            held: Bytes::new(),
            held_at: 0,
            ahead: READ_FIRST,
        }
    }
}

const READ_FIRST: u64 = 256 * 1024;
const READ_MOST: u64 = 8 * 1024 * 1024;

/// Reads a raw file by ranges, larger as the reading goes on in a line. For
/// blocking threads only.
pub struct RawReader {
    file: Arc<RawFile>,
    at: u64,
    held: Bytes,
    held_at: u64,
    ahead: u64,
}

impl Read for RawReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.file.len || out.is_empty() {
            return Ok(0);
        }
        let held_end = self.held_at + self.held.len() as u64;
        if self.at < self.held_at || self.at >= held_end {
            self.ahead = if self.at == held_end {
                (self.ahead * 2).min(READ_MOST)
            } else {
                READ_FIRST
            };
            self.held = self.file.range_blocking(self.at, self.ahead)?;
            self.held_at = self.at;
        }
        let from = (self.at - self.held_at) as usize;
        let n = out.len().min(self.held.len() - from);
        out[..n].copy_from_slice(&self.held[from..from + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for RawReader {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.file.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

/// A Parquet file is read by its footer, then the ranges of the columns asked.
pub struct RawChunks(pub Arc<RawFile>);

impl parquet::file::reader::Length for RawChunks {
    fn len(&self) -> u64 {
        self.0.len
    }
}

impl parquet::file::reader::ChunkReader for RawChunks {
    type T = RawReader;

    fn get_read(&self, start: u64) -> parquet::errors::Result<RawReader> {
        let mut r = self.0.reader();
        r.at = start;
        Ok(r)
    }

    fn get_bytes(&self, start: u64, length: usize) -> parquet::errors::Result<Bytes> {
        let got = self.0.range_blocking(start, length as u64)?;
        if got.len() != length {
            return Err(parquet::errors::ParquetError::EOF("raw file".into()));
        }
        Ok(got)
    }
}

/// A body being kept: its parts stored so far and the one in memory.
pub struct Collector {
    zone: Option<Zone>,
    url: String,
    max: u64,
    /// Set once the first part is stored.
    id: Option<Uuid>,
    holder: Uuid,
    part_bytes: usize,
    parts: Vec<Part>,
    stored: u64,
    buf: Vec<u8>,
    validator: Option<String>,
    beat: Instant,
}

impl Drop for Collector {
    /// A collection stopped halfway: with a validator its parts wait for the
    /// next run, without one nothing can use them.
    fn drop(&mut self) {
        let (Some(zone), Some(id), None) = (self.zone.take(), self.id, &self.validator) else {
            return;
        };
        // Outside the runtime or lost with the process: the sweep removes it.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Err(e) = remove(&zone.db, &zone.store, zone.org, id).await {
                    tracing::warn!(%id, error = %e, "raw file left to the sweep");
                }
            });
        }
    }
}

impl Collector {
    /// `zone`: `None` only where a body is small (a token, a test).
    pub fn new(zone: Option<&Zone>, url: &str, max: u64) -> Self {
        Collector {
            part_bytes: zone.map_or(PART_BYTES, |z| z.part_bytes),
            zone: zone.cloned(),
            url: url.to_string(),
            max,
            id: None,
            holder: Uuid::new_v4(),
            parts: Vec::new(),
            stored: 0,
            buf: Vec::new(),
            validator: None,
            beat: Instant::now(),
        }
    }

    /// Bytes received so far, stored or not.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.stored + self.buf.len() as u64
    }

    /// Takes the collection of the same address an earlier run left open.
    async fn take_over(&mut self) -> Result<(), Failure> {
        let Some(zone) = &self.zone else {
            return Ok(());
        };
        let found = zone
            .db
            .query_one_raw(stmt(
                "UPDATE pipeline_raw_objects SET holder = $4, beat_at = now() WHERE id = ( \
                   SELECT id FROM pipeline_raw_objects \
                   WHERE org_id = $1 AND pipeline = $2 AND url = $3 AND state = 'open' \
                     AND validator IS NOT NULL AND part_bytes = $5 \
                     AND (holder IS NULL OR beat_at < now() - make_interval(secs => $6::int)) \
                   ORDER BY created_at DESC LIMIT 1 FOR UPDATE SKIP LOCKED) \
                 RETURNING id, validator",
                vec![
                    zone.org.into(),
                    zone.pipeline.clone().into(),
                    self.url.clone().into(),
                    self.holder.into(),
                    (self.part_bytes as i64).into(),
                    (STALE_SECS as i32).into(),
                ],
            ))
            .await
            .map_err(storage)?;
        let Some(row) = found else {
            return Ok(());
        };
        let id: Uuid = row.try_get("", "id").map_err(storage)?;
        let parts = parts_of(&zone.db, id).await?;
        self.stored = parts.iter().map(|p| p.bytes).sum();
        self.validator = row.try_get("", "validator").map_err(storage)?;
        self.id = Some(id);
        self.parts = parts;
        tracing::info!(%id, bytes = self.stored, "collection taken over");
        Ok(())
    }

    /// Says the collection is alive; an error when another run took it.
    async fn beat(&mut self) -> Result<(), Failure> {
        let (Some(zone), Some(id)) = (&self.zone, self.id) else {
            return Ok(());
        };
        if self.beat.elapsed() < BEAT {
            return Ok(());
        }
        self.beat = Instant::now();
        let held = zone
            .db
            .execute_raw(stmt(
                "UPDATE pipeline_raw_objects SET beat_at = now() WHERE id = $1 AND holder = $2",
                vec![id.into(), self.holder.into()],
            ))
            .await
            .map_err(storage)?;
        if held.rows_affected() == 0 {
            return Err(storage("collection taken by another run"));
        }
        Ok(())
    }

    pub async fn push(&mut self, mut chunk: &[u8]) -> Result<(), Failure> {
        if self.len() + chunk.len() as u64 > self.max {
            return Err(fail("too_large", json!({ "max": self.max })));
        }
        while !chunk.is_empty() {
            let n = chunk.len().min(self.part_bytes - self.buf.len());
            self.buf.extend_from_slice(&chunk[..n]);
            chunk = &chunk[n..];
            if self.buf.len() == self.part_bytes {
                self.store_part().await?;
            }
        }
        self.beat().await
    }

    // shortcut: the source waits while a part is stored, send the part from a second task if the bench shows the link half used.
    async fn store_part(&mut self) -> Result<(), Failure> {
        let zone = self
            .zone
            .clone()
            .ok_or_else(|| storage("no raw zone for this body"))?;
        let id = match self.id {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4();
                zone.db
                    .execute_raw(stmt(
                        "INSERT INTO pipeline_raw_objects \
                           (id, org_id, pipeline, url, validator, part_bytes, holder) \
                         VALUES ($1, $2, $3, $4, $5, $6, $7)",
                        vec![
                            id.into(),
                            zone.org.into(),
                            zone.pipeline.clone().into(),
                            self.url.clone().into(),
                            self.validator.clone().into(),
                            (self.part_bytes as i64).into(),
                            self.holder.into(),
                        ],
                    ))
                    .await
                    .map_err(storage)?;
                self.id = Some(id);
                id
            }
        };
        let body = Bytes::from(std::mem::take(&mut self.buf));
        let (bytes, hashed) = (body.len() as u64, body.clone());
        let sha256 = tokio::task::spawn_blocking(move || hex::encode(Sha256::digest(&hashed)))
            .await
            .map_err(storage)?;
        let n = self.parts.len();
        zone.store
            .put_bytes(&part_key(zone.org, id, n), body)
            .await
            .map_err(storage)?;
        // Only while this run holds the collection: a part of a run that lost it is dropped.
        let kept = zone
            .db
            .execute_raw(stmt(
                "INSERT INTO pipeline_raw_parts (object_id, n, bytes, sha256) \
                 SELECT $1, $2, $3, $4 WHERE EXISTS ( \
                   SELECT 1 FROM pipeline_raw_objects WHERE id = $1 AND holder = $5)",
                vec![
                    id.into(),
                    (n as i32).into(),
                    (bytes as i64).into(),
                    sha256.clone().into(),
                    self.holder.into(),
                ],
            ))
            .await
            .map_err(storage)?;
        if kept.rows_affected() == 0 {
            return Err(storage("collection taken by another run"));
        }
        self.stored += bytes;
        self.parts.push(Part { bytes, sha256 });
        Ok(())
    }

    pub async fn finish(mut self) -> Result<Blob, Failure> {
        if self.id.is_none() && self.buf.len() <= IN_MEMORY {
            return Ok(Blob::Mem(std::mem::take(&mut self.buf)));
        }
        if !self.buf.is_empty() {
            self.store_part().await?;
        }
        let (Some(zone), Some(id)) = (self.zone.clone(), self.id) else {
            return Err(storage("no raw zone for this body"));
        };
        let done = zone
            .db
            .execute_raw(stmt(
                "UPDATE pipeline_raw_objects SET state = 'done', beat_at = now() \
                 WHERE id = $1 AND holder = $2",
                vec![id.into(), self.holder.into()],
            ))
            .await
            .map_err(storage)?;
        if done.rows_affected() == 0 {
            return Err(storage("collection taken by another run"));
        }
        // The file owns the objects from here.
        self.id = None;
        Ok(Blob::Raw(Arc::new(RawFile {
            fingerprint: fingerprint(&self.parts),
            part_bytes: self.part_bytes as u64,
            len: self.stored,
            runtime: tokio::runtime::Handle::current(),
            zone,
            id,
        })))
    }

    /// Back to nothing: what was stored goes.
    async fn restart(&mut self) -> Result<(), Failure> {
        if let (Some(zone), Some(id)) = (&self.zone, self.id.take()) {
            remove(&zone.db, &zone.store, zone.org, id)
                .await
                .map_err(storage)?;
        }
        self.parts.clear();
        self.buf.clear();
        self.stored = 0;
        Ok(())
    }

    /// After a failure: the parts stay for the next run when the source lets
    /// it go on from them, else they go.
    pub async fn give_up(mut self, keep: bool) {
        let kept = match (&self.zone, self.id) {
            (Some(zone), Some(id)) if keep && self.validator.is_some() => zone
                .db
                .execute_raw(stmt(
                    "UPDATE pipeline_raw_objects SET holder = NULL, beat_at = now() \
                     WHERE id = $1 AND holder = $2",
                    vec![id.into(), self.holder.into()],
                ))
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            _ => self.restart().await.map_err(|f| f.args.to_string()),
        };
        if let Err(e) = kept {
            tracing::warn!(error = %e, "collection left to the sweep");
        }
    }
}

fn fingerprint(parts: &[Part]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.sha256.as_bytes());
    }
    hex::encode(h.finalize())
}

async fn parts_of(db: &DatabaseConnection, id: Uuid) -> Result<Vec<Part>, Failure> {
    db.query_all_raw(stmt(
        "SELECT bytes, sha256 FROM pipeline_raw_parts WHERE object_id = $1 ORDER BY n",
        vec![id.into()],
    ))
    .await
    .map_err(storage)?
    .into_iter()
    .map(|r| {
        Ok(Part {
            bytes: r.try_get::<i64>("", "bytes").map_err(storage)? as u64,
            sha256: r.try_get("", "sha256").map_err(storage)?,
        })
    })
    .collect()
}

/// The objects first, then their row: a row left behind is swept again.
async fn remove(
    db: &DatabaseConnection,
    store: &S3Store,
    org: i64,
    id: Uuid,
) -> Result<(), String> {
    let prefix = format!("org_{org}/datasets/_raw/{id}/");
    for (key, _, _) in store.list_prefix(&prefix).await? {
        store.delete_key(&key).await?;
    }
    db.execute_raw(stmt(
        "DELETE FROM pipeline_raw_objects WHERE id = $1",
        vec![id.into()],
    ))
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Removes the raw files nobody holds any more. Returns how many.
pub async fn sweep(db: &DatabaseConnection, store: &S3Store) -> Result<usize, String> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT id, org_id FROM pipeline_raw_objects \
             WHERE beat_at < now() - make_interval(hours => CASE state WHEN 'open' THEN 24 ELSE $1::int END)",
            vec![ABANDONED_HOURS.into()],
        ))
        .await
        .map_err(|e| e.to_string())?;
    let n = rows.len();
    for r in rows {
        let id = r.try_get("", "id").map_err(|e| e.to_string())?;
        let org = r.try_get("", "org_id").map_err(|e| e.to_string())?;
        remove(db, store, org, id).await?;
    }
    Ok(n)
}

/// What a source promises about its bytes: a strong ETag, else its date.
fn validator(h: &header::HeaderMap) -> Option<String> {
    let text = |k| h.get(k).and_then(|v: &header::HeaderValue| v.to_str().ok());
    text(header::ETAG)
        .filter(|t| !t.starts_with("W/"))
        .or_else(|| text(header::LAST_MODIFIED))
        .map(str::to_string)
}

/// First byte and whole length of `bytes 100-199/1000`.
fn content_range(h: &header::HeaderMap) -> Option<(u64, Option<u64>)> {
    let t = h.get(header::CONTENT_RANGE)?.to_str().ok()?;
    let (range, total) = t.strip_prefix("bytes ")?.split_once('/')?;
    Some((range.split_once('-')?.0.parse().ok()?, total.parse().ok()))
}

/// Reads the answer to `send` whole. `resumable`: the same request may be sent
/// again (a GET), so a cut goes on from where it was. `None`: a 404.
pub async fn collect(
    zone: Option<&Zone>,
    url: &reqwest::Url,
    max: u64,
    resumable: bool,
    send: impl Fn() -> reqwest::RequestBuilder,
) -> Result<Option<Blob>, Failure> {
    let mut c = Collector::new(zone, url.as_str(), max);
    if resumable {
        c.take_over().await?;
    }
    match pull(&mut c, url, max, resumable, send).await {
        Ok(true) => c.finish().await.map(Some),
        Ok(false) => {
            c.give_up(false).await;
            Ok(None)
        }
        Err(f) => {
            c.give_up(resumable && f.code != "too_large").await;
            Err(f)
        }
    }
}

async fn pull(
    c: &mut Collector,
    url: &reqwest::Url,
    max: u64,
    resumable: bool,
    send: impl Fn() -> reqwest::RequestBuilder,
) -> Result<bool, Failure> {
    let unreachable = || fail("unreachable", json!({ "url": url.as_str() }));
    let (mut cuts, mut restarts, mut mark) = (0u32, 0u32, c.len());
    // The answer is asked once more only after a cut in the middle of it: a
    // source that refuses at once is left to the caller's cadence.
    let mut cut = false;
    loop {
        if cut {
            if c.len() >= mark + PROGRESS {
                cuts = 0;
            }
            mark = c.len();
            cuts += 1;
            if cuts > CUTS_MAX || !resumable {
                return Err(unreachable());
            }
            tokio::time::sleep(Duration::from_secs(1 << (cuts - 1))).await;
            c.beat().await?;
        }
        let from = c.len();
        let mut req = send();
        if from > 0 {
            match &c.validator {
                Some(v) => {
                    req = req
                        .header(header::RANGE, format!("bytes={from}-"))
                        .header(header::IF_RANGE, v);
                }
                None => {
                    restarts += 1;
                    if restarts > RESTARTS_MAX {
                        return Err(unreachable());
                    }
                    c.restart().await?;
                }
            }
        }
        let mut resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                tracing::info!(url = %url, error = %e.without_url(), "pipeline source unreachable");
                if cut {
                    continue;
                }
                return Err(unreachable());
            }
        };
        let status = resp.status();
        if cut && (status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS) {
            continue;
        }
        let from = c.len();
        // Cut exactly at its end: nothing is left to send.
        if status == StatusCode::RANGE_NOT_SATISFIABLE && from > 0 {
            let total = resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|t| t.strip_prefix("bytes */")?.parse::<u64>().ok());
            if total == Some(from) {
                return Ok(true);
            }
            c.validator = None;
            cut = true;
            continue;
        }
        // A range past the last record holds nothing, like a missing page.
        if matches!(
            status,
            StatusCode::NOT_FOUND | StatusCode::RANGE_NOT_SATISFIABLE
        ) {
            return Ok(false);
        }
        if !status.is_success() {
            return Err(fail(
                "http_status",
                json!({ "url": url.as_str(), "status": status.as_u16() }),
            ));
        }
        // A caller may ask a range of its own (`Range` in its headers): only
        // the answer to ours is checked.
        let total = if from > 0 && status == StatusCode::PARTIAL_CONTENT {
            match content_range(resp.headers()) {
                Some((at, total)) if at == from => total,
                _ => {
                    c.validator = None;
                    cut = true;
                    continue;
                }
            }
        } else {
            if from > 0 {
                // The whole file again: it changed, or ranges are not served.
                restarts += 1;
                if restarts > RESTARTS_MAX {
                    return Err(unreachable());
                }
                tracing::info!(url = %url, bytes = from, "collection started again from zero");
                c.restart().await?;
                mark = 0;
            }
            c.validator = resumable.then(|| validator(resp.headers())).flatten();
            resp.content_length()
        };
        if total.is_some_and(|n| n > max) {
            return Err(fail("too_large", json!({ "max": max })));
        }
        cut = loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => c.push(&chunk).await?,
                Ok(None) => break total.is_some_and(|n| c.len() < n),
                Err(e) => {
                    tracing::info!(url = %url, bytes = c.len(), error = %e.without_url(), "pipeline source cut");
                    break true;
                }
            }
        };
        if !cut {
            return Ok(true);
        }
    }
}
