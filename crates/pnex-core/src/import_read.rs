//! Readers of import sources (partners.md D301): hostile input, read
//! with caps (§5): zip bombs refused from the central directory and the
//! inflate itself capped, XML without DTD or entities and with a bounded
//! depth, sheets cut at the row cap. Each reader yields the records the
//! mapping plans (`ontology::import`).

use std::io::{Cursor, Read};

use serde_json::{Map, Value};

use crate::ontology::import::{json_rows, parse_csv, table_rows, Mapping, SourceFormat, ROWS_MAX};

/// Decompressed size of a source (zip content, xlsx parts).
pub const UNZIPPED_MAX: u64 = 200 * 1024 * 1024;
const ZIP_ENTRIES_MAX: usize = 10_000;
const XML_DEPTH_MAX: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// Not the expected format, or broken.
    Malformed,
    TooLarge(Limit),
    /// The format cannot be told (no mapping format, no known extension).
    UnknownFormat,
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

fn zip_guard(bytes: &[u8]) -> Result<zip::ZipArchive<Cursor<&[u8]>>, ReadError> {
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
    Ok(z)
}

/// The first file of a zip whose extension gives a format (or `want`).
fn unzip(bytes: &[u8], want: Option<SourceFormat>) -> Result<(Vec<u8>, SourceFormat), ReadError> {
    let mut z = zip_guard(bytes)?;
    for i in 0..z.len() {
        let f = z.by_index(i).map_err(|_| ReadError::Malformed)?;
        let Some(fmt) = f.name().ok().and_then(|n| SourceFormat::of_name(&n)) else {
            continue;
        };
        if f.is_dir() || want.is_some_and(|w| w != fmt) {
            continue;
        }
        let mut out = Vec::new();
        // The declared size can lie: cap the actual inflate too.
        f.take(UNZIPPED_MAX + 1)
            .read_to_end(&mut out)
            .map_err(|_| ReadError::Malformed)?;
        if out.len() as u64 > UNZIPPED_MAX {
            return Err(Limit::of("bytes", out.len(), UNZIPPED_MAX as usize));
        }
        return Ok((out, fmt));
    }
    Err(ReadError::UnknownFormat)
}

/// The CSV file of a zip, under the same caps as an import's source.
pub fn unzip_csv(bytes: &[u8]) -> Result<Vec<u8>, ReadError> {
    unzip(bytes, Some(SourceFormat::Csv)).map(|(b, _)| b)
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

/// Records of a source. `name` (file name or URL path) gives the format
/// when the mapping does not.
pub fn read_records(bytes: &[u8], name: &str, m: &Mapping) -> Result<Vec<Value>, ReadError> {
    let mut fmt = m.format.or_else(|| SourceFormat::of_name(name));
    let owned;
    let mut bytes = bytes;
    let is_zip = bytes.starts_with(b"PK\x03\x04");
    if is_zip && fmt != Some(SourceFormat::Xlsx) {
        let (inner, f) = unzip(bytes, fmt)?;
        owned = inner;
        bytes = &owned;
        fmt = Some(f);
    }
    let rows = match fmt.ok_or(ReadError::UnknownFormat)? {
        SourceFormat::Csv => table_rows(parse_csv(&text_of(bytes), m.delimiter)),
        SourceFormat::Xlsx => sheet_rows(bytes)?,
        SourceFormat::Json => {
            let doc: Value = serde_json::from_slice(bytes).map_err(|_| ReadError::Malformed)?;
            json_rows(&doc, &m.rows).ok_or(ReadError::Malformed)?
        }
        SourceFormat::Xml => xml_rows(bytes, &m.rows)?,
    };
    if rows.len() > ROWS_MAX {
        return Err(Limit::of("rows", rows.len(), ROWS_MAX));
    }
    Ok(rows)
}

fn cell(c: &calamine::Data) -> String {
    use calamine::Data;
    match c {
        Data::Empty | Data::Error(_) => String::new(),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::DateTime(d) => {
            let serial = d.as_f64();
            let day = chrono::NaiveDate::from_ymd_opt(1899, 12, 30).and_then(|o| {
                o.checked_add_days(chrono::Days::new(serial.floor().max(0.0) as u64))
            });
            match day {
                Some(day) => day.format("%Y-%m-%d").to_string(),
                None => String::new(),
            }
        }
        other => other.to_string(),
    }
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
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|_| ReadError::Malformed)?;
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
    let range = book
        .worksheet_range(&name)
        .map_err(|_| ReadError::Malformed)?;
    Ok(Some(
        range.rows().map(|r| r.iter().map(cell).collect()).collect(),
    ))
}

