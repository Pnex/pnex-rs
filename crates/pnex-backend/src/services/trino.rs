//! Trino connectors (connectors.md D1634), by the HTTP interface of the coordinator.
//! Every read runs in a read-only transaction, which the server also holds on the
//! databases behind it, once the text is known to be a query: the transaction alone
//! lets a `DROP CATALOG` through.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{stream, StreamExt};
use pnex_core::connectors::CURSOR_PLACEHOLDER;
use pnex_core::err_codes;
use pnex_core::named_query::external::{literal, Dialect};
use pnex_core::named_query::ParamKind;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::Instant;

use super::connectors::{Refusal, CONNECT_TIMEOUT};
use super::outside_rows::{check_names, Rows};

/// One page of an answer waits whole in memory; the server aims at 16 MB.
const PAGE_MAX_BYTES: usize = 64 * 1024 * 1024;
const TRIES: u32 = 5;
const TRANSACTION: &str = "X-Trino-Transaction-Id";

#[derive(Clone)]
pub(crate) struct TrinoTarget {
    client: reqwest::Client,
    url: reqwest::Url,
    username: String,
    password: Option<String>,
    /// `catalog` or `catalog.schema`.
    database: String,
}

#[derive(Deserialize)]
struct Column {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Failed {
    #[serde(default, rename = "errorName")]
    name: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Page {
    next_uri: Option<String>,
    columns: Option<Vec<Column>>,
    data: Option<Vec<Vec<Value>>>,
    error: Option<Failed>,
    update_count: Option<u64>,
}

/// A statement being read. Dropped before its end, it is cancelled on the server, and
/// the transaction it reads in is closed in every case.
struct Turn {
    target: TrinoTarget,
    transaction: Option<String>,
    next: Option<String>,
    until: Instant,
}

impl TrinoTarget {
    /// The name is kept for TLS; the socket goes to the checked address.
    pub(crate) fn new(
        host: &str,
        addr: SocketAddr,
        tls: bool,
        username: String,
        password: Option<String>,
        database: String,
    ) -> Result<Self, Refusal> {
        let scheme = if tls { "https" } else { "http" };
        let client = reqwest::Client::builder()
            .resolve(host, addr)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?;
        let url = reqwest::Url::parse(&format!("{scheme}://{host}:{}/", addr.port()))
            .map_err(|_| err_codes::CONNECTOR_HOST_REFUSED)?;
        Ok(Self {
            client,
            url,
            username,
            password,
            database,
        })
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        // Only the path of a link the server gives: it never names another host.
        let mut url = self.url.clone();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        url.set_path(path);
        url.set_query((!query.is_empty()).then_some(query));
        let call = self
            .client
            .request(method, url)
            .header("X-Trino-User", &self.username);
        match &self.password {
            Some(password) => call.basic_auth(&self.username, Some(password)),
            None => call,
        }
    }

    pub(crate) async fn ping(&self) -> Result<(), Refusal> {
        match self.read("SELECT 1 AS x", None, CONNECT_TIMEOUT).await {
            Ok(_) => Ok(()),
            Err(_) => Err(err_codes::CONNECTOR_UNREACHABLE),
        }
    }

    /// `cursor`: its column and the value to start from; the rows then come in its order.
    pub(crate) async fn read(
        &self,
        text: &str,
        cursor: Option<(&str, &str)>,
        timeout: Duration,
    ) -> Result<Rows<'static>, Value> {
        let text = text.trim_end().trim_end_matches(';');
        let mut turn = Turn {
            target: self.clone(),
            transaction: Some("NONE".into()),
            next: None,
            until: Instant::now() + timeout,
        };
        turn.all("START TRANSACTION READ ONLY".into()).await?;
        // A sub-query takes a query alone, and the types of its columns are known
        // before any row is read.
        let probe = text.replace(CURSOR_PLACEHOLDER, "NULL");
        let (columns, _) = turn
            .all(format!("SELECT * FROM ({probe}\n) q LIMIT 0"))
            .await?;
        let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        check_names(&names)?;
        let text = match cursor {
            // As it is written: the order of a sub-query is lost.
            None => text.to_string(),
            Some((column, from)) => {
                let Some(c) = columns.iter().find(|c| c.name == column) else {
                    return Err(json!({ "reason": "cursor_column" }));
                };
                // The server compares no text with a date or a number.
                let from = literal(ParamKind::Text, from, Dialect::Trino);
                let from = format!("CAST({from} AS {})", c.kind);
                let query = text.replace(CURSOR_PLACEHOLDER, &from);
                let ident = column.replace('"', "\"\"");
                // Nulls first: the last row holds the highest value.
                format!("SELECT * FROM ({query}\n) q ORDER BY q.\"{ident}\" ASC NULLS FIRST")
            }
        };
        let zoned: Vec<bool> = columns
            .iter()
            .map(|c| c.kind.starts_with("timestamp") && c.kind.ends_with("with time zone"))
            .collect();
        let first = turn.start(text).await?;
        let rows = stream::try_unfold(
            (turn, VecDeque::from(first.data.unwrap_or_default())),
            move |(mut turn, mut held)| {
                let zoned = zoned.clone();
                async move {
                    loop {
                        if let Some(mut row) = held.pop_front() {
                            if row.len() != zoned.len() {
                                return Err(json!({ "reason": "answer" }));
                            }
                            for (v, _) in row.iter_mut().zip(&zoned).filter(|(_, z)| **z) {
                                if let Some(t) = v.as_str().and_then(utc) {
                                    *v = Value::String(t);
                                }
                            }
                            return Ok(Some((row, (turn, held))));
                        }
                        match turn.follow().await? {
                            Some(page) => held = page.data.unwrap_or_default().into(),
                            None => return Ok(None),
                        }
                    }
                }
            },
        );
        Ok(Rows {
            names,
            rows: rows.boxed(),
        })
    }

