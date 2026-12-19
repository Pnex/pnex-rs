//! The pages of a `table_consumer` node (pipelines.md D1241, D1242): the rows written to
//! a Table, one page at a time, each once the flow finished the one before. The cursor
//! follows the writes of the Table, never a count of rows; the worker reads the files.

use std::time::{Duration, Instant};

use pnex_core::err_codes;
use pnex_core::flow::{flow_source_ref, FlowGraph, FlowNodeKind, FlowViolation};
use pnex_core::flow_events::{TablePage, TablePageReply, TablePageRequest};
use pnex_core::named_query::typed_rows;
use pnex_core::ontology::flow::FlowNodeRef;
use pnex_core::pipelines::{TableConsumerConfig, TABLE_CONSUMERS_MAX, TABLE_RESET, TABLE_ROWS};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::services::analysis::{self, AnalysisError};
use crate::services::artifact_store::S3Store;
use crate::services::datasets::{self, DatasetError};
use crate::services::named_requests::run::turns;
use crate::services::ontology::flow_nodes::{deployed, NodeError};
use crate::services::{governance, iam, provenance};

/// Starts of the runtime an unfinished page survives, as for an event (D1294).
const ATTEMPTS_MAX: i32 = 5;
/// How long a page is waited for, under the 30 s of the node's call.
const PAGE_TIME: Duration = Duration::from_secs(25);
/// Writes without a row passed over by one call.
const WRITES_MAX: usize = 20;
const READ: &str = "datasets:read";

/// A place in the writes of a Table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Place {
    /// `seq` of the write being read.
    seq: i64,
    /// Every row of that write was finished.
    done: bool,
    /// That write replaced the Table, and the flow was not told yet.
    reset: bool,
    /// Reads all the Table held at that write, not only what it wrote.
    whole: bool,
    /// File being read, empty for the first one, and the rows finished in it.
    file: String,
    row: u64,
}

struct Cursor {
    table: Uuid,
    at: Place,
    page: i64,
    next: Option<Place>,
    attempts: i32,
    error: Option<String>,
}

