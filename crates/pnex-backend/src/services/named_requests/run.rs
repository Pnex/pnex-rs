//! Runs a named request on its connector (connectors.md D1160–D1166, D1234, D1235):
//! bounded, and never with the text of the outside server in its answer (R4).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use futures_util::stream::BoxStream;
use futures_util::{StreamExt, TryStreamExt};
use pnex_core::connectors::rest::{next_link, Paging, RestQuery};
use pnex_core::connectors::ConnectorKind;
use pnex_core::err_codes;
use pnex_core::named_query::external::{clickhouse_read, BoundSql, Call, Dialect};
use pnex_core::named_query::node::DirectTarget;
use pnex_core::named_query::tsql;
use pnex_core::named_query::{
    HttpMethod, NamedQuery, NamedRequestResult, ParamKind, QueryKind, QueryMode,
};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Arguments, Connection, Executor, SqlSafeStr};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::services::clickhouse::ChTarget;
use crate::services::connectors::{self, body_up_to, Refusal, RestTarget, Target};
use crate::services::external_calls::{Ended, Leaving};
use crate::services::mssql;
use crate::services::outside_rows::{self, Rows};
use crate::services::secrets::{store, Keyring, Sealed};
use crate::services::trino::TrinoTarget;

/// Rows and bytes one call gives at most (D1165).
pub const ROWS_MAX: usize = 500;
pub const BYTES_MAX: usize = 1024 * 1024;
/// No new page is asked past this; the answer says rows are left.
const PAGES_TIME: Duration = Duration::from_secs(30);
/// The whole call, retries included.
pub(super) const RUN_TIME: Duration = Duration::from_secs(60);
const SQL_TIME: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum RunError {
    /// A value of the caller, as `(param, token)`.
    Param(String, String),
    /// The org has no connector of that name, or it is of another kind.
    ConnectorMissing(String),
    /// One page alone is past the limits.
    PageTooLarge,
    Refused {
        code: Refusal,
        args: Option<Value>,
    },
}

impl RunError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Param(..) => err_codes::FIELD_INVALID,
            Self::ConnectorMissing(_) => err_codes::NAMED_REQUEST_CONNECTOR_MISSING,
            Self::PageTooLarge => err_codes::NAMED_REQUEST_PAGE_TOO_LARGE,
            Self::Refused { code, .. } => code,
        }
    }

    pub fn args(&self) -> Value {
        match self {
            Self::Param(name, token) => json!({ "param": name, "reason": token }),
            Self::ConnectorMissing(name) => json!({ "connector": name }),
            Self::PageTooLarge => json!({ "rows": ROWS_MAX, "bytes": BYTES_MAX }),
            Self::Refused { args, .. } => args.clone().unwrap_or_default(),
        }
    }
}

impl From<Refusal> for RunError {
    fn from(code: Refusal) -> Self {
        Self::Refused { code, args: None }
    }
}

impl From<(String, String)> for RunError {
    fn from((param, token): (String, String)) -> Self {
        Self::Param(param, token)
    }
}

/// Where a request goes.
pub enum To<'a> {
    /// The connector it names.
    Connector,
    /// An address of its own, written in a node (D1237).
    Direct(&'a DirectTarget),
}

/// Calls of one org in flight on this server: the others wait, inside their own time.
const ORG_CALLS_MAX: usize = 16;
/// The same for the questions on its Tables: one worker answers every org.
const ORG_QUESTIONS_MAX: usize = 4;

type Turns = HashMap<(i64, bool), Arc<Semaphore>>;

pub(crate) fn turns(org_id: i64, tables: bool) -> Arc<Semaphore> {
    static TURNS: LazyLock<Mutex<Turns>> = LazyLock::new(Mutex::default);
    let max = if tables {
        ORG_QUESTIONS_MAX
    } else {
        ORG_CALLS_MAX
    };
    let mut turns = TURNS.lock().unwrap_or_else(|p| p.into_inner());
    turns
        .entry((org_id, tables))
        .or_insert_with(|| Arc::new(Semaphore::new(max)))
        .clone()
}

