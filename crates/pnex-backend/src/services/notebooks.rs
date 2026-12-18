//! Notebooks (notebooks.md D1346–D1349): documents saved in versions, kept as they
//! were written and without any result, and the run of one of their cells under the
//! rights of who runs it.

use pnex_core::notebook::document::{
    parse, put_cell, to_yaml, Cell, CellRun, Notebook, NotebookDoc, NotebookRow, NotebookVersion,
    NotebookViolation, PutCell,
};
use pnex_core::notebook::plan::Output;
use pnex_core::provenance::Provenance;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::services::analysis::{self, AnalysisError};
use crate::services::artifact_store::S3Store;
use crate::services::flow::FlowSettings;
use crate::services::ontology::redact::Redaction;

pub enum NotebookError {
    Invalid(Vec<NotebookViolation>),
    NotFound,
    KeyTaken,
    VersionConflict { expected: i32, current: i32 },
    Db(DbErr),
}

impl From<DbErr> for NotebookError {
    fn from(e: DbErr) -> Self {
        // Two creations of one key at the same time: the index decides.
        match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(m)) if m.contains("notebooks_key") => {
                Self::KeyTaken
            }
            _ => Self::Db(e),
        }
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn refuse(path: &str, token: &str) -> NotebookError {
    NotebookError::Invalid(vec![NotebookViolation::new(path, token)])
}

const ROW: &str = "n.id, n.key, n.name, n.description, n.current_version_number, \
    to_char(n.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at";

/// The notebooks of the org by name, among `only` when given, and their count.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    only: Option<Vec<Uuid>>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<NotebookRow>), NotebookError> {
    let filter = "n.org_id = $1 AND ($2::uuid[] IS NULL OR n.id = ANY($2))";
    let count = db
        .query_one_raw(stmt(
            &format!("SELECT count(*) AS n FROM notebooks n WHERE {filter}"),
            vec![org_id.into(), only.clone().into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {ROW} FROM notebooks n WHERE {filter} \
                 ORDER BY lower(n.name), n.id LIMIT $3 OFFSET $4"
            ),
            vec![org_id.into(), only.into(), limit.into(), offset.into()],
        ))
        .await?;
    let rows = rows.iter().map(|r| {
        Ok(NotebookRow {
            id: r.try_get::<Uuid>("", "id")?.to_string(),
            key: r.try_get("", "key")?,
            name: r.try_get("", "name")?,
            description: r.try_get("", "description")?,
            current_version_number: r.try_get("", "current_version_number")?,
            updated_at: r.try_get("", "updated_at")?,
        })
    });
    Ok((count, rows.collect::<Result<_, DbErr>>()?))
}

pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Notebook, NotebookError> {
    let r = db
        .query_one_raw(stmt(
            &format!(
                "SELECT {ROW}, v.doc FROM notebooks n JOIN notebook_versions v \
                   ON v.notebook_id = n.id AND v.version_number = n.current_version_number \
                 WHERE n.org_id = $1 AND n.id = $2"
            ),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(NotebookError::NotFound)?;
    let document: String = r.try_get("", "doc")?;
    Ok(Notebook {
        id: id.to_string(),
        key: r.try_get("", "key")?,
        name: r.try_get("", "name")?,
        description: r.try_get("", "description")?,
        current_version_number: r.try_get("", "current_version_number")?,
        // A rule added after the save may refuse the text: it still opens as text.
        cells: parse(&document).map(|d| d.spec.cells).unwrap_or_default(),
        document,
        updated_at: r.try_get("", "updated_at")?,
    })
}

async fn add_version<C: ConnectionTrait>(
    db: &C,
    id: Uuid,
    number: i32,
    text: &str,
    user_id: i64,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "INSERT INTO notebook_versions (notebook_id, version_number, doc, source_ref) \
         VALUES ($1, $2, $3, $4)",
        vec![
            id.into(),
            number.into(),
            text.into(),
            Provenance::manual(user_id).source_ref.into(),
        ],
    ))
    .await?;
    Ok(())
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    text: &str,
) -> Result<Notebook, NotebookError> {
    let doc = parse(text).map_err(NotebookError::Invalid)?;
    let id = Uuid::new_v4();
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO notebooks (id, org_id, key, name, description) VALUES ($1, $2, $3, $4, $5)",
        vec![
            id.into(),
            org_id.into(),
            doc.metadata.name.into(),
            doc.spec.name.trim().into(),
            doc.spec.description.into(),
        ],
    ))
    .await?;
    add_version(&txn, id, 1, text, user_id).await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

