//! Elasticsearch and OpenSearch connectors (connectors.md D1635), by the part of their
//! HTTP interface they share. The paths are fixed and only read: no text of a request
//! reaches one that writes.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Duration;

use futures_util::stream::{self, BoxStream};
use futures_util::{StreamExt, TryStreamExt};
use pnex_core::connectors::search::{Search, SearchQuery};
use pnex_core::err_codes;
use reqwest::{Method, StatusCode};
use serde_json::{json, Map, Value};
use tokio::time::Instant;

use super::connectors::{Refusal, CONNECT_TIMEOUT};
use super::outside_rows::Rows;

const PAGE_ROWS: u64 = 1_000;
/// One page waits whole in memory; a page over it is asked again with fewer rows.
const PAGE_MAX_BYTES: usize = 64 * 1024 * 1024;
const TRIES: u32 = 5;
/// How long the server keeps the view between two pages.
const KEEP: &str = "5m";
/// Bytes of field names in one address.
const NAMES_MAX: usize = 3_000;

#[derive(Clone)]
pub(crate) struct SearchTarget {
    client: reqwest::Client,
    url: reqwest::Url,
    username: String,
    /// The password of `username`, or an API key without one.
    secret: Option<String>,
}

/// Where a column comes from.
#[derive(Clone, PartialEq)]
enum From {
    /// `_id`, `_index`: beside the document.
    Hit,
    /// An object, as the document holds it.
    Source,
    /// A value as the index knows it, with its type.
    Field(String),
}

/// One unchanging view of the indexes, closed with the read.
struct View {
    target: SearchTarget,
    id: String,
    /// The two servers name it in their own way.
    opensearch: bool,
}