/// What the caller gives a run.
pub struct Ask<'a> {
    /// Who calls, as the journal writes it (D1238).
    pub source: &'a str,
    /// Id of the saved request, empty for one written in a node.
    pub request_id: &'a str,
    pub version: Option<i32>,
    pub to: To<'a>,
    pub params: &'a serde_json::Map<String, Value>,
    pub after: Option<&'a str>,
    /// SQL writes: run, count, undo (D1166).
    pub undo: bool,
}

pub async fn run(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    query: &NamedQuery,
    ask: Ask<'_>,
) -> Result<NamedRequestResult, RunError> {
    let started = Instant::now();
    // A value refused never leaves: no line for it.
    query.values(ask.params)?;
    let system = match ask.to {
        To::Connector => query.connector.clone(),
        To::Direct(t) => reqwest::Url::parse(&t.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default(),
    };
    let sent = query.request.as_ref().map(|r| method(r.method));
    let line = Leaving {
        org_id,
        source: ask.source,
        system: &system,
        request: &query.name,
        request_id: ask.request_id,
        collection: &query.collection,
        version: ask.version,
        writes: query.mode == QueryMode::Write,
        method: match (query.kind, &sent) {
            (QueryKind::Sql, _) => "sql",
            (QueryKind::Mongodb, _) => "mongodb",
            (QueryKind::Elasticsearch, _) => "elasticsearch",
            (_, Some(m)) => m.as_str(),
            _ => "POST",
        },
    };
    let line = line.open(db).await.map_err(|e| {
        tracing::error!(error = %e, "outside call refused: no line in the journal");
        RunError::from(err_codes::CONNECTOR_UNREACHABLE)
    })?;
    let out = tokio::time::timeout(RUN_TIME, play(db, ring, org_id, query, &ask))
        .await
        .unwrap_or_else(|_| Err(err_codes::CONNECTOR_UNREACHABLE.into()));
    let end = match &out {
        Ok(out) => Ended {
            status: out.status,
            rows: Some(out.affected.unwrap_or(out.rows.len() as u64)),
            error: None,
        },
        Err(e) => Ended {
            error: Some(e.code()),
            ..Default::default()
        },
    };
    line.close(db, end).await;
    out.map(|out| NamedRequestResult {
        duration_ms: started.elapsed().as_millis() as u64,
        ..out
    })
}

async fn play(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    query: &NamedQuery,
    ask: &Ask<'_>,
) -> Result<NamedRequestResult, RunError> {
    let _turn = turns(org_id, false).acquire_owned().await;
    let target = match ask.to {
        To::Direct(t) => Target::Rest(Box::new(direct(db, ring, org_id, t).await?)),
        To::Connector => connectors::target(db, ring, org_id, Some(&query.connector), None)
            .await
            .map_err(|code| match code {
                err_codes::CONNECTOR_NOT_FOUND => {
                    RunError::ConnectorMissing(query.connector.clone())
                }
                code => code.into(),
            })?,
    };
    match (query.kind, target) {
        (QueryKind::Sql, Target::Pg(t)) => {
            let sql = query.bound(ask.params, Dialect::Postgres)?;
            let mut conn = t.connect(SQL_TIME).await?;
            let out = postgres(&mut conn, query, sql, ask.undo).await;
            let _ = conn.close().await;
            out
        }
        (QueryKind::Sql, Target::My(t)) => {
            let sql = query.bound(ask.params, Dialect::Mysql)?;
            let mut conn = t.connect(SQL_TIME).await?;
            let out = mysql(&mut conn, query, sql, ask.undo).await;
            let _ = conn.close().await;
            out
        }
        (QueryKind::Sql, Target::Ms(t)) => {
            let sql = query.bound(ask.params, Dialect::SqlServer)?;
            let mut conn = t.connect().await?;
            tokio::time::timeout(SQL_TIME, sqlserver(&mut conn, query, sql, ask.undo))
                .await
                .unwrap_or_else(|_| Err(outside_refused(json!({ "reason": "timeout" }))))
        }
        (QueryKind::Sql, Target::Ch(t)) => {
            let sql = query.bound(ask.params, Dialect::Clickhouse)?;
            clickhouse(&t, query, sql, ask.undo).await
        }
        (QueryKind::Sql, Target::Trino(t)) => {
            let sql = query.bound(ask.params, Dialect::Trino)?;
            trino(&t, query, &sql.text, ask.undo).await
        }
        (QueryKind::Mongodb, Target::Mongo(t)) => {
            let stages = query.stages(ask.params, false)?;
            let Some(q) = &query.mongodb else {
                return Err(err_codes::CONNECTOR_QUERY_INVALID.into());
            };
            let conn = t.connect().await?;
            let work = async {
                if q.columns.is_empty() {
                    let found = conn.documents(q, &stages, SQL_TIME).await;
                    return first_objects(found.map_err(outside_refused)?).await;
                }
                let rows = conn.read(q, &stages, SQL_TIME).await;
                first_rows(rows.map_err(outside_refused)?).await
            };
            tokio::time::timeout(SQL_TIME, work)
                .await
                .unwrap_or_else(|_| Err(outside_refused(json!({ "reason": "timeout" }))))
        }
        (QueryKind::Elasticsearch, Target::Search(t)) => {
            let search = query.search(ask.params, false)?;
            let Some(q) = &query.elasticsearch else {
                return Err(err_codes::CONNECTOR_QUERY_INVALID.into());
            };
            if q.columns.is_empty() {
                let found = t.documents(q, search, SQL_TIME).await;
                return first_objects(found.map_err(outside_refused)?).await;
            }
            let rows = t.read(q, search, None, SQL_TIME).await;
            first_rows(rows.map_err(outside_refused)?).await
        }
        (QueryKind::Http | QueryKind::Graphql, Target::Rest(mut t)) => {
            let call = query.call(ask.params, t.paging())?;
            t.with_headers(&call.headers);
            if query.mode == QueryMode::Write {
                write(&mut t, query, call).await
            } else {
                let pages = Pages {
                    db,
                    ring,
                    org_id,
                    binding: binding(&t.url(""), &call),
                };
                read(&mut t, query, call, pages, ask.after).await
            }
        }
        _ => Err(RunError::ConnectorMissing(query.connector.clone())),
    }
}

/// The address written in a node, its secrets taken from the vault of the org.
async fn direct(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    t: &DirectTarget,
) -> Result<RestTarget, RunError> {
    let (mut secret, mut proxy) = (None, None);
    for (field, slot) in t.secret_slots() {
        let Some(id) = slot.secret_id() else { continue };
        let value = store::reveal(db, ring, Some(org_id), id)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "named request: secret not read");
                RunError::from(err_codes::CONNECTOR_UNREACHABLE)
            })?;
        match field {
            "proxy.password" => proxy = Some(value),
            _ => secret = Some(value),
        }
    }
    Ok(RestTarget::direct(t, secret, proxy.as_deref())?)
}