/// Saves the next version, on the one that was read: `next` makes its text from the
/// current one.
async fn save(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    id: Uuid,
    expected: i32,
    next: impl FnOnce(String) -> Result<String, NotebookError>,
) -> Result<Notebook, NotebookError> {
    let txn = db.begin().await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT n.key, n.current_version_number, v.doc \
             FROM notebooks n JOIN notebook_versions v \
               ON v.notebook_id = n.id AND v.version_number = n.current_version_number \
             WHERE n.org_id = $1 AND n.id = $2 FOR UPDATE OF n",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(NotebookError::NotFound)?;
    let current: i32 = row.try_get("", "current_version_number")?;
    if current != expected {
        return Err(NotebookError::VersionConflict { expected, current });
    }
    let text = next(row.try_get("", "doc")?)?;
    let doc = parse(&text).map_err(NotebookError::Invalid)?;
    if row.try_get::<String>("", "key")? != doc.metadata.name {
        return Err(refuse("metadata.name", "immutable"));
    }
    add_version(&txn, id, current + 1, &text, user_id).await?;
    txn.execute_raw(stmt(
        "UPDATE notebooks SET name = $2, description = $3, current_version_number = $4, \
           updated_at = now() WHERE id = $1",
        vec![
            id.into(),
            doc.spec.name.trim().into(),
            doc.spec.description.into(),
            (current + 1).into(),
        ],
    ))
    .await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    id: Uuid,
    expected: i32,
    text: &str,
) -> Result<Notebook, NotebookError> {
    save(db, org_id, user_id, id, expected, |_| Ok(text.into())).await
}

/// Changes the cells of the current text and writes it again, as YAML.
fn edited(
    text: &str,
    change: impl FnOnce(&mut NotebookDoc) -> Result<(), NotebookError>,
) -> Result<String, NotebookError> {
    let mut doc = parse(text).map_err(NotebookError::Invalid)?;
    change(&mut doc)?;
    to_yaml(&doc).map_err(|_| refuse("document", "yaml"))
}

pub async fn put(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    id: Uuid,
    name: &str,
    input: PutCell,
) -> Result<Notebook, NotebookError> {
    let position = input.position.map(|p| p as usize);
    save(
        db,
        org_id,
        user_id,
        id,
        input.expected_version_number,
        |text| {
            edited(&text, |doc| {
                put_cell(doc, name, input.cell, position);
                Ok(())
            })
        },
    )
    .await
}

pub async fn remove_cell(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    id: Uuid,
    name: &str,
    expected: i32,
) -> Result<Notebook, NotebookError> {
    save(db, org_id, user_id, id, expected, |text| {
        edited(&text, |doc| {
            let before = doc.spec.cells.len();
            doc.spec.cells.retain(|c| c.name() != name);
            if doc.spec.cells.len() == before {
                return Err(NotebookError::NotFound);
            }
            Ok(())
        })
    })
    .await
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), NotebookError> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM notebooks WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(NotebookError::NotFound),
        _ => Ok(()),
    }
}

fn version_select() -> String {
    format!(
        "SELECT version_number, doc, {}, \
         to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at \
         FROM notebook_versions WHERE notebook_id = $1",
        crate::services::provenance::COLUMNS
    )
}

fn version_of(r: &QueryResult) -> Result<NotebookVersion, DbErr> {
    Ok(NotebookVersion {
        version_number: r.try_get("", "version_number")?,
        document: r.try_get("", "doc")?,
        provenance: crate::services::provenance::from_row(r)?,
        created_at: r.try_get("", "created_at")?,
    })
}

