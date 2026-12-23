//! One reader per format. `csv`, `lines`, `binary`, `parquet`, `json` and
//! `xml` pass as a stream; a web page, a calendar, a columnar JSON and a
//! spreadsheet are read whole, under a cap.

use std::io::{BufRead, BufReader, Read as _, Seek, SeekFrom};
use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::{Array, ArrayRef};
use arrow_schema::{DataType, Field, Schema};
use bytes::Bytes;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder,
};
use parquet::arrow::ProjectionMask;
use pnex_core::import_read;
use pnex_core::pipeline::doc::{Column, ColumnType, Format, Header, Read};
use serde_json::{json, Value};

use crate::typed::{cell_of, cell_of_json, decode, At, Typed};
use crate::{documents, fail, Chunks, Cols, Done, Emit, Failure, Slice, Source};

/// Largest record of a stream, and largest document one `read` parses whole.
pub const READ_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Largest spreadsheet: its archive is read whole.
const SHEET_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Line breaks looked for before the end of a slice. A longer run only costs
/// one more reading of the next slice.
const BREAKS: u64 = 16;

fn unread(_: std::io::Error) -> Failure {
    fail("unreadable", json!({ "what": "stream" }))
}

/// A file read whole, refused past `cap` bytes.
pub(crate) fn whole<S: Source>(file: &S, cap: u64) -> Result<Bytes, Failure> {
    if file.len() > cap {
        return Err(fail("too_large", json!({ "max": cap })));
    }
    let got = file.range(0, file.len()).map_err(unread)?;
    if got.len() as u64 != file.len() {
        return Err(fail("unreadable", json!({ "what": "stream" })));
    }
    Ok(got)
}

/// A spreadsheet's sheet, written as a CSV then read as one: the same
/// headers, columns and types.
pub(crate) fn read_sheet<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let bytes = whole(file, SHEET_MAX_BYTES)?;
    let table = pnex_core::import_read::sheet_table(&bytes, r.sheet.as_deref())
        .map_err(|e| match e {
            import_read::ReadError::TooLarge(l) => fail("too_large", l.args()),
            _ => fail("unreadable", json!({ "what": "spreadsheet" })),
        })?
        .ok_or_else(|| fail("not_found", json!({ "sheet": r.sheet })))?;
    let mut w = csv::WriterBuilder::new()
        .flexible(true)
        .from_writer(Vec::new());
    for line in &table {
        w.write_record(line)
            .map_err(|_| fail("unreadable", json!({ "what": "spreadsheet" })))?;
    }
    let csv = w
        .into_inner()
        .map_err(|_| fail("unreadable", json!({ "what": "spreadsheet" })))?;
    let mut as_csv = r.clone();
    as_csv.quoted = true;
    as_csv.delimiter = None;
    as_csv.encoding = Some("utf-8".into());
    read_csv(&as_csv, row, &Bytes::from(csv), None, out)?;
    Ok(())
}

/// Where a text slice starts and ends: whole file when none is asked.
struct Bounds {
    first: u64,
    end: u64,
}

/// `at`, past the line breaks found there: where the next record starts.
fn past_breaks<S: Source>(file: &S, at: u64) -> std::io::Result<u64> {
    let mut rd = file.reader();
    rd.seek(SeekFrom::Start(at))?;
    let mut n = at;
    for b in std::io::BufReader::new(rd).bytes() {
        if !matches!(b?, b'\r' | b'\n') {
            break;
        }
        n += 1;
    }
    Ok(n)
}

impl Bounds {
    /// `empty`: an empty line is a record (`lines`), not a gap (`csv`).
    fn of<S: Source>(file: &S, slice: Option<Slice>, empty: bool) -> std::io::Result<Self> {
        let len = file.len();
        let Some(s) = slice else {
            return Ok(Bounds { first: 0, end: len });
        };
        let end = s.end.min(len);
        if s.exact || s.start == 0 {
            return Ok(Bounds {
                first: s.start,
                end,
            });
        }
        // From the byte before: a line that starts right at `start` is ours.
        let mut rd = file.reader();
        rd.seek(SeekFrom::Start(s.start - 1))?;
        let mut line = std::io::BufReader::new(rd);
        let mut at = s.start - 1;
        loop {
            let held = line.fill_buf()?;
            if held.is_empty() {
                break;
            }
            match held.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    at += i as u64 + 1;
                    break;
                }
                None => {
                    let n = held.len();
                    at += n as u64;
                    line.consume(n);
                }
            }
        }
        let first = if empty { at } else { past_breaks(file, at)? };
        Ok(Bounds { first, end })
    }
}

