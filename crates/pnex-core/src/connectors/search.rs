//! A read of an Elasticsearch or OpenSearch index (connectors.md D1635): the part of a
//! search body both servers share, written in JSON. A value takes a whole string,
//! `"{{name}}"`, and never becomes a clause or a field.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::mongo::{token, Given, COLUMNS_MAX};
use super::CursorSpec;
use crate::named_query::{placeholders, ParamKind};

/// Refused at any depth: a script runs on the server, for each document, and `wrapper`
/// holds a query in base64, where one can hide.
const SCRIPTS: [&str; 5] = [
    "script",
    "script_score",
    "_script",
    "minimum_should_match_script",
    "wrapper",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SearchQuery {
    /// An index, an alias or a data stream; several with commas or `*`: `logs-*`.
    pub index: String,
    /// A JSON object with `query`, `sort` and `size` (the most rows), each optional:
    /// `{"query": {"term": {"status": "{{status}}"}}}`.
    pub search: String,
    /// The fields kept, in this order: `_id`, `customer.name`. Absent: every field,
    /// which a pipeline step refuses, since a Table keeps the same columns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
}

/// A search with its values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Search {
    /// Absent: every document.
    pub query: Option<Value>,
    pub sort: Vec<Value>,
    /// The most rows read.
    pub size: Option<u64>,
}

/// Every key and every text, with whether it is a key.
fn walk<'a>(v: &'a Value, see: &mut dyn FnMut(&'a str, bool)) {
    match v {
        Value::Object(o) => o.iter().for_each(|(k, v)| {
            see(k, true);
            walk(v, see);
        }),
        Value::Array(a) => a.iter().for_each(|v| walk(v, see)),
        Value::String(s) => see(s, false),
        _ => {}
    }
}

fn written(name: &str, kind: ParamKind, v: &str) -> Result<Value, String> {
    let wrong = || name.to_string();
    Ok(match kind {
        ParamKind::Integer | ParamKind::Number => serde_json::from_str(v).map_err(|_| wrong())?,
        ParamKind::Json => {
            // A list of ids stays a value; an object could be another clause.
            let value: Value = serde_json::from_str(v).map_err(|_| wrong())?;
            let plain = |v: &Value| !v.is_object() && !v.is_array();
            match &value {
                Value::Array(a) if a.iter().all(plain) => value,
                v if plain(v) => value,
                _ => return Err(wrong()),
            }
        }
        _ => Value::String(v.to_string()),
    })
}

/// `None`: an optional value left out takes its condition with it.
fn filled(v: &Value, given: &[Given]) -> Result<Option<Value>, String> {
    Ok(Some(match v {
        Value::String(s) => {
            match token(s).and_then(|name| given.iter().find(|(n, ..)| *n == name)) {
                Some((name, kind, Some(text))) => written(name, *kind, text)?,
                Some((.., None)) => return Ok(None),
                None => v.clone(),
            }
        }
        Value::Array(a) => {
            let out: Result<Vec<_>, _> = a.iter().map(|v| filled(v, given)).collect();
            Value::Array(out?.into_iter().flatten().collect())
        }
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                if let Some(v) = filled(v, given)? {
                    out.insert(k.clone(), v);
                }
            }
            if out.is_empty() && !o.is_empty() {
                return Ok(None);
            }
            Value::Object(out)
        }
        _ => v.clone(),
    }))
}

impl Search {
    /// The search with the value the cursor of a pipeline starts from, and only the
    /// documents that have that field: the last one holds the highest value.
    pub fn from_cursor(&self, column: &str, from: &str) -> Result<Self, String> {
        let given = [("cursor", ParamKind::Text, Some(from))];
        let query = self.query.as_ref().map(|q| filled(q, &given)).transpose()?;
        let mut all = vec![json!({ "exists": { "field": column } })];
        all.extend(query.flatten());
        Ok(Self {
            query: Some(json!({ "bool": { "filter": all } })),
            ..self.clone()
        })
    }
}

impl SearchQuery {
    fn tree(&self) -> Option<Map<String, Value>> {
        serde_json::from_str(&self.search).ok()
    }

