//! Read-only SQL (analysis.md D825–D828). The server fixes what a query may read
//! when it is sent: the tables of the org its author reads, the marked ones he is
//! not cleared for named as refused, and each `objects.<type>` frozen as the author
//! sees it. The worker runs it and never sees more.

use std::sync::Arc;
use std::time::{Duration, Instant};

use arrow_array::{ArrayRef, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};
use pnex_core::analysis::{
    object_types, AnalysisLanguage, AnalysisQuery, AnalysisQueryRow, AnalysisState,
    OBJECT_TYPES_MAX, REUSE_MAX_SECS, SQL_MAX_BYTES,
};
use pnex_core::err_codes;
use pnex_core::notebook::document::CellOutput;
use pnex_core::notebook::plan::{Computed, Job, Output, Reads, VersionAt};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::services::artifact_store::S3Store;
use crate::services::ontology::redact::Redaction;

/// Objects one type may freeze for a query.
pub const OBJECTS_MAX: u64 = 50_000;

#[derive(Debug)]
pub enum AnalysisError {
    Invalid {
        field: &'static str,
        token: String,
    },
    Busy,
    NotFound,
    /// A machine code with its args (too many objects, storage).
    Coded(&'static str, Value),
    Db(DbErr),
}

impl From<DbErr> for AnalysisError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The prefix of a query's frozen objects.
fn prefix(org_id: i64, id: Uuid) -> String {
    format!("org_{org_id}/analysis/{id}/")
}

/// Sends a query (D825): checks, fixes what it may read, queues it.
pub async fn submit(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    user: i64,
    hide: Redaction,
    sql: &str,
    max_age_secs: Option<u32>,
) -> Result<AnalysisQuery, AnalysisError> {
    let sql = sized(sql)?;
    if let Some(age) = max_age_secs.map(|a| a.min(REUSE_MAX_SECS)) {
        let earlier = db
            .query_one_raw(stmt(
                "SELECT id FROM analysis_queries WHERE org_id = $1 AND user_id = $2 AND sql = $3 AND job IS NULL \
                 AND (state IN ('queued', 'running') \
                   OR (state = 'done' AND finished_at > now() - make_interval(secs => $4))) \
                 ORDER BY created_at DESC LIMIT 1",
                vec![
                    org_id.into(),
                    user.into(),
                    sql.into(),
                    f64::from(age).into(),
                ],
            ))
            .await?;
        if let Some(r) = earlier {
            return get(db, org_id, user, r.try_get("", "id")?).await;
        }
    }
    send(db, store, org_id, user, hide, sql, None).await
}

/// Sends the plans a cell built (notebooks.md D1315) as [`submit`] sends a query:
/// `code` is the text of the cell, kept for the history.
pub async fn submit_plans(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    user: i64,
    hide: Redaction,
    code: &str,
    outputs: Vec<Output>,
) -> Result<AnalysisQuery, AnalysisError> {
    send(db, store, org_id, user, hide, code, Some(outputs)).await
}

async fn send(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    user: i64,
    hide: Redaction,
    text: &str,
    outputs: Option<Vec<Output>>,
) -> Result<AnalysisQuery, AnalysisError> {
    let busy = db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM analysis_queries WHERE user_id = $1 AND state IN ('queued', 'running') \
               AND NOT background",
            vec![user.into()],
        ))
        .await?
        .is_some();
    if busy {
        return Err(AnalysisError::Busy);
    }
    // Two sends at once: the unique index keeps one.
    let id = queue(db, store, org_id, user, hide, text, outputs, ("ui", false))
        .await?
        .ok_or(AnalysisError::Busy)?;
    get(db, org_id, user, id).await
}

fn sized(sql: &str) -> Result<&str, AnalysisError> {
    let sql = sql.trim();
    let token = match sql.len() {
        0 => "required".into(),
        n if n > SQL_MAX_BYTES => format!("max_length:{SQL_MAX_BYTES}"),
        _ => return Ok(sql),
    };
    Err(AnalysisError::Invalid {
        field: "sql",
        token,
    })
}