fn csv_reader<R: std::io::Read>(r: &Read, from: R) -> csv::Reader<R> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .quoting(r.quoted)
        .delimiter(r.delimiter.map_or(b',', |d| d as u8))
        .buffer_capacity(64 * 1024)
        .from_reader(from)
}

fn csv_cells(r: &Read, rec: &csv::ByteRecord) -> Result<Vec<String>, Failure> {
    rec.iter()
        .map(|f| decode(f, r.encoding.as_deref()))
        .collect()
}

fn without_bom(mut cells: Vec<String>) -> Vec<String> {
    if let Some(f) = cells.first_mut() {
        *f = f.trim_start_matches('\u{feff}').to_string();
    }
    cells
}

pub(crate) fn read_csv<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    slice: Option<Slice>,
    out: &'a mut Emit<'a>,
) -> Result<Done, Failure> {
    let Bounds { first, end } = Bounds::of(file, slice, false).map_err(unread)?;
    let unreadable = |line: u64| fail("unreadable", json!({ "line": line }));
    let mut rec = csv::ByteRecord::new();
    let mut header = Vec::new();
    if r.header == Header::Yes {
        // Every slice names its columns from the first line of the file.
        let mut rd = csv_reader(r, file.reader());
        if rd.read_byte_record(&mut rec).map_err(|_| unreadable(1))? {
            header = without_bom(csv_cells(r, &rec)?);
        }
    }
    let mut done = Done {
        first,
        end: first,
        records: 0,
    };
    if first >= end {
        return Ok(done);
    }
    let mut from = file.reader();
    from.seek(SeekFrom::Start(first)).map_err(unread)?;
    let mut rd = csv_reader(r, from);
    let mut typed = Typed::new(r, row, &header, out)?;
    loop {
        let at = first + rd.position().byte();
        // A line break left before `end` belongs to the record before it.
        if at >= end || (end - at <= BREAKS && past_breaks(file, at).map_err(unread)? >= end) {
            done.end = past_breaks(file, at).map_err(unread)?;
            break;
        }
        let line = done.records + 1;
        if !rd
            .read_byte_record(&mut rec)
            .map_err(|_| unreadable(line))?
        {
            done.end = file.len();
            break;
        }
        done.records = line;
        let mut cells = csv_cells(r, &rec)?;
        if first == 0 && line == 1 {
            if r.header == Header::Yes {
                continue;
            }
            cells = without_bom(cells);
            // An `auto` first line that does not read as the columns is a header.
            if r.header == Header::Auto && !typed.reads(&cells) {
                continue;
            }
        } else if cells.len() == 1 && cells[0].trim().is_empty() {
            continue;
        }
        typed.push(line as usize, |_, at| cell_of(at, &cells))?;
    }
    typed.finish()?;
    Ok(done)
}

/// Lines: a record per line of text, key `line` (a page read by a function).
pub(crate) fn read_lines<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    slice: Option<Slice>,
    out: &'a mut Emit<'a>,
) -> Result<Done, Failure> {
    let Bounds { first, end } = Bounds::of(file, slice, true).map_err(unread)?;
    let mut done = Done {
        first,
        end: first,
        records: 0,
    };
    if first >= end {
        return Ok(done);
    }
    let mut from = file.reader();
    from.seek(SeekFrom::Start(first)).map_err(unread)?;
    let mut from = std::io::BufReader::with_capacity(64 * 1024, from);
    let mut typed = Typed::new(r, row, &[], out)?;
    let mut held = Vec::new();
    while done.end < end {
        held.clear();
        // One byte past the most a line may hold tells a longer one.
        let n = std::io::Read::take(&mut from, READ_MAX_BYTES as u64 + 1)
            .read_until(b'\n', &mut held)
            .map_err(unread)?;
        if n == 0 {
            break;
        }
        if n > READ_MAX_BYTES {
            return Err(fail("too_large", json!({ "max": READ_MAX_BYTES })));
        }
        done.end += n as u64;
        done.records += 1;
        if held.last() == Some(&b'\n') {
            held.pop();
            if held.last() == Some(&b'\r') {
                held.pop();
            }
        }
        let record = json!({ "line": decode(&held, r.encoding.as_deref())? });
        typed.push(done.records as usize, |c, at| {
            record_cell(r, c, at, &Value::Null, &[], &record)
        })?;
    }
    typed.finish()?;
    Ok(done)
}