    /// One write, kept as soon as it ends, and the rows it touched.
    pub(crate) async fn write(&self, text: &str, timeout: Duration) -> Result<u64, Value> {
        let mut turn = Turn {
            target: self.clone(),
            transaction: None,
            next: None,
            until: Instant::now() + timeout,
        };
        let text = text.trim_end().trim_end_matches(';').to_string();
        Ok(turn.all(text).await?.1)
    }
}

impl Turn {
    /// A statement to its end: its columns and the rows it touched.
    async fn all(&mut self, text: String) -> Result<(Vec<Column>, u64), Value> {
        let mut page = self.start(text).await?;
        let (mut columns, mut count) = (None, None);
        loop {
            columns = page.columns.or(columns);
            count = page.update_count.or(count);
            match self.follow().await? {
                Some(next) => page = next,
                None => return Ok((columns.unwrap_or_default(), count.unwrap_or_default())),
            }
        }
    }

    async fn start(&mut self, text: String) -> Result<Page, Value> {
        let (catalog, schema) = match self.target.database.split_once('.') {
            Some((catalog, schema)) => (catalog, Some(schema)),
            None => (self.target.database.as_str(), None),
        };
        let left = self.left()?;
        let limit = format!("query_max_run_time={}s", left.as_secs().max(1));
        let mut call = self
            .target
            .request(Method::POST, "/v1/statement")
            .header("X-Trino-Source", "pnex-connector")
            .header("X-Trino-Catalog", catalog)
            .header("X-Trino-Time-Zone", "UTC")
            .header("X-Trino-Session", limit)
            // Else the digits of a second stop at the third, and a cursor goes back.
            .header("X-Trino-Client-Capabilities", "PARAMETRIC_DATETIME");
        if let Some(schema) = schema {
            call = call.header("X-Trino-Schema", schema);
        }
        if let Some(id) = &self.transaction {
            call = call.header(TRANSACTION, id);
        }
        let answer = call.timeout(left).body(text).send().await;
        self.page(answer.map_err(stopped)?).await
    }

    /// The next page, `None` at the end.
    async fn follow(&mut self) -> Result<Option<Page>, Value> {
        let Some(next) = self.next.clone() else {
            return Ok(None);
        };
        let mut tries = 0;
        loop {
            let call = self
                .target
                .request(Method::GET, &next)
                .timeout(self.left()?);
            let answer = call.send().await.map_err(stopped)?;
            tries += 1;
            // What the protocol asks for: the page is still there.
            let busy = matches!(
                answer.status(),
                StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::BAD_GATEWAY
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::GATEWAY_TIMEOUT
            );
            if busy && tries < TRIES {
                tokio::time::sleep(Duration::from_millis(100) * tries).await;
                continue;
            }
            return self.page(answer).await.map(Some);
        }
    }

    async fn page(&mut self, mut answer: reqwest::Response) -> Result<Page, Value> {
        if !answer.status().is_success() {
            tracing::info!(status = %answer.status(), "connector query refused");
            return Err(json!({ "status": answer.status().as_u16() }));
        }
        let started = answer.headers().get("X-Trino-Started-Transaction-Id");
        if let Some(id) = started.and_then(|v| v.to_str().ok()) {
            self.transaction = Some(id.to_string());
        }
        let mut body = Vec::new();
        while let Some(bytes) = answer.chunk().await.map_err(stopped)? {
            if body.len() + bytes.len() > PAGE_MAX_BYTES {
                return Err(json!({ "reason": "row_too_large" }));
            }
            body.extend_from_slice(&bytes);
        }
        let page: Page =
            serde_json::from_slice(&body).map_err(|_| json!({ "reason": "answer" }))?;
        self.next = match &page.next_uri {
            None => None,
            Some(link) => Some(path_of(link).ok_or_else(|| json!({ "reason": "answer" }))?),
        };
        match &page.error {
            Some(e) => {
                tracing::info!(code = %e.name, "connector query refused");
                Err(json!({ "sqlstate": e.name }))
            }
            None => Ok(page),
        }
    }

