//! The `connector` step (pipelines.md D352, connectors.md D793, D795): one read of a
//! connector of the org, its result as CSV in a file of the run, for a
//! `read`. The result is untrusted data. The text of an outside server stays
//! in the logs: a failure carries codes only (R4).

use std::time::Duration;

use futures_util::TryStreamExt;
use pnex_core::connectors::mongo::{MongoQuery, Node};
use pnex_core::connectors::rest::{self, Paging, RestColumn};
use pnex_core::connectors::search::Search;
use pnex_core::connectors::{cursor_after, QUERY_MAX_BYTES};
use pnex_core::err_codes;
use pnex_core::named_query::external::{literal, Dialect};
use pnex_core::named_query::{ParamKind, QueryKind, QueryMode};
use pnex_core::pipeline::doc::{duration_ms, Connector};
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{json, Value};
use sqlx::{Connection, Executor, SqlSafeStr};
use uuid::Uuid;

use super::blob::Blob;
use super::raw::{Collector, Zone};
use super::{fail, Failure};
use crate::services::clickhouse::ChTarget;
use crate::services::connectors::{self, Target};
use crate::services::external_calls::{Ended, Leaving};
use crate::services::mongo::MongoTarget;
use crate::services::mssql;
use crate::services::named_requests;
use crate::services::outside_rows::{self, Rows};
use crate::services::search::SearchTarget;
use crate::services::trino::TrinoTarget;

const QUERY_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Bytes a sliced read takes at once: what a failed run reads again (D1090).
const SLICE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// The same where the rows of one cursor value wait in memory, and the bytes
/// of one page of an API.
const HELD_MAX_BYTES: u64 = pnex_core::ingest::DOWNLOAD_MAX_BYTES;
/// Calls read from an inbox per query.
const INBOX_BATCH: i64 = 1_000;
/// Records one run reads at most; the next run goes on from there.
const INBOX_RUN_MAX: u64 = 100_000;

/// The cursor a step kept: its last value and the incremental reads since
/// the last full one.
#[derive(Debug, Clone, Default)]
pub struct Kept {
    pub value: Option<String>,
    pub runs: u32,
}

/// What a read moves the cursor to once the run succeeds. `value` empty:
/// nothing new, the kept value stays.
#[derive(Debug, Clone, PartialEq)]
pub struct Next {
    pub value: String,
    pub full: bool,
    /// The read stopped at its cap: the rows past `value` wait (D1090).
    pub capped: bool,
}