/// The connector kinds a query runs on.
pub fn fits(kind: QueryKind, connector: ConnectorKind) -> bool {
    match kind {
        QueryKind::Sql => connector.is_sql(),
        QueryKind::Mongodb => connector == ConnectorKind::Mongodb,
        QueryKind::Elasticsearch => connector == ConnectorKind::Elasticsearch,
        QueryKind::Http | QueryKind::Graphql => connector == ConnectorKind::Rest,
    }
}

/// Where a paged read stands.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct At {
    page: u32,
    /// Rows read so far: an offset follows them, since a server may give fewer rows
    /// than asked.
    offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link: Option<String>,
}

/// Seals the place a read stopped at. It travels through a flow's message: sealed, it
/// cannot be written by hand to reach another address, and it opens for the same query
/// with the same values only (D1235).
struct Pages<'a> {
    db: &'a DatabaseConnection,
    ring: &'a Keyring,
    org_id: i64,
    binding: Uuid,
}

fn binding(base: &reqwest::Url, call: &Call) -> Uuid {
    use sha2::Digest;
    let same = json!([
        "named-request-next",
        base.as_str(),
        call.body,
        RestQuery {
            max_pages: None,
            ..call.read.clone()
        }
    ]);
    let hash = sha2::Sha256::digest(same.to_string());
    let mut id = [0u8; 16];
    id.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(id)
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

impl Pages<'_> {
    async fn seal(&self, at: &At) -> Result<String, RunError> {
        let text = serde_json::to_string(at).unwrap_or_default();
        let s = self
            .ring
            .seal(self.db, Some(self.org_id), self.binding, &text)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "named request: next not sealed");
                RunError::from(err_codes::CONNECTOR_UNREACHABLE)
            })?;
        Ok(format!(
            "{}.{}.{}",
            s.dek_id.simple(),
            B64.encode(s.nonce),
            B64.encode(s.ciphertext)
        ))
    }

    async fn open(&self, after: &str) -> Result<At, RunError> {
        let refused = || RunError::Param("after".into(), "invalid".into());
        let parts: Vec<&str> = after.split('.').collect();
        let [dek, nonce, text] = parts.as_slice() else {
            return Err(refused());
        };
        let sealed = Sealed {
            dek_id: Uuid::parse_str(dek).map_err(|_| refused())?,
            nonce: B64.decode(nonce).map_err(|_| refused())?,
            ciphertext: B64.decode(text).map_err(|_| refused())?,
        };
        let text = self
            .ring
            .open(self.db, Some(self.org_id), self.binding, &sealed)
            .await
            .map_err(|_| refused())?;
        serde_json::from_str(&text).map_err(|_| refused())
    }
}

