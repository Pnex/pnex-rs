//! A named request on the Tables of the org (pipelines.md D1240): a bounded question,
//! run by the engine of `/analysis` with the rights and the clearances of a person. It
//! never gives a part of its answer: past the limits it is refused.

use std::time::Instant;

use pnex_core::err_codes;
use pnex_core::named_query::{NamedQuery, NamedRequestResult};
use sea_orm::DatabaseConnection;
use serde_json::{json, Map, Value};

use super::run::{turns, RunError, BYTES_MAX, ROWS_MAX, RUN_TIME};
use crate::services::analysis::{self, AnalysisError};
use crate::services::artifact_store::S3Store;
use crate::services::ontology::redact::Redaction;

/// Whose eyes the question reads with, and where it comes from.
pub struct Reader<'a> {
    pub org_id: i64,
    pub user: i64,
    pub hide: Redaction,
    /// `ui`, or the node of a flow.
    pub origin: &'a str,
}

pub async fn run(
    db: &DatabaseConnection,
    store: Option<&S3Store>,
    reader: Reader<'_>,
    query: &NamedQuery,
    params: &Map<String, Value>,
    after: Option<&str>,
) -> Result<NamedRequestResult, RunError> {
    let started = Instant::now();
    if after.is_some() {
        return Err(RunError::Param("after".into(), "not_allowed".into()));
    }
    let sql = query.filled(params)?;
    let store = store.ok_or(err_codes::ANALYSIS_UNAVAILABLE)?;
    let until = started + RUN_TIME;
    let _turn = tokio::time::timeout(RUN_TIME, turns(reader.org_id, true).acquire_owned())
        .await
        .map_err(|_| err_codes::ANALYSIS_TIMEOUT)?;
    let Reader {
        org_id,
        user,
        hide,
        origin,
    } = reader;
    let found = analysis::ask(db, store, org_id, user, hide, &sql, origin, until)
        .await
        .map_err(|e| match e {
            AnalysisError::Coded(code, args) => RunError::Refused {
                code,
                args: Some(args),
            },
            AnalysisError::Invalid { field, token } => RunError::Refused {
                code: err_codes::ANALYSIS_SQL_INVALID,
                args: Some(json!({ "reason": format!("{field} {token}") })),
            },
            e => {
                tracing::error!(error = ?e, "question on the tables failed");
                err_codes::ANALYSIS_UNAVAILABLE.into()
            }
        })?;
    let rows = rows(&found);
    if found["truncated"] == true
        || rows.len() > ROWS_MAX
        || Value::from(rows.clone()).to_string().len() > BYTES_MAX
    {
        return Err(RunError::Refused {
            code: err_codes::ANALYSIS_RESULT_TOO_LARGE,
            args: Some(json!({ "rows": ROWS_MAX, "bytes": BYTES_MAX })),
        });
    }
    Ok(NamedRequestResult {
        rows,
        duration_ms: started.elapsed().as_millis() as u64,
        ..Default::default()
    })
}

/// Each row as an object, a number and a boolean as such.
fn rows(found: &Value) -> Vec<Value> {
    let list = |k: &str| found[k].as_array().cloned().unwrap_or_default();
    let (columns, types) = (list("columns"), list("types"));
    list("rows")
        .iter()
        .map(|row| {
            columns
                .iter()
                .enumerate()
                .filter_map(|(i, c)| Some((c.as_str()?.to_string(), cell(&row[i], types.get(i)))))
                .collect::<Map<_, _>>()
                .into()
        })
        .collect()
}

fn cell(v: &Value, kind: Option<&Value>) -> Value {
    let typed = match (v.as_str(), kind.and_then(Value::as_str)) {
        (Some(t), Some("integer")) => t.parse::<i64>().ok().map(Value::from),
        // Not a number stays text: JSON has none.
        (Some(t), Some("number")) => {
            let n = t.parse::<f64>().ok().filter(|n| n.is_finite());
            n.map(Value::from)
        }
        (Some(t), Some("boolean")) => t.parse::<bool>().ok().map(Value::from),
        _ => None,
    };
    typed.unwrap_or_else(|| v.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_keeps_its_type() {
        let found = json!({
            "columns": ["n", "x", "ok", "code", "none"],
            "types": ["integer", "number", "boolean", "text", "integer"],
            "rows": [["7", "1.5", "true", "007", null], ["8", "NaN", "false", "1", "2"]]
        });
        assert_eq!(
            rows(&found),
            vec![
                json!({"n": 7, "x": 1.5, "ok": true, "code": "007", "none": null}),
                json!({"n": 8, "x": "NaN", "ok": false, "code": "1", "none": 2}),
            ]
        );
    }
}
