//! ClickHouse connectors (connectors.md D1632), by the HTTP interface of the server:
//! its `readonly` setting refuses every write, a second statement, a change of that
//! setting, and the functions that reach another address.

use std::net::SocketAddr;
use std::time::Duration;

use bytes::{Buf, Bytes, BytesMut};
use futures_util::stream::{self, BoxStream};
use futures_util::{Stream, StreamExt, TryStreamExt};
use pnex_core::err_codes;
use pnex_core::named_query::ParamKind;
use serde_json::{json, Value};

use super::connectors::{Refusal, CONNECT_TIMEOUT};
use super::outside_rows::{check_names, Rows};

/// One row waits whole in memory.
const ROW_MAX_BYTES: usize = 64 * 1024 * 1024;

/// An array per row after one of names; whole numbers keep their digits, and a date
/// with a time is in UTC, the form a cursor sends back.
const READ: &[(&str, &str)] = &[
    ("readonly", "1"),
    ("default_format", "JSONCompactEachRowWithNames"),
    ("output_format_json_quote_64bit_integers", "0"),
    ("output_format_json_validate_utf8", "1"),
    ("date_time_output_format", "iso"),
    ("date_time_input_format", "best_effort"),
    // An error after the first rows cuts the answer: it never looks like an end.
    ("http_write_exception_in_output_format", "0"),
];

pub(crate) struct ChTarget {
    client: reqwest::Client,
    url: reqwest::Url,
    username: String,
    password: String,
    database: String,
}

impl ChTarget {
    /// The name is kept for TLS; the socket goes to the checked address.
    pub(crate) fn new(
        host: &str,
        addr: SocketAddr,
        tls: bool,
        username: String,
        password: String,
        database: String,
    ) -> Result<Self, Refusal> {
        let scheme = if tls { "https" } else { "http" };
        let client = reqwest::Client::builder()
            .resolve(host, addr)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent("pnex-connector")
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

    async fn send(
        &self,
        text: String,
        settings: &[(&str, &str)],
        values: &[(ParamKind, Option<String>)],
        timeout: Duration,
    ) -> Result<reqwest::Response, Value> {
        let params: Vec<(String, String)> = values
            .iter()
            .enumerate()
            .map(|(i, (kind, v))| (format!("param_p{}", i + 1), parameter(*kind, v.as_deref())))
            .collect();
        let limit = timeout.as_secs().to_string();
        let answer = self
            .client
            .post(self.url.clone())
            .query(settings)
            .query(&[("max_execution_time", &limit)])
            .query(&params)
            .header("X-ClickHouse-User", &self.username)
            .header("X-ClickHouse-Key", &self.password)
            .header("X-ClickHouse-Database", &self.database)
            .timeout(timeout)
            .body(text)
            .send()
            .await
            .map_err(stopped)?;
        if answer.status().is_success() {
            return Ok(answer);
        }
        let code = answer
            .headers()
            .get("x-clickhouse-exception-code")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        tracing::info!(status = %answer.status(), ?code, "connector query refused");
        Err(json!({ "sqlstate": code }))
    }

    pub(crate) async fn ping(&self) -> Result<(), Refusal> {
        let text = "SELECT 1 AS x".to_string();
        match self.read(text, &[], CONNECT_TIMEOUT).await {
            Ok(_) => Ok(()),
            Err(_) => Err(err_codes::CONNECTOR_UNREACHABLE),
        }
    }

    pub(crate) async fn read(
        &self,
        text: String,
        values: &[(ParamKind, Option<String>)],
        timeout: Duration,
    ) -> Result<Rows<'static>, Value> {
        let answer = self.send(text, READ, values, timeout).await?;
        let body = stream::try_unfold(answer, |mut answer| async move {
            Ok(answer.chunk().await?.map(|bytes| (bytes, answer)))
        });
        let mut lines = lines(body.boxed()).boxed();
        let names: Vec<String> = lines
            .try_next()
            .await?
            .unwrap_or_default()
            .iter()
            .map(super::outside_rows::cell)
            .collect();
        check_names(&names)?;
        if names.is_empty() {
            return Err(json!({ "reason": "only_select" }));
        }
        Ok(Rows { names, rows: lines })
    }