/// Fixes what the query may read, then queues it. `from`: who asks, for the journal of
/// the markings, and whether it yields to the queries people wait for in the Analysis
/// page, which are one at a time per person.
#[allow(clippy::too_many_arguments)]
async fn queue(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    user: i64,
    hide: Redaction,
    sql: &str,
    outputs: Option<Vec<Output>>,
    from: (&str, bool),
) -> Result<Option<Uuid>, AnalysisError> {
    let (origin, background) = from;
    let reads = reads_of(sql, outputs.as_deref())?;
    let (tables, refused) = readable_tables(db, org_id, user, &reads, origin).await?;
    let job = match outputs {
        None => None,
        Some(outputs) => {
            let versions = versions(db, &tables, &reads).await?;
            Some(json!(Job { outputs, versions }).to_string())
        }
    };
    let id = Uuid::new_v4();
    let objects = freeze_objects(db, store, org_id, id, hide, &reads).await?;
    let done = db
        .execute_raw(stmt(
            "INSERT INTO analysis_queries \
               (id, org_id, user_id, sql, tables, refused, objects, background, job) \
             VALUES ($1, $2, $3, $4, $5::jsonb, $6::jsonb, $7::jsonb, $8, $9::jsonb) \
             ON CONFLICT DO NOTHING",
            vec![
                id.into(),
                org_id.into(),
                user.into(),
                sql.into(),
                Value::from(tables).to_string().into(),
                Value::from(refused).to_string().into(),
                Value::from(objects).to_string().into(),
                background.into(),
                job.into(),
            ],
        ))
        .await?;
    Ok((done.rows_affected() > 0).then_some(id))
}

/// What the query names: its SQL, or the sources of its plans.
fn reads_of(sql: &str, outputs: Option<&[Output]>) -> Result<Reads, AnalysisError> {
    let mut all = Reads::default();
    let Some(outputs) = outputs else {
        all.sql.push(sql.into());
        return Ok(all);
    };
    for o in outputs {
        let one = o.plan.check().map_err(plan_invalid)?;
        all.tables.extend(one.tables);
        all.objects.extend(one.objects);
        all.sql.extend(one.sql);
    }
    Ok(all)
}

fn plan_invalid(reason: String) -> AnalysisError {
    AnalysisError::Coded(
        err_codes::NOTEBOOK_PLAN_INVALID,
        json!({ "reason": reason }),
    )
}

/// The version of each table a plan reads at an instant. A table the caller does not
/// read is left out: the worker says why.
async fn versions(
    db: &DatabaseConnection,
    tables: &serde_json::Map<String, Value>,
    reads: &Reads,
) -> Result<Vec<VersionAt>, AnalysisError> {
    let mut out = Vec::new();
    for (name, as_of) in &reads.tables {
        let Some(as_of) = as_of else { continue };
        let id = tables.get(name).and_then(Value::as_str);
        let Some(id) = id.and_then(|id| Uuid::parse_str(id).ok()) else {
            continue;
        };
        let at = instant(as_of)
            .ok_or_else(|| plan_invalid(format!("`as_of` is not a date: {as_of}")))?;
        let snapshot = crate::services::datasets::snapshot_at(db, id, at)
            .await?
            .ok_or_else(|| {
                let args = json!({ "table": name, "as_of": as_of });
                AnalysisError::Coded(err_codes::DATASET_VERSION_PURGED, args)
            })?;
        out.push(VersionAt {
            name: name.clone(),
            as_of: as_of.clone(),
            snapshot,
        });
    }
    Ok(out)
}

/// A date is the end of its day, in UTC: what the table held on that day.
fn instant(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some(t.to_utc());
    }
    let day = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    Some(
        day.succ_opt()?.and_time(chrono::NaiveTime::MIN).and_utc()
            - chrono::Duration::microseconds(1),
    )
}