fn parquet_unreadable() -> Failure {
    fail("unreadable", json!({ "what": "parquet" }))
}

/// Only the columns asked are decoded; each cell is read as text, then typed
/// like the cell of any other format. A slice counts row groups.
pub(crate) fn read_parquet<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    slice: Option<Slice>,
    out: &'a mut Emit<'a>,
) -> Result<Done, Failure> {
    let file = Chunks(file.clone());
    let bad = |_| parquet_unreadable();
    let found = ArrowReaderMetadata::load(&file, Default::default()).map_err(bad)?;
    let groups = found.metadata().num_row_groups() as u64;
    let (first, end) = slice.map_or((0, groups), |s| (s.start, s.end.min(groups)));
    // Texts as views: a long value repeated a million times is held once.
    let fields: Vec<Field> = found
        .schema()
        .fields()
        .iter()
        .map(|f| match f.data_type() {
            DataType::Utf8 | DataType::LargeUtf8 => {
                Field::new(f.name(), DataType::Utf8View, f.is_nullable())
            }
            _ => f.as_ref().clone(),
        })
        .collect();
    let header: Vec<String> = fields.iter().map(|f| f.name().clone()).collect();
    let options = ArrowReaderOptions::new().with_schema(Arc::new(Schema::new(fields)));
    let meta = ArrowReaderMetadata::try_new(found.metadata().clone(), options).map_err(bad)?;
    let mut typed = Typed::new(r, row, &header, out)?;
    let mut asked: Vec<usize> = typed
        .ats
        .iter()
        .flatten()
        .flat_map(|at| match at {
            At::Index(i) => i.clone(),
            At::Key(_) => Vec::new(),
        })
        .collect();
    asked.sort_unstable();
    asked.dedup();
    if asked.last().is_some_and(|i| *i >= header.len()) {
        return Err(fail("schema_changed", json!({ "columns": header.len() })));
    }
    let mask = ProjectionMask::roots(meta.parquet_schema(), asked.iter().copied());
    let batches = ParquetRecordBatchReaderBuilder::new_with_metadata(file, meta)
        .with_projection(mask)
        .with_row_groups((first..end).map(|g| g as usize).collect())
        .build()
        .map_err(bad)?;
    let mut line = 0;
    for b in batches {
        let b = b.map_err(|_| parquet_unreadable())?;
        // By position in the file; a column nobody asked stays empty.
        let mut cells: Vec<Option<ArrayRef>> = vec![None; header.len()];
        for (i, a) in asked.iter().zip(b.columns()) {
            let text = match a.data_type() {
                DataType::Utf8View => a.clone(),
                _ => arrow_cast::cast(a, &DataType::Utf8View).map_err(|_| {
                    fail(
                        "unreadable",
                        json!({ "what": "parquet", "column": header[*i] }),
                    )
                })?,
            };
            cells[*i] = Some(text);
        }
        for n in 0..b.num_rows() {
            line += 1;
            typed.push(line, |_, at| {
                let At::Index(idx) = at else { return None };
                let parts: Vec<&str> = idx
                    .iter()
                    .map(|i| {
                        let a = cells[*i].as_ref()?.as_string_view();
                        a.is_valid(n).then(|| a.value(n))
                    })
                    .collect::<Option<_>>()?;
                Some(parts.join(" "))
            })?;
        }
    }
    typed.finish()?;
    Ok(Done {
        first,
        end,
        records: line as u64,
    })
}

/// Records a JSON document gives, at most this many.
const JSON_RECORDS_MAX: usize = 5_000_000;

fn too_many() -> Failure {
    fail("too_large", json!({ "max_rows": JSON_RECORDS_MAX }))
}

/// The records under a pointer whose `*` segments walk every value: each
/// with the keys it was reached through.
fn walk<'a>(
    v: &'a Value,
    segments: &[&str],
    keys: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, &'a Value)>,
) -> Result<(), Failure> {
    let Some((first, rest)) = segments.split_first() else {
        if out.len() >= JSON_RECORDS_MAX {
            return Err(too_many());
        }
        out.push((keys.clone(), v));
        return Ok(());
    };
    match (*first, v) {
        ("*", Value::Object(o)) => {
            for (k, child) in o {
                keys.push(k.clone());
                walk(child, rest, keys, out)?;
                keys.pop();
            }
        }
        ("*", Value::Array(a)) => {
            for (i, child) in a.iter().enumerate() {
                keys.push(i.to_string());
                walk(child, rest, keys, out)?;
                keys.pop();
            }
        }
        (seg, _) => {
            let seg = seg.replace("~1", "/").replace("~0", "~");
            let child = match v {
                Value::Object(o) => o.get(&seg),
                Value::Array(a) => seg.parse::<usize>().ok().and_then(|i| a.get(i)),
                _ => None,
            };
            if let Some(c) = child {
                walk(c, rest, keys, out)?;
            }
        }
    }
    Ok(())
}