fn refused(code: &'static str) -> Failure {
    fail(code, Value::Null)
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> sea_orm::Statement {
    sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// The cursor a step of a pipeline kept.
pub async fn kept(db: &DatabaseConnection, org: i64, pipeline: &str, step: &str) -> Kept {
    let row = db
        .query_one_raw(stmt(
            "SELECT value, runs FROM pipeline_cursors WHERE org_id = $1 AND pipeline = $2 AND step = $3",
            vec![org.into(), pipeline.into(), step.into()],
        ))
        .await
        .ok()
        .flatten();
    match row {
        Some(r) => Kept {
            value: r.try_get("", "value").ok(),
            runs: r.try_get::<i32>("", "runs").unwrap_or(0).max(0) as u32,
        },
        None => Kept::default(),
    }
}

/// Keeps what a successful run read up to.
pub async fn keep(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    cursors: &[(String, Next)],
) -> Result<(), sea_orm::DbErr> {
    for (step, next) in cursors {
        if next.value.is_empty() {
            // Nothing new: one more incremental read, the value stays.
            db.execute_raw(stmt(
                "UPDATE pipeline_cursors SET runs = runs + 1, capped = false, updated_at = now() \
                 WHERE org_id = $1 AND pipeline = $2 AND step = $3",
                vec![org.into(), pipeline.into(), step.as_str().into()],
            ))
            .await?;
            continue;
        }
        db.execute_raw(stmt(
            "INSERT INTO pipeline_cursors (org_id, pipeline, step, value, runs, advanced_at, capped) \
             VALUES ($1, $2, $3, $4, CASE WHEN $5 THEN 0 ELSE 1 END, now(), $6) \
             ON CONFLICT (org_id, pipeline, step) DO UPDATE SET value = EXCLUDED.value, \
               runs = CASE WHEN $5 THEN 0 ELSE pipeline_cursors.runs + 1 END, updated_at = now(), \
               advanced_at = now(), capped = EXCLUDED.capped",
            vec![
                org.into(),
                pipeline.into(),
                step.as_str().into(),
                next.value.as_str().into(),
                next.full.into(),
                next.capped.into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

/// The value this run reads past: the start on a full read, the kept one otherwise.
struct Read {
    /// Past the cap, stop between two cursor values instead of failing (D1090).
    slices: bool,
    full: bool,
    from: String,
}

/// What a cited request sends beside its URL.
#[derive(Default)]
struct Sent {
    headers: std::collections::BTreeMap<String, String>,
    /// GraphQL, or a `POST` declared a read (D1286): the body, the same for each page but
    /// its page fields.
    body: Option<Value>,
    graphql: bool,
    /// MongoDB: the stages, with the values of the step.
    stages: Option<Vec<Node>>,
    /// Elasticsearch, OpenSearch: the search, with the values of the step.
    search: Option<Search>,
    /// Collection of the cited request, for the journal (D1290).
    collection: String,
}

/// The step with its saved request written in it (D1170): the same read as a request
/// written in the pipeline, so the same caps, cursor and slices.
async fn cited(
    db: &DatabaseConnection,
    org: i64,
    c: &Connector,
    target: &Target,
) -> Result<(Connector, Sent), Failure> {
    let Some(r) = &c.request else {
        return Ok((c.clone(), Sent::default()));
    };
    let q = named_requests::at_version(db, org, &r.id, r.version)
        .await
        .map_err(|e| {
            if let named_requests::RequestError::Db(e) = e {
                tracing::error!(error = %e, "pipeline: named request not read");
                return refused(err_codes::CONNECTOR_UNREACHABLE);
            }
            fail(
                err_codes::NAMED_REQUEST_NOT_FOUND,
                json!({ "request": r.id }),
            )
        })?;
    // A pipeline only reads (D791), and only the connector its step names.
    if q.mode != QueryMode::Read || q.connector != c.name {
        return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
    }
    let wrong = |(param, reason): (String, String)| {
        fail(
            err_codes::CONNECTOR_QUERY_INVALID,
            json!({ "param": param, "reason": reason }),
        )
    };
    let (mut c, mut sent) = (
        c.clone(),
        Sent {
            collection: q.collection.clone(),
            ..Sent::default()
        },
    );
    let cursor = c.cursor.is_some();
    match (target, q.kind) {
        (Target::Pg(_), QueryKind::Sql) => {
            c.query = q
                .written(&r.params, Dialect::Postgres, cursor)
                .map_err(wrong)?
        }
        (Target::My(_), QueryKind::Sql) => {
            c.query = q
                .written(&r.params, Dialect::Mysql, cursor)
                .map_err(wrong)?
        }
        (Target::Ms(_), QueryKind::Sql) => {
            c.query = q
                .written(&r.params, Dialect::SqlServer, cursor)
                .map_err(wrong)?
        }
        (Target::Ch(_), QueryKind::Sql) => {
            c.query = q
                .written(&r.params, Dialect::Clickhouse, cursor)
                .map_err(wrong)?
        }
        (Target::Trino(_), QueryKind::Sql) => {
            c.query = q
                .written(&r.params, Dialect::Trino, cursor)
                .map_err(wrong)?
        }
        (Target::Mongo(_), QueryKind::Mongodb) => {
            sent.stages = Some(q.stages(&r.params, cursor).map_err(wrong)?);
            c.mongodb = q.mongodb;
            let m = c.mongodb.as_ref();
            // Its values are in the stages: what is left to check is its columns.
            let fit = m.is_some_and(|m| {
                !m.columns.is_empty()
                    && c.cursor.as_ref().is_none_or(|cur| {
                        cur.check(true, &m.pipeline).is_none() && m.columns.contains(&cur.column)
                    })
            });
            if !fit {
                return Err(wrong(("columns".into(), "required".into())));
            }
            return Ok((c, sent));
        }
        (Target::Search(_), QueryKind::Elasticsearch) => {
            sent.search = Some(q.search(&r.params, cursor).map_err(wrong)?);
            c.elasticsearch = q.elasticsearch;
            // Its values are in the search: what is left to check is its columns.
            let fit = c.elasticsearch.as_ref().is_some_and(|s| {
                !s.columns.is_empty() && c.cursor.as_ref().is_none_or(|cur| s.fits(cur))
            });
            if !fit {
                return Err(wrong(("columns".into(), "required".into())));
            }
            return Ok((c, sent));
        }
        (Target::Rest(t), QueryKind::Http | QueryKind::Graphql) => {
            let call = q.call(&r.params, t.paging()).map_err(wrong)?;
            c.rest = Some(call.read);
            sent.headers = call.headers;
            sent.body = call.body;
            sent.graphql = q.kind == QueryKind::Graphql;
        }
        _ => return Err(refused(err_codes::CONNECTOR_QUERY_INVALID)),
    }
    let unfit = |cur: &pnex_core::connectors::CursorSpec| {
        // A GraphQL request takes its cursor as a variable the step cannot set.
        sent.body.is_some() || cur.check(c.rest.is_none(), &c.query).is_some()
    };
    if c.cursor.as_ref().is_some_and(unfit) {
        return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
    }
    Ok((c, sent))
}

/// What a connector gave: its files, each with its repository for a git one, and where
/// its cursor goes.
type Given = (Vec<(Option<String>, Blob)>, Option<Next>);

fn alone((file, next): (Blob, Option<Next>)) -> Given {
    (vec![(None, file)], next)
}

/// Reads the connector `c` names. `seed` names the document: a git read answers again,
/// even if nothing moved, once it changed; `by`: only the repositories that moved. `None` in the second place: no cursor.
pub async fn read(
    zone: &Zone,
    c: &Connector,
    kept: Kept,
    slices: bool,
    by: bool,
    seed: &str,
) -> Result<Given, Failure> {
    let (db, org, pipeline) = (&zone.db, zone.org, zone.pipeline.as_str());
    let Some(ring) = crate::services::markets::keyring() else {
        return Err(refused(err_codes::CONNECTOR_UNREACHABLE));
    };
    let read = c.cursor.as_ref().map(|cur| {
        let full = cur.full(kept.value.as_deref(), kept.runs);
        Read {
            slices,
            full,
            from: if full {
                cur.start.clone()
            } else {
                kept.value.clone().unwrap_or_default()
            },
        }
    });
    let target = connectors::target(db, ring, org, Some(&c.name), None)
        .await
        .map_err(refused)?;
    // An inbox is read at home: nothing leaves.
    if let Target::Webhook { id, .. } = target {
        return inbox(db, org, c, id, kept, zone).await.map(alone);
    }
    let (c, sent) = cited(db, org, c, &target).await?;
    let c = &c;
    let source = format!("pipeline:{pipeline}");
    let line = Leaving {
        org_id: org,
        source: &source,
        system: &c.name,
        request: &c.as_,
        request_id: c.request.as_ref().map_or("", |r| r.id.as_str()),
        collection: &sent.collection,
        version: c.request.as_ref().and_then(|r| r.version),
        writes: false,
        method: match target {
            Target::Rest(_) if sent.body.is_some() => "POST",
            Target::Rest(_) => "GET",
            Target::Git(_) => "git",
            Target::Mongo(_) => "mongodb",
            Target::Search(_) => "elasticsearch",
            _ => "sql",
        },
    };
    let line = line.open(db).await.map_err(|e| {
        tracing::error!(error = %e, "outside call refused: no line in the journal");
        refused(err_codes::CONNECTOR_UNREACHABLE)
    })?;
    // By connector, not by host: a forge counts the calls of an account, and one org
    // must not slow another.
    let every = c.every.as_deref().and_then(duration_ms);
    let pace = every.map(|ms| (format!("connector:{org}:{}", c.name), ms));
    let out = match target {
        Target::Pg(t) => pg(c, *t, read, zone).await.map(alone),
        Target::My(t) => mysql(c, *t, read, zone).await.map(alone),
        Target::Ms(t) => sqlserver(c, *t, read, zone).await.map(alone),
        Target::Ch(t) => clickhouse(c, *t, read, zone).await.map(alone),
        Target::Trino(t) => trino(c, *t, read, zone).await.map(alone),
        Target::Mongo(t) => mongodb(c, *t, sent.stages, read, zone).await.map(alone),
        Target::Search(t) => search(c, *t, sent.search, read, zone).await.map(alone),
        Target::Rest(mut t) => {
            t.with_headers(&sent.headers);
            t.pace(pace);
            rest(c, &mut t, read, sent.body, sent.graphql, zone)
                .await
                .map(alone)
        }
        Target::Git(mut t) => match &c.git {
            Some(q) => {
                t.pace(pace);
                super::git::read(q, &mut t, seed, &kept, by, cap(zone), zone)
                    .await
                    .map(|(files, next)| {
                        let files = files.into_iter().map(|(r, f)| (Some(r), f)).collect();
                        (files, Some(next))
                    })
            }
            None => Err(refused(err_codes::CONNECTOR_QUERY_INVALID)),
        },
        // Neither is read by a step: a bucket is read in place later (catalog.md DC1).
        Target::Webhook { .. } | Target::S3(_) | Target::Syslog(_) => {
            Err(refused(err_codes::CONNECTOR_NOT_FOUND))
        }
    };
    let end = Ended {
        error: out.as_ref().err().map(|e| e.code),
        ..Default::default()
    };
    line.close(db, end).await;
    out
}

fn invalid_sql(e: &sqlx::Error) -> Failure {
    // The server's text can quote the data: the code stays, the text in the logs.
    let state = e
        .as_database_error()
        .and_then(|d| d.code())
        .map(|c| c.to_string());
    tracing::info!(error = %e, "connector query refused");
    fail(
        err_codes::CONNECTOR_QUERY_INVALID,
        json!({ "sqlstate": state }),
    )
}

fn checked_query(c: &Connector) -> Result<String, Failure> {
    if c.query.trim().is_empty() || c.query.len() > QUERY_MAX_BYTES {
        return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
    }
    Ok(c.query.clone())
}

fn too_large(cap: u64) -> Failure {
    fail("too_large", json!({ "max": cap }))
}

/// Bytes a database read gives at most; lowered by tests only.
#[doc(hidden)]
pub static READ_CAP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// Bytes this read may give: what is left of the run's budget.
fn cap(zone: &Zone) -> u64 {
    READ_CAP
        .load(std::sync::atomic::Ordering::Relaxed)
        .min(zone.budget.left())
}

/// One read-only statement on a PostgreSQL connector, copied out as CSV.
async fn pg(
    c: &Connector,
    target: connectors::PgTarget,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let mut query = checked_query(c)?;
    let mut conn = target.connect(QUERY_TIMEOUT).await.map_err(refused)?;
    if let Some(read) = &read {
        // One snapshot for the rows and their highest cursor: a row committed between
        // the two reads can be neither missed nor counted twice.
        let begun = (&mut conn)
            .execute("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await;
        // The source quotes the value: it comes from its own data, never trusted.
        let literal = sqlx::query_scalar::<_, String>("SELECT quote_literal($1::text)")
            .bind(&read.from)
            .fetch_one(&mut conn)
            .await;
        match (begun, literal) {
            (Ok(_), Ok(lit)) => {
                query = query.replace(pnex_core::connectors::CURSOR_PLACEHOLDER, &lit)
            }
            _ => return Err(refused(err_codes::CONNECTOR_UNREACHABLE)),
        }
    }
    // The extended protocol parses one statement alone. Parsed, it cannot close the
    // parenthesis below or chain another statement; the driver would run those. The
    // SQL is the admin's on purpose, on their own database.
    (&mut conn)
        .prepare(sqlx::AssertSqlSafe(query.clone()).into_sql_str())
        .await
        .map_err(|e| invalid_sql(&e))?;
    // CockroachDB lets a COPY write in a read-only session (SEC-166), not a SELECT.
    (&mut conn)
        .execute(sqlx::AssertSqlSafe(format!(
            "SELECT 1 FROM ({query}\n) q LIMIT 0"
        )))
        .await
        .map_err(|e| invalid_sql(&e))?;
    let Some((cur, read)) = c.cursor.as_ref().zip(read) else {
        let out = pg_copy(&mut conn, &query, cap(zone), zone).await?;
        let _ = conn.close().await;
        return Ok((out, None));
    };
    let ident = sqlx::query_scalar::<_, String>("SELECT quote_ident($1::text)")
        .bind(&cur.column)
        .fetch_one(&mut conn)
        .await
        .map_err(|_| refused(err_codes::CONNECTOR_UNREACHABLE))?;
    let cursor_failed = |e: sqlx::Error| {
        tracing::info!(error = %e, "connector cursor not read");
        fail(
            err_codes::CONNECTOR_QUERY_INVALID,
            json!({ "cursor": cur.column }),
        )
    };
    // Where a slice ends, measured first: a COPY stopped midway leaves the
    // connection unusable. The rows' text measures their CSV within a few quotes.
    let cut = if read.slices {
        let budget = cap(zone).min(SLICE_BYTES) / 10 * 8;
        let sql = format!(
            "WITH s AS (SELECT q.{ident}::text AS v, sum(octet_length(q::text)) \
             OVER (ORDER BY q.{ident}) AS b FROM ({query}\n) q) \
             SELECT (SELECT v FROM s WHERE b <= {budget} ORDER BY b DESC LIMIT 1) AS cut, \
             EXISTS (SELECT 1 FROM s WHERE b > {budget}) AS over"
        );
        let (cut, over) = sqlx::query_as::<_, (Option<String>, bool)>(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut conn)
            .await
            .map_err(cursor_failed)?;
        match (over, cut) {
            (false, _) => None,
            // One value alone holds more than the cap: no slice keeps every row.
            (true, None) => return Err(too_large(cap(zone))),
            (true, Some(cut)) => Some(cut),
        }
    } else {
        None
    };
    let next = match cut {
        None => {
            let out = pg_copy(&mut conn, &query, cap(zone), zone).await?;
            let sql = format!("SELECT max(q.{ident})::text FROM ({query}\n) q");
            let top = sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(sql))
                .fetch_one(&mut conn)
                .await
                .map_err(cursor_failed)?;
            (
                out,
                Next {
                    value: top.unwrap_or_default(),
                    full: read.full,
                    capped: false,
                },
            )
        }
        Some(cut) => {
            let lit = sqlx::query_scalar::<_, String>("SELECT quote_literal($1::text)")
                .bind(&cut)
                .fetch_one(&mut conn)
                .await
                .map_err(|_| refused(err_codes::CONNECTOR_UNREACHABLE))?;
            let slice =
                format!("SELECT * FROM ({query}\n) q WHERE q.{ident} <= {lit} ORDER BY q.{ident}");
            let out = pg_copy(&mut conn, &slice, cap(zone), zone).await?;
            (
                out,
                Next {
                    value: cut,
                    full: read.full,
                    capped: true,
                },
            )
        }
    };
    let (out, next) = next;
    let _ = (&mut conn).execute("COMMIT").await;
    let _ = conn.close().await;
    Ok((out, Some(next)))
}

/// Copies the rows of `query` out as CSV, `cap` bytes at most.
async fn pg_copy(
    conn: &mut sqlx::PgConnection,
    query: &str,
    cap: u64,
    zone: &Zone,
) -> Result<Blob, Failure> {
    let copy = format!("COPY ({query}\n) TO STDOUT (FORMAT csv, HEADER true)");
    let mut out = collector(zone, cap);
    let mut stream = conn.copy_out_raw(&copy).await.map_err(|e| {
        tracing::info!(error = %e, "connector query failed");
        refused(err_codes::CONNECTOR_QUERY_INVALID)
    })?;
    loop {
        match stream.try_next().await {
            Ok(Some(chunk)) => out.push(&chunk).await?,
            Ok(None) => return out.finish().await,
            Err(e) => {
                tracing::info!(error = %e, "connector query stopped");
                return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
            }
        }
    }
}

/// The answer of a connector, kept like a fetched body (D1297). A query
/// cannot go on after a cut: it has no validator.
fn collector(zone: &Zone, cap: u64) -> Collector {
    Collector::new(Some(zone), "connector", cap)
}

/// One read-only statement on a MySQL connector, its rows as CSV (D792). No COPY:
/// rows come by the text protocol, each value as the server writes it.
async fn mysql(
    c: &Connector,
    target: connectors::MyTarget,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    use sqlx::{Column, Row, Statement};
    let mut query = checked_query(c)?;
    let mut conn = target.connect(QUERY_TIMEOUT).await.map_err(refused)?;
    if let Some(read) = &read {
        // One snapshot for the rows and their highest cursor, as for PostgreSQL.
        let begun = (&mut conn)
            .execute("START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY")
            .await;
        // The source quotes the value: it comes from its own data, never trusted.
        let literal = sqlx::query_scalar::<_, String>("SELECT QUOTE(?)")
            .bind(&read.from)
            .fetch_one(&mut conn)
            .await;
        match (begun, literal) {
            (Ok(_), Ok(lit)) => {
                query = query.replace(pnex_core::connectors::CURSOR_PLACEHOLDER, &lit)
            }
            _ => return Err(refused(err_codes::CONNECTOR_UNREACHABLE)),
        }
    }
    // A prepared statement is one statement; it must return rows, which refuses a
    // `SET` that would change the session.
    let names: Vec<String> = match (&mut conn)
        .prepare(sqlx::AssertSqlSafe(query.clone()).into_sql_str())
        .await
    {
        Ok(p) if !p.columns().is_empty() => {
            p.columns().iter().map(|c| c.name().to_string()).collect()
        }
        Ok(_) => return Err(refused(err_codes::CONNECTOR_QUERY_INVALID)),
        Err(e) => return Err(invalid_sql(&e)),
    };
    let ident = c
        .cursor
        .as_ref()
        .map(|cur| format!("`{}`", cur.column.replace('`', "``")));
    let at = c
        .cursor
        .as_ref()
        .and_then(|cur| names.iter().position(|n| *n == cur.column));
    // In cursor order: a slice ends between two values (D1090).
    let rows_query = match (&ident, &read) {
        (Some(ident), Some(_)) => format!("SELECT * FROM ({query}\n) q ORDER BY q.{ident}"),
        _ => query.clone(),
    };
    let at = read
        .as_ref()
        .is_some_and(|r| r.slices)
        .then_some(at)
        .flatten();
    // The query orders by the cursor: no order check.
    let mut slicer = Slicer::new(
        collector(zone, cap(zone)),
        rest::csv_line(&names),
        cap(zone).min(HELD_MAX_BYTES),
        at.is_some(),
        None,
    );
    {
        let mut stream = sqlx::raw_sql(sqlx::AssertSqlSafe(rows_query)).fetch(&mut conn);
        loop {
            let row = match stream.try_next().await {
                Ok(row) => row,
                Err(e) => {
                    tracing::info!(error = %e, "connector query stopped");
                    return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
                }
            };
            let Some(row) = row else { break };
            let cells: Vec<String> = (0..row.len())
                .map(|i| {
                    row.try_get_unchecked::<Option<Vec<u8>>, _>(i)
                        .ok()
                        .flatten()
                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                        .unwrap_or_default()
                })
                .collect();
            let value = at.and_then(|i| cells.get(i)).cloned();
            if !slicer.push(&cells, value).await? {
                break;
            }
        }
    }
    let (out, cut) = slicer.finish().await?;
    let next = match (&c.cursor, ident, read) {
        (Some(cur), Some(ident), Some(read)) => {
            let capped = cut.is_some();
            let value = match cut {
                Some(v) => v,
                None => {
                    let sql = format!("SELECT CAST(MAX(q.{ident}) AS CHAR) FROM ({query}\n) q");
                    sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(sql))
                        .fetch_one(&mut conn)
                        .await
                        .map_err(|e| {
                            tracing::info!(error = %e, "connector cursor not read");
                            fail(
                                err_codes::CONNECTOR_QUERY_INVALID,
                                json!({ "cursor": cur.column }),
                            )
                        })?
                        .unwrap_or_default()
                }
            };
            let _ = (&mut conn).execute("COMMIT").await;
            Some(Next {
                capped,
                value,
                full: read.full,
            })
        }
        _ => None,
    };
    let _ = conn.close().await;
    Ok((out, next))
}

fn wrong(args: Value) -> Failure {
    fail(err_codes::CONNECTOR_QUERY_INVALID, args)
}

/// One `SELECT` on a SQL Server connector, its rows as CSV (D1631).
async fn sqlserver(
    c: &Connector,
    target: mssql::MsTarget,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let mut query = checked_query(c)?;
    if let (Some(cur), Some(read)) = (&c.cursor, &read) {
        query = from_cursor(&query, read, Dialect::SqlServer);
        // Checked alone too: a text may be balanced only once it is wrapped.
        if !pnex_core::named_query::tsql::reads_only(&query) {
            return Err(wrong(json!({ "reason": "only_select" })));
        }
        let ident = cur.column.replace(']', "]]");
        query = format!("SELECT * FROM ({query}\n) q ORDER BY q.[{ident}]");
    }
    let mut conn = target.connect().await.map_err(refused)?;
    let work = async {
        let rows = mssql::read(&mut conn, &query, &[]).await.map_err(wrong)?;
        rows_file(c, rows, read, zone).await
    };
    tokio::time::timeout(QUERY_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| Err(wrong(json!({ "reason": "timeout" }))))
}

/// One `SELECT` on a ClickHouse connector, its rows as CSV (D1632).
async fn clickhouse(
    c: &Connector,
    target: ChTarget,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let mut query = checked_query(c)?;
    let mut order = String::new();
    if let (Some(cur), Some(read)) = (&c.cursor, &read) {
        query = from_cursor(&query, read, Dialect::Clickhouse);
        let ident = cur.column.replace('\\', "\\\\").replace('`', "\\`");
        // Nulls first: the last row holds the highest value.
        order = format!(" ORDER BY q.`{ident}` ASC NULLS FIRST");
    }
    let rows = target
        .read(
            pnex_core::named_query::external::clickhouse_read(&query, &order),
            &[],
            QUERY_TIMEOUT,
        )
        .await
        .map_err(wrong)?;
    rows_file(c, rows, read, zone).await
}

/// One query on a Trino connector, its rows as CSV (D1634).
async fn trino(
    c: &Connector,
    target: TrinoTarget,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let query = checked_query(c)?;
    let cursor = match (&c.cursor, &read) {
        (Some(cur), Some(read)) => Some((cur.column.as_str(), read.from.as_str())),
        _ => None,
    };
    let rows = target
        .read(&query, cursor, QUERY_TIMEOUT)
        .await
        .map_err(wrong)?;
    rows_file(c, rows, read, zone).await
}

/// One aggregation on a MongoDB connector, its columns as CSV (D1633).
async fn mongodb(
    c: &Connector,
    target: MongoTarget,
    stages: Option<Vec<Node>>,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let Some(q) = &c.mongodb else {
        return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
    };
    let mut stages = match stages {
        Some(stages) => stages,
        None if q.step_check(c.cursor.as_ref()).is_some() => {
            return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
        }
        None => q.stages(&[]).map_err(|_| wrong(Value::Null))?,
    };
    if let (Some(cur), Some(read)) = (&c.cursor, &read) {
        stages = pnex_core::connectors::mongo::from_cursor(&stages, &read.from)
            .map_err(|_| refused(err_codes::CONNECTOR_QUERY_INVALID))?;
        stages.push(MongoQuery::by(&cur.column));
    }
    let conn = target.connect().await.map_err(refused)?;
    let work = async {
        let rows = conn.read(q, &stages, QUERY_TIMEOUT).await.map_err(wrong)?;
        rows_file(c, rows, read, zone).await
    };
    tokio::time::timeout(QUERY_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| Err(wrong(json!({ "reason": "timeout" }))))
}

/// One search on an Elasticsearch or OpenSearch connector, its columns as CSV (D1635).
async fn search(
    c: &Connector,
    target: SearchTarget,
    search: Option<Search>,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let Some(q) = &c.elasticsearch else {
        return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
    };
    let mut search = match search {
        Some(search) => search,
        None if q.step_check(c.cursor.as_ref()).is_some() => {
            return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
        }
        None => q.filled(&[]).map_err(|_| wrong(Value::Null))?,
    };
    let mut cursor = None;
    if let (Some(cur), Some(read)) = (&c.cursor, &read) {
        search = search
            .from_cursor(&cur.column, &read.from)
            .map_err(|_| refused(err_codes::CONNECTOR_QUERY_INVALID))?;
        cursor = Some(cur.column.as_str());
    }
    let rows = target
        .read(q, search, cursor, QUERY_TIMEOUT)
        .await
        .map_err(wrong)?;
    rows_file(c, rows, read, zone).await
}

/// The query with the value its cursor starts from.
fn from_cursor(query: &str, read: &Read, dialect: Dialect) -> String {
    let from = literal(ParamKind::Text, &read.from, dialect);
    query
        .trim_end()
        .trim_end_matches(';')
        .replace(pnex_core::connectors::CURSOR_PLACEHOLDER, &from)
}

/// Rows as CSV. With a cursor they come in its order, so the last one holds the
/// highest value: a second query would count rows that came in between.
async fn rows_file(
    c: &Connector,
    Rows { names, mut rows }: Rows<'_>,
    read: Option<Read>,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let at = match (&c.cursor, &read) {
        (Some(cur), Some(_)) => names.iter().position(|n| *n == cur.column),
        _ => None,
    };
    let sliced = read.as_ref().is_some_and(|r| r.slices) && at.is_some();
    let mut slicer = Slicer::new(
        collector(zone, cap(zone)),
        rest::csv_line(&names),
        cap(zone).min(HELD_MAX_BYTES),
        sliced,
        None,
    );
    let mut last = String::new();
    while let Some(row) = rows.try_next().await.map_err(wrong)? {
        let cells: Vec<String> = row.iter().map(outside_rows::cell).collect();
        if let Some(v) = at.and_then(|i| cells.get(i)) {
            last.clone_from(v);
        }
        if !slicer.push(&cells, sliced.then(|| last.clone())).await? {
            break;
        }
    }
    let (out, cut) = slicer.finish().await?;
    let next = read.map(|read| Next {
        capped: cut.is_some(),
        value: cut.unwrap_or(last),
        full: read.full,
    });
    Ok((out, next))
}

/// Rows written as CSV up to a cap. With a cursor column, a read past the
/// cap keeps the rows before the value it reached and stops (D1090).
struct Slicer {
    out: Collector,
    /// Rows of earlier cursor values, not yet in `out`.
    done: String,
    /// Rows of the current cursor value.
    group: String,
    value: Option<String>,
    /// The last value whose rows are all kept.
    kept: Option<String>,
    cap: u64,
    /// Slices: the rows come with their cursor value.
    cursor: bool,
    /// A source whose order is not known: a value lower than the one before
    /// fails the read, named by this cursor column (D1090).
    ordered: Option<String>,
    capped: bool,
}

impl Slicer {
    fn new(
        out: Collector,
        header: String,
        cap: u64,
        cursor: bool,
        ordered: Option<String>,
    ) -> Self {
        Slicer {
            out,
            done: header,
            group: String::new(),
            value: None,
            kept: None,
            cap,
            cursor,
            ordered,
            capped: false,
        }
    }

    fn size(&self) -> u64 {
        self.out.len() + (self.done.len() + self.group.len()) as u64
    }

    /// Adds a row with its cursor value; `false`: the cap is reached, the
    /// read stops there.
    async fn push(&mut self, cells: &[String], value: Option<String>) -> Result<bool, Failure> {
        let line = rest::csv_line(cells);
        match value.filter(|_| self.cursor) {
            None => self.done.push_str(&line),
            Some(v) => {
                // A row without a value stays with the rows around it.
                let v = if v.is_empty() {
                    self.value.clone().unwrap_or_default()
                } else {
                    v
                };
                if let (Some(column), Some(before)) = (&self.ordered, &self.value) {
                    if !v.is_empty() && cursor_after(before, &v) {
                        return Err(fail(
                            err_codes::CONNECTOR_CURSOR_UNORDERED,
                            json!({ "cursor": column }),
                        ));
                    }
                }
                if self.value.as_ref() != Some(&v) {
                    // A new value: the rows of the one before are whole.
                    self.done.push_str(&std::mem::take(&mut self.group));
                    self.kept = self.value.replace(v);
                }
                if self.size() + line.len() as u64 > self.cap {
                    // One value alone holds more than the cap: no slice keeps every row.
                    if !self.cut() {
                        return Err(too_large(self.cap));
                    }
                    return Ok(false);
                }
                self.group.push_str(&line);
            }
        }
        if self.done.len() >= 1 << 20 {
            self.out.push(self.done.as_bytes()).await?;
            self.done.clear();
        }
        Ok(true)
    }

    /// Stops after the last value whose rows are all read; `false` when no
    /// value is whole yet.
    fn cut(&mut self) -> bool {
        if !self.cursor || self.kept.is_none() {
            return false;
        }
        self.group.clear();
        self.capped = true;
        true
    }

    /// The CSV, and the value it stopped after when capped.
    async fn finish(mut self) -> Result<(Blob, Option<String>), Failure> {
        self.done.push_str(&self.group);
        self.out.push(self.done.as_bytes()).await?;
        Ok((
            self.out.finish().await?,
            self.capped.then_some(self.kept).flatten(),
        ))
    }
}

/// Reads a REST API page after page into one CSV (D793).
async fn rest(
    c: &Connector,
    t: &mut connectors::RestTarget,
    read: Option<Read>,
    mut body: Option<Value>,
    graphql: bool,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let Some(q) = c.rest.as_ref().filter(|q| q.check().is_none()) else {
        return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
    };
    let since = match (&c.cursor, &read) {
        (Some(cur), Some(r)) if !r.from.is_empty() => Some((cur.param.clone(), r.from.clone())),
        _ => None,
    };
    // Pages in cursor order are cut in slices like a database read (D1090).
    // Their order is not known: the slicer checks it.
    let slicing = read.as_ref().is_some_and(|r| r.slices) && c.cursor.is_some();
    let mut slicer = None::<Slicer>;
    let mut top = String::new();
    let first = t.url(&q.path);
    let mut columns = None::<Vec<RestColumn>>;
    let (mut cursor, mut link) = (None::<String>, None::<reqwest::Url>);
    let mut done = false;
    for n in 0..q.max_pages() {
        let (url, params) = match link.take() {
            Some(next) => (next, Vec::new()),
            None => {
                let mut p = q.page_params(n, cursor.as_deref());
                if let Some((k, v)) = &since {
                    p.retain(|(x, _)| x != k);
                    p.push((k.clone(), v.clone()));
                }
                (first.clone(), p)
            }
        };
        let res = match &mut body {
            Some(body) if graphql => {
                if let Some(after) = &cursor {
                    body["variables"][&q.cursor_param] = json!(after);
                }
                t.call(reqwest::Method::POST, url.clone(), &[], Some(body))
                    .await
            }
            // A `POST` declared a read (D1286): the page goes into fields of its body.
            Some(body) => {
                let (mut params, mut body) = (params, body.clone());
                q.page_into_body(&mut params, &mut body);
                t.call(reqwest::Method::POST, url.clone(), &params, Some(&body))
                    .await
            }
            None => t.get(url.clone(), &params).await,
        };
        let mut res = match res {
            // Past the last page, a server may answer 404, as Django REST framework does (D1567).
            Err(err_codes::CONNECTOR_REST_NOT_FOUND)
                if n > 0 && matches!(q.paging, Paging::Page | Paging::Offset) =>
            {
                done = true;
                break;
            }
            res => res.map_err(refused)?,
        };
        // The budget bounds what is kept: here one page only.
        let mut received = 0u64;
        let next = res
            .headers()
            .get(reqwest::header::LINK)
            .and_then(|v| v.to_str().ok())
            .and_then(rest::next_link);
        let mut raw = Vec::new();
        loop {
            match res.chunk().await {
                Ok(Some(chunk)) => {
                    received += chunk.len() as u64;
                    if received > HELD_MAX_BYTES {
                        return Err(too_large(HELD_MAX_BYTES));
                    }
                    raw.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => {
                    tracing::info!(error = %e, "connector page stopped");
                    return Err(refused(err_codes::CONNECTOR_UNREACHABLE));
                }
            }
        }
        let page: Value = serde_json::from_slice(&raw)
            .map_err(|_| refused(err_codes::CONNECTOR_REST_NOT_JSON))?;
        drop(raw);
        // A GraphQL server says `200` and puts the failure in `errors`.
        if body.is_some() && page["errors"].as_array().is_some_and(|e| !e.is_empty()) {
            tracing::info!(errors = %page["errors"], "connector graphql query refused");
            return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
        }
        let records = q
            .records(&page)
            .ok_or_else(|| refused(err_codes::CONNECTOR_REST_NO_RECORDS))?;
        let cols = columns.get_or_insert_with(|| q.columns_for(records.first()));
        let out = slicer.get_or_insert_with(|| {
            Slicer::new(
                collector(zone, cap(zone)),
                rest::csv_line(cols.iter().map(|c| c.name.as_str())),
                cap(zone).min(HELD_MAX_BYTES),
                slicing,
                c.cursor.as_ref().map(|cur| cur.column.clone()),
            )
        });
        let mut capped = false;
        for r in records {
            let cells: Vec<String> = cols.iter().map(|c| rest::cell(r, &c.pointer)).collect();
            let value = c.cursor.as_ref().map(|cur| rest::cell(r, &cur.column));
            if let Some(v) = value.as_ref().filter(|v| !v.is_empty()) {
                if top.is_empty() || cursor_after(v, &top) {
                    top = v.clone();
                }
            }
            if !out.push(&cells, value).await? {
                capped = true;
                break;
            }
        }
        if capped {
            done = true;
            break;
        }
        let short = q.page_size.is_some_and(|s| records.len() < s as usize);
        let more = match q.paging {
            Paging::None => false,
            Paging::Page | Paging::Offset => !records.is_empty() && !short,
            Paging::Cursor => match q.next_cursor(&page) {
                // The same cursor twice would loop until the page limit.
                Some(c) if cursor.as_deref() != Some(c.as_str()) => {
                    cursor = Some(c);
                    true
                }
                _ => false,
            },
            Paging::Link => match next {
                Some(href) => {
                    let next = url
                        .join(&href)
                        .map_err(|_| refused(err_codes::CONNECTOR_REST_HOST_CHANGED))?;
                    if !t.same_origin(&next) {
                        return Err(refused(err_codes::CONNECTOR_REST_HOST_CHANGED));
                    }
                    link = Some(next);
                    true
                }
                None => false,
            },
        };
        if !more {
            done = true;
            break;
        }
    }
    // With slices, the page limit cuts like the byte cap.
    if !done && !slicer.as_mut().is_some_and(Slicer::cut) {
        return Err(fail(
            err_codes::CONNECTOR_REST_PAGE_LIMIT,
            json!({ "max": q.max_pages() }),
        ));
    }
    let (out, cut) = match slicer {
        Some(s) => s.finish().await?,
        None => (Blob::Mem(Default::default()), None),
    };
    let next = read.map(|r| Next {
        capped: cut.is_some(),
        value: cut.unwrap_or(top),
        full: r.full,
    });
    Ok((out, next))
}

/// Reads the calls a webhook kept past the last one read (D795). The cursor
/// is the inbox id, implicit: the first run reads all, then each run only the
/// new calls. Shape from `rest.records` and `rest.columns`: without them a
/// call is one record, or a list of records.
async fn inbox(
    db: &DatabaseConnection,
    org: i64,
    c: &Connector,
    connector: Uuid,
    kept: Kept,
    zone: &Zone,
) -> Result<(Blob, Option<Next>), Failure> {
    let unavailable = |_| refused(err_codes::CONNECTOR_UNREACHABLE);
    let shape = c.rest.clone().unwrap_or_default();
    if shape.check().is_some() {
        return Err(refused(err_codes::CONNECTOR_QUERY_INVALID));
    }
    let from: i64 = kept
        .value
        .as_deref()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    // Calls past the retention go, read or not (connectors.md D795).
    let _ = db
        .execute_raw(stmt(
            "DELETE FROM connector_inbox WHERE connector_id = $1 \
               AND received_at < now() - make_interval(days => $2::int)",
            vec![
                connector.into(),
                (crate::services::hooks::INBOX_DAYS as i32).into(),
            ],
        ))
        .await;
    let mut out = collector(zone, cap(zone));
    let (mut count, mut last) = (0u64, from);
    let mut columns = None::<Vec<RestColumn>>;
    loop {
        let rows = db
            .query_all_raw(stmt(
                "SELECT id, body::text AS body FROM connector_inbox \
                 WHERE org_id = $1 AND connector_id = $2 AND id > $3 ORDER BY id LIMIT $4",
                vec![
                    org.into(),
                    connector.into(),
                    last.into(),
                    INBOX_BATCH.into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
        if rows.is_empty() {
            break;
        }
        let mut csv = String::new();
        for row in &rows {
            let id: i64 = row.try_get("", "id").map_err(unavailable)?;
            let text: String = row.try_get("", "body").map_err(unavailable)?;
            let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let records: Vec<&Value> = match body.pointer(&shape.records) {
                Some(Value::Array(a)) => a.iter().collect(),
                Some(v @ Value::Object(_)) => vec![v],
                _ => Vec::new(),
            };
            let cols = columns.get_or_insert_with(|| {
                let c = shape.columns_for(records.first().copied());
                csv.push_str(&rest::csv_line(c.iter().map(|c| c.name.as_str())));
                c
            });
            for r in records {
                csv.push_str(&rest::csv_line(
                    cols.iter().map(|c| rest::cell(r, &c.pointer)),
                ));
                count += 1;
            }
            last = id;
        }
        out.push(csv.as_bytes()).await?;
        if count >= INBOX_RUN_MAX || (rows.len() as i64) < INBOX_BATCH {
            break;
        }
    }
    let next = Next {
        capped: false,
        value: if last > from {
            last.to_string()
        } else {
            String::new()
        },
        full: kept.value.is_none(),
    };
    Ok((out.finish().await?, Some(next)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(code: &str, v: &str) -> Vec<String> {
        vec![code.to_string(), v.to_string()]
    }

    fn small(cap: u64) -> Collector {
        Collector::new(None, "test", cap)
    }

    fn text(b: Blob) -> String {
        match b {
            Blob::Mem(m) => String::from_utf8(m.to_vec()).unwrap(),
            _ => unreachable!("small reads stay in memory"),
        }
    }

    #[tokio::test]
    async fn a_slice_ends_between_two_cursor_values() {
        // Header 13 bytes, rows 6 each: room for the header and four rows.
        let mut s = Slicer::new(small(37), "code,updated\n".into(), 37, true, None);
        let mut taken = 0;
        for (c, v) in [
            ("A1", "1"),
            ("B1", "1"),
            ("C2", "2"),
            ("D2", "2"),
            ("E3", "3"),
        ] {
            if !s.push(&row(c, v), Some(v.to_string())).await.unwrap() {
                break;
            }
            taken += 1;
        }
        assert_eq!(taken, 4);
        let (out, cut) = s.finish().await.unwrap();
        assert_eq!(cut.as_deref(), Some("2"));
        assert_eq!(text(out), "code,updated\nA1,1\r\nB1,1\r\nC2,2\r\nD2,2\r\n");

        // The cap falls inside the second value: its rows wait whole.
        let mut s = Slicer::new(small(30), "code,updated\n".into(), 30, true, None);
        for (c, v) in [("A1", "1"), ("B2", "2"), ("C2", "2"), ("D2", "2")] {
            if !s.push(&row(c, v), Some(v.to_string())).await.unwrap() {
                break;
            }
        }
        let (out, cut) = s.finish().await.unwrap();
        assert_eq!(
            (text(out).as_str(), cut.as_deref()),
            ("code,updated\nA1,1\r\n", Some("1"))
        );

        // One value alone past the cap: no slice keeps all its rows.
        let mut s = Slicer::new(small(20), "code,updated\n".into(), 20, true, None);
        assert!(s.push(&row("A1", "1"), Some("1".into())).await.unwrap());
        assert_eq!(
            s.push(&row("B1", "1"), Some("1".into()))
                .await
                .unwrap_err()
                .code,
            "too_large"
        );
    }

    #[tokio::test]
    async fn a_source_out_of_cursor_order_fails_a_sliced_read() {
        let mut s = Slicer::new(
            small(1000),
            "code,v\n".into(),
            1000,
            true,
            Some("/v".into()),
        );
        for (c, v) in [("A", "2"), ("B", ""), ("C", "10")] {
            assert!(s.push(&row(c, v), Some(v.into())).await.unwrap());
        }
        let e = s.push(&row("D", "9"), Some("9".into())).await.unwrap_err();
        assert_eq!(e.code, err_codes::CONNECTOR_CURSOR_UNORDERED);
        // The page limit cuts after the last whole value.
        let mut s = Slicer::new(small(1000), "code,v\n".into(), 1000, true, None);
        assert!(!s.cut());
        for (c, v) in [("A", "1"), ("B", "2")] {
            s.push(&row(c, v), Some(v.into())).await.unwrap();
        }
        assert!(s.cut());
        let (out, cut) = s.finish().await.unwrap();
        assert_eq!(
            (text(out).as_str(), cut.as_deref()),
            ("code,v\nA,1\r\n", Some("1"))
        );
    }
}