/// Asks and waits for the answer (pipelines.md D1240): the stored result, or the code
/// of the failure. Nothing of it is kept: a flow may ask at each message.
#[allow(clippy::too_many_arguments)]
pub async fn ask(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    user: i64,
    hide: Redaction,
    sql: &str,
    origin: &str,
    until: Instant,
) -> Result<Value, AnalysisError> {
    let from = (origin, true);
    let id = queue(db, store, org_id, user, hide, sized(sql)?, None, from)
        .await?
        .ok_or(AnalysisError::Busy)?;
    answer(db, store, id, until).await
}

/// The next rows of one file of a Table, from its row `row` (pipelines.md D1241), read by
/// the worker. The caller checked that `user` may read them.
pub async fn file_rows(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    user: i64,
    file: &str,
    row: u64,
    until: Instant,
) -> Result<Value, AnalysisError> {
    let id = Uuid::new_v4();
    db.execute_raw(stmt(
        "INSERT INTO analysis_queries (id, org_id, user_id, sql, background, job) \
         VALUES ($1, $2, $3, '', true, $4::jsonb)",
        vec![
            id.into(),
            org_id.into(),
            user.into(),
            json!({ "file": file, "row": row }).to_string().into(),
        ],
    ))
    .await?;
    answer(db, store, id, until).await
}

/// Waits for the answer of a question nobody keeps, then deletes it.
async fn answer(
    db: &DatabaseConnection,
    store: &S3Store,
    id: Uuid,
    until: Instant,
) -> Result<Value, AnalysisError> {
    let mut pause = Duration::from_millis(50);
    let answer = loop {
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_millis(500));
        let row = db
            .query_one_raw(stmt(
                "SELECT state, result, code, args FROM analysis_queries WHERE id = $1",
                vec![id.into()],
            ))
            .await?
            .ok_or(AnalysisError::NotFound)?;
        match row.try_get::<String>("", "state")?.as_str() {
            "done" => break Ok(row.try_get("", "result")?),
            "failed" => {
                let code: String = row.try_get("", "code")?;
                let known = err_codes::ALL.iter().find(|c| **c == code);
                break Err(AnalysisError::Coded(
                    known.copied().unwrap_or(err_codes::ANALYSIS_UNAVAILABLE),
                    row.try_get::<Option<Value>>("", "args")?
                        .unwrap_or_default(),
                ));
            }
            _ if Instant::now() > until => {
                // Nobody waits for it any more: it must not take the turn of another.
                let waiting = "id = $1 AND state = 'queued'";
                forget(db, store, waiting, vec![id.into()]).await?;
                break Err(AnalysisError::Coded(
                    err_codes::ANALYSIS_TIMEOUT,
                    Value::Null,
                ));
            }
            _ => {}
        }
    };
    forget(db, store, "id = $1", vec![id.into()]).await?;
    answer
}

/// Tables of the org by name, and the marked ones `user` is not cleared for. A read
/// of a marked table the query names is journaled with its purposes (D828).
async fn readable_tables(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    reads: &Reads,
    origin: &str,
) -> Result<(serde_json::Map<String, Value>, Vec<Value>), DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT d.id, d.name, \
               EXISTS (SELECT 1 FROM dataset_markings dm WHERE dm.dataset_id = d.id) AS marked, \
               EXISTS (SELECT 1 FROM dataset_markings dm WHERE dm.dataset_id = d.id \
                 AND NOT EXISTS (SELECT 1 FROM clearances c WHERE c.marking_id = dm.marking_id \
                   AND c.user_id = $2 AND c.revoked_at IS NULL AND c.expires_at > now())) AS refused \
             FROM datasets d WHERE d.org_id = $1",
            vec![org_id.into(), user.into()],
        ))
        .await?;
    let named = named_by(reads);
    let (mut tables, mut refused) = (serde_json::Map::new(), Vec::new());
    for r in &rows {
        let id: Uuid = r.try_get("", "id")?;
        let name: String = r.try_get("", "name")?;
        if r.try_get::<bool>("", "refused")? {
            refused.push(Value::String(name));
            continue;
        }
        if r.try_get::<bool>("", "marked")? && named(&name) {
            let check = crate::services::governance::check_dataset_read(
                db, org_id, user, id, "sql", origin,
            );
            let _ = check.await;
        }
        tables.insert(name, Value::String(id.to_string()));
    }
    Ok((tables, refused))
}