/// The versions of a notebook, the latest first, and their count.
pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<NotebookVersion>), NotebookError> {
    let latest = get(db, org_id, id).await?;
    let sql = format!(
        "{} ORDER BY version_number DESC LIMIT $2 OFFSET $3",
        version_select()
    );
    let rows = db
        .query_all_raw(stmt(&sql, vec![id.into(), limit.into(), offset.into()]))
        .await?;
    let rows = rows.iter().map(version_of).collect::<Result<_, _>>()?;
    // Versions are never deleted alone: the latest number is their count.
    Ok((latest.current_version_number.into(), rows))
}

pub async fn version(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    number: i32,
) -> Result<NotebookVersion, NotebookError> {
    get(db, org_id, id).await?;
    let sql = format!("{} AND version_number = $2", version_select());
    let row = db
        .query_one_raw(stmt(&sql, vec![id.into(), number.into()]))
        .await?
        .ok_or(NotebookError::NotFound)?;
    Ok(version_of(&row)?)
}

pub enum RunError {
    Document(NotebookError),
    Query(AnalysisError),
    /// The sandbox did not answer: its diagnostic.
    Sandbox(String),
    /// This server runs no flow, so it has no sandbox.
    Disabled,
    /// Every sandbox is taken.
    Full(loco_rs::Error),
}

/// What the sandbox answers: [`pnex_core::notebook::starlark_api`]'s `CellEval`, which
/// the server does not link.
#[derive(serde::Deserialize)]
struct Evaluated {
    outputs: Vec<Output>,
    prints: Vec<String>,
    error: Option<pnex_core::notebook::document::CellError>,
}

/// Who runs a cell, and what they may see.
pub struct Caller {
    pub org_id: i64,
    pub user: i64,
    pub hide: Redaction,
}

/// Runs the cell `name` of `text`, saved or not. A `sql` cell is a query; a `starlark`
/// one runs in the sandbox after those above it, and only its plans reach the queue.
pub async fn run(
    db: &DatabaseConnection,
    store: &S3Store,
    settings: &FlowSettings,
    caller: Caller,
    text: &str,
    name: &str,
) -> Result<CellRun, RunError> {
    let doc = parse(text).map_err(|v| RunError::Document(NotebookError::Invalid(v)))?;
    let cells = &doc.spec.cells;
    let not_found = || RunError::Document(NotebookError::NotFound);
    let at = cells
        .iter()
        .position(|c| c.name() == name)
        .ok_or_else(not_found)?;
    let Caller { org_id, user, hide } = caller;
    match &cells[at] {
        Cell::Sql { code, .. } => {
            let query = analysis::submit(db, store, org_id, user, hide, code, None).await;
            Ok(CellRun {
                query: Some(query.map_err(RunError::Query)?),
                ..Default::default()
            })
        }
        Cell::Starlark { code, .. } => {
            let request: Vec<_> = cells[..=at]
                .iter()
                .filter_map(|c| match c {
                    Cell::Starlark { name, code } => {
                        Some(serde_json::json!({ "name": name, "code": code }))
                    }
                    _ => None,
                })
                .collect();
            let done = evaluate(settings, &request.into()).await?;
            let query = if done.error.is_some() || done.outputs.is_empty() {
                None
            } else {
                let sent =
                    analysis::submit_plans(db, store, org_id, user, hide, code, done.outputs).await;
                Some(sent.map_err(RunError::Query)?)
            };
            Ok(CellRun {
                prints: done.prints,
                error: done.error,
                query,
            })
        }
        Cell::Chart { .. } | Cell::Text { .. } => {
            Err(RunError::Document(refuse("cell", "not_runnable")))
        }
    }
}

async fn evaluate(
    settings: &FlowSettings,
    request: &serde_json::Value,
) -> Result<Evaluated, RunError> {
    if !settings.enabled {
        return Err(RunError::Disabled);
    }
    let _permit = crate::services::compute_limits::runtime_check()
        .acquire()
        .await
        .map_err(|e| RunError::Full(e.into()))?;
    let (status, line) =
        crate::services::functions::run_runtime_with_request(settings, "--notebook-cells", request)
            .await
            .map_err(RunError::Sandbox)?;
    serde_json::from_str(&line)
        .map_err(|_| RunError::Sandbox(format!("unreadable output, {status}")))
}