/// The rows of one answer, and whether they were a list.
fn rows_of(query: &RestQuery, body: Value) -> Result<(Vec<Value>, bool), RunError> {
    if !query.records.is_empty() {
        let rows = query
            .records(&body)
            .ok_or(err_codes::CONNECTOR_REST_NO_RECORDS)?;
        return Ok((rows.clone(), true));
    }
    Ok(match body {
        Value::Array(rows) => (rows, true),
        Value::Null => (Vec::new(), false),
        one => (vec![one], false),
    })
}

/// A GraphQL server says `200` and puts the failure in `errors`.
fn graphql_ok(query: &NamedQuery, body: &Value) -> Result<(), RunError> {
    if query.kind != QueryKind::Graphql || body["errors"].as_array().is_none_or(Vec::is_empty) {
        return Ok(());
    }
    tracing::info!(errors = %body["errors"], "connector graphql query refused");
    Err(err_codes::CONNECTOR_QUERY_INVALID.into())
}

fn method(m: HttpMethod) -> reqwest::Method {
    match m {
        HttpMethod::Get => reqwest::Method::GET,
        HttpMethod::Post => reqwest::Method::POST,
        HttpMethod::Put => reqwest::Method::PUT,
        HttpMethod::Patch => reqwest::Method::PATCH,
        HttpMethod::Delete => reqwest::Method::DELETE,
    }
}

async fn write(
    t: &mut connectors::RestTarget,
    query: &NamedQuery,
    call: Call,
) -> Result<NamedRequestResult, RunError> {
    let params: Vec<(String, String)> = call.read.params.clone().into_iter().collect();
    let url = t.url(&call.read.path);
    let body = match call.form.is_empty() {
        true => call.body.as_ref().map(connectors::Payload::Json),
        false => Some(connectors::Payload::Form(&call.form)),
    };
    let res = t
        .send_payload(method(call.method), url, &params, body)
        .await?;
    let status = res.status().as_u16();
    // The write happened: an answer too big or unreadable is left out, not an error
    // that would make the caller write again.
    let body = match body_up_to(res, BYTES_MAX).await {
        Ok(Some(bytes)) => t.answer(&bytes).ok(),
        _ => None,
    };
    let truncated = body.is_none();
    let body = body.unwrap_or_default();
    graphql_ok(query, &body)?;
    let rows = rows_of(&call.read, body).map_or_else(|_| Vec::new(), |(rows, _)| rows);
    Ok(NamedRequestResult {
        rows,
        truncated,
        status: Some(status),
        ..Default::default()
    })
}