    /// One write, and the rows it added.
    pub(crate) async fn write(
        &self,
        text: String,
        values: &[(ParamKind, Option<String>)],
        timeout: Duration,
    ) -> Result<u64, Value> {
        // The server answers once the work is done, its errors included.
        let answer = self
            .send(text, &[("wait_end_of_query", "1")], values, timeout)
            .await?;
        let summary = answer
            .headers()
            .get("x-clickhouse-summary")
            .and_then(|v| serde_json::from_slice::<Value>(v.as_bytes()).ok());
        Ok(summary
            .and_then(|s| s["written_rows"].as_str()?.parse().ok())
            .unwrap_or_default())
    }
}

/// The rows of an answer, one per line.
fn lines(
    body: BoxStream<'static, reqwest::Result<Bytes>>,
) -> impl Stream<Item = Result<Vec<Value>, Value>> {
    // `seen`: the bytes of `held` known to end no line.
    stream::try_unfold(
        (body, BytesMut::new(), 0),
        |(mut body, mut held, mut seen)| async move {
            loop {
                if let Some(at) = held[seen..].iter().position(|b| *b == b'\n') {
                    let line = held.split_to(seen + at);
                    held.advance(1);
                    seen = 0;
                    if line.is_empty() {
                        continue;
                    }
                    let row =
                        serde_json::from_slice(&line).map_err(|_| json!({ "reason": "answer" }))?;
                    return Ok(Some((row, (body, held, seen))));
                }
                seen = held.len();
                if seen > ROW_MAX_BYTES {
                    return Err(json!({ "reason": "row_too_large" }));
                }
                match body.try_next().await.map_err(stopped)? {
                    Some(bytes) => held.extend_from_slice(&bytes),
                    None if held.is_empty() => return Ok(None),
                    // Every line ends: a rest is the text of an error.
                    None => return Err(json!({ "reason": "answer" })),
                }
            }
        },
    )
}

fn stopped(e: reqwest::Error) -> Value {
    // The address carries the values of the query.
    let e = e.without_url();
    tracing::info!(error = %e, "connector query stopped");
    json!({ "reason": if e.is_timeout() { "timeout" } else { "stopped" } })
}

/// A value of `{pN:<type>}`: the server reads it as a field of a TSV.
fn parameter(kind: ParamKind, v: Option<&str>) -> String {
    let Some(v) = v else {
        return "\\N".into();
    };
    let utc = match kind {
        ParamKind::Timestamp => v.parse::<chrono::DateTime<chrono::Utc>>().ok(),
        _ => None,
    };
    match utc {
        Some(t) => t.format("%F %T%.6f").to_string(),
        None => v
            .replace('\\', "\\\\")
            .replace('\t', "\\t")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\0', "\\0"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read(parts: &[&'static str]) -> Result<Vec<Vec<Value>>, Value> {
        let parts: Vec<_> = parts.iter().map(|p| Ok(Bytes::from(*p))).collect();
        lines(stream::iter(parts).boxed()).try_collect().await
    }

    #[tokio::test]
    async fn rows_are_whole_or_the_read_fails() {
        let rows = read(&["[\"a\"]\n[1844674", "4073709551615]\n[\"x\\ny\"", "]\n"]).await;
        let rows = json!(rows.unwrap()).to_string();
        assert_eq!(rows, r#"[["a"],[18446744073709551615],["x\ny"]]"#);
        assert!(read(&["[\"a\"]\n[1"]).await.is_err());
        // An old server writes its error in a 200 answer and ends it well.
        assert!(read(&["[\"a\"]\n[1]\nCode: 395. DB::Exception: x\n"])
            .await
            .is_err());
    }

    #[test]
    fn a_value_is_one_field() {
        assert_eq!(
            parameter(ParamKind::Text, Some("a\\N\tb\n")),
            "a\\\\N\\tb\\n"
        );
        assert_eq!(parameter(ParamKind::Text, None), "\\N");
        let t = parameter(ParamKind::Timestamp, Some("2026-01-01T10:00:00+02:00"));
        assert_eq!(t, "2026-01-01 08:00:00.000000");
    }
}