enum Failed {
    /// Shown on the node, which asks again later.
    Coded(&'static str),
    Db(DbErr),
}

impl From<DbErr> for Failed {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

impl From<DatasetError> for Failed {
    fn from(e: DatasetError) -> Self {
        match e {
            DatasetError::Db(e) => Self::Db(e),
            e => Self::Coded(e.code()),
        }
    }
}

impl From<AnalysisError> for Failed {
    fn from(e: AnalysisError) -> Self {
        match e {
            AnalysisError::Db(e) => Self::Db(e),
            AnalysisError::Coded(code, _) => Self::Coded(code),
            _ => Self::Coded(err_codes::ANALYSIS_UNAVAILABLE),
        }
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn unread(e: serde_json::Error) -> DbErr {
    DbErr::Json(e.to_string())
}

/// Takes the end of the page before, then gives the next one.
pub async fn read(
    db: &DatabaseConnection,
    store: Option<&S3Store>,
    req: &TablePageRequest,
) -> Result<TablePageReply, NodeError> {
    let node = &req.node;
    let FlowNodeKind::TableConsumer { config } = deployed(db, node).await? else {
        return Err(NodeError::NotDeployed);
    };
    if let Some(page) = req.finished {
        db.execute_raw(stmt(
            "UPDATE flow_table_cursors SET at = next, next = NULL, attempts = 0 \
             WHERE flow_id = $1 AND node_id = $2 AND page = $3 AND next IS NOT NULL",
            vec![
                node.flow_id.into(),
                node.node_id.clone().into(),
                page.into(),
            ],
        ))
        .await?;
    }
    if req.last {
        return Ok(TablePageReply::default());
    }
    match next(db, store, req, &config).await {
        Ok(reply) => Ok(reply),
        Err(Failed::Coded(code)) => Ok(TablePageReply {
            error: Some(code.into()),
            ..Default::default()
        }),
        Err(Failed::Db(e)) => Err(e.into()),
    }
}

async fn next(
    db: &DatabaseConnection,
    store: Option<&S3Store>,
    req: &TablePageRequest,
    config: &TableConsumerConfig,
) -> Result<TablePageReply, Failed> {
    let node = &req.node;
    let table = table_of(db, node.org_id, &config.dataset)
        .await?
        .ok_or(Failed::Coded(err_codes::DATASET_NOT_FOUND))?;
    let mut c = match stored(db, node, config, table).await? {
        Some(c) => c,
        None => placed(db, config, table).await?,
    };
    if req.start && c.next.is_some() {
        c.attempts += 1;
        if c.attempts >= ATTEMPTS_MAX {
            c.error = Some(err_codes::TABLE_PAGE_STUCK.into());
        }
    }
    let found = match &c.error {
        Some(code) => {
            let known = err_codes::ALL.iter().find(|k| *k == code);
            Err(Failed::Coded(
                known.copied().unwrap_or(err_codes::TABLE_PAGE_STUCK),
            ))
        }
        None => page(db, store, node, &mut c).await,
    };
    if let Err(Failed::Coded(err_codes::TABLE_CURSOR_PURGED)) = found {
        c.error = Some(err_codes::TABLE_CURSOR_PURGED.into());
    }
    save(db, node, config, &c).await?;
    Ok(TablePageReply {
        page: found?,
        behind: behind(db, &c).await?,
        error: None,
    })
}

async fn table_of(db: &DatabaseConnection, org: i64, name: &str) -> Result<Option<Uuid>, DbErr> {
    db.query_one_raw(stmt(
        "SELECT id FROM datasets WHERE org_id = $1 AND name = $2",
        vec![org.into(), name.into()],
    ))
    .await?
    .map(|r| r.try_get("", "id"))
    .transpose()
}

/// Where the node stands, unless it now reads another Table or starts elsewhere.
async fn stored(
    db: &DatabaseConnection,
    node: &FlowNodeRef,
    config: &TableConsumerConfig,
    table: Uuid,
) -> Result<Option<Cursor>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT at, page, next, attempts, error FROM flow_table_cursors \
             WHERE flow_id = $1 AND node_id = $2 AND dataset_id = $3 AND start_from = $4",
            vec![
                node.flow_id.into(),
                node.node_id.clone().into(),
                table.into(),
                start_of(config).into(),
            ],
        ))
        .await?;
    let Some(r) = row else { return Ok(None) };
    let next: Option<Value> = r.try_get("", "next")?;
    Ok(Some(Cursor {
        table,
        at: serde_json::from_value(r.try_get("", "at")?).map_err(unread)?,
        page: r.try_get("", "page")?,
        next: next
            .map(serde_json::from_value)
            .transpose()
            .map_err(unread)?,
        attempts: r.try_get("", "attempts")?,
        error: r.try_get("", "error")?,
    }))
}

fn start_of(config: &TableConsumerConfig) -> &'static str {
    if config.from_beginning() {
        "beginning"
    } else {
        "now"
    }
}

/// A new cursor, on the last write of the Table: after it, or before all it held.
async fn placed(
    db: &DatabaseConnection,
    config: &TableConsumerConfig,
    table: Uuid,
) -> Result<Cursor, DbErr> {
    let last = write(db, table, "ORDER BY seq DESC", 0).await?;
    Ok(Cursor {
        table,
        at: Place {
            seq: last.as_ref().map_or(0, |w| w.seq),
            done: last.is_none() || !config.from_beginning(),
            whole: true,
            ..Default::default()
        },
        page: 0,
        next: None,
        attempts: 0,
        error: None,
    })
}

async fn save(
    db: &DatabaseConnection,
    node: &FlowNodeRef,
    config: &TableConsumerConfig,
    c: &Cursor,
) -> Result<(), DbErr> {
    let next = c.next.as_ref().map(|n| json!(n).to_string());
    db.execute_raw(stmt(
        "INSERT INTO flow_table_cursors \
           (flow_id, node_id, dataset_id, start_from, at, page, next, attempts, error) \
         VALUES ($1, $2, $3, $4, $5::jsonb, $6, $7::jsonb, $8, $9) \
         ON CONFLICT (flow_id, node_id) DO UPDATE SET dataset_id = $3, start_from = $4, \
           at = $5::jsonb, page = $6, next = $7::jsonb, attempts = $8, error = $9",
        vec![
            node.flow_id.into(),
            node.node_id.clone().into(),
            c.table.into(),
            start_of(config).into(),
            json!(c.at).to_string().into(),
            c.page.into(),
            next.into(),
            c.attempts.into(),
            c.error.clone().into(),
        ],
    ))
    .await?;
    Ok(())
}

struct Write {
    id: Uuid,
    seq: i64,
    snapshot: Option<i64>,
    replaces: bool,
    rows: i64,
}