/// Whether the plans or the SQL of `reads` name a table.
fn named_by(reads: &Reads) -> impl Fn(&str) -> bool + '_ {
    let texts: Vec<String> = reads.sql.iter().map(|s| s.to_ascii_lowercase()).collect();
    let in_text = |name: &str, lower: &str| {
        // As SQL writes it between quotes.
        let name = name.to_ascii_lowercase().replace('"', "\"\"");
        lower.match_indices(&name).any(|(i, _)| {
            let before = lower[..i].chars().last();
            let after = lower[i + name.len()..].chars().next();
            let edge = |c: Option<char>| !c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            edge(before) && edge(after)
        })
    };
    move |name| {
        reads.tables.iter().any(|(t, _)| t == name) || texts.iter().any(|t| in_text(name, t))
    }
}

/// The rows of a result as CSV: of the query, or of its `output` for a notebook cell.
/// The markings are checked again, a clearance may have ended since the run, and the
/// journal keeps who took the rows out.
pub async fn export(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    id: Uuid,
    output: usize,
) -> Result<String, AnalysisError> {
    use pnex_core::connectors::rest::csv_line;
    let q = get(db, org_id, user, id).await?;
    let row = db
        .query_one_raw(stmt(
            "SELECT job, tables FROM analysis_queries WHERE id = $1",
            vec![id.into()],
        ))
        .await?
        .ok_or(AnalysisError::NotFound)?;
    let unread = |e: serde_json::Error| AnalysisError::Db(DbErr::Json(e.to_string()));
    let job: Option<Value> = row.try_get("", "job")?;
    let job: Option<Job> = job
        .map(serde_json::from_value)
        .transpose()
        .map_err(unread)?;
    let reads = reads_of(&q.sql, job.as_ref().map(|j| &j.outputs[..]))?;
    // By the ids the run fixed: a table may have another name since.
    let tables: std::collections::BTreeMap<String, Uuid> =
        serde_json::from_value(row.try_get("", "tables")?).map_err(unread)?;
    let named = named_by(&reads);
    for (table, dataset) in tables.iter().filter(|(t, _)| named(t)) {
        let check = crate::services::governance::check_dataset_read(
            db, org_id, user, *dataset, "sql", "export",
        );
        if !check.await?.is_empty() {
            return Err(AnalysisError::Coded(
                err_codes::MARKING_REQUIRED,
                json!({ "table": table }),
            ));
        }
    }
    let found = match q.outputs.into_iter().nth(output).map(|o| o.result) {
        Some(Computed::Rows(r)) => Some((r.columns, r.rows)),
        Some(Computed::Profile(_)) => None,
        None => (job.is_none() && q.state == AnalysisState::Done && output == 0)
            .then_some((q.columns, q.rows)),
    };
    let (columns, rows) = found.ok_or_else(|| AnalysisError::Invalid {
        field: "output",
        token: "unknown".into(),
    })?;
    crate::services::governance::journal(
        org_id,
        user,
        "query_exported",
        json!({ "object": id.to_string(), "what": "sql", "origin": "export" }),
    );
    let mut out = csv_line(&columns);
    for row in &rows {
        out.push_str(&csv_line(
            row.iter().map(|v| v.as_deref().unwrap_or_default()),
        ));
    }
    Ok(out)
}

