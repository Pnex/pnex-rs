//! A file read by ranges: an object, or the parts of one.

use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom};

use bytes::Bytes;
use parquet::errors::{ParquetError, Result as ParquetResult};
use parquet::file::reader::{ChunkReader, Length};

/// Blocking: for a decoder's thread.
#[allow(clippy::len_without_is_empty)]
pub trait Source: Clone + Send + Sync + 'static {
    fn len(&self) -> u64;

    /// Bytes `from..from + len`, cut at the end of the file.
    fn range(&self, from: u64, len: u64) -> Result<Bytes>;

    fn reader(&self) -> Reader<Self> {
        Reader {
            file: self.clone(),
            at: 0,
            held: Bytes::new(),
            held_at: 0,
            ahead: READ_FIRST,
        }
    }
}

impl Source for Bytes {
    fn len(&self) -> u64 {
        Bytes::len(self) as u64
    }

    fn range(&self, from: u64, len: u64) -> Result<Bytes> {
        let end = Source::len(self).min(from.saturating_add(len));
        Ok(self.slice(from.min(end) as usize..end as usize))
    }
}

const READ_FIRST: u64 = 256 * 1024;
const READ_MOST: u64 = 8 * 1024 * 1024;

/// Reads a file by ranges, larger as the reading goes on in a line.
pub struct Reader<S> {
    file: S,
    at: u64,
    held: Bytes,
    held_at: u64,
    ahead: u64,
}

impl<S: Source> Read for Reader<S> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.at >= self.file.len() || out.is_empty() {
            return Ok(0);
        }
        let held_end = self.held_at + self.held.len() as u64;
        if self.at < self.held_at || self.at >= held_end {
            self.ahead = if self.at == held_end {
                (self.ahead * 2).min(READ_MOST)
            } else {
                READ_FIRST
            };
            self.held = self.file.range(self.at, self.ahead)?;
            self.held_at = self.at;
            if self.held.is_empty() {
                // Shorter than announced: an end here would pass for the file's.
                return Err(Error::from(ErrorKind::UnexpectedEof));
            }
        }
        let from = (self.at - self.held_at) as usize;
        let n = out.len().min(self.held.len() - from);
        out[..n].copy_from_slice(&self.held[from..from + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl<S: Source> Seek for Reader<S> {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.file.len().checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

/// A Parquet file is read by its footer, then the ranges of the columns asked.
pub struct Chunks<S>(pub S);

impl<S: Source> Length for Chunks<S> {
    fn len(&self) -> u64 {
        self.0.len()
    }
}

impl<S: Source> ChunkReader for Chunks<S> {
    type T = Reader<S>;

    fn get_read(&self, start: u64) -> ParquetResult<Reader<S>> {
        let mut r = self.0.reader();
        r.at = start;
        Ok(r)
    }

    fn get_bytes(&self, start: u64, length: usize) -> ParquetResult<Bytes> {
        let got = self.0.range(start, length as u64)?;
        if got.len() != length {
            return Err(ParquetError::EOF("file".into()));
        }
        Ok(got)
    }
}