async fn write(
    db: &DatabaseConnection,
    table: Uuid,
    which: &str,
    seq: i64,
) -> Result<Option<Write>, DbErr> {
    let sql = format!(
        "SELECT id, seq, snapshot_id, kind, rows FROM dataset_transactions \
         WHERE dataset_id = $1 AND state = 'committed' AND $2::bigint IS NOT NULL {which} LIMIT 1"
    );
    db.query_one_raw(stmt(&sql, vec![table.into(), seq.into()]))
        .await?
        .map(|r| {
            Ok(Write {
                id: r.try_get("", "id")?,
                seq: r.try_get("", "seq")?,
                snapshot: r.try_get("", "snapshot_id")?,
                replaces: r.try_get::<String>("", "kind")? == "snapshot",
                rows: r.try_get("", "rows")?,
            })
        })
        .transpose()
}

/// Writes of the Table the flow has not finished. A compaction changes no row.
async fn behind(db: &DatabaseConnection, c: &Cursor) -> Result<u64, DbErr> {
    let after: i64 = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM dataset_transactions \
             WHERE dataset_id = $1 AND state = 'committed' AND kind <> 'compact' AND seq > $2",
            vec![c.table.into(), c.at.seq.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    Ok(after as u64 + u64::from(!c.at.done))
}

/// The page after the cursor, which then waits for its end. `None`: nothing new.
async fn page(
    db: &DatabaseConnection,
    store: Option<&S3Store>,
    node: &FlowNodeRef,
    c: &mut Cursor,
) -> Result<Option<TablePage>, Failed> {
    let store = store.ok_or(Failed::Coded(err_codes::DATASET_STORAGE_UNAVAILABLE))?;
    // An unfinished page is read again from the cursor.
    c.next = None;
    for _ in 0..WRITES_MAX {
        let w = if c.at.done {
            let after = "AND kind <> 'compact' AND seq > $2 ORDER BY seq";
            let Some(w) = write(db, c.table, after, c.at.seq).await? else {
                return Ok(None);
            };
            c.at = Place {
                seq: w.seq,
                reset: w.replaces,
                ..Default::default()
            };
            w
        } else {
            write(db, c.table, "AND seq = $2", c.at.seq)
                .await?
                .ok_or(Failed::Coded(err_codes::TABLE_CURSOR_PURGED))?
        };
        let user = reader(db, node, c.table).await?;
        let (topic, rows, next) = if c.at.reset {
            let told = Place {
                reset: false,
                ..c.at.clone()
            };
            (TABLE_RESET, Vec::new(), told)
        } else {
            let mut files = datasets::files_at(db, store, c.table, w.snapshot).await?;
            if !c.at.whole {
                files.retain(|f| f.transaction == w.id);
            }
            if files.is_empty() && w.rows > 0 {
                return Err(Failed::Coded(err_codes::TABLE_CURSOR_PURGED));
            }
            // An erasure wrote this file again under another key: the write is read again.
            let known = files.iter().position(|f| f.key == c.at.file);
            let (from, row) = known.map_or((0, 0), |i| (i, c.at.row));
            let mut left = files[from..].iter().enumerate();
            let Some((i, file)) = left.find(|(i, f)| f.rows > if *i == 0 { row } else { 0 }) else {
                c.at.done = true;
                continue;
            };
            let row = if i == 0 { row } else { 0 };
            let rows = rows_at(db, store, node.org_id, user, &file.key, row).await?;
            if rows.is_empty() {
                return Err(Failed::Coded(err_codes::ANALYSIS_UNAVAILABLE));
            }
            let read = Place {
                file: file.key.clone(),
                row: row + rows.len() as u64,
                ..c.at.clone()
            };
            (TABLE_ROWS, rows, read)
        };
        c.page += 1;
        c.next = Some(next);
        return Ok(Some(TablePage {
            id: c.page,
            topic: topic.into(),
            rows,
        }));
    }
    Ok(None)
}

/// The person who deployed the flow, if they may still read the Table (D1242).
async fn reader(db: &DatabaseConnection, node: &FlowNodeRef, table: Uuid) -> Result<i64, Failed> {
    let source = flow_source_ref(node.flow_id, node.version, &node.node_id);
    let denied = || Failed::Coded(err_codes::ACCESS_DENIED);
    let user = provenance::launcher(db, &source)
        .await?
        .ok_or_else(denied)?;
    let grants = iam::store::member_grants(db, node.org_id, user).await?;
    if !grants.is_some_and(|g| g.can(READ)) {
        return Err(denied());
    }
    let missing =
        governance::check_dataset_read(db, node.org_id, user, table, "rows", &source).await?;
    if !missing.is_empty() {
        return Err(Failed::Coded(err_codes::MARKING_REQUIRED));
    }
    Ok(user)
}

async fn rows_at(
    db: &DatabaseConnection,
    store: &S3Store,
    org_id: i64,
    user: i64,
    file: &str,
    row: u64,
) -> Result<Vec<Value>, Failed> {
    let until = Instant::now() + PAGE_TIME;
    let turn = tokio::time::timeout(PAGE_TIME, turns(org_id, true).acquire_owned())
        .await
        .map_err(|_| Failed::Coded(err_codes::ANALYSIS_TIMEOUT))?;
    // On its own: a node that hangs up must not free its turn while the worker still
    // has the question (SEC-125).
    let (db, store, file) = (db.clone(), store.clone(), file.to_string());
    let asked = tokio::spawn(async move {
        let _turn = turn;
        analysis::file_rows(&db, &store, org_id, user, &file, row, until).await
    });
    let found = asked
        .await
        .map_err(|_| Failed::Coded(err_codes::ANALYSIS_UNAVAILABLE))??;
    Ok(typed_rows(&found))
}

/// A person deployed the flow again: its nodes that stopped start again, at their `from`
/// when their place left with its version (D1242).
pub async fn resume(db: &DatabaseConnection, flow_id: i64) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "DELETE FROM flow_table_cursors WHERE flow_id = $1 AND error = $2",
        vec![flow_id.into(), err_codes::TABLE_CURSOR_PURGED.into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "UPDATE flow_table_cursors SET error = NULL, attempts = 0 WHERE flow_id = $1",
        vec![flow_id.into()],
    ))
    .await?;
    Ok(())
}