impl SearchTarget {
    /// The name is kept for TLS; the socket goes to the checked address.
    pub(crate) fn new(
        host: &str,
        addr: SocketAddr,
        tls: bool,
        username: String,
        secret: Option<String>,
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
            secret,
        })
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, &str)],
        body: Option<&Value>,
        until: Instant,
    ) -> Result<Value, Value> {
        let mut url = self.url.clone();
        url.set_path(path);
        let mut tries = 0;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(json!({ "reason": "timeout" }));
            }
            let mut call = self
                .client
                .request(method.clone(), url.clone())
                .query(params)
                .timeout(left);
            call = match &self.secret {
                Some(key) if self.username.is_empty() => {
                    call.header("Authorization", format!("ApiKey {key}"))
                }
                Some(password) => call.basic_auth(&self.username, Some(password)),
                None => call,
            };
            if let Some(body) = body {
                call = call.json(body);
            }
            let mut answer = call.send().await.map_err(stopped)?;
            let status = answer.status();
            tries += 1;
            // Every call reads: a busy server is asked again.
            let busy = matches!(
                status,
                StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::BAD_GATEWAY
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::GATEWAY_TIMEOUT
            );
            if busy && tries < TRIES {
                tokio::time::sleep(Duration::from_millis(200) * tries).await;
                continue;
            }
            let mut bytes = Vec::new();
            while let Some(part) = answer.chunk().await.map_err(stopped)? {
                if bytes.len() + part.len() > PAGE_MAX_BYTES {
                    return Err(json!({ "reason": "row_too_large" }));
                }
                bytes.extend_from_slice(&part);
            }
            let answer = serde_json::from_slice::<Value>(&bytes);
            if status.is_success() {
                return answer.map_err(|_| json!({ "reason": "answer" }));
            }
            // The kind of the error, never its text: it can quote the data.
            let kind = answer.ok().and_then(|a| {
                let kind = a["error"]["root_cause"][0]["type"].as_str()?;
                let plain = kind.chars().all(|c| c.is_ascii_lowercase() || c == '_');
                plain.then(|| kind.to_string())
            });
            tracing::info!(%status, ?kind, "connector query refused");
            return Err(json!({ "status": status.as_u16(), "sqlstate": kind }));
        }
    }

    pub(crate) async fn ping(&self) -> Result<(), Refusal> {
        let until = Instant::now() + CONNECT_TIMEOUT;
        match self.call(Method::GET, "/", &[], None, until).await {
            Ok(_) => Ok(()),
            // A known account without the right to see the version of the server.
            Err(e) if e["status"] == 403 => Ok(()),
            Err(_) => Err(err_codes::CONNECTOR_UNREACHABLE),
        }
    }

    /// Where each column is, as the indexes say it.
    async fn columns(&self, q: &SearchQuery, until: Instant) -> Result<Vec<From>, Value> {
        // With the objects above each column: inside a nested one, a server gives nothing.
        // And what is under it: an object is only said with one of its fields.
        let mut names: Vec<String> = Vec::new();
        for c in q.columns.iter().filter(|c| !beside(c)) {
            let above = c.match_indices('.').map(|(i, _)| c[..i].to_string());
            for name in above.chain([c.clone(), format!("{c}.*")]) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        let mut known = Map::new();
        let mut rest = names.as_slice();
        while !rest.is_empty() {
            let mut bytes = 0;
            let fit = rest.iter().take_while(|n| {
                bytes += n.len() + 1;
                bytes <= NAMES_MAX
            });
            let (now, after) = rest.split_at(fit.count().max(1));
            rest = after;
            let path = format!("/{}/_field_caps", q.index);
            let fields = now.join(",");
            let params = [("fields", fields.as_str())];
            let answer = self.call(Method::GET, &path, &params, None, until).await?;
            if let Some(fields) = answer["fields"].as_object() {
                known.extend(fields.clone());
            }
        }
        let is = |name: &str, kind: &str| known.get(name).is_some_and(|t| t.get(kind).is_some());
        let mut out = Vec::with_capacity(q.columns.len());
        for c in &q.columns {
            let wrong = |reason: &str| Err(json!({ "reason": reason, "column": c }));
            if beside(c) {
                out.push(From::Hit);
                continue;
            }
            let types: Vec<&String> = match known.get(c).and_then(Value::as_object) {
                Some(t) => t.keys().filter(|k| *k != "unmapped").collect(),
                None => return wrong("column_unknown"),
            };
            if c.match_indices('.').any(|(i, _)| is(&c[..i], "nested")) {
                return wrong("column_nested");
            }
            let dates = types.iter().filter(|t| t.starts_with("date")).count();
            if is(c, "object") || is(c, "nested") {
                out.push(From::Source);
            } else if dates > 0 && dates < types.len() {
                // A date in one index and a text in another: no one form for both.
                return wrong("column_types");
            } else {
                let exact = types.iter().find(|t| **t == "date_nanos");
                let Some(kind) = exact.or(types.first()) else {
                    return wrong("column_unknown");
                };
                out.push(From::Field(kind.to_string()));
            }
        }
        Ok(out)
    }

    /// The documents of a search, a page at a time.
    async fn hits(
        &self,
        index: &str,
        search: Search,
        shown: Value,
        until: Instant,
    ) -> Result<BoxStream<'static, Result<Value, Value>>, Value> {
        let view = View::open(self, index, until).await?;
        let mut sort = search.sort;
        // OpenSearch counts the documents of each index from zero: without the name of
        // the index, two of them are equal and a page leaves one out.
        sort.extend([json!({ "_shard_doc": "asc" }), json!({ "_index": "asc" })]);
        let mut body = json!({ "sort": sort, "track_total_hits": false });
        if let (Value::Object(body), Value::Object(shown)) = (&mut body, shown) {
            body.extend(shown);
            body.extend(search.query.map(|q| ("query".to_string(), q)));
        }
        struct At {
            view: View,
            body: Value,
            held: VecDeque<Value>,
            left: u64,
            page: u64,
            end: bool,
        }
        let at = At {
            view,
            body,
            held: VecDeque::new(),
            left: search.size.unwrap_or(u64::MAX),
            page: PAGE_ROWS,
            end: false,
        };
        let rows = stream::try_unfold(at, move |mut at| async move {
            loop {
                if let Some(hit) = at.held.pop_front() {
                    return Ok(Some((hit, at)));
                }
                if at.end || at.left == 0 {
                    return Ok(None);
                }
                let size = at.page.min(at.left);
                at.body["size"] = json!(size);
                at.body["pit"] = json!({ "id": at.view.id, "keep_alive": KEEP });
                // Without it, a part of the index that fails is only counted.
                let whole = [("allow_partial_search_results", "false")];
                let target = &at.view.target;
                let answer = target
                    .call(Method::POST, "/_search", &whole, Some(&at.body), until)
                    .await;
                let mut answer = match answer {
                    Err(e) if e["reason"] == "row_too_large" && size > 1 => {
                        at.page = (size / 10).max(1);
                        continue;
                    }
                    answer => answer?,
                };
                if answer["timed_out"] == true {
                    return Err(json!({ "reason": "timeout" }));
                }
                if answer["_shards"]["failed"].as_u64() != Some(0) {
                    return Err(json!({ "reason": "answer" }));
                }
                if let Some(id) = answer["pit_id"].as_str() {
                    at.view.id = id.to_string();
                }
                let Value::Array(hits) = answer["hits"]["hits"].take() else {
                    return Err(json!({ "reason": "answer" }));
                };
                at.end = (hits.len() as u64) < size;
                at.left -= (hits.len() as u64).min(at.left);
                if let Some(last) = hits.last() {
                    at.body["search_after"] = last["sort"].clone();
                }
                at.held = hits.into();
            }
        });
        Ok(rows.boxed())
    }

    /// The columns of a search. `cursor`: the column that gives the order.
    pub(crate) async fn read(
        &self,
        q: &SearchQuery,
        mut search: Search,
        cursor: Option<&str>,
        timeout: Duration,
    ) -> Result<Rows<'static>, Value> {
        let until = Instant::now() + timeout;
        let from = self.columns(q, until).await?;
        let cursor = cursor.and_then(|c| q.columns.iter().position(|x| x == c));
        if let Some(i) = cursor {
            let From::Field(kind) = &from[i] else {
                return Err(json!({ "reason": "cursor_column" }));
            };
            let mut by = json!({ "order": "asc", "unmapped_type": kind });
            if kind == "date_nanos" {
                // Dates of two precisions are compared in the finer one.
                by["numeric_type"] = json!(kind);
            }
            search.sort = vec![json!({ q.columns[i].as_str(): by })];
        }
        let (mut fields, mut source) = (Vec::new(), Vec::new());
        for (name, from) in q.columns.iter().zip(&from) {
            match from {
                From::Hit => {}
                From::Source => source.push(json!(name)),
                From::Field(kind) => fields.push(match kind.as_str() {
                    "date" => json!({ "field": name, "format": "strict_date_optional_time" }),
                    "date_nanos" => {
                        json!({ "field": name, "format": "strict_date_optional_time_nanos" })
                    }
                    _ => json!(name),
                }),
            }
        }
        let source = match source.is_empty() {
            true => json!(false),
            false => json!(source),
        };
        let shown = json!({ "fields": fields, "_source": source });
        let hits = self.hits(&q.index, search, shown, until).await?;
        let names = q.columns.clone();
        let rows = hits.and_then(move |mut hit| {
            let row = names
                .iter()
                .zip(&from)
                .enumerate()
                .map(|(i, (name, from))| {
                    let value = match from {
                        From::Hit => hit[name.as_str()].take(),
                        From::Source => inside(&hit["_source"], name),
                        From::Field(_) => match hit["fields"][name.as_str()].take() {
                            Value::Array(mut a) if a.len() == 1 => a.remove(0),
                            v => v,
                        },
                    };
                    match cursor == Some(i) && value.is_array() {
                        true => Err(json!({ "reason": "cursor_column" })),
                        false => Ok(value),
                    }
                });
            std::future::ready(row.collect::<Result<Vec<_>, _>>())
        });
        Ok(Rows {
            names: q.columns.clone(),
            rows: rows.boxed(),
        })
    }

    /// The whole documents, each with its `_id`.
    pub(crate) async fn documents(
        &self,
        q: &SearchQuery,
        search: Search,
        timeout: Duration,
    ) -> Result<BoxStream<'static, Result<Map<String, Value>, Value>>, Value> {
        let until = Instant::now() + timeout;
        let hits = self.hits(&q.index, search, json!({}), until).await?;
        let rows = hits.map_ok(|mut hit| {
            let mut row = Map::from_iter([("_id".to_string(), hit["_id"].take())]);
            if let Value::Object(source) = hit["_source"].take() {
                row.extend(source);
            }
            row
        });
        Ok(rows.boxed())
    }
}