/// A `base` written `^/pointer`: the document's number of the column's
/// `format` unit (`epoch_s`…), as the RFC 3339 instant a count is added to.
fn based(r: &Read, doc: &Value) -> Result<Option<Read>, Failure> {
    if !r
        .columns
        .iter()
        .any(|c| c.base.as_deref().is_some_and(|b| b.starts_with('^')))
    {
        return Ok(None);
    }
    let mut r = r.clone();
    for c in &mut r.columns {
        let Some(p) = c.base.as_deref().and_then(|b| b.strip_prefix('^')) else {
            continue;
        };
        let unit = match c.format.as_deref() {
            Some("epoch_s") => 1e6,
            Some("epoch_us") => 1.0,
            _ => 1e3,
        };
        let us = doc
            .pointer(p)
            .and_then(Value::as_f64)
            .map(|x| x * unit)
            .filter(|x| x.is_finite() && x.abs() < 9e18)
            .and_then(|x| chrono::DateTime::from_timestamp_micros(x.round() as i64))
            .ok_or_else(|| fail("invalid_value", json!({ "name": c.name, "value": p })))?;
        c.base = Some(us.to_rfc3339());
    }
    Ok(Some(r))
}

pub(crate) fn read_json<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    // A file packed in gzip (each entry of a tar of traces) is read unpacked.
    let mut head = [0u8; 2];
    let n = file.reader().read(&mut head).map_err(unread)?;
    let packed = n == 2 && head == [0x1f, 0x8b];
    let open = || -> BufReader<Box<dyn std::io::Read + '_>> {
        let from = file.reader();
        BufReader::with_capacity(
            64 * 1024,
            match packed {
                true => Box::new(flate2::read::MultiGzDecoder::new(from)),
                false => Box::new(from),
            },
        )
    };
    let pointer = r.records.as_deref().unwrap_or("");
    // Records by position: their arrays are side by side in one object.
    if r.columnar && r.format == Format::Json {
        let mut bytes = Vec::new();
        open()
            .take(READ_MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(unread)?;
        if bytes.len() > READ_MAX_BYTES {
            return Err(fail("too_large", json!({ "max": READ_MAX_BYTES })));
        }
        let doc = serde_json::from_slice(&bytes)
            .map_err(|_| fail("unreadable", json!({ "what": "json" })))?;
        return records_of(r, row, &doc, pointer, out);
    }
    // The fields beside the records are found first: they may come after.
    let beside = beside(r);
    let doc = match beside.is_empty() || r.format == Format::Xml {
        true => Value::Null,
        false => documents::fields(open(), &beside)?,
    };
    let based = based(r, &doc)?;
    let r = based.as_ref().unwrap_or(r);
    let mut typed = Typed::new(r, row, &[], out)?;
    let mut line = 0;
    let mut each = |keys: &[String], record: Value| {
        line += 1;
        typed.push(line, |c, at| record_cell(r, c, at, &doc, keys, &record))?;
        Ok::<_, Failure>(())
    };
    // XML: `records` is the element path (`FICHES/FICHE`), each element a
    // JSON-like record (attributes `@name`, repeated children as arrays).
    match r.format {
        Format::Xml => {
            import_read::xml_each(open(), pointer, READ_MAX_BYTES, |v| Ok(each(&[], v)?))
                .map_err(|XmlFailure(f)| f)?;
        }
        _ => documents::records(open(), pointer, &mut each)?,
    }
    typed.finish()
}

/// The failure of a record, or of the XML around it.
struct XmlFailure(Failure);

impl From<Failure> for XmlFailure {
    fn from(f: Failure) -> Self {
        XmlFailure(f)
    }
}

impl From<import_read::ReadError> for XmlFailure {
    fn from(e: import_read::ReadError) -> Self {
        XmlFailure(match e {
            import_read::ReadError::TooLarge(l) if l.what == "record_bytes" => {
                fail("too_large", json!({ "max": READ_MAX_BYTES }))
            }
            _ => fail("unreadable", json!({ "what": "xml" })),
        })
    }
}