async fn read(
    t: &mut connectors::RestTarget,
    query: &NamedQuery,
    call: Call,
    pages: Pages<'_>,
    after: Option<&str>,
) -> Result<NamedRequestResult, RunError> {
    let started = Instant::now();
    let q = &call.read;
    let first = t.url(&q.path);
    let mut at = match after {
        Some(a) => pages.open(a).await?,
        None => At::default(),
    };
    let mut out = NamedRequestResult::default();
    let mut bytes = 0;
    let mut read = 0;
    loop {
        let url = match &at.link {
            Some(link) => reqwest::Url::parse(link)
                .ok()
                .filter(|u| t.same_origin(u))
                .ok_or(err_codes::CONNECTOR_REST_HOST_CHANGED)?,
            None => first.clone(),
        };
        let res = match &call.body {
            Some(body) if query.kind == QueryKind::Graphql => {
                let mut body = body.clone();
                if let Some(c) = &at.cursor {
                    body["variables"][&q.cursor_param] = json!(c);
                }
                t.call(method(call.method), url.clone(), &[], Some(&body))
                    .await?
            }
            None if at.link.is_some() => t.get(url.clone(), &[]).await?,
            body => {
                let mut params = q.page_params(at.page, at.cursor.as_deref());
                if q.paging == Paging::Offset {
                    params.retain(|(k, _)| k != &q.page_param);
                    params.push((q.page_param.clone(), at.offset.to_string()));
                }
                let sent = if call.method == HttpMethod::Get {
                    t.get(url.clone(), &params).await
                } else {
                    // A `POST` declared a read (D1286): the page goes into fields of its body.
                    let mut body = body.clone().unwrap_or(Value::Null);
                    q.page_into_body(&mut params, &mut body);
                    t.call(method(call.method), url.clone(), &params, Some(&body))
                        .await
                };
                match sent {
                    // Past the last page, a server may answer 404, as Django REST framework
                    // does (D1567).
                    Err(err_codes::CONNECTOR_REST_NOT_FOUND)
                        if read > 0 && matches!(q.paging, Paging::Page | Paging::Offset) =>
                    {
                        return Ok(out);
                    }
                    sent => sent?,
                }
            }
        };
        out.status = Some(res.status().as_u16());
        let link = res
            .headers()
            .get(reqwest::header::LINK)
            .and_then(|v| v.to_str().ok())
            .and_then(next_link);
        // Whole pages only: one that does not fit is left for the next call.
        let page = match body_up_to(res, BYTES_MAX - bytes).await? {
            Some(raw) => {
                bytes += raw.len();
                let body = t.answer(&raw)?;
                graphql_ok(query, &body)?;
                let cursor = q.next_cursor(&body);
                let (rows, list) = rows_of(q, body)?;
                (out.rows.len() + rows.len() <= ROWS_MAX).then_some((rows, list, cursor))
            }
            None => None,
        };
        let Some((rows, list, cursor)) = page else {
            if read == 0 {
                return Err(RunError::PageTooLarge);
            }
            out.truncated = true;
            break;
        };
        let more = list && !rows.is_empty();
        let mut next = At {
            page: at.page.saturating_add(1),
            offset: at.offset + rows.len() as u64,
            ..Default::default()
        };
        out.rows.extend(rows);
        let goes_on = match q.paging {
            Paging::None => false,
            // Until an empty page: a short one may be a limit of the server.
            Paging::Page | Paging::Offset => more,
            Paging::Cursor => {
                // The same cursor twice would loop.
                let moved = cursor.is_some() && cursor != at.cursor;
                next.cursor = cursor;
                // An empty page may come before a full one: only the cursor says the end.
                list && moved
            }
            Paging::Link => match link {
                Some(href) => {
                    let u = url
                        .join(&href)
                        .ok()
                        .filter(|u| t.same_origin(u))
                        .ok_or(err_codes::CONNECTOR_REST_HOST_CHANGED)?;
                    next.link = Some(u.to_string());
                    true
                }
                None => false,
            },
        };
        if !goes_on {
            return Ok(out);
        }
        at = next;
        read += 1;
        if read >= q.max_pages() || started.elapsed() > PAGES_TIME {
            out.truncated = true;
            break;
        }
    }
    out.next = Some(pages.seal(&at).await?);
    Ok(out)
}

