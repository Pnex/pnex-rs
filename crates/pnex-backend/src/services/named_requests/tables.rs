//! A named request on the Tables of the org (pipelines.md D1240): a bounded question,
//! run by the engine of `/analysis` with the rights and the clearances of a person. It
//! never gives a part of its answer: past the limits it is refused.

use std::time::Instant;

use pnex_core::err_codes;
use pnex_core::named_query::{typed_rows, NamedQuery, NamedRequestResult};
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
    let rows = typed_rows(&found);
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