/// One cell of an object view as text: what a table of text columns holds.
fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// D825: each type of objects the query names, frozen as `hide` lets the author see
/// it (hidden objects absent, masked properties empty), in a Parquet file.
async fn freeze_objects(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    id: Uuid,
    hide: Redaction,
    reads: &Reads,
) -> Result<serde_json::Map<String, Value>, AnalysisError> {
    use crate::services::ontology::{query, schema};
    use pnex_core::ontology::api::{OntologyQuery, QUERY_LIMIT_MAX};
    let mut wanted = reads.objects.clone();
    wanted.extend(reads.sql.iter().flat_map(|s| object_types(s)));
    let wanted: Vec<String> = wanted.into_iter().take(OBJECT_TYPES_MAX).collect();
    let mut out = serde_json::Map::new();
    if wanted.is_empty() {
        return Ok(out);
    }
    let s = schema(db, org_id).await.map_err(|e| {
        AnalysisError::Coded(
            err_codes::ANALYSIS_UNAVAILABLE,
            json!({ "reason": e.to_string() }),
        )
    })?;
    for type_key in wanted {
        let Some(def) = s.object_type(&type_key) else {
            // Left out: the worker answers that the table does not exist.
            continue;
        };
        let props: Vec<String> = def.properties.iter().map(|p| p.key.clone()).collect();
        let mut columns: Vec<Vec<Option<String>>> = vec![Vec::new(); props.len() + 2];
        let mut offset = 0u64;
        loop {
            let q = OntologyQuery {
                type_key: Some(type_key.clone()),
                limit: Some(QUERY_LIMIT_MAX),
                offset: Some(offset),
                ..Default::default()
            };
            let mut page = query::run(db, None, org_id, &q, hide.clone())
                .await
                .map_err(|e| {
                    AnalysisError::Coded(
                        err_codes::ANALYSIS_UNAVAILABLE,
                        json!({ "reason": e.to_string() }),
                    )
                })?;
            hide.query(&s, &mut page);
            if page.count as u64 > OBJECTS_MAX {
                let args = json!({ "type": type_key, "max": OBJECTS_MAX });
                return Err(AnalysisError::Coded(
                    err_codes::ANALYSIS_TOO_MANY_OBJECTS,
                    args,
                ));
            }
            for row in &page.rows {
                let o = &row.object;
                columns[0].push(Some(o.id.clone()));
                columns[1].push(Some(o.title.clone()));
                for (i, p) in props.iter().enumerate() {
                    columns[i + 2].push(o.properties.get(p).and_then(text_of));
                }
            }
            offset += page.rows.len() as u64;
            if page.rows.is_empty() || offset >= page.count as u64 {
                break;
            }
        }
        let names: Vec<String> = ["id".to_string(), "title".to_string()]
            .into_iter()
            .chain(props)
            .collect();
        let schema = Arc::new(Schema::new(
            names
                .iter()
                .map(|n| Field::new(n, DataType::Utf8, true))
                .collect::<Vec<_>>(),
        ));
        let arrays: Vec<ArrayRef> = columns
            .into_iter()
            .map(|c| Arc::new(StringArray::from(c)) as ArrayRef)
            .collect();
        let bytes = RecordBatch::try_new(schema.clone(), arrays)
            .map_err(|e| e.to_string())
            .and_then(|batch| {
                let mut buf = Vec::new();
                let mut w = ::parquet::arrow::ArrowWriter::try_new(&mut buf, schema, None)
                    .map_err(|e| e.to_string())?;
                w.write(&batch).map_err(|e| e.to_string())?;
                w.close().map_err(|e| e.to_string())?;
                Ok(buf)
            })
            .map_err(|e| {
                AnalysisError::Coded(err_codes::ANALYSIS_UNAVAILABLE, json!({ "reason": e }))
            })?;
        let key = format!("{}{type_key}.parquet", prefix(org_id, id));
        store.put_bytes(&key, bytes.into()).await.map_err(|e| {
            AnalysisError::Coded(err_codes::ANALYSIS_UNAVAILABLE, json!({ "reason": e }))
        })?;
        out.insert(type_key, Value::String(key));
    }
    Ok(out)
}

const TS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'";

fn state_of(state: &str) -> AnalysisState {
    match state {
        "running" => AnalysisState::Running,
        "done" => AnalysisState::Done,
        "failed" => AnalysisState::Failed,
        _ => AnalysisState::Queued,
    }
}

