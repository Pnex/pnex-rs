use std::sync::Arc;

use arrow_array::{ArrayRef, RecordBatch};
use bytes::Bytes;
use serde_json::{json, Map};

use super::*;

/// The rows as JSON records, as a `write` step reads them.
fn records(batches: &[RecordBatch]) -> Vec<Value> {
    use arrow_array::Array;
    use arrow_cast::display::{ArrayFormatter, FormatOptions};
    let options = FormatOptions::default();
    let mut out = Vec::new();
    for b in batches {
        for n in 0..b.num_rows() {
            let mut rec = Map::new();
            for (f, c) in b.schema().fields().iter().zip(b.columns()) {
                if !c.is_null(n) {
                    let v = ArrayFormatter::try_new(c.as_ref(), &options).unwrap();
                    rec.insert(f.name().clone(), v.value(n).to_string().into());
                }
            }
            out.push(Value::Object(rec));
        }
    }
    out
}

fn read_with(
    r: &Read,
    cols: &Cols,
    bytes: impl AsRef<[u8]>,
    slice: Option<Slice>,
) -> Result<(Vec<Value>, Done), Failure> {
    let file = Bytes::copy_from_slice(bytes.as_ref());
    let mut got = Vec::new();
    let mut out = |b| {
        got.push(b);
        Ok(())
    };
    let done = read(r, cols, &file, slice, &mut out)?;
    Ok((records(&got), done))
}

fn rows(r: &Read, bytes: impl AsRef<[u8]>) -> Result<Vec<Value>, Failure> {
    read_with(r, &Map::new(), bytes, None).map(|(rows, _)| rows)
}

#[test]
fn decimals_are_exact_or_refused() {
    assert_eq!(decimal("1.10427", 8), Some(110_427_000));
    assert_eq!(decimal("-0.5", 2), Some(-50));
    assert_eq!(decimal("12", 0), Some(12));
    assert_eq!(decimal("1.123", 2), None, "never rounded");
    assert_eq!(decimal("1e5", 2), None);
    assert_eq!(decimal("", 2), None);
}

#[test]
fn a_csv_without_header_reads_date_and_time_in_new_york() {
    let r: Read = serde_json::from_value(json!({
        "as": "bars", "from": "f", "format": "csv", "header": false,
        "columns": [
            {"name": "ts", "at": [0, 1], "type": "timestamp", "format": "%Y.%m.%d %H:%M", "timezone": "America/New_York"},
            {"name": "open", "at": 2, "type": "decimal", "scale": 8},
            {"name": "interval", "type": "text", "value": "1m"},
            {"name": "pair", "type": "text", "value": "{{pair}}"},
            {"name": "trades", "type": "integer", "value": null}
        ]
    }))
    .unwrap();
    let mut cols = Cols::new();
    cols.insert("pair".into(), "EURUSD".into());
    let bytes = b"2024.07.05,16:59,1.08,1,1,1,0\n2024.01.02,08:30,1.1,1,1,1,0\n";
    let (rec, _) = read_with(&r, &cols, bytes, None).unwrap();
    assert!(
        rec[0]["ts"]
            .as_str()
            .unwrap()
            .starts_with("2024-07-05T20:59:00"),
        "{rec:?}"
    );
    assert!(rec[1]["ts"]
        .as_str()
        .unwrap()
        .starts_with("2024-01-02T13:30:00"));
    assert_eq!(rec[0]["open"], "1.08000000");
    assert_eq!(rec[0]["interval"], "1m");
    assert_eq!(rec[0]["pair"], "EURUSD");
    assert!(rec[0].get("trades").is_none());
}

