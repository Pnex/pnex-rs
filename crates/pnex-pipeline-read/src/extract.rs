//! The `extract` step (pipelines.md D936): rows drawn from a page or a
//! document. Fetched files are hostile input: one is capped and only parsed.

use pnex_core::pipeline::doc::Extract;
use pnex_core::pipeline::glob_match;
use serde_json::{json, Map, Value};
use url::Url;

use super::formats::whole;
use super::{fail, page, text, Cols, Failure, Source, READ_MAX_BYTES};

/// Rows one extraction gives from one file.
const ROWS_MAX: usize = 100_000;

fn unreadable(what: &str) -> Failure {
    fail("unreadable", json!({ "what": what }))
}

/// The rows of one file that the step's `where` keeps, each with the columns
/// of the row the file came with.
pub fn extract<S: Source>(e: &Extract, row: &Cols, file: &S) -> Result<Vec<Cols>, Failure> {
    let base = text(row, "url").and_then(|u| Url::parse(&u).ok());
    let absolute = |href: &str| match &base {
        Some(b) => b.join(href).map(|u| u.to_string()).ok(),
        None => Url::parse(href).map(|u| u.to_string()).ok(),
    };
    let mut out = Vec::new();
    let mut push = |cols: Map<String, Value>| {
        let mut all = row.clone();
        all.extend(cols);
        let kept = e
            .r#where
            .iter()
            .all(|(c, glob)| text(&all, c).is_some_and(|v| glob_match(glob, &v)));
        if kept {
            if out.len() == ROWS_MAX {
                return Err(fail("too_large", json!({ "max_rows": ROWS_MAX })));
            }
            out.push(all);
        }
        Ok(())
    };
    let bytes = whole(file, READ_MAX_BYTES as u64)?;
    let body = String::from_utf8_lossy(&bytes);
    if e.text {
        let page = page::text(&scraper::Html::parse_document(&body));
        push(Map::from_iter([("text".into(), Value::String(page))]))?;
    } else if let Some(sel) = &e.form {
        let sel = scraper::Selector::parse(sel).map_err(|_| unreadable("selector"))?;
        let html = scraper::Html::parse_document(&body);
        let Some(form) = html.select(&sel).next() else {
            return Ok(out);
        };
        let inputs = scraper::Selector::parse("input[name]").map_err(|_| unreadable("selector"))?;
        let mut fields = Map::new();
        let mut cols = Map::new();
        for i in form.select(&inputs) {
            let name = i.value().attr("name").unwrap_or_default().to_string();
            let value = Value::String(i.value().attr("value").unwrap_or_default().to_string());
            // A field never hides a column of the row it came from.
            if pnex_core::pipeline::doc::valid_name(&name) && !row.contains_key(&name) {
                cols.insert(name.clone(), value.clone());
            }
            fields.insert(name, value);
        }
        let action = form.value().attr("action").unwrap_or_default();
        cols.insert("fields".into(), Value::Object(fields));
        if let Some(a) = absolute(action) {
            cols.insert("action".into(), Value::String(a));
        }
        push(cols)?;
    } else if let Some(sel) = &e.links {
        let sel = scraper::Selector::parse(sel).map_err(|_| unreadable("selector"))?;
        let html = scraper::Html::parse_document(&body);
        for a in html.select(&sel) {
            let Some(href) = a.value().attr("href").and_then(absolute) else {
                continue;
            };
            let mut cols = Map::new();
            cols.insert("url".into(), Value::String(href));
            cols.insert(
                "text".into(),
                Value::String(a.text().collect::<String>().trim().to_string()),
            );
            push(cols)?;
        }
    } else if let Some(pointer) = &e.json {
        let doc: Value = serde_json::from_slice(&bytes).map_err(|_| unreadable("json"))?;
        let items = doc
            .pointer(pointer)
            .and_then(Value::as_array)
            .ok_or_else(|| unreadable("json"))?;
        for item in items.iter() {
            let cols = match item {
                Value::Object(o) => o.clone(),
                v => Map::from_iter([("value".to_string(), v.clone())]),
            };
            push(cols)?;
        }
    } else if let Some(pattern) = &e.regex {
        let re = regex::Regex::new(pattern).map_err(|_| unreadable("regex"))?;
        for caps in re.captures_iter(&body) {
            let cols = re
                .capture_names()
                .flatten()
                .filter_map(|n| Some((n.to_string(), Value::String(caps.name(n)?.as_str().into()))))
                .collect();
            push(cols)?;
        }
    }
    Ok(out)
}

/// Keeps the one row with the highest value of the step's `latest_by`; of
/// equal ones, the last.
pub fn latest(e: &Extract, rows: Vec<Cols>) -> Vec<Cols> {
    let Some(col) = &e.latest_by else {
        return rows;
    };
    rows.into_iter()
        .filter_map(|r| Some((text(&r, col)?, r)))
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, r)| r)
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    /// Cut without a word, the rows left out would look deleted.
    #[test]
    fn more_rows_than_the_bound_is_an_error() {
        let e: Extract = serde_json::from_value(json!({
            "as": "r", "from": "f", "json": "/items"
        }))
        .unwrap();
        let row = Cols::default();
        let read = |n: usize| {
            let body = json!({ "items": vec![0; n] }).to_string();
            extract(&e, &row, &Bytes::from(body))
        };
        assert_eq!(read(ROWS_MAX).unwrap().len(), ROWS_MAX);
        assert_eq!(read(ROWS_MAX + 1).unwrap_err().code, "too_large");
    }

    fn drawn(e: &Extract, body: &'static str) -> Vec<Cols> {
        let row = json!({ "pair": "EURUSD", "url": "https://data.example.io/p/2024" });
        let file = Bytes::from_static(body.as_bytes());
        extract(e, row.as_object().unwrap(), &file).unwrap()
    }

    #[test]
    fn a_form_gives_its_fields_and_action() {
        let e: Extract = serde_json::from_value(json!({
            "as": "form", "from": "page", "form": "#file_down", "where": {"tk": "?*"}
        }))
        .unwrap();
        let html = r#"<form id="file_down" action="/get.php"><input name="tk" value="abc"/><input name="pair" value="x"/></form>"#;
        let rows = drawn(&e, html);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["action"], "https://data.example.io/get.php");
        assert_eq!(rows[0]["pair"], "EURUSD", "a field never hides a column");
        assert_eq!(rows[0]["fields"]["pair"], "x");
        let empty = r#"<form id="file_down"><input name="tk" value=""/></form>"#;
        assert!(drawn(&e, empty).is_empty());
    }

    #[test]
    fn the_latest_matching_resource_is_kept() {
        let e: Extract = serde_json::from_value(json!({
            "as": "link", "from": "c", "json": "/resources",
            "where": {"title": "export-*.zip"}, "latest_by": "last_modified"
        }))
        .unwrap();
        let body = r#"{"resources": [
            {"title": "export-1.zip", "url": "https://d.example.io/1", "last_modified": "2026-01-01"},
            {"title": "export-2.zip", "url": "https://d.example.io/2", "last_modified": "2026-03-01"},
            {"title": "notes.txt", "url": "https://d.example.io/3", "last_modified": "2026-05-01"}]}"#;
        let rows = latest(&e, drawn(&e, body));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["url"], "https://d.example.io/2");
    }
}
