//! Readers of outside files (partners.md D301): hostile input, read with
//! caps (§5): zip bombs refused from the central directory, XML without DTD
//! or entities and with a bounded depth, sheets of a bounded number of cells.

use std::io::{Cursor, Read};

use serde_json::{Map, Value};

/// Decompressed size of a source (zip content, xlsx parts).
pub const UNZIPPED_MAX: u64 = 200 * 1024 * 1024;
const ZIP_ENTRIES_MAX: usize = 10_000;
const XML_DEPTH_MAX: usize = 32;
/// Cells of the rectangle a sheet spans. The reader fills all of it, empty cells
/// too: a file of a few KB can span billions.
const CELLS_MAX: usize = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// Not the expected format, or broken.
    Malformed,
    TooLarge(Limit),
}

/// The limit a source went over: `what` (`rows`, `bytes`, `entries`,
/// `depth`), what was found, the maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub what: &'static str,
    pub found: u64,
    pub max: u64,
}

impl Limit {
    fn of(what: &'static str, found: usize, max: usize) -> ReadError {
        ReadError::TooLarge(Self {
            what,
            found: found as u64,
            max: max as u64,
        })
    }

    /// `{<what>: found, max}`, the arguments of `import-source-too-large`.
    pub fn args(&self) -> Value {
        serde_json::json!({ self.what: self.found, "max": self.max })
    }
}

fn zip_guard(bytes: &[u8]) -> Result<(), ReadError> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| ReadError::Malformed)?;
    if z.len() > ZIP_ENTRIES_MAX {
        return Err(Limit::of("entries", z.len(), ZIP_ENTRIES_MAX));
    }
    let mut total = 0u64;
    for i in 0..z.len() {
        let f = z.by_index_raw(i).map_err(|_| ReadError::Malformed)?;
        total = total.saturating_add(f.size());
    }
    if total > UNZIPPED_MAX {
        return Err(Limit::of("bytes", total as usize, UNZIPPED_MAX as usize));
    }
    Ok(())
}

/// A raw LZMA stream (`.lzma`, as Dukascopy's `.bi5`), capped at
/// [`UNZIPPED_MAX`] like a zip.
pub fn unlzma(bytes: &[u8]) -> Result<Vec<u8>, ReadError> {
    struct Capped(Vec<u8>, bool);
    impl std::io::Write for Capped {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if (self.0.len() + buf.len()) as u64 > UNZIPPED_MAX {
                self.1 = true;
                return Err(std::io::Error::other("too large"));
            }
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut out = Capped(Vec::new(), false);
    match lzma_rs::lzma_decompress(&mut std::io::BufReader::new(bytes), &mut out) {
        Ok(()) => Ok(out.0),
        Err(_) if out.1 => Err(Limit::of(
            "unzipped_bytes",
            out.0.len(),
            UNZIPPED_MAX as usize,
        )),
        Err(_) => Err(ReadError::Malformed),
    }
}

/// UTF-8, else Latin-1 (a CSV saved by a spreadsheet on Windows).
pub fn text_of(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        // shortcut: Latin-1, not Windows-1252 (0x80–0x9F differ: €, curly
        // quotes); use encoding_rs when such files show up.
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    }
}

fn cell(c: &calamine::Data) -> String {
    use calamine::Data;
    match c {
        Data::Empty | Data::Error(_) => String::new(),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::DateTime(d) => date_cell(d.as_f64(), d.is_duration()),
        other => other.to_string(),
    }
}

/// `YYYY-MM-DD`, with `THH:MM:SS` when it has a time; the time alone of a duration
/// or of a cell without a day.
fn date_cell(serial: f64, duration: bool) -> String {
    let secs = (serial.max(0.0) * 86_400.0).round() as u64;
    let (day, time) = (secs / 86_400, secs % 86_400);
    let (h, m, s) = (time / 3600, time / 60 % 60, time % 60);
    if duration || (day == 0 && time > 0) {
        return format!("{:02}:{m:02}:{s:02}", day * 24 + h);
    }
    let date = chrono::NaiveDate::from_ymd_opt(1899, 12, 30)
        .and_then(|o| o.checked_add_days(chrono::Days::new(day)));
    match date {
        Some(d) if time > 0 => format!("{d}T{h:02}:{m:02}:{s:02}"),
        Some(d) => d.to_string(),
        None => String::new(),
    }
}