impl View {
    async fn open(target: &SearchTarget, index: &str, until: Instant) -> Result<Self, Value> {
        let keep = [("keep_alive", KEEP)];
        let path = format!("/{index}/_pit");
        let (answer, opensearch) = match target.call(Method::POST, &path, &keep, None, until).await
        {
            // OpenSearch has no such address; it says so without a kind of error.
            Err(e) if e["status"] == 400 && e["sqlstate"].is_null() => {
                let path = format!("/{index}/_search/point_in_time");
                let answer = target.call(Method::POST, &path, &keep, None, until).await?;
                (answer, true)
            }
            answer => (answer?, false),
        };
        let id = answer[if opensearch { "pit_id" } else { "id" }].as_str();
        Ok(Self {
            target: target.clone(),
            id: id.ok_or_else(|| json!({ "reason": "answer" }))?.to_string(),
            opensearch,
        })
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (target, id) = (self.target.clone(), std::mem::take(&mut self.id));
        let (path, body) = match self.opensearch {
            true => ("/_search/point_in_time", json!({ "pit_id": [id] })),
            false => ("/_pit", json!({ "id": id })),
        };
        // Best effort: the server closes it by itself after a few minutes.
        runtime.spawn(async move {
            let until = Instant::now() + CONNECT_TIMEOUT;
            let _ = target
                .call(Method::DELETE, path, &[], Some(&body), until)
                .await;
        });
    }
}

fn beside(column: &str) -> bool {
    matches!(column, "_id" | "_index")
}

/// `customer.address` in a document, which may also hold a key with a dot.
fn inside(v: &Value, path: &str) -> Value {
    if let Some(v) = v.get(path) {
        return v.clone();
    }
    let found = path.match_indices('.').find_map(|(i, _)| {
        let found = inside(v.get(&path[..i])?, &path[i + 1..]);
        (!found.is_null()).then_some(found)
    });
    found.unwrap_or_default()
}

fn stopped(e: reqwest::Error) -> Value {
    let e = e.without_url();
    tracing::info!(error = %e, "connector query stopped");
    json!({ "reason": if e.is_timeout() { "timeout" } else { "stopped" } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_is_found_by_its_path() {
        let v = json!({ "a": { "b": { "c": 1 } }, "x.y": { "z": 2 } });
        assert_eq!(inside(&v, "a.b"), json!({ "c": 1 }));
        assert_eq!(inside(&v, "x.y.z"), json!(2));
        assert_eq!(inside(&v, "a.c"), Value::Null);
    }
}
