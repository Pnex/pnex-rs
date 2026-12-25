//! Format readers of the `read` step (large-volume.md §3.18, D1299, pipelines.md D939): a
//! file into typed rows, batch after batch. A reader knows no source and
//! keeps no file. Runs in the pipeline worker, on blocking threads.

mod archive;
mod code;
mod documents;
pub mod erased;
mod extract;
mod formats;
mod git;
mod links;
mod names;
pub mod page;
mod plan;
mod secrets;
mod source;
#[cfg(test)]
mod tests;
mod typed;

use arrow_array::RecordBatch;
use pnex_core::pipeline::doc::{Format, Read};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use archive::{unpack, Entry};
pub use extract::{extract, latest};
pub use formats::READ_MAX_BYTES;
pub use git::files_under;
pub use plan::{
    held, needs, output, parts, place, ExtractJob, File, Object, Part, ReadJob, Segment, UnpackJob,
    OUTPUT_BYTES,
};
pub use source::{Chunks, Reader, Source};
pub use typed::{decimal, fields, UTC};

/// Why a step stopped: a machine code and its arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: &'static str,
    pub args: Value,
}

pub fn fail(code: &'static str, args: Value) -> Failure {
    Failure { code, args }
}

/// Every code this crate fails with.
const CODES: &[&str] = &[
    "budget_exceeded",
    "entry_missing",
    "invalid_value",
    "missing_value",
    "not_found",
    "schema_changed",
    "step_unsupported",
    "storage",
    "too_large",
    "unreadable",
];

/// The failure of a job, read back from its row.
pub fn failure(code: &str, args: Value) -> Option<Failure> {
    let code = CODES.iter().find(|c| **c == code)?;
    Some(Failure { code, args })
}

/// The columns of the row a file came with: a constant column reads them.
pub type Cols = Map<String, Value>;

pub fn text(cols: &Cols, name: &str) -> Option<String> {
    match cols.get(name)? {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        v => Some(v.to_string()),
    }
}

/// Takes the typed batches, in the order of the file.
pub type Emit<'a> = dyn FnMut(RecordBatch) -> Result<(), Failure> + 'a;

/// A part of one file: bytes of a text, row groups of a Parquet file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slice {
    pub start: u64,
    pub end: u64,
    /// `start` is the first byte of a record. Otherwise the reader looks for
    /// the next line, which a line break inside quotes can fool: the caller
    /// compares [`Done::first`] with the [`Done::end`] of the slice before.
    pub exact: bool,
}

/// What a slice read. Two slices follow each other when the `end` of one is
/// the `first` of the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Done {
    pub first: u64,
    pub end: u64,
    /// Records met, kept or not: the lines before the next slice.
    pub records: u64,
}

/// Whether a file of this step can be read by [`Slice`]s.
pub fn sliceable(r: &Read) -> bool {
    matches!(r.format, Format::Csv | Format::Lines | Format::Parquet)
}

/// The typed rows of one file, or of one slice of it.
pub fn read<'a, S: Source>(
    r: &Read,
    cols: &Cols,
    file: &S,
    slice: Option<Slice>,
    out: &'a mut Emit<'a>,
) -> Result<Done, Failure> {
    match r.format {
        Format::Csv => return formats::read_csv(r, cols, file, slice, out),
        Format::Lines => return formats::read_lines(r, cols, file, slice, out),
        Format::Parquet => return formats::read_parquet(r, cols, file, slice, out),
        _ if slice.is_some() => {
            return Err(fail(
                "step_unsupported",
                serde_json::json!({ "step": "slice" }),
            ))
        }
        Format::Json | Format::Xml => formats::read_json(r, cols, file, out)?,
        Format::Html => formats::read_html(r, cols, file, out)?,
        Format::Binary => formats::read_binary(r, cols, file, out)?,
        Format::Ical => formats::read_ical(r, cols, file, out)?,
        Format::Xlsx => formats::read_sheet(r, cols, file, out)?,
        Format::Git => git::read_git(r, cols, file, out)?,
        Format::Code => code::read_code(r, cols, file, out)?,
    }
    Ok(Done {
        first: 0,
        end: file.len(),
        records: 0,
    })
}
