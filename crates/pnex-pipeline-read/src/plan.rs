//! What the server asks of a worker: the parts of a file to read, and where
//! their bytes are (large-volume.md §3.18).

use std::io::{Error, Result as IoResult};
use std::ops::Range;

use parquet::arrow::arrow_reader::ArrowReaderMetadata;
use pnex_core::pipeline::doc::{Extract, Format, Read, Unpack};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::source::{Chunks, Source};
use super::{fail, sliceable, Cols, Failure, Slice, READ_MAX_BYTES};

/// Bytes a text is recognised by: its byte order mark and its header line.
const HEAD: u64 = 1024 * 1024;

/// Where the bytes of a segment are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Object {
    /// A signed address: a raw object, out of the worker's own rights (D1310).
    Url(String),
    /// A key the worker may read.
    Key(String),
}

/// Bytes `from..from + bytes` of a file, at `at` in an object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub from: u64,
    pub bytes: u64,
    pub at: u64,
    pub object: Object,
}

/// A file given to a worker: only the segments it needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct File {
    #[serde(default)]
    pub cols: Cols,
    pub bytes: u64,
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub slice: Option<Slice>,
}

/// Bytes of one file or object a job writes at most: past it, it opens the
/// next one. A lost upload costs no more, and no object nears S3's limits.
pub const OUTPUT_BYTES: u64 = 1024 * 1024 * 1024;

/// Where attempt `attempt` (from 1) of a job writes its output `n` (from 0).
/// Both sides compute it: a worker taken for lost never writes where the next
/// one does, and the server never reads a key a worker chose.
pub fn output(key: &str, attempt: i32, n: usize) -> String {
    if attempt <= 1 && n == 0 {
        return key.to_string();
    }
    let name = key.rfind('/').map_or(0, |i| i + 1);
    let dot = key[name..].rfind('.').map_or(key.len(), |i| name + i);
    format!("{}-{attempt}-{n}{}", &key[..dot], &key[dot..])
}

/// The job of a `read` step: a slice of a file, or several small files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadJob {
    pub read: Read,
    pub files: Vec<File>,
}

/// The job of an `extract` step: whole files. It writes its rows as JSON texts
/// in one column: a value may be an object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractJob {
    pub extract: Extract,
    pub files: Vec<File>,
}

/// The job of an `unpack` step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnpackJob {
    pub unpack: Unpack,
    /// Each with its own name: what a single packed file is called.
    pub archives: Vec<(String, File)>,
    /// Unpacked bytes allowed, all together.
    pub max: u64,
    /// Bytes of each object written but the last.
    pub part: u64,
}

/// A part of a file read by one job, and the bytes it looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub slice: Option<Slice>,
    pub needs: Vec<Range<u64>>,
}

/// Bytes a slice of text looks at: the header, then one byte before itself to
/// the end of its last record.
pub fn needs(slice: Slice, bytes: u64) -> Vec<Range<u64>> {
    let end = slice.end.saturating_add(READ_MAX_BYTES as u64).min(bytes);
    vec![0..HEAD.min(bytes), slice.start.saturating_sub(1)..end]
}