#[test]
fn a_parquet_gives_the_columns_asked_typed_and_filtered() {
    use arrow_array::{BooleanArray, Date32Array, Int64Array, StringArray};
    let batch = RecordBatch::try_from_iter([
        (
            "name",
            Arc::new(StringArray::from(vec![Some("Alpha"), None, Some("Closed")])) as ArrayRef,
        ),
        ("state", Arc::new(StringArray::from(vec!["A", "A", "C"]))),
        ("since", Arc::new(Date32Array::from(vec![19723, 0, 0]))),
        ("form", Arc::new(Int64Array::from(vec![5499, 5710, 5710]))),
        (
            "seat",
            Arc::new(BooleanArray::from(vec![true, false, true])),
        ),
    ])
    .unwrap();
    let mut bytes = Vec::new();
    let mut w = parquet::arrow::ArrowWriter::try_new(&mut bytes, batch.schema(), None).unwrap();
    w.write(&batch).unwrap();
    w.close().unwrap();
    let step = |columns: Value, filter: Value| -> Read {
        serde_json::from_value(json!({
            "as": "t", "from": "f", "format": "parquet", "columns": columns, "where": filter
        }))
        .unwrap()
    };
    let r = step(
        json!([
            {"name": "state"},
            {"name": "company", "at": "name", "optional": true},
            {"name": "created_on", "at": "since", "type": "date"},
            {"name": "form", "type": "integer"},
            {"name": "seat", "type": "bool"}
        ]),
        json!({"state": ["A"]}),
    );
    let rec = rows(&r, &bytes).unwrap();
    assert_eq!(rec.len(), 2, "{rec:?}");
    assert_eq!(rec[0]["company"], "Alpha");
    assert_eq!(rec[0]["created_on"], "2024-01-01");
    assert_eq!(rec[0]["form"], "5499");
    assert_eq!(rec[0]["seat"].to_string().trim_matches('"'), "true");
    assert!(rec[1].get("company").is_none_or(Value::is_null));

    let gone = step(json!([{"name": "gone"}]), json!({}));
    assert_eq!(rows(&gone, &bytes).unwrap_err().code, "schema_changed");
    let e = rows(&r, b"not a parquet file").unwrap_err();
    assert_eq!(e.code, "unreadable");
}

#[test]
fn a_bad_cell_names_its_line() {
    let r: Read = serde_json::from_value(json!({
        "as": "t", "from": "f", "format": "csv",
        "columns": [{"name": "v", "type": "decimal", "scale": 2}]
    }))
    .unwrap();
    let e = rows(&r, b"v\n1.5\nabc\n").unwrap_err();
    assert_eq!((e.code, e.args["line"].as_u64()), ("unreadable", Some(3)));
}

/// Binance's files: a header line in some, none in others; the time
/// unit moved from ms to µs; `buyer is maker` read as a side.
#[test]
fn an_auto_header_epoch_times_and_mapped_values() {
    let r: Read = serde_json::from_value(json!({
        "as": "t", "from": "f", "format": "csv", "header": "auto",
        "columns": [
            {"name": "id", "at": 0, "type": "integer"},
            {"name": "ts", "at": 1, "type": "timestamp", "format": "epoch"},
            {"name": "side", "at": 2, "type": "text", "map": {"True": "sell", "False": "buy"}}
        ]
    }))
    .unwrap();
    let rec = rows(&r, "id,time,is_buyer_maker\n1,1704067200000,True\n").unwrap();
    assert_eq!(rec.len(), 1, "{rec:?}");
    assert!(rec[0]["ts"]
        .as_str()
        .unwrap()
        .starts_with("2024-01-01T00:00:00"));
    assert_eq!(rec[0]["side"], "sell");
    let rec = rows(&r, "2,1735689600000000,False\n").unwrap();
    assert!(
        rec[0]["ts"]
            .as_str()
            .unwrap()
            .starts_with("2025-01-01T00:00:00"),
        "{rec:?}"
    );
    assert_eq!(rec[0]["side"], "buy");
}