type Book<'a> = calamine::Sheets<Cursor<&'a [u8]>>;

/// A workbook, its zip already checked. An OpenDocument one is expanded when it
/// opens: its cells are counted before.
pub(crate) fn open_book(bytes: &[u8]) -> Result<Book<'_>, ReadError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| ReadError::Malformed)?;
    if let (true, Ok(xml)) = (
        zip.index_for_name("mimetype").is_some(),
        zip.by_name("content.xml"),
    ) {
        ods_cells(std::io::BufReader::new(xml.take(UNZIPPED_MAX)))?;
    }
    calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|_| ReadError::Malformed)
}

/// Refuses a table of an OpenDocument file that spans too many cells. The empty
/// rows and cells an editor repeats up to the edge do not count.
fn ods_cells(from: impl std::io::BufRead) -> Result<(), ReadError> {
    use quick_xml::events::Event;
    let mut xml = quick_xml::Reader::from_reader(from);
    let mut buf = Vec::new();
    let (mut row, mut rows, mut col, mut cols) = (0usize, 1usize, 0usize, 0usize);
    loop {
        buf.clear();
        let e = match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) => e,
            Ok(Event::Eof) => return Ok(()),
            Ok(_) => continue,
            Err(_) => return Err(ReadError::Malformed),
        };
        let (mut repeat, mut full) = (1usize, false);
        for a in e.attributes().flatten() {
            match a.key.local_name().as_ref() {
                "number-rows-repeated" | "number-columns-repeated" => {
                    repeat = a.value.parse().map_err(|_| ReadError::Malformed)?;
                }
                "value-type" | "formula" => full = true,
                _ => {}
            }
        }
        match e.local_name().as_ref() {
            "table" => (row, rows, col, cols) = (0, 1, 0, 0),
            "table-row" => {
                row = row.saturating_add(rows);
                (rows, col) = (repeat, 0);
            }
            "table-cell" | "covered-table-cell" => {
                col = col.saturating_add(repeat);
                if full {
                    cols = cols.max(col);
                    span(row.saturating_add(rows), cols)?;
                }
            }
            _ => {}
        }
    }
}

fn span(rows: usize, cols: usize) -> Result<(), ReadError> {
    match rows.saturating_mul(cols) {
        n if n > CELLS_MAX => Err(Limit::of("cells", n, CELLS_MAX)),
        _ => Ok(()),
    }
}

/// The cells of one sheet, once their rectangle is known to fit.
pub(crate) fn sheet_range(
    book: &mut Book<'_>,
    name: &str,
) -> Result<calamine::Range<calamine::Data>, ReadError> {
    use calamine::Reader;
    macro_rules! check {
        ($b:expr) => {
            if let Ok(mut cells) = $b.worksheet_cells_reader(name) {
                let (mut rows, mut cols) = (0, 0);
                while let Some(c) = cells.next_cell().map_err(|_| ReadError::Malformed)? {
                    let (r, c) = c.get_position();
                    (rows, cols) = (rows.max(r as usize + 1), cols.max(c as usize + 1));
                    span(rows, cols)?;
                }
            }
        };
    }
    match book {
        calamine::Sheets::Xlsx(b) => check!(b),
        calamine::Sheets::Xlsb(b) => check!(b),
        // 65 536 rows of 256 at most, or counted when it opened.
        calamine::Sheets::Xls(_) | calamine::Sheets::Ods(_) => {}
    }
    book.worksheet_range(name).map_err(|_| ReadError::Malformed)
}