    /// What is wrong with it, as `(field, token)`.
    pub fn check(&self) -> Option<(&'static str, String)> {
        // It is a part of a path. A name that starts with `_` is a command, one with `.`
        // belongs to the server.
        let named = |name: &str| {
            !name.trim_start_matches('-').starts_with(['_', '.'])
                && !name.is_empty()
                && (name.chars())
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '*' | ':' | '+'))
        };
        if self.index.len() > 200 || !self.index.split(',').all(named) {
            return Some(("index", "invalid".into()));
        }
        let wrong = |token: &str| Some(("search", token.to_string()));
        let Some(tree) = self.tree() else {
            return wrong("invalid");
        };
        let sorts = |v: &Value| v.is_string() || v.as_object().is_some_and(|o| o.len() == 1);
        for (k, v) in &tree {
            let fits = match k.as_str() {
                "query" => v.is_object(),
                // One key for each: two in one object come in no sure order.
                "sort" => match v {
                    Value::Array(a) => a.iter().all(sorts),
                    v => sorts(v),
                },
                "size" => v.is_u64() || v.as_str().is_some_and(|s| token(s).is_some()),
                _ => return wrong(&format!("key:{k}")),
            };
            if !fits {
                return wrong("invalid");
            }
        }
        let (mut script, mut misplaced) = (None, false);
        for v in tree.values() {
            walk(v, &mut |s, key| {
                if key {
                    script = script.or(SCRIPTS.iter().find(|x| **x == s));
                }
                misplaced |= s.contains("{{") && (key || token(s).is_none());
            });
        }
        if let Some(s) = script {
            return wrong(&format!("key:{s}"));
        }
        if misplaced {
            return wrong("token_in_string");
        }
        let twice = |(i, c): (usize, &String)| {
            c.trim().is_empty()
                || c.len() > 200
                || c.contains(['*', ','])
                || self.columns[..i].contains(c)
        };
        if self.columns.len() > COLUMNS_MAX || self.columns.iter().enumerate().any(twice) {
            return Some(("columns", "invalid".into()));
        }
        None
    }

    /// As [`Self::check`], for a step of a pipeline: its columns are said, and its only
    /// value is the cursor, which also gives the order.
    pub fn step_check(&self, cursor: Option<&CursorSpec>) -> Option<(&'static str, String)> {
        if let Some(wrong) = self.check() {
            return Some(wrong);
        }
        if self.columns.is_empty() {
            return Some(("columns", "required".into()));
        }
        let mut values = placeholders(&self.search).into_iter();
        if values.any(|n| n != "cursor" || cursor.is_none()) {
            return Some(("search", "invalid".into()));
        }
        cursor
            .filter(|c| !self.fits(c))
            .map(|_| ("cursor", "invalid".into()))
    }

    /// Whether a pipeline can follow this cursor: a sort or a size of its own would
    /// leave documents behind the last value.
    pub fn fits(&self, cursor: &CursorSpec) -> bool {
        let tree = self.tree().unwrap_or_default();
        cursor.check(true, &self.search).is_none()
            && self.columns.contains(&cursor.column)
            && !tree.contains_key("sort")
            && !tree.contains_key("size")
    }

    /// The search with these values; a name not given stays as it is written.
    /// `Err`: the name of the value refused, or nothing when the query is wrong.
    pub fn filled(&self, given: &[Given]) -> Result<Search, String> {
        if self.check().is_some() {
            return Err(String::new());
        }
        let tree = self.tree().ok_or_else(String::new)?;
        let get = |k: &str| tree.get(k).map(|v| filled(v, given)).transpose();
        let size = match get("size")?.flatten() {
            Some(v) => Some(v.as_u64().ok_or_else(|| {
                let name = tree["size"].as_str().and_then(token);
                name.unwrap_or_default().to_string()
            })?),
            None => None,
        };
        Ok(Search {
            query: get("query")?.flatten(),
            sort: match get("sort")?.flatten() {
                Some(Value::Array(a)) => a,
                Some(v) => vec![v],
                None => Vec::new(),
            },
            size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(search: &str) -> SearchQuery {
        SearchQuery {
            index: "orders".into(),
            search: search.into(),
            columns: vec!["updated".into()],
        }
    }

    #[test]
    fn only_a_plain_search_is_taken() {
        let token = |s: &str| q(s).check().map(|(_, t)| t).unwrap_or_default();
        for good in [
            "{}",
            r#"{"query": {"term": {"description": "a"}}, "sort": [{"a": "desc"}, "_doc"], "size": 5}"#,
        ] {
            assert_eq!(token(good), "", "{good}");
        }
        assert_eq!(token(r#"{"aggs": {}}"#), "key:aggs");
        assert_eq!(token(r#"{"runtime_mappings": {}}"#), "key:runtime_mappings");
        for script in [
            r#"{"query": {"bool": {"filter": [{"script": {"script": "1"}}]}}}"#,
            r#"{"query": {"\u0073cript": {}}}"#,
        ] {
            assert_eq!(token(script), "key:script", "{script}");
        }
        assert_eq!(token(r#"{"sort": {"_script": {}}}"#), "key:_script");
        let unsure = r#"{"sort": [{"b": "asc", "a": "asc"}]}"#;
        assert_eq!(token(unsure), "invalid");
        let hidden = r#"{"query": {"bool": {"must": {"wrapper": {"query": "e30="}}}}}"#;
        assert_eq!(token(hidden), "key:wrapper");
        for bad in [
            "",
            "[]",
            r#"{"query": 1}"#,
            r#"{"size": -1}"#,
            r#"{"size": "5"}"#,
        ] {
            assert_eq!(token(bad), "invalid", "{bad}");
        }
        for bad in [
            r#"{"query": {"term": {"{{k}}": 1}}}"#,
            r#"{"query": {"term": {"a": "x{{k}}"}}}"#,
        ] {
            assert_eq!(token(bad), "token_in_string", "{bad}");
        }
        for (index, ok) in [
            ("logs-*,-logs-old", true),
            ("eu:logs-2026.01.02", true),
            ("", false),
            ("a,", false),
            ("_all", false),
            (".security", false),
            ("-.security", false),
            ("a/_doc", false),
            ("a?b", false),
            ("a%2fb", false),
            ("..", false),
            ("{{i}}", false),
        ] {
            let q = SearchQuery {
                index: index.into(),
                ..q("{}")
            };
            assert_eq!(q.check().is_none(), ok, "{index}");
        }
    }

    #[test]
    fn a_value_never_becomes_a_part_of_the_question() {
        use ParamKind::{Integer, Json, Text};
        let s = r#"{"query": {"terms": {"a": "{{v}}"}}, "size": "{{n}}"}"#;
        let n = ("n", Integer, Some("5"));
        let out = q(s).filled(&[("v", Json, Some(r#"["x", 2]"#)), n]).unwrap();
        assert_eq!(out.query, Some(json!({ "terms": { "a": ["x", 2] } })));
        assert_eq!(out.size, Some(5));
        for clause in [
            r#"{"index": "secret", "id": "1", "path": "x"}"#,
            r#"[{"a": 1}]"#,
        ] {
            let given = [("v", Json, Some(clause)), n];
            assert_eq!(q(s).filled(&given), Err("v".into()));
        }
        let out = q(s).filled(&[("v", Text, Some(r#"{"a": 1}"#)), n]).unwrap();
        assert_eq!(out.query, Some(json!({ "terms": { "a": "{\"a\": 1}" } })));
        let below = [("v", Text, Some("a")), ("n", Integer, Some("-1"))];
        assert_eq!(q(s).filled(&below), Err("n".into()));
    }

    #[test]
    fn a_value_left_out_takes_its_condition() {
        let s = r#"{"query": {"bool": {"filter": [{"term": {"a": "{{v}}"}}, {"exists": {"field": "b"}}]}}}"#;
        let none = [("v", ParamKind::Text, None)];
        let kept = json!({ "bool": { "filter": [{ "exists": { "field": "b" } }] } });
        assert_eq!(q(s).filled(&none).unwrap().query, Some(kept));
        let only = r#"{"query": {"term": {"a": "{{v}}"}}}"#;
        assert_eq!(q(only).filled(&none).unwrap(), Search::default());
    }

    #[test]
    fn a_cursor_gives_the_order_alone() {
        let cursor = CursorSpec {
            column: "updated".into(),
            start: "2000-01-01".into(),
            ..Default::default()
        };
        let good = r#"{"query": {"range": {"updated": {"gt": "{{cursor}}"}}}}"#;
        assert_eq!(q(good).step_check(Some(&cursor)), None);
        let from = q(good).filled(&[]).unwrap();
        assert_eq!(
            from.from_cursor("updated", "2026").unwrap().query,
            Some(json!({ "bool": { "filter": [
                { "exists": { "field": "updated" } },
                { "range": { "updated": { "gt": "2026" } } }
            ] } }))
        );
        let sized = good.replacen('{', r#"{"size": 5, "#, 1);
        let wrong = Some(("cursor", "invalid".to_string()));
        assert_eq!(q(&sized).step_check(Some(&cursor)), wrong);
        assert_eq!(q("{}").step_check(Some(&cursor)), wrong);
        assert!(q(good).step_check(None).is_some());
    }
}