/// The parts a file is read by, about `target` bytes each; a format that
/// cannot be cut gives one. Only a Parquet file is looked into: its footer.
pub fn parts<S: Source>(r: &Read, file: &S, target: u64) -> Result<Vec<Part>, Failure> {
    let bytes = file.len();
    let whole = || {
        vec![Part {
            slice: None,
            needs: std::iter::once(0..bytes).collect(),
        }]
    };
    if bytes <= target || !sliceable(r) {
        return Ok(whole());
    }
    if r.format != Format::Parquet {
        let mut out = Vec::new();
        let mut start = 0;
        while start < bytes {
            let slice = Slice {
                start,
                end: start.saturating_add(target).min(bytes),
                exact: start == 0,
            };
            out.push(Part {
                slice: Some(slice),
                needs: needs(slice, bytes),
            });
            start = slice.end;
        }
        return Ok(out);
    }
    let bad = || fail("unreadable", json!({ "what": "parquet" }));
    let tail = file.range(bytes - 8, 8).map_err(|_| bad())?;
    let size = tail
        .get(..4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(bad)?;
    let footer = bytes.saturating_sub(u64::from(size) + 8)..bytes;
    let meta =
        ArrowReaderMetadata::load(&Chunks(file.clone()), Default::default()).map_err(|_| bad())?;
    let mut out: Vec<Part> = Vec::new();
    let (mut start, mut held): (u64, Option<Range<u64>>) = (0, None);
    let groups = meta.metadata().row_groups();
    for (i, g) in groups.iter().enumerate() {
        for c in g.columns() {
            let (at, len) = c.byte_range();
            let end = at.saturating_add(len).min(bytes);
            held = Some(match held {
                Some(h) => h.start.min(at)..h.end.max(end),
                None => at..end,
            });
        }
        let full = held
            .as_ref()
            .is_some_and(|h| h.end - h.start.min(h.end) >= target);
        if full || i + 1 == groups.len() {
            let end = i as u64 + 1;
            out.push(Part {
                slice: Some(Slice {
                    start,
                    end,
                    exact: true,
                }),
                needs: held.take().into_iter().chain([footer.clone()]).collect(),
            });
            start = end;
        }
    }
    Ok(match out.is_empty() {
        true => whole(),
        false => out,
    })
}

/// The segments that hold some of `needs`.
pub fn held(segments: &[Segment], needs: &[Range<u64>]) -> Vec<Segment> {
    segments
        .iter()
        .filter(|s| {
            needs
                .iter()
                .any(|n| n.start < s.from + s.bytes && s.from < n.end)
        })
        .cloned()
        .collect()
}

/// The segment holding byte `at` and the bytes it has from there, `len` at
/// most: its place in the object.
pub fn place(segments: &[Segment], at: u64, len: u64) -> IoResult<(&Segment, Range<u64>)> {
    // The last segment that starts at or before `at`.
    let i = segments.partition_point(|s| s.from <= at);
    let s = i
        .checked_sub(1)
        .map(|i| &segments[i])
        .filter(|s| at < s.from + s.bytes)
        .ok_or_else(|| Error::other("bytes not given to this job"))?;
    let start = s.at + (at - s.from);
    let end = (s.at + s.bytes).min(start.saturating_add(len));
    Ok((s, start..end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    fn step(format: &str) -> Read {
        serde_json::from_value(json!({
            "as": "t", "from": "f", "format": format, "columns": [{"name": "n"}]
        }))
        .unwrap()
    }

    #[test]
    fn each_attempt_writes_its_own_outputs() {
        assert_eq!(output("a.b/out.parquet", 1, 0), "a.b/out.parquet");
        assert_eq!(output("a.b/out.parquet", 1, 2), "a.b/out-1-2.parquet");
        assert_eq!(output("a.b/out", 2, 0), "a.b/out-2-0");
    }

    #[test]
    fn parts_cover_the_file_and_only_a_text_or_a_parquet_is_cut() {
        let file = Bytes::from(vec![b'a'; 25]);
        let csv = parts(&step("csv"), &file, 10).unwrap();
        let cut: Vec<_> = csv
            .iter()
            .filter_map(|p| p.slice)
            .map(|s| (s.start, s.end, s.exact))
            .collect();
        assert_eq!(cut, [(0, 10, true), (10, 20, false), (20, 25, false)]);
        assert_eq!(csv[2].needs, [0..25, 19..25]);
        assert_eq!(parts(&step("json"), &file, 10).unwrap().len(), 1);
        assert_eq!(parts(&step("csv"), &file, 25).unwrap()[0].slice, None);
        assert_eq!(
            parts(&step("parquet"), &file, 10).unwrap_err().code,
            "unreadable"
        );
    }

    #[test]
    fn a_byte_is_found_in_its_segment_or_refused() {
        let s = |from, bytes, at, key: &str| Segment {
            from,
            bytes,
            at,
            object: Object::Key(key.into()),
        };
        let all = [s(0, 10, 100, "a"), s(10, 10, 0, "b"), s(20, 5, 7, "c")];
        let (seg, range) = place(&all, 4, 50).unwrap();
        assert_eq!((seg, range), (&all[0], 104..110));
        assert_eq!(place(&all, 10, 3).unwrap().1, 0..3);
        assert!(place(&all, 25, 1).is_err());
        let some = held(&all, &[0..1, 20..21]);
        assert_eq!(some, [all[0].clone(), all[2].clone()]);
        assert!(
            place(&some, 12, 1).is_err(),
            "a hole is never read as an end"
        );
    }
}