fn view(r: &QueryResult) -> Result<AnalysisQuery, DbErr> {
    let state: String = r.try_get("", "state")?;
    let result: Option<Value> = r.try_get("", "result")?;
    let result = result.unwrap_or(Value::Null);
    let rows: Vec<Vec<Option<String>>> =
        serde_json::from_value(result["rows"].clone()).unwrap_or_default();
    let job: Option<Job> = r
        .try_get::<Option<Value>>("", "job")?
        .and_then(|j| serde_json::from_value(j).ok());
    let computed: Vec<Computed> =
        serde_json::from_value(result["outputs"].clone()).unwrap_or_default();
    let outputs = job
        .into_iter()
        .flat_map(|j| j.outputs)
        .zip(computed)
        .map(|(asked, result)| CellOutput {
            view: asked.view,
            result,
        })
        .collect();
    Ok(AnalysisQuery {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        state: state_of(&state),
        sql: r.try_get("", "sql")?,
        columns: serde_json::from_value(result["columns"].clone()).unwrap_or_default(),
        rows,
        truncated: result["truncated"].as_bool().unwrap_or(false),
        outputs,
        code: r.try_get("", "code")?,
        args: r
            .try_get::<Option<Value>>("", "args")?
            .unwrap_or(Value::Null),
        created_at: r.try_get("", "created_at")?,
        finished_at: r.try_get("", "finished_at")?,
    })
}

/// A query of its author only: anyone else gets not found.
pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    id: Uuid,
) -> Result<AnalysisQuery, AnalysisError> {
    let sql = format!(
        "SELECT id, state, sql, result, code, args, job, tables, objects, \
           to_char(created_at AT TIME ZONE 'UTC', {TS}) AS created_at, \
           to_char(finished_at AT TIME ZONE 'UTC', {TS}) AS finished_at \
         FROM analysis_queries WHERE org_id = $1 AND user_id = $2 AND id = $3"
    );
    let row = db
        .query_one_raw(stmt(&sql, vec![org_id.into(), user.into(), id.into()]))
        .await?
        .ok_or(AnalysisError::NotFound)?;
    let q = view(&row)?;
    if q.state == AnalysisState::Done {
        still_cleared(db, org_id, user, &row).await?;
    }
    Ok(q)
}

/// SEC-119: a result kept a day is not read past a clearance. A table it read carries a
/// marking the author lacks now, or a clearance ended since the run while objects of a type
/// it read carry its marking. Objects hidden during the run are not in the result.
// shortcut: a marking put on an object after the run is not seen, `object_markings` keeps no
// date; add one if results come to live longer than a day.
async fn still_cleared(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    row: &QueryResult,
) -> Result<(), AnalysisError> {
    let unread = |e: serde_json::Error| AnalysisError::Db(DbErr::Json(e.to_string()));
    let job: Option<Job> = row
        .try_get::<Option<Value>>("", "job")?
        .map(serde_json::from_value)
        .transpose()
        .map_err(unread)?;
    let sql: String = row.try_get("", "sql")?;
    let reads = reads_of(&sql, job.as_ref().map(|j| &j.outputs[..]))?;
    let tables: std::collections::BTreeMap<String, Uuid> =
        serde_json::from_value(row.try_get("", "tables")?).map_err(unread)?;
    let named = named_by(&reads);
    let (names, ids): (Vec<String>, Vec<Uuid>) =
        tables.into_iter().filter(|(t, _)| named(t)).unzip();
    let types: Vec<String> = row
        .try_get::<Value>("", "objects")?
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let lost = db
        .query_one_raw(stmt(
            "WITH lacking AS (SELECT m.id FROM markings m WHERE m.org_id = $1 AND NOT EXISTS ( \
               SELECT 1 FROM clearances c WHERE c.marking_id = m.id AND c.user_id = $2 \
                 AND c.revoked_at IS NULL AND c.expires_at > now())), \
             ended AS (SELECT c.marking_id FROM clearances c JOIN lacking l ON l.id = c.marking_id \
               JOIN analysis_queries q ON q.id = $3 \
               WHERE c.user_id = $2 AND c.created_at <= q.finished_at \
                 AND least(c.revoked_at, c.expires_at) >= q.created_at) \
             SELECT t.name FROM unnest($4::text[], $5::uuid[]) t(name, id) \
               JOIN dataset_markings dm ON dm.dataset_id = t.id JOIN lacking l ON l.id = dm.marking_id \
             UNION ALL \
             SELECT 'objects.' || o.type_key FROM objects o JOIN ( \
                 SELECT object_id, marking_id FROM object_markings \
                 UNION ALL SELECT d.object_id, dm.marking_id FROM dataset_markings dm \
                   JOIN datasets d ON d.id = dm.dataset_id) om ON om.object_id = o.id \
               JOIN ended e ON e.marking_id = om.marking_id \
               WHERE o.org_id = $1 AND o.type_key = ANY($6::text[]) \
             LIMIT 1",
            vec![
                org_id.into(),
                user.into(),
                row.try_get::<Uuid>("", "id")?.into(),
                names.into(),
                ids.into(),
                types.into(),
            ],
        ))
        .await?;
    match lost {
        None => Ok(()),
        Some(r) => Err(AnalysisError::Coded(
            err_codes::MARKING_REQUIRED,
            json!({ "table": r.try_get::<String>("", "name")? }),
        )),
    }
}