/// The server's text can quote the data: the code stays, the text in the logs.
fn sql_refused(e: sqlx::Error) -> RunError {
    let state = e
        .as_database_error()
        .and_then(|d| d.code())
        .map(|c| c.to_string());
    tracing::info!(error = %e, "named request refused");
    RunError::Refused {
        code: err_codes::CONNECTOR_QUERY_INVALID,
        args: Some(json!({ "sqlstate": state })),
    }
}

fn outside_refused(args: Value) -> RunError {
    RunError::Refused {
        code: err_codes::CONNECTOR_QUERY_INVALID,
        args: Some(args),
    }
}

async fn sqlserver(
    conn: &mut mssql::Conn,
    query: &NamedQuery,
    sql: BoundSql,
    undo: bool,
) -> Result<NamedRequestResult, RunError> {
    let refused = |e: tiberius::error::Error| outside_refused(mssql::args_of(&e));
    let mut out = NamedRequestResult::default();
    if query.mode == QueryMode::Write {
        if tsql::ends_transaction(&sql.text) {
            return Err(outside_refused(json!({ "reason": "transaction" })));
        }
        conn.begin_transaction().await.map_err(refused)?;
        let done = mssql::bound(&sql.text, &sql.values)
            .execute(conn)
            .await
            .map_err(refused)?;
        match undo {
            true => conn.rollback_transaction().await,
            false => conn.commit_transaction().await,
        }
        .map_err(refused)?;
        out.affected = Some(done.total());
        out.rolled_back = undo;
        return Ok(out);
    }
    let rows = mssql::read(conn, &sql.text, &sql.values)
        .await
        .map_err(outside_refused)?;
    first_rows(rows).await
}

async fn clickhouse(
    target: &ChTarget,
    query: &NamedQuery,
    sql: BoundSql,
    undo: bool,
) -> Result<NamedRequestResult, RunError> {
    if query.mode == QueryMode::Write {
        // No transaction there: a try would stay.
        if undo {
            return Err(err_codes::NAMED_REQUEST_NO_UNDO.into());
        }
        let affected = target
            .write(sql.text, &sql.values, SQL_TIME)
            .await
            .map_err(outside_refused)?;
        return Ok(NamedRequestResult {
            affected: Some(affected),
            ..Default::default()
        });
    }
    let text = clickhouse_read(&sql.text, "");
    let rows = target
        .read(text, &sql.values, SQL_TIME)
        .await
        .map_err(outside_refused)?;
    first_rows(rows).await
}

async fn trino(
    target: &TrinoTarget,
    query: &NamedQuery,
    sql: &str,
    undo: bool,
) -> Result<NamedRequestResult, RunError> {
    if query.mode == QueryMode::Write {
        // Most databases behind it write outside a transaction only: a try would stay.
        if undo {
            return Err(err_codes::NAMED_REQUEST_NO_UNDO.into());
        }
        let affected = target.write(sql, SQL_TIME).await.map_err(outside_refused)?;
        return Ok(NamedRequestResult {
            affected: Some(affected),
            ..Default::default()
        });
    }
    let rows = target
        .read(sql, None, SQL_TIME)
        .await
        .map_err(outside_refused)?;
    first_rows(rows).await
}