    fn left(&self) -> Result<Duration, Value> {
        match self.until.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(json!({ "reason": "timeout" })),
            left => Ok(left),
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let cancel = self.next.take();
        let open = self.transaction.take().filter(|id| id != "NONE");
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if cancel.is_none() && open.is_none() {
            return;
        }
        let target = self.target.clone();
        // Best effort: the server closes what its client left after a few minutes.
        runtime.spawn(async move {
            if let Some(path) = cancel {
                let call = target.request(Method::DELETE, &path);
                let _ = call.timeout(CONNECT_TIMEOUT).send().await;
            }
            if open.is_some() {
                let mut end = Turn {
                    target,
                    transaction: open,
                    next: None,
                    until: Instant::now() + CONNECT_TIMEOUT,
                };
                let _ = end.all("ROLLBACK".into()).await;
                end.transaction = None;
                end.next = None;
            }
        });
    }
}

/// The path of a link to a page, whatever host the server believes it has.
fn path_of(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link).ok()?;
    let path = url.path();
    path.starts_with("/v1/statement/")
        .then(|| match url.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.to_string(),
        })
}

fn stopped(e: reqwest::Error) -> Value {
    tracing::info!(error = %e.without_url(), "connector query stopped");
    json!({ "reason": "stopped" })
}

/// `2026-01-01 10:00:00.007 Europe/Paris` in UTC, a form the server reads back. Its
/// digits are kept: there can be twelve.
fn utc(text: &str) -> Option<String> {
    use chrono::{FixedOffset, NaiveDateTime, TimeZone, Utc};
    let (time, zone) = text.rsplit_once(' ')?;
    let (seconds, digits) = match time.split_once('.') {
        Some((seconds, digits)) => (seconds, format!(".{digits}")),
        None => (time, String::new()),
    };
    let local = NaiveDateTime::parse_from_str(seconds, "%Y-%m-%d %H:%M:%S").ok()?;
    let at = if let Ok(zone) = zone.parse::<FixedOffset>() {
        zone.from_local_datetime(&local)
            .earliest()?
            .with_timezone(&Utc)
    } else {
        let zone: chrono_tz::Tz = zone.parse().ok()?;
        zone.from_local_datetime(&local)
            .earliest()?
            .with_timezone(&Utc)
    };
    Some(format!("{}{digits}+00:00", at.format("%F %T")))
}

#[cfg(test)]
mod tests {
    use futures_util::TryStreamExt;

    use super::*;

    #[test]
    fn a_time_keeps_its_digits_in_utc() {
        for (given, wanted) in [
            (
                "2026-01-01 10:00:00.123456789012 Europe/Paris",
                "2026-01-01 09:00:00.123456789012+00:00",
            ),
            ("2026-01-01 10:00:00 UTC", "2026-01-01 10:00:00+00:00"),
            (
                "2026-01-01 10:00:00.5 -05:30",
                "2026-01-01 15:30:00.5+00:00",
            ),
        ] {
            assert_eq!(utc(given).as_deref(), Some(wanted));
        }
        assert_eq!(utc("2026-01-01 10:00:00.5"), None);
    }

    #[test]
    fn a_link_leads_to_a_page_of_the_same_server() {
        let page = "/v1/statement/queued/1/y/2";
        for host in ["http://10.0.0.1:8080", "https://elsewhere.example.com"] {
            assert_eq!(
                path_of(&format!("{host}{page}?slug=a")).unwrap(),
                format!("{page}?slug=a")
            );
        }
        for bad in [
            "http://h/v1/query/1",
            "http://h/v1/statement/../query",
            "/v1/statement/1",
        ] {
            assert_eq!(path_of(bad), None, "{bad}");
        }
    }

    /// A flow plays a write: `TEST_TRINO_URL`, as the test of `tests/connectors.rs`.
    #[tokio::test]
    #[ignore = "needs a Trino: TEST_TRINO_URL"]
    async fn a_write_is_kept_and_counted() {
        let url = reqwest::Url::parse(&std::env::var("TEST_TRINO_URL").unwrap()).unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], url.port().unwrap()));
        let user = "pnex".to_string();
        let target = TrinoTarget::new(
            "127.0.0.1",
            addr,
            false,
            user,
            None,
            "memory.default".into(),
        )
        .unwrap();
        let time = Duration::from_secs(30);
        for (text, count) in [
            ("DROP TABLE IF EXISTS written", 0),
            ("CREATE TABLE written (a integer);", 0),
            ("INSERT INTO written VALUES 1, 2, 3", 3),
        ] {
            assert_eq!(target.write(text, time).await, Ok(count), "{text}");
        }
        assert!(target
            .write("INSERT INTO nowhere VALUES 1", time)
            .await
            .is_err());
        let rows = target
            .read("SELECT a FROM written ORDER BY a", None, time)
            .await;
        let rows: Vec<Vec<Value>> = rows.unwrap().rows.try_collect().await.unwrap();
        assert_eq!(json!(rows), json!([[1], [2], [3]]));
    }
}