/// The queries a person asked for, the latest first, and their count. Those of their
/// flows are not theirs to read again.
pub async fn history(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<AnalysisQueryRow>), DbErr> {
    let filter = "org_id = $1 AND user_id = $2 AND NOT background";
    let count = db
        .query_one_raw(stmt(
            &format!("SELECT count(*) AS n FROM analysis_queries WHERE {filter}"),
            vec![org_id.into(), user.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let sql = format!(
        "SELECT id, state, sql, code, job IS NOT NULL AS starlark, \
           to_char(created_at AT TIME ZONE 'UTC', {TS}) AS created_at, \
           (extract(epoch FROM finished_at - started_at) * 1000)::bigint AS duration_ms \
         FROM analysis_queries WHERE {filter} \
         ORDER BY analysis_queries.created_at DESC, id LIMIT $3 OFFSET $4"
    );
    let values = vec![org_id.into(), user.into(), limit.into(), offset.into()];
    let rows = db.query_all_raw(stmt(&sql, values)).await?;
    let rows = rows.iter().map(|r| {
        Ok(AnalysisQueryRow {
            id: r.try_get::<Uuid>("", "id")?.to_string(),
            state: state_of(&r.try_get::<String>("", "state")?),
            language: match r.try_get("", "starlark")? {
                true => AnalysisLanguage::Starlark,
                false => AnalysisLanguage::Sql,
            },
            sql: r.try_get("", "sql")?,
            code: r.try_get("", "code")?,
            created_at: r.try_get("", "created_at")?,
            duration_ms: r.try_get("", "duration_ms")?,
        })
    });
    Ok((count, rows.collect::<Result<_, DbErr>>()?))
}

/// Queries kept a day (D826); their frozen objects go with them.
// shortcut: a frozen object file of a query the worker never finished stays until this
// purge; delete it at the end of the run if the store grows.
pub async fn purge(db: &DatabaseConnection, store: &S3Store) -> Result<u64, DbErr> {
    forget(db, store, "created_at < now() - interval '1 day'", vec![]).await
}

async fn forget(
    db: &DatabaseConnection,
    store: &S3Store,
    which: &'static str,
    values: Vec<sea_orm::Value>,
) -> Result<u64, DbErr> {
    let sql = format!("DELETE FROM analysis_queries WHERE {which} RETURNING objects");
    let old = db.query_all_raw(stmt(&sql, values)).await?;
    for r in &old {
        let objects: Value = r.try_get("", "objects")?;
        for key in objects
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(_, v)| v.as_str())
        {
            let _ = store.delete_key(key).await;
        }
    }
    Ok(old.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_found_by_its_whole_name() {
        let reads = Reads {
            sql: vec![r#"SELECT * FROM "Pay ""2026""" JOIN staff"#.into()],
            ..Default::default()
        };
        let named = named_by(&reads);
        assert!(named("pay \"2026\"") && named("Staff"));
        assert!(!named("staf"));
    }
}
