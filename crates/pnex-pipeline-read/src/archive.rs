//! The `unpack` step: the entries of an archive, one after the other in one
//! output, each known by its place there. An archive is hostile input: its
//! entries and its unpacked bytes are capped.

use std::io::{Read, Write};

use pnex_core::pipeline::doc::{Archive, Unpack};
use pnex_core::pipeline::glob_match;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::source::Source;
use super::{fail, Failure, READ_MAX_BYTES};

/// Entries kept from one archive at most (a day of traces, one per aircraft).
const ENTRIES_MAX: usize = 200_000;
/// Entries looked at in one archive at most, kept or not.
const LOOKED_MAX: usize = 2_000_000;

/// An entry of an archive, at its place in the output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub at: u64,
    pub bytes: u64,
}

fn unreadable(what: &str) -> Failure {
    fail("unreadable", json!({ "what": what }))
}

fn kind_of(head: &[u8], declared: Archive) -> Archive {
    match declared {
        Archive::Auto if head.starts_with(b"PK\x03\x04") => Archive::Zip,
        Archive::Auto if head.starts_with(&[0x1f, 0x8b]) => Archive::Gzip,
        Archive::Auto if head.len() > 262 && &head[257..262] == b"ustar" => Archive::Tar,
        other => other,
    }
}

struct Kept<'a> {
    out: &'a mut dyn Write,
    entries: Vec<Entry>,
    at: u64,
    max: u64,
}

impl Kept<'_> {
    /// Copies an entry; refused before a byte past the budget is written.
    fn push(&mut self, name: String, mut from: impl Read, what: &str) -> Result<(), Failure> {
        if self.entries.len() >= ENTRIES_MAX {
            return Err(fail("too_large", json!({ "entries": ENTRIES_MAX })));
        }
        let start = self.at;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = from.read(&mut buf).map_err(|_| unreadable(what))?;
            if n == 0 {
                break;
            }
            if self.at + n as u64 > self.max {
                return Err(fail("too_large", json!({ "max": self.max })));
            }
            self.out
                .write_all(&buf[..n])
                .map_err(|_| fail("storage", json!({ "what": "archive" })))?;
            self.at += n as u64;
        }
        self.entries.push(Entry {
            name,
            at: start,
            bytes: self.at - start,
        });
        Ok(())
    }
}