/// Every row of one sheet as text cells (a pipeline's `read` of a
/// spreadsheet): the sheet named `sheet`, or at that position from 1, or the
/// first. `None` when the workbook has no such sheet.
pub fn sheet_table(
    bytes: &[u8],
    sheet: Option<&str>,
) -> Result<Option<Vec<Vec<String>>>, ReadError> {
    use calamine::Reader;
    zip_guard(bytes)?;
    let mut book = open_book(bytes)?;
    let names = book.sheet_names();
    let name = match sheet {
        None => names.first().cloned(),
        Some(s) => match s.parse::<usize>() {
            Ok(n) if n >= 1 => names.get(n - 1).cloned(),
            _ => names.iter().find(|x| x.as_str() == s).cloned(),
        },
    };
    let Some(name) = name else {
        return Ok(None);
    };
    let range = sheet_range(&mut book, &name)?;
    Ok(Some(
        range.rows().map(|r| r.iter().map(cell).collect()).collect(),
    ))
}

/// Says how many bytes a [`Held`] reader may still give: what a parser keeps
/// in memory stays bounded, whatever the file.
#[derive(Clone)]
pub struct Holder(std::rc::Rc<std::cell::Cell<Option<u64>>>);

impl Holder {
    /// What is read from here on is kept: `max` bytes at most.
    pub fn hold(&self, max: u64) {
        self.0.set(Some(max));
    }

    /// What is read from here on is dropped.
    pub fn free(&self) {
        if !self.over() {
            self.0.set(None);
        }
    }

    /// The reader stopped on its bound.
    pub fn over(&self) -> bool {
        self.0.get() == Some(0)
    }
}

/// A reader that stops past what its [`Holder`] allows.
pub struct Held<R> {
    from: R,
    left: Holder,
}

impl<R: std::io::BufRead> Held<R> {
    pub fn new(from: R) -> Self {
        let left = Holder(std::rc::Rc::new(std::cell::Cell::new(None)));
        Held { from, left }
    }

    pub fn holder(&self) -> Holder {
        self.left.clone()
    }
}

impl<R: std::io::BufRead> std::io::BufRead for Held<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.left.over() {
            return Err(std::io::Error::other("past its bound"));
        }
        let max = self.left.0.get().unwrap_or(u64::MAX);
        let buf = self.from.fill_buf()?;
        Ok(&buf[..buf.len().min(usize::try_from(max).unwrap_or(usize::MAX))])
    }

    fn consume(&mut self, n: usize) {
        if let Some(left) = self.left.0.get() {
            self.left.0.set(Some(left.saturating_sub(n as u64)));
        }
        self.from.consume(n);
    }
}

impl<R: std::io::BufRead> std::io::Read for Held<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let buf = std::io::BufRead::fill_buf(self)?;
        let n = buf.len().min(out.len());
        out[..n].copy_from_slice(&buf[..n]);
        std::io::BufRead::consume(self, n);
        Ok(n)
    }
}

/// A text as UTF-8: a byte that is not part of it is read as Latin-1, as
/// [`text_of`] does for a whole text.
struct Utf8<R> {
    from: R,
    /// Read, not decoded: the start of a character at most.
    raw: Vec<u8>,
    text: Vec<u8>,
    at: usize,
}