/// A press release page: its JSON-LD article (inside `@graph`), its
/// meta tags and its links, each a pointer away.
#[test]
fn an_html_page_reads_its_json_ld_meta_and_links() {
    let page = r#"<html><head><title> ACME opens a plant </title>
        <meta property="og:title" content="ACME opens a plant">
        <meta property="article:published_time" content="2026-11-10T08:00:00Z">
        <link rel="canonical" href="https://news.example.org/plant">
        <script type="application/ld+json">{"@context":"https://schema.org","@graph":[
          {"@type":"WebPage","name":"x"},
          {"@type":"NewsArticle","headline":"ACME opens a plant","datePublished":"2026-11-10"}]}</script>
        <script type="application/ld+json">{ not json</script>
        </head><body><a href="/files/plant.pdf"> The   release (PDF)</a></body></html>"#;
    let read_at = |records: &str, columns: Value| {
        let r: Read = serde_json::from_value(json!({
            "as": "t", "from": "f", "format": "html", "records": records, "columns": columns
        }))
        .unwrap();
        rows(&r, page).unwrap()
    };
    let ld = read_at(
        "/ld",
        json!([{"name": "type", "at": "/@type"}, {"name": "headline", "optional": true}]),
    );
    assert_eq!(ld.len(), 2, "{ld:?}");
    assert_eq!(ld[1]["headline"], "ACME opens a plant");
    let meta = read_at(
        "/meta",
        json!([
            {"name": "title"}, {"name": "canonical"},
            {"name": "published", "at": "/article:published_time"}
        ]),
    );
    assert_eq!(meta[0]["title"], "ACME opens a plant");
    assert_eq!(meta[0]["canonical"], "https://news.example.org/plant");
    assert_eq!(meta[0]["published"], "2026-11-10T08:00:00Z");
    let links = read_at("/links", json!([{"name": "href"}, {"name": "text"}]));
    assert_eq!(
        (links[0]["href"].as_str(), links[0]["text"].as_str()),
        (Some("/files/plant.pdf"), Some("The release (PDF)"))
    );
}

/// Reads a file in slices of `size` bytes as the server does: a slice that
/// does not start where the one before ended is read again from there.
fn in_slices(r: &Read, bytes: &[u8], size: u64) -> (Vec<Value>, u32) {
    let (mut out, mut again, mut at) = (Vec::new(), 0, 0);
    for start in (0..bytes.len() as u64).step_by(size as usize) {
        let slice = |start, exact| Slice {
            start,
            end: start.max((start / size + 1) * size),
            exact,
        };
        let guess = read_with(r, &Map::new(), bytes, Some(slice(start, false)));
        let (rows, done) = match guess {
            Ok((rows, done)) if done.first == at => (rows, done),
            _ => {
                again += 1;
                let exact = Slice {
                    start: at,
                    end: start + size,
                    exact: true,
                };
                read_with(r, &Map::new(), bytes, Some(exact)).unwrap()
            }
        };
        out.extend(rows);
        at = done.end;
    }
    assert_eq!(at, bytes.len() as u64, "the whole file was read");
    (out, again)
}

#[test]
fn slices_of_a_csv_give_the_rows_of_the_whole_file_whatever_their_size() {
    let r: Read = serde_json::from_value(json!({
        "as": "t", "from": "f", "format": "csv",
        "columns": [{"name": "id", "type": "integer"}, {"name": "note", "optional": true}]
    }))
    .unwrap();
    for (eol, name) in [("\n", "unix"), ("\r\n", "windows")] {
        let plain: String = (0..40).map(|i| format!("{i},n{i}{eol}")).collect();
        let plain = format!("id,note{eol}{plain}{eol}{eol}99,last");
        // A line break and something like a row, inside quotes.
        let quoted: String = (0..40)
            .map(|i| format!("{i},\"a{eol}7,\"\"b\"\"{eol}{i}\"{eol}"))
            .collect();
        let quoted = format!("\u{feff}id,note{eol}{quoted}");
        for (text, breaks) in [(plain, false), (quoted, true)] {
            let want = rows(&r, &text).unwrap();
            assert!(want.len() >= 40);
            for size in 1..=text.len() as u64 + 1 {
                let (got, again) = in_slices(&r, text.as_bytes(), size);
                assert_eq!(got, want, "{name}, slices of {size}");
                assert!(breaks || again == 0, "{name}: {again} read twice at {size}");
            }
        }
    }
}

#[test]
fn slices_of_lines_and_of_a_parquet_give_the_rows_of_the_whole_file() {
    let r: Read = serde_json::from_value(json!({
        "as": "t", "from": "f", "format": "lines", "columns": [{"name": "line", "optional": true}]
    }))
    .unwrap();
    let text = "one\r\n\n\nt\u{e9}o\n  \nlast";
    let want = rows(&r, text).unwrap();
    assert_eq!(want.len(), 6, "an empty line is a record");
    for size in 1..=text.len() as u64 {
        let (got, _) = in_slices(&r, text.as_bytes(), size);
        assert_eq!(got, want, "slices of {size}");
    }

    let batch = RecordBatch::try_from_iter([(
        "n",
        Arc::new(arrow_array::Int64Array::from_iter_values(0..10)) as ArrayRef,
    )])
    .unwrap();
    let props = parquet::file::properties::WriterProperties::builder()
        .set_max_row_group_row_count(Some(3))
        .build();
    let mut bytes = Vec::new();
    let mut w =
        parquet::arrow::ArrowWriter::try_new(&mut bytes, batch.schema(), Some(props)).unwrap();
    w.write(&batch).unwrap();
    w.close().unwrap();
    let r: Read = serde_json::from_value(json!({
        "as": "t", "from": "f", "format": "parquet", "columns": [{"name": "n", "type": "integer"}]
    }))
    .unwrap();
    let part = |start, end| {
        let s = Slice {
            start,
            end,
            exact: true,
        };
        read_with(&r, &Map::new(), &bytes, Some(s)).unwrap()
    };
    let (a, done) = part(0, 2);
    assert_eq!((a.len(), done.records, done.end), (6, 6, 2));
    assert_eq!([a, part(2, 9).0].concat(), rows(&r, &bytes).unwrap());
}

/// Larger than a document read whole: the records pass one by one, with a field
/// written after them, through keys and under a pointer.
#[test]
fn a_large_json_is_read_record_by_record() {
    let pad = "x".repeat(1000);
    let n = READ_MAX_BYTES / 1000 + 10;
    let list: Vec<String> = (0..n)
        .map(|i| format!("{{\"id\":{i},\"pad\":\"{pad}\"}}"))
        .collect();
    let doc = format!(
        "{{\"skip\":[{{\"id\":0}}],\"a\":{{\"k\":[{}]}},\"of\":[0,\"z\"]}}",
        list.join(",")
    );
    let read = |records: &str, keys: Value| {
        let r: Read = serde_json::from_value(json!({
            "as": "t", "from": "f", "format": "json", "records": records, "keys": keys,
            "columns": [{"name": "id", "at": "/id", "type": "integer"}, {"name": "of", "at": "^/of/1"}]
        }))
        .unwrap();
        rows(&r, &doc)
    };
    for (records, keys) in [("/a/k", json!([])), ("/a/k/*", json!(["i"]))] {
        let got = read(records, keys).unwrap();
        assert_eq!(got.len(), n, "{records}");
        let last = json!({"id": (n - 1).to_string(), "of": "z"});
        assert_eq!(got.last(), Some(&last), "{records}");
    }
    assert_eq!(read("/none", json!([])).unwrap_err().code, "unreadable");
    assert_eq!(read("/a", json!([])).unwrap_err().code, "unreadable");
    // A single record past the bound is refused, not held.
    assert_eq!(read("/a/*", json!(["k"])).unwrap_err().code, "too_large");
}

/// Arrays of different lengths: a small document that asks for billions of places.
#[test]
fn a_columnar_json_is_bounded_by_what_it_can_hold() {
    let r: Read = serde_json::from_value(json!({
        "as": "t", "from": "f", "format": "json", "columnar": true,
        "columns": [{"name": "a", "at": "/a", "type": "integer"},
                    {"name": "b", "at": "/b", "type": "integer", "optional": true}]
    }))
    .unwrap();
    let got = rows(&r, r#"{"a":[1,2],"b":[3]}"#).unwrap();
    assert_eq!(got, [json!({"a": "1", "b": "3"}), json!({"a": "2"})]);
    let mut wide = serde_json::Map::from_iter([("a".into(), json!(vec![0; 100_000]))]);
    wide.extend((0..1000).map(|i| (format!("k{i}"), json!([]))));
    let refused = rows(&r, Value::Object(wide).to_string()).unwrap_err();
    assert_eq!(refused.code, "too_large");
}