/// The first sheet, its first row as headers.
fn sheet_rows(bytes: &[u8]) -> Result<Vec<Value>, ReadError> {
    use calamine::Reader;
    zip_guard(bytes)?;
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|_| ReadError::Malformed)?;
    let Some(first) = book.sheet_names().into_iter().next() else {
        return Ok(Vec::new());
    };
    let range = book
        .worksheet_range(&first)
        .map_err(|_| ReadError::Malformed)?;
    let table: Vec<Vec<String>> = range
        .rows()
        .take(ROWS_MAX + 2)
        .map(|r| r.iter().map(cell).collect())
        .filter(|r: &Vec<String>| r.iter().any(|c| !c.is_empty()))
        .collect();
    Ok(table_rows(table))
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

/// XML → JSON-like records: an element is an object of its attributes
/// (`@name`) and children (repeated ones as arrays), or its text when it
/// has neither. `path` names the record elements from the root
/// (`root/item`; the root alone when empty).
pub fn xml_rows(bytes: &[u8], path: &str) -> Result<Vec<Value>, ReadError> {
    let mut rows = Vec::new();
    xml_each(bytes, path, usize::MAX, |v| {
        if rows.len() >= ROWS_MAX {
            return Err(Limit::of("rows", rows.len() + 1, ROWS_MAX));
        }
        rows.push(v);
        Ok(())
    })?;
    Ok(rows)
}

/// The records of [`xml_rows`], one at a time: the memory holds one of them, of
/// `max` bytes at most.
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

    fn mapping(format: Option<SourceFormat>, rows: &str) -> Mapping {
        crate::ontology::import::from_value(json!({
            "key": "m", "name": "m", "rows": rows,
            "format": format, "objects": []
        }))
        .unwrap()
    }

    #[test]
    fn xml_records_by_path() {
        let xml = r#"<?xml version="1.0"?><fiches><fiche id="1"><code>RNCP1</code><t>A &amp; B &#233;</t><certificateurs><c>A</c><c>B</c></certificateurs></fiche><fiche id="2"><code>RS2</code></fiche></fiches>"#;
        let rows = read_records(xml.as_bytes(), "x.xml", &mapping(None, "fiches/fiche")).unwrap();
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
        assert_eq!(
            read_records(xml.as_bytes(), "x.xml", &mapping(None, "")),
            Err(ReadError::Malformed)
        );
    }

    #[test]
    fn zipped_csv_is_read_and_bombs_refused() {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        w.start_file("readme.txt.md", zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(b"ignored").unwrap();
        w.start_file("data.csv", zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all("siret;nom\n1;Été\n".as_bytes()).unwrap();
        let bytes = w.finish().unwrap().into_inner();
        let rows = read_records(&bytes, "export.zip", &mapping(None, "")).unwrap();
        assert_eq!(rows, vec![json!({"siret": "1", "nom": "Été"})]);
        // Declared sizes over the cap: refused before any inflate.
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().large_file(true);
        w.start_file("big.csv", opts).unwrap();
        let chunk = vec![b'a'; 1 << 20];
        for _ in 0..201 {
            w.write_all(&chunk).unwrap();
        }
        let bomb = w.finish().unwrap().into_inner();
        match read_records(&bomb, "b.zip", &mapping(None, "")) {
            Err(ReadError::TooLarge(l)) => {
                assert_eq!((l.what, l.max), ("bytes", UNZIPPED_MAX));
                assert_eq!(l.args()["max"], UNZIPPED_MAX);
                assert!(l.args()["bytes"].as_u64() > Some(UNZIPPED_MAX));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn xlsx_first_sheet_is_read_and_garbage_refused() {
        let parts = [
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
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>siret</t></is></c><c r="B1" t="inlineStr"><is><t>nom</t></is></c></row><row r="2"><c r="A2"><v>12</v></c><c r="B2" t="inlineStr"><is><t>Été</t></is></c></row></sheetData></worksheet>"#,
            ),
        ];
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in parts {
            w.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        let bytes = w.finish().unwrap().into_inner();
        let rows = read_records(&bytes, "a.xlsx", &mapping(None, "")).unwrap();
        assert_eq!(rows, vec![json!({"siret": "12", "nom": "Été"})]);
        // An OLE2 header with a junk body: an error, never a panic.
        let mut ole = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".to_vec();
        ole.extend(vec![0xFF; 4096]);
        assert!(read_records(&ole, "a.xlsx", &mapping(None, "")).is_err());
    }

    #[test]
    fn latin1_csv_and_json_path() {
        let rows = read_records(b"nom\nB\xe9ziers\n", "a.csv", &mapping(None, "")).unwrap();
        assert_eq!(rows[0]["nom"], json!("Béziers"));
        let doc = br#"{"results": [{"siren": "1"}, {"siren": "2"}], "page": 1}"#;
        let rows = read_records(doc, "api", &mapping(Some(SourceFormat::Json), "results")).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            read_records(b"x", "noext", &mapping(None, "")),
            Err(ReadError::UnknownFormat)
        );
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