/// The rows within the limits; the rest is left on the server.
async fn first_rows(Rows { names, rows }: Rows<'_>) -> Result<NamedRequestResult, RunError> {
    first_objects(rows.map_ok(|row| outside_rows::object(&names, row)).boxed()).await
}

async fn first_objects(
    mut rows: BoxStream<'_, Result<serde_json::Map<String, Value>, Value>>,
) -> Result<NamedRequestResult, RunError> {
    let (mut out, mut bytes) = (NamedRequestResult::default(), 0);
    while let Some(row) = rows.try_next().await.map_err(outside_refused)? {
        let row = Value::Object(row);
        bytes += row.to_string().len();
        if out.rows.len() == ROWS_MAX || bytes > BYTES_MAX {
            out.truncated = true;
            break;
        }
        out.rows.push(row);
    }
    match out.truncated && out.rows.is_empty() {
        true => Err(RunError::PageTooLarge),
        false => Ok(out),
    }
}

/// Binds the checked values with the type of their parameter.
macro_rules! bound {
    ($args:ty, $values:expr) => {{
        let mut args = <$args>::default();
        for (kind, text) in $values {
            let text: Option<&str> = text.as_deref();
            let added = match kind {
                ParamKind::Integer => args.add(text.and_then(|t| t.parse::<i64>().ok())),
                ParamKind::Number => args.add(text.and_then(|t| t.parse::<f64>().ok())),
                ParamKind::Date => args.add(text.and_then(|t| t.parse::<chrono::NaiveDate>().ok())),
                ParamKind::Timestamp => {
                    args.add(text.and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()))
                }
                ParamKind::Uuid => args.add(bound!(@uuid $args, text)),
                ParamKind::Text | ParamKind::Choice | ParamKind::Json | ParamKind::Table => {
                    args.add(text.map(str::to_string))
                }
            };
            added.map_err(|e| sql_refused(sqlx::Error::Encode(e)))?;
        }
        args
    }};
    (@uuid sqlx::postgres::PgArguments, $t:expr) => {
        $t.and_then(|t| Uuid::parse_str(t).ok())
    };
    // MySQL has no uuid type: its text.
    (@uuid $args:ty, $t:expr) => {
        $t.map(str::to_string)
    };
}

/// Rows come as one JSON text each: the server turns its own types into JSON.
async fn rows<'c, S>(mut stream: S) -> Result<(NamedRequestResult, u64), RunError>
where
    S: futures_util::Stream<Item = Result<String, sqlx::Error>> + Unpin + 'c,
{
    let (mut out, mut bytes, mut count) = (NamedRequestResult::default(), 0, 0u64);
    while let Some(text) = stream.try_next().await.map_err(sql_refused)? {
        count += 1;
        bytes += text.len();
        if out.rows.len() == ROWS_MAX || bytes > BYTES_MAX {
            out.truncated = true;
            continue;
        }
        out.rows
            .push(serde_json::from_str(&text).map_err(|_| err_codes::CONNECTOR_QUERY_INVALID)?);
    }
    if out.truncated && out.rows.is_empty() {
        return Err(RunError::PageTooLarge);
    }
    Ok((out, count))
}

