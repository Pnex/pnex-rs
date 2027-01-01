//! Rows of an outside database whose driver is not sqlx (connectors.md D1631,
//! D1632), the same for every one of them.

use futures_util::stream::BoxStream;
use serde_json::{json, Map, Value};

/// The columns of an answer and its rows, each a value per column. An error carries
/// what the caller may know of it: never the text of the server.
pub(crate) struct Rows<'c> {
    pub(crate) names: Vec<String>,
    pub(crate) rows: BoxStream<'c, Result<Vec<Value>, Value>>,
}

/// A server may give a column without a name, or a name twice; a Table and a JSON
/// object do not take them.
pub(crate) fn check_names(names: &[String]) -> Result<(), Value> {
    match (names.iter().enumerate()).find(|(i, n)| n.is_empty() || names[..*i].contains(n)) {
        Some((i, _)) => Err(json!({ "reason": "column_name", "column": i + 1 })),
        None => Ok(()),
    }
}

pub(crate) fn object(names: &[String], row: Vec<Value>) -> Map<String, Value> {
    names.iter().cloned().zip(row).collect()
}

/// A value as a cell of a CSV: nothing for a null.
pub(crate) fn cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