/// Writes the entries kept by `u` to `out`, `max` bytes at most. `name` is the
/// archive's own name: what a single packed file is called.
pub fn unpack<S: Source>(
    u: &Unpack,
    name: &str,
    file: &S,
    max: u64,
    out: &mut dyn Write,
) -> Result<Vec<Entry>, Failure> {
    let head = file.range(0, 263).map_err(|_| unreadable("archive"))?;
    let keep = |name: &str| u.entries.is_empty() || u.entries.iter().any(|g| glob_match(g, name));
    let mut kept = Kept {
        out,
        entries: Vec::new(),
        at: 0,
        max,
    };
    let kind = kind_of(&head, u.format);
    match kind {
        Archive::Zip => {
            let mut z = zip::ZipArchive::new(file.reader()).map_err(|_| unreadable("zip"))?;
            if z.len() > LOOKED_MAX {
                return Err(fail("too_large", json!({ "entries": LOOKED_MAX })));
            }
            for i in 0..z.len() {
                let f = z.by_index(i).map_err(|_| unreadable("zip"))?;
                let name = f.name().map_err(|_| unreadable("zip"))?.to_string();
                if !f.is_dir() && keep(&name) {
                    kept.push(name, f, "zip")?;
                }
            }
        }
        Archive::Tar => {
            let mut t = tar::Archive::new(file.reader());
            for (n, entry) in t.entries().map_err(|_| unreadable("tar"))?.enumerate() {
                if n >= LOOKED_MAX {
                    return Err(fail("too_large", json!({ "entries": LOOKED_MAX })));
                }
                let entry = entry.map_err(|_| unreadable("tar"))?;
                let name = entry
                    .path()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if entry.header().entry_type().is_file() && keep(&name) {
                    kept.push(name, entry, "tar")?;
                }
            }
        }
        Archive::Gzip => kept.push(
            name.trim_end_matches(".gz").to_string(),
            flate2::read::MultiGzDecoder::new(file.reader()),
            "gzip",
        )?,
        Archive::Lzma => {
            // Small files (an hour of ticks): read whole, capped by the reader.
            if file.len() > READ_MAX_BYTES as u64 {
                return Err(fail("too_large", json!({ "max": READ_MAX_BYTES })));
            }
            let raw = file.range(0, file.len()).map_err(|_| unreadable("lzma"))?;
            let bytes = pnex_core::import_read::unlzma(&raw).map_err(|_| unreadable("lzma"))?;
            kept.push(
                name.trim_end_matches(".bi5").to_string(),
                bytes.as_slice(),
                "lzma",
            )?;
        }
        Archive::Auto => return Err(unreadable("archive")),
    }
    // Entries asked by name that the archive lacks: a changed export, not an
    // empty one.
    if kept.entries.is_empty()
        && !u.entries.is_empty()
        && file.len() > 0
        && !matches!(kind, Archive::Gzip | Archive::Lzma)
    {
        return Err(fail("entry_missing", json!({ "entries": u.entries })));
    }
    Ok(kept.entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    fn step(v: serde_json::Value) -> Unpack {
        serde_json::from_value(v).unwrap()
    }

    fn zipped(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn entries_asked_are_written_one_after_the_other() {
        let zip = zipped(&[("a.csv", "one"), ("a.txt", "no"), ("b.csv", "three")]);
        let u = step(json!({"as": "f", "from": "z", "entries": ["*.csv"]}));
        let mut out = Vec::new();
        let got = unpack(&u, "x.zip", &Bytes::from(zip.clone()), 100, &mut out).unwrap();
        assert_eq!(out, b"onethree");
        let places: Vec<_> = got.iter().map(|e| (&*e.name, e.at, e.bytes)).collect();
        assert_eq!(places, [("a.csv", 0, 3), ("b.csv", 3, 5)]);

        let code = |u: &Unpack, bytes: Vec<u8>, max| {
            unpack(u, "x", &Bytes::from(bytes), max, &mut Vec::new())
                .unwrap_err()
                .code
        };
        assert_eq!(code(&u, zip.clone(), 7), "too_large");
        assert_eq!(code(&u, b"not an archive".to_vec(), 100), "unreadable");
        let gone = step(json!({"as": "f", "from": "z", "entries": ["*.xml"]}));
        assert_eq!(code(&gone, zip.clone(), 100), "entry_missing");
        // A byte of the content changed on the way: the checksum refuses it.
        let mut cut = zip;
        let at = cut.windows(5).position(|w| w == b"a.csv").unwrap() + 5;
        cut[at + 1] ^= 0x10;
        assert_eq!(code(&u, cut, 100), "unreadable");
    }

    #[test]
    fn a_tar_and_a_packed_file_are_told_apart() {
        let mut t = tar::Builder::new(Vec::new());
        for (name, body) in [("d/one", "1"), ("d/two", "22")] {
            let mut h = tar::Header::new_ustar();
            h.set_size(body.len() as u64);
            h.set_cksum();
            t.append_data(&mut h, name, body.as_bytes()).unwrap();
        }
        let tar = t.into_inner().unwrap();
        let u = step(json!({"as": "f", "from": "z"}));
        let mut out = Vec::new();
        let got = unpack(&u, "x.tar", &Bytes::from(tar), 100, &mut out).unwrap();
        assert_eq!((got.len(), &*got[1].name, &*out), (2, "d/two", &b"122"[..]));

        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"hello").unwrap();
        let mut out = Vec::new();
        let packed = Bytes::from(gz.finish().unwrap());
        let got = unpack(&u, "day.csv.gz", &packed, 100, &mut out).unwrap();
        assert_eq!((&*got[0].name, &*out), ("day.csv", &b"hello"[..]));
    }
}