/// Deploy gate: the Table exists, the person deploying may read it, and the org keeps
/// under its maximum. The caller holds the deploy lock of the org.
pub async fn deploy_violations(
    db: &DatabaseConnection,
    org: &crate::auth::OrgContext,
    flow_id: i64,
    graph: &FlowGraph,
) -> Result<Vec<FlowViolation>, DbErr> {
    let mut out = Vec::new();
    let mut count = 0;
    for n in &graph.nodes {
        let FlowNodeKind::TableConsumer { config } = &n.kind else {
            continue;
        };
        count += 1;
        let mut wrong = |code: &str, message: &str, args: Value| {
            out.push(FlowViolation::with_args(
                Some(n.id.as_str()),
                code,
                message,
                args,
            ));
        };
        if let Some((code, message)) = config.check_deployable() {
            wrong(code, &message, Value::Null);
            continue;
        }
        if !org.can(READ) {
            wrong(
                err_codes::ACCESS_DENIED,
                "the person deploying may not read the tables",
                json!({ "permission": READ }),
            );
            continue;
        }
        let Some(table) = table_of(db, org.org.id, &config.dataset).await? else {
            wrong(
                err_codes::DATASET_NOT_FOUND,
                "table_consumer names a table absent from the organization",
                json!({ "dataset": config.dataset }),
            );
            continue;
        };
        let user = org.auth.user.id;
        let missing =
            governance::check_dataset_read(db, org.org.id, user, table, "rows", "deploy").await?;
        if !missing.is_empty() {
            wrong(
                err_codes::MARKING_REQUIRED,
                "the person deploying is not cleared for this table",
                json!({ "markings": missing }),
            );
        }
    }
    if count == 0 {
        return Ok(out);
    }
    let others: i64 = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM flows f JOIN flow_versions v ON v.id = f.deployed_version_id, \
               jsonb_array_elements(coalesce(v.graph->'nodes', '[]'::jsonb)) n \
             WHERE f.org_id = $1 AND f.id <> $2 AND n->>'kind' = 'table_consumer'",
            vec![org.org.id.into(), flow_id.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    if others as usize + count > TABLE_CONSUMERS_MAX {
        out.push(FlowViolation::with_args(
            None,
            err_codes::TABLE_CONSUMER_LIMIT,
            "the organization has its maximum of deployed table_consumer nodes",
            json!({ "max": TABLE_CONSUMERS_MAX }),
        ));
    }
    Ok(out)
}