impl<R: std::io::Read> std::io::Read for Utf8<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.text.len() {
            self.text.clear();
            self.at = 0;
            let held = self.raw.len();
            self.raw.resize(held + 64 * 1024, 0);
            let n = loop {
                match self.from.read(&mut self.raw[held..]) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    got => break got?,
                }
            };
            self.raw.truncate(held + n);
            let mut done = 0;
            while done < self.raw.len() {
                match std::str::from_utf8(&self.raw[done..]) {
                    Ok(s) => {
                        self.text.extend_from_slice(s.as_bytes());
                        done = self.raw.len();
                    }
                    Err(e) => {
                        let valid = done + e.valid_up_to();
                        self.text.extend_from_slice(&self.raw[done..valid]);
                        done = valid;
                        // Cut at the end of what was read: the rest may follow.
                        if e.error_len().is_none() && n > 0 {
                            break;
                        }
                        let c = self.raw[done] as char;
                        self.text
                            .extend_from_slice(c.encode_utf8(&mut [0; 2]).as_bytes());
                        done += 1;
                    }
                }
            }
            self.raw.drain(..done);
            if n == 0 && self.text.is_empty() {
                return Ok(0);
            }
        }
        let n = out.len().min(self.text.len() - self.at);
        out[..n].copy_from_slice(&self.text[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// XML → JSON-like records, one at a time: the memory holds one of them, of
/// `max` bytes at most. An element is an object of its attributes (`@name`) and
/// children (repeated ones as arrays), or its text when it has neither. `path`
/// names the record elements from the root (`root/item`; the root alone when
/// empty).
pub fn xml_each<E: From<ReadError>>(
    from: impl std::io::Read,
    path: &str,
    max: usize,
    mut each: impl FnMut(Value) -> Result<(), E>,
) -> Result<(), E> {
    use quick_xml::events::Event;
    let held = Held::new(std::io::BufReader::new(Utf8 {
        from,
        raw: Vec::new(),
        text: Vec::new(),
        at: 0,
    }));
    let holder = held.holder();
    let malformed = |holder: &Holder| match holder.over() {
        true => Limit::of("record_bytes", max, max),
        false => ReadError::Malformed,
    };
    let mut reader = quick_xml::Reader::from_reader(held);
    // (name, attributes+children, text)
    let mut stack: Vec<(String, Map<String, Value>, String)> = Vec::new();
    let mut segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let (any_root, mut rooted) = (segs.is_empty(), false);
    if any_root {
        segs.push("");
    }
    let attrs = |e: &quick_xml::events::BytesStart| -> Result<Map<String, Value>, ReadError> {
        let mut m = Map::new();
        for a in e.attributes() {
            let a = a.map_err(|_| ReadError::Malformed)?;
            let v = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|_| ReadError::Malformed)?;
            m.insert(
                format!("@{}", a.key.local_name().as_ref()),
                Value::String(v.into_owned()),
            );
        }
        Ok(m)
    };
    let close = |map: Map<String, Value>, txt: String| -> Value {
        // Text is trimmed once whole (references split it in fragments).
        let txt = txt.trim().to_string();
        if map.is_empty() {
            return Value::String(txt);
        }
        let mut map = map;
        if !txt.is_empty() {
            map.insert("#text".into(), Value::String(txt));
        }
        Value::Object(map)
    };
    // Whether the open elements lead to a record, or are in one.
    let leads = |stack: &[(String, Map<String, Value>, String)]| {
        any_root || stack.iter().zip(&segs).all(|((n, ..), s)| n == s)
    };
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let inside = stack.len() >= segs.len() && leads(&stack);
        if !inside {
            holder.hold(max as u64);
        }
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|_| malformed(&holder))?;
        let ended = match event {
            // No DTD: no entity can be declared, expanded nor fetched.
            Event::DocType(_) => return Err(ReadError::Malformed.into()),
            Event::Start(e) => {
                if stack.len() >= XML_DEPTH_MAX {
                    return Err(Limit::of("depth", stack.len() + 1, XML_DEPTH_MAX).into());
                }
                let name = e.local_name().as_ref().to_string();
                stack.push((name, attrs(&e)?, String::new()));
                false
            }
            Event::Empty(e) => {
                let name = e.local_name().as_ref().to_string();
                stack.push((name, attrs(&e)?, String::new()));
                true
            }
            Event::Text(t) => {
                if let (true, Some((_, _, txt))) = (inside, stack.last_mut()) {
                    txt.push_str(&t);
                }
                false
            }
            // `&amp;`, `&#233;`…: predefined and character references only.
            Event::GeneralRef(r) => {
                let c = match r.resolve_char_ref().map_err(|_| ReadError::Malformed)? {
                    Some(c) => c.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(&r)
                        .ok_or(ReadError::Malformed)?
                        .to_string(),
                };
                if let (true, Some((_, _, txt))) = (inside, stack.last_mut()) {
                    txt.push_str(&c);
                }
                false
            }
            Event::CData(t) => {
                if let (true, Some((_, _, txt))) = (inside, stack.last_mut()) {
                    txt.push_str(&t);
                }
                false
            }
            Event::End(_) => true,
            Event::Eof => break,
            _ => false,
        };
        if !ended {
            continue;
        }
        let record = stack.len() == segs.len() && leads(&stack);
        let part = stack.len() > segs.len() && leads(&stack);
        let (name, map, txt) = stack.pop().ok_or(ReadError::Malformed)?;
        rooted |= stack.is_empty();
        if record {
            each(close(map, txt))?;
        } else if let (true, Some((_, parent, _))) = (part, stack.last_mut()) {
            let v = close(map, txt);
            match parent.get_mut(&name) {
                Some(Value::Array(a)) => a.push(v),
                Some(prev) => {
                    let first = prev.take();
                    *prev = Value::Array(vec![first, v]);
                }
                None => {
                    parent.insert(name, v);
                }
            }
        }
    }
    match rooted && stack.is_empty() {
        true => Ok(()),
        false => Err(ReadError::Malformed.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn xml_rows(xml: &str, path: &str) -> Result<Vec<Value>, ReadError> {
        let mut rows = Vec::new();
        xml_each(xml.as_bytes(), path, usize::MAX, |v| {
            rows.push(v);
            Ok::<_, ReadError>(())
        })?;
        Ok(rows)
    }

    #[test]
    fn xml_records_by_path() {
        let xml = r#"<?xml version="1.0"?><fiches><fiche id="1"><code>RNCP1</code><t>A &amp; B &#233;</t><certificateurs><c>A</c><c>B</c></certificateurs></fiche><fiche id="2"><code>RS2</code></fiche></fiches>"#;
        let rows = xml_rows(xml, "fiches/fiche").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["@id"], json!("1"));
        assert_eq!(rows[0]["code"], json!("RNCP1"));
        assert_eq!(rows[0]["t"], json!("A & B é"));
        assert_eq!(rows[0]["certificateurs"]["c"], json!(["A", "B"]));
    }

    #[test]
    fn xml_records_come_one_at_a_time_under_a_bound() {
        let mut got = Vec::new();
        let mut xml = b"<r>pad<other><i>0</i></other>".to_vec();
        // Latin-1, beside the start of a UTF-8 character cut by the end.
        xml.extend(b"<i>caf\xe9</i><i a='1'><i>in</i></i><i/></r>");
        let each = |v| {
            got.push(v);
            Ok::<_, ReadError>(())
        };
        xml_each(&xml[..], "r/i", 100, each).unwrap();
        assert_eq!(
            Value::Array(got),
            json!(["café", {"@a": "1", "i": "in"}, ""])
        );
        let long = format!("<r><i>a</i><i><b>{}</b></i></r>", "x".repeat(200));
        let refused = xml_each(long.as_bytes(), "r/i", 100, |_| Ok::<_, ReadError>(()));
        assert!(
            matches!(refused, Err(ReadError::TooLarge(_))),
            "{refused:?}"
        );
        assert!(xml_each(&b"<r><i>a</i>"[..], "r/i", 100, |_| Ok::<_, ReadError>(())).is_err());
    }

    #[test]
    fn xml_with_a_dtd_is_refused() {
        let xml = r#"<?xml version="1.0"?><!DOCTYPE a [<!ENTITY x SYSTEM "file:///etc/passwd">]><a>&x;</a>"#;
        assert_eq!(xml_rows(xml, ""), Err(ReadError::Malformed));
    }

    #[test]
    fn a_zip_bomb_is_refused() {
        // Declared sizes over the cap: refused before any inflate.
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().large_file(true);
        w.start_file("big.csv", opts).unwrap();
        let chunk = vec![b'a'; 1 << 20];
        for _ in 0..201 {
            w.write_all(&chunk).unwrap();
        }
        let bomb = w.finish().unwrap().into_inner();
        match zip_guard(&bomb) {
            Err(ReadError::TooLarge(l)) => {
                assert_eq!((l.what, l.max), ("bytes", UNZIPPED_MAX));
                assert_eq!(l.args()["max"], UNZIPPED_MAX);
                assert!(l.args()["bytes"].as_u64() > Some(UNZIPPED_MAX));
            }
            other => panic!("{other:?}"),
        }
    }

    fn zipped(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in parts {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    /// A workbook of one sheet with these rows.
    fn xlsx(rows: &str) -> Vec<u8> {
        let sheet = format!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#
        );
        let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="22"/></cellXfs></styleSheet>"#;
        zipped(&[
            (
                "[Content_Types].xml",
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/styles.xml", styles),
            ("xl/worksheets/sheet1.xml", &sheet),
        ])
    }

    #[test]
    fn a_sheet_is_read_and_garbage_refused() {
        let bytes = xlsx(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>siret</t></is></c></row><row r="2"><c r="A2"><v>12</v></c><c r="B2" t="inlineStr"><is><t>Été</t></is></c></row>"#,
        );
        let table = sheet_table(&bytes, None).unwrap().unwrap();
        assert_eq!(table, [["siret", ""], ["12", "Été"]]);
        assert_eq!(sheet_table(&bytes, Some("none")), Ok(None));
        // An OLE2 header with a junk body: an error, never a panic.
        let mut ole = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".to_vec();
        ole.extend(vec![0xFF; 4096]);
        assert!(sheet_table(&ole, None).is_err());
    }

    #[test]
    fn a_date_cell_keeps_its_time() {
        assert_eq!(date_cell(46024.0, false), "2026-01-02");
        assert_eq!(date_cell(46024.604166666664, false), "2026-01-02T14:30:00");
        assert_eq!(date_cell(0.604166666664, false), "14:30:00");
        assert_eq!(date_cell(1.25, true), "30:00:00");
        let bytes = xlsx(r#"<row r="1"><c r="A1" s="1"><v>46024.604166666664</v></c></row>"#);
        let table = sheet_table(&bytes, None).unwrap().unwrap();
        assert_eq!(table, [["2026-01-02T14:30:00"]]);
    }

    /// The two corners of a sheet: a few KB, billions of cells once filled.
    #[test]
    fn a_sheet_that_spans_too_many_cells_is_refused() {
        let wide = xlsx(
            r#"<row r="1"><c r="A1"><v>1</v></c></row><row r="6000"><c r="XFD6000"><v>1</v></c></row>"#,
        );
        let refused = sheet_table(&wide, None).unwrap_err();
        assert!(matches!(refused, ReadError::TooLarge(l) if l.what == "cells"));

        let ods = |rows: &str| {
            let body = format!(
                r#"<office:document-content xmlns:office="o" xmlns:table="t"><office:body><office:spreadsheet><table:table table:name="S">{rows}</table:table></office:spreadsheet></office:body></office:document-content>"#
            );
            zipped(&[
                ("mimetype", "application/vnd.oasis.opendocument.spreadsheet"),
                ("content.xml", &body),
                ("META-INF/manifest.xml", "<manifest/>"),
            ])
        };
        let cell = r#"<table:table-cell office:value-type="float" office:value="1" table:number-columns-repeated="16000"/>"#;
        let bomb = ods(&format!(
            r#"<table:table-row table:number-rows-repeated="1000000">{cell}</table:table-row>"#
        ));
        let refused = sheet_table(&bomb, None).unwrap_err();
        assert!(matches!(refused, ReadError::TooLarge(l) if l.what == "cells"));
        // The empty end an editor writes up to the edge of the sheet.
        let usual = ods(
            r#"<table:table-row><table:table-cell office:value-type="float" office:value="1"/><table:table-cell table:number-columns-repeated="16383"/></table:table-row><table:table-row table:number-rows-repeated="1048575"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>"#,
        );
        assert_eq!(sheet_table(&usual, None).unwrap().unwrap(), [["1"]]);
    }

    #[test]
    fn a_text_that_is_not_utf8_reads_as_latin1() {
        assert_eq!(text_of(b"B\xe9ziers"), "Béziers");
    }

    #[test]
    fn lzma_streams_are_read_and_junk_refused() {
        let raw: Vec<u8> = (0..4000_u32).flat_map(|i| i.to_be_bytes()).collect();
        let mut packed = Vec::new();
        lzma_rs::lzma_compress(&mut std::io::Cursor::new(&raw), &mut packed).unwrap();
        assert_eq!(unlzma(&packed).unwrap(), raw);
        assert!(matches!(unlzma(b"not lzma"), Err(ReadError::Malformed)));
    }
}