async fn postgres(
    conn: &mut sqlx::PgConnection,
    query: &NamedQuery,
    sql: BoundSql,
    undo: bool,
) -> Result<NamedRequestResult, RunError> {
    use sqlx::Statement;
    let args = bound!(sqlx::postgres::PgArguments, &sql.values);
    let text = sql.text.trim_end().trim_end_matches(';');
    if query.mode == QueryMode::Read {
        // The session is read-only since its start (D352). A wrapped text is one
        // statement: the extended protocol refuses several.
        let wrapped = format!(
            "SELECT row_to_json(q)::text FROM ({text}\n) q LIMIT {}",
            ROWS_MAX + 1
        );
        let stream =
            sqlx::query_scalar_with::<_, String, _>(sqlx::AssertSqlSafe(wrapped), args).fetch(conn);
        return Ok(rows(stream).await?.0);
    }
    conn.execute("BEGIN READ WRITE")
        .await
        .map_err(sql_refused)?;
    // PostgreSQL refuses a writing `WITH` inside another: it gives its count only.
    let with = text.trim_start().get(..4);
    let with = with.is_some_and(|w| w.eq_ignore_ascii_case("with"));
    let gives = (&mut *conn)
        .prepare(sqlx::AssertSqlSafe(text.to_string()).into_sql_str())
        .await
        .map_err(sql_refused)?;
    // Prepared without its values, so with other types than the ones bound below.
    conn.clear_cached_statements().await.map_err(sql_refused)?;
    let done = if !gives.columns().is_empty() && !with {
        let wrapped = format!("WITH q AS ({text}\n) SELECT row_to_json(q)::text FROM q");
        let stream = sqlx::query_scalar_with::<_, String, _>(sqlx::AssertSqlSafe(wrapped), args)
            .fetch(&mut *conn);
        rows(stream).await
    } else {
        sqlx::query_with(sqlx::AssertSqlSafe(text.to_string()), args)
            .execute(&mut *conn)
            .await
            .map(|r| (NamedRequestResult::default(), r.rows_affected()))
            .map_err(sql_refused)
    };
    // An error drops the connection, and the transaction with it.
    let (mut out, affected) = done?;
    conn.execute(if undo { "ROLLBACK" } else { "COMMIT" })
        .await
        .map_err(sql_refused)?;
    out.affected = Some(affected);
    out.rolled_back = undo;
    Ok(out)
}

async fn mysql(
    conn: &mut sqlx::MySqlConnection,
    query: &NamedQuery,
    sql: BoundSql,
    undo: bool,
) -> Result<NamedRequestResult, RunError> {
    use sqlx::{Column, Statement};
    let text = sql.text.trim_end().trim_end_matches(';');
    if query.mode == QueryMode::Read {
        let names: Vec<String> = conn
            .prepare(sqlx::AssertSqlSafe(text.to_string()).into_sql_str())
            .await
            .map_err(sql_refused)?
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();
        // It must return rows, which refuses a `SET` that would change the session.
        if names.is_empty() {
            return Err(err_codes::CONNECTOR_QUERY_INVALID.into());
        }
        let object: Vec<String> = names
            .iter()
            .map(|n| format!("?, q.`{}`", n.replace('`', "``")))
            .collect();
        let wrapped = format!(
            "SELECT CAST(JSON_OBJECT({}) AS CHAR) FROM ({text}\n) q LIMIT {}",
            object.join(", "),
            ROWS_MAX + 1
        );
        let values: Vec<(ParamKind, Option<String>)> = names
            .into_iter()
            .map(|n| (ParamKind::Text, Some(n)))
            .chain(sql.values)
            .collect();
        let args = bound!(sqlx::mysql::MySqlArguments, &values);
        let stream =
            sqlx::query_scalar_with::<_, String, _>(sqlx::AssertSqlSafe(wrapped), args).fetch(conn);
        return Ok(rows(stream).await?.0);
    }
    let args = bound!(sqlx::mysql::MySqlArguments, &sql.values);
    for begin in ["SET SESSION TRANSACTION READ WRITE", "START TRANSACTION"] {
        conn.execute(begin).await.map_err(sql_refused)?;
    }
    let affected = sqlx::query_with(sqlx::AssertSqlSafe(text.to_string()), args)
        .execute(&mut *conn)
        .await
        .map_err(sql_refused)?
        .rows_affected();
    conn.execute(if undo { "ROLLBACK" } else { "COMMIT" })
        .await
        .map_err(sql_refused)?;
    Ok(NamedRequestResult {
        affected: Some(affected),
        rolled_back: undo,
        ..Default::default()
    })
}