/// The pointers of the columns read beside the records (`^/…`).
fn beside(r: &Read) -> Vec<String> {
    fn find(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) if s.starts_with("^/") => out.push(s[1..].to_string()),
            Value::Array(a) => a.iter().for_each(|v| find(v, out)),
            Value::Object(o) => o.values().for_each(|v| find(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    find(&json!(r.columns), &mut out);
    out
}

/// A web page read as a document of three arrays: `ld` (every JSON-LD
/// object, `@graph` flattened), `meta` (one object: `<meta>` name or
/// property to content, plus `title` and `canonical`) and `links` (each
/// `<a href>` with its text), then walked like JSON.
pub(crate) fn read_html<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let bytes = whole(file, READ_MAX_BYTES as u64)?;
    let doc = html_doc(&String::from_utf8_lossy(&bytes));
    records_of(r, row, &doc, r.records.as_deref().unwrap_or(""), out)
}

fn html_doc(text: &str) -> Value {
    use scraper::{Html, Selector};
    let page = Html::parse_document(text);
    let sel = |s: &str| Selector::parse(s).expect("static selector");
    let mut ld = Vec::new();
    for script in page.select(&sel(r#"script[type="application/ld+json"]"#)) {
        // A malformed block is skipped: the page's other blocks still read.
        let Ok(v) = serde_json::from_str::<Value>(&script.text().collect::<String>()) else {
            continue;
        };
        let items = match v {
            Value::Array(a) => a,
            v => vec![v],
        };
        for item in items {
            match item.get("@graph").and_then(Value::as_array) {
                Some(graph) => ld.extend(graph.iter().cloned()),
                None => ld.push(item),
            }
        }
    }
    let mut meta = serde_json::Map::new();
    for m in page.select(&sel("meta[content]")) {
        let e = m.value();
        if let Some(k) = e.attr("property").or_else(|| e.attr("name")) {
            meta.entry(k.to_string())
                .or_insert_with(|| Value::String(e.attr("content").unwrap_or("").to_string()));
        }
    }
    if let Some(t) = page.select(&sel("title")).next() {
        meta.insert(
            "title".into(),
            Value::String(t.text().collect::<String>().trim().to_string()),
        );
    }
    if let Some(href) = page
        .select(&sel(r#"link[rel="canonical"][href]"#))
        .next()
        .and_then(|l| l.value().attr("href"))
    {
        meta.insert("canonical".into(), Value::String(href.to_string()));
    }
    let links: Vec<Value> = page
        .select(&sel("a[href]"))
        .map(|a| {
            let text = a.text().collect::<Vec<_>>().join(" ");
            json!({
                "href": a.value().attr("href").unwrap_or(""),
                "text": text.split_whitespace().collect::<Vec<_>>().join(" "),
            })
        })
        .collect();
    json!({ "ld": ld, "meta": [meta], "links": links })
}

/// The records a pointer reaches in a document, typed.
fn records_of<'a>(
    r: &Read,
    row: &Cols,
    doc: &Value,
    pointer: &str,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let unreadable = || fail("unreadable", json!({ "what": "json" }));
    let segments: Vec<&str> = pointer.split('/').skip(1).collect();
    let mut found = Vec::new();
    walk(doc, &segments, &mut Vec::new(), &mut found)?;
    if found.is_empty() && !pointer.contains('*') {
        return Err(unreadable());
    }
    let based = based(r, doc)?;
    let r = based.as_ref().unwrap_or(r);
    let mut typed = Typed::new(r, row, &[], out)?;
    let mut n = 0;
    // One record at a time: all of them at once hold many times the document.
    let mut push = |keys: &[String], item: &Value| {
        n += 1;
        if n > JSON_RECORDS_MAX {
            return Err(too_many());
        }
        typed.push(n, |c, at| record_cell(r, c, at, doc, keys, item))?;
        Ok(())
    };
    // The records: each array reached, or an object of arrays read by position.
    for (keys, v) in found {
        match (r.columnar, v) {
            (true, Value::Object(o)) => {
                let lens = o.values().filter_map(Value::as_array).map(Vec::len);
                let len = lens.max().unwrap_or(0);
                // A value takes two bytes at least: more places than that means arrays of
                // different lengths, and each empty place would still be read.
                if len.saturating_mul(o.len()) > READ_MAX_BYTES / 2 {
                    return Err(fail("too_large", json!({ "max": READ_MAX_BYTES / 2 })));
                }
                for i in 0..len {
                    let rec: serde_json::Map<String, Value> = o
                        .iter()
                        .map(|(k, a)| (k.clone(), a.get(i).cloned().unwrap_or(Value::Null)))
                        .collect();
                    push(&keys, &Value::Object(rec))?;
                }
            }
            (false, Value::Array(a)) if !pointer.ends_with('*') => {
                for e in a {
                    push(&keys, e)?;
                }
            }
            (false, v) if pointer.contains('*') => push(&keys, v)?,
            _ => return Err(unreadable()),
        }
    }
    typed.finish()
}

/// The cell of a column in a record: by its key, or by `^/…` a field of the
/// document beside the records.
fn record_cell(
    r: &Read,
    c: &Column,
    at: &At,
    doc: &Value,
    keys: &[String],
    record: &Value,
) -> Option<String> {
    let At::Key(names) = at else { return None };
    let as_json = c.kind == ColumnType::Json;
    let parts: Option<Vec<String>> = names
        .iter()
        .map(|k| match k.strip_prefix('^') {
            Some(root) => cell_of_json(doc, root, as_json),
            None => match r.keys.iter().position(|n| n == k) {
                Some(p) => keys.get(p).cloned(),
                None => cell_of_json(record, k, as_json),
            },
        })
        .collect();
    parts.map(|p| p.join(" "))
}

/// Typed rows of records read from a document (JSON, XML, iCalendar).
fn typed_records<'a>(
    r: &Read,
    row: &Cols,
    doc: &Value,
    records: &[(Vec<String>, Value)],
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let based = based(r, doc)?;
    let r = based.as_ref().unwrap_or(r);
    let mut typed = Typed::new(r, row, &[], out)?;
    for (i, (keys, item)) in records.iter().enumerate() {
        typed.push(i + 1, |c, at| record_cell(r, c, at, doc, keys, item))?;
    }
    typed.finish()
}

/// iCalendar: a record per `VEVENT`, keys `uid`, `summary`, `start`, `end`
/// (RFC 3339; a `DURATION` gives the end), `category`, `url`, `description`.
pub(crate) fn read_ical<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let bytes = whole(file, READ_MAX_BYTES as u64)?;
    let events = pnex_core::ical::events(&bytes)
        .map_err(|_| fail("unreadable", json!({ "what": "ical" })))?;
    let records: Vec<(Vec<String>, Value)> = events
        .into_iter()
        .map(|(_, i)| {
            let description = i
                .attrs
                .as_ref()
                .and_then(|a| a.get("description"))
                .cloned()
                .unwrap_or(Value::Null);
            let rec = json!({
                "uid": i.external_id, "summary": i.label, "start": i.planned_start,
                "end": i.planned_end, "category": i.category, "url": i.source_url,
                "description": description,
            });
            (Vec::new(), rec)
        })
        .collect();
    typed_records(r, row, &Value::Null, &records, out)
}

/// Fixed-size records (D939): each column reads its type at its byte offset.
pub(crate) fn read_binary<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let size = r.record_size.unwrap_or(0) as usize;
    if size == 0 || !file.len().is_multiple_of(size as u64) {
        return Err(fail("unreadable", json!({ "what": "record size" })));
    }
    let big = r.endian.as_deref() != Some("little");
    let mut typed = Typed::new(r, row, &[], out)?;
    let mut from = std::io::BufReader::new(file.reader());
    let mut rec = vec![0u8; size];
    for i in 0..file.len() / size as u64 {
        from.read_exact(&mut rec).map_err(unread)?;
        typed.push(i as usize + 1, |c, at| {
            let At::Index(idx) = at else { return None };
            let off = *idx.first()?;
            let take = |n: usize| rec.get(off..off + n);
            macro_rules! num {
                ($t:ty, $n:expr) => {{
                    let b: [u8; $n] = take($n)?.try_into().ok()?;
                    if big {
                        <$t>::from_be_bytes(b)
                    } else {
                        <$t>::from_le_bytes(b)
                    }
                }};
            }
            Some(match c.binary.as_deref()? {
                "u8" => take(1)?[0].to_string(),
                "u16" => num!(u16, 2).to_string(),
                "u32" => num!(u32, 4).to_string(),
                "u64" => num!(u64, 8).to_string(),
                "i32" => num!(i32, 4).to_string(),
                "i64" => num!(i64, 8).to_string(),
                "f32" => num!(f32, 4).to_string(),
                "f64" => num!(f64, 8).to_string(),
                _ => return None,
            })
        })?;
    }
    typed.finish()
}
