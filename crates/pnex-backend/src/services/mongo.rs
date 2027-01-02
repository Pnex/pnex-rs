//! MongoDB connectors (connectors.md D1633), by the official driver. It looks names up
//! and follows a replica set by itself, so it never gets the network: it talks to a
//! socket of this process, whose other end goes to the checked address only.

use std::net::SocketAddr;
use std::time::Duration;

use bson::{spec::BinarySubtype, Bson, Document};
use futures_util::stream::BoxStream;
use futures_util::{StreamExt, TryStreamExt};
use mongodb::error::{Error, ErrorKind};
use mongodb::options::{ClientOptions, Credential, ServerAddress, ServerMonitoringMode};
use pnex_core::connectors::mongo::{MongoQuery, Node};
use pnex_core::err_codes;
use serde_json::{json, Map, Value};
use tokio::net::{TcpStream, UnixListener, UnixStream};
use tokio::task::JoinSet;

use super::connectors::{Refusal, CONNECT_TIMEOUT};
use super::outside_rows::Rows;

pub(crate) struct MongoTarget {
    pub(crate) host: String,
    pub(crate) addr: SocketAddr,
    pub(crate) tls: bool,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) database: String,
}

/// An open connection; its relay stops with it.
pub(crate) struct MongoConn {
    db: mongodb::Database,
    _relay: JoinSet<()>,
    _dir: tempfile::TempDir,
}

impl MongoTarget {
    /// Opens it and signs in.
    pub(crate) async fn connect(&self) -> Result<MongoConn, Refusal> {
        // An account lives in `admin`, or in the database it reads.
        let mut last = None;
        for source in ["admin", self.database.as_str()] {
            let conn = self.open(source).await?;
            let hello = bson::doc! { "ping": 1 };
            match conn.db.run_command(hello).await {
                Ok(_) => return Ok(conn),
                Err(e) => {
                    let sign_in = matches!(*e.kind, ErrorKind::Authentication { .. });
                    last = Some(e);
                    if !sign_in {
                        break;
                    }
                }
            }
        }
        tracing::info!(error = ?last, "mongodb connector failed");
        Err(err_codes::CONNECTOR_UNREACHABLE)
    }

    async fn open(&self, source: &str) -> Result<MongoConn, Refusal> {
        let failed = |e: std::io::Error| {
            tracing::error!(error = %e, "mongodb relay not opened");
            err_codes::CONNECTOR_UNREACHABLE
        };
        // A folder only this process opens.
        let dir = tempfile::tempdir().map_err(failed)?;
        let path = dir.path().join("s");
        let listener = UnixListener::bind(&path).map_err(failed)?;
        let (host, addr, tls) = (self.host.clone(), self.addr, self.tls);
        let mut relay = JoinSet::new();
        relay.spawn(async move {
            let mut open = JoinSet::new();
            while let Ok((near, _)) = listener.accept().await {
                let host = host.clone();
                open.spawn(async move {
                    if let Err(e) = carry(near, &host, addr, tls).await {
                        tracing::info!(error = %e, "mongodb connection ended");
                    }
                });
                while open.try_join_next().is_some() {}
            }
        });
        let options = ClientOptions::builder()
            .hosts(vec![ServerAddress::Unix { path }])
            .direct_connection(true)
            .credential(
                Credential::builder()
                    .username(self.username.clone())
                    .password(self.password.clone())
                    .source(source.to_string())
                    .build(),
            )
            .app_name("pnex-connector".to_string())
            .max_pool_size(1)
            .server_monitoring_mode(ServerMonitoringMode::Poll)
            .connect_timeout(CONNECT_TIMEOUT)
            .server_selection_timeout(CONNECT_TIMEOUT)
            .build();
        let client = mongodb::Client::with_options(options).map_err(|e| {
            tracing::info!(error = %e, "mongodb connector refused");
            err_codes::CONNECTOR_QUERY_INVALID
        })?;
        Ok(MongoConn {
            db: client.database(&self.database),
            _relay: relay,
            _dir: dir,
        })
    }
}

async fn carry(
    mut near: UnixStream,
    host: &str,
    addr: SocketAddr,
    tls: bool,
) -> std::io::Result<()> {
    let mut far = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await??;
    far.set_nodelay(true)?;
    if tls {
        let name = rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(std::io::Error::other)?;
        let tls = tokio_rustls::TlsConnector::from(super::mail::imap::tls_config());
        let mut far = tokio::time::timeout(CONNECT_TIMEOUT, tls.connect(name, far)).await??;
        tokio::io::copy_bidirectional(&mut near, &mut far).await?;
    } else {
        tokio::io::copy_bidirectional(&mut near, &mut far).await?;
    }
    Ok(())
}

impl MongoConn {
    async fn find(
        &self,
        collection: &str,
        stages: &[Node],
        timeout: Duration,
    ) -> Result<BoxStream<'static, Result<Document, Value>>, Value> {
        let mut pipeline = Vec::with_capacity(stages.len());
        for s in stages {
            match stage(s) {
                Some(Bson::Document(d)) => pipeline.push(d),
                _ => return Err(json!({ "reason": "value" })),
            }
        }
        let found = self
            .db
            .collection::<Document>(collection)
            .aggregate(pipeline)
            .max_time(timeout)
            .await
            .map_err(stopped)?;
        Ok(found.map_err(stopped).boxed())
    }

    /// The rows of the columns of `q`.
    pub(crate) async fn read(
        &self,
        q: &MongoQuery,
        stages: &[Node],
        timeout: Duration,
    ) -> Result<Rows<'static>, Value> {
        let found = self.find(&q.collection, stages, timeout).await?;
        let names = q.columns.clone();
        let rows = found.map_ok(move |d| names.iter().map(|n| at(&d, n)).collect());
        Ok(Rows {
            names: q.columns.clone(),
            rows: rows.boxed(),
        })
    }

    /// Every field of every document, a nested one as `customer.name`.
    pub(crate) async fn documents(
        &self,
        q: &MongoQuery,
        stages: &[Node],
        timeout: Duration,
    ) -> Result<BoxStream<'static, Result<Map<String, Value>, Value>>, Value> {
        let found = self.find(&q.collection, stages, timeout).await?;
        Ok(found
            .map_ok(|d| {
                let mut out = Map::new();
                flat(d, "", &mut out);
                out
            })
            .boxed())
    }
}

fn stopped(e: Error) -> Value {
    // The text of the server may quote the data: logs only.
    tracing::info!(error = %e, "connector query refused");
    match *e.kind {
        // MaxTimeMSExpired
        ErrorKind::Command(ref c) if c.code == 50 => json!({ "reason": "timeout" }),
        ErrorKind::Command(ref c) => json!({ "sqlstate": c.code.to_string() }),
        _ => json!({ "reason": "stopped" }),
    }
}

fn stage(n: &Node) -> Option<Bson> {
    Some(match n {
        Node::Object(_) if n.is_typed() => Bson::try_from(plain(n)).ok()?,
        Node::Object(o) => Bson::Document(
            o.iter()
                .map(|(k, v)| Some((k.clone(), stage(v)?)))
                .collect::<Option<_>>()?,
        ),
        Node::Array(a) => Bson::Array(a.iter().map(stage).collect::<Option<_>>()?),
        Node::Leaf(Value::Number(n)) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i32::try_from(i).map_or(Bson::Int64(i), Bson::Int32),
            (None, Some(f)) => Bson::Double(f),
            _ => return None,
        },
        Node::Leaf(Value::String(s)) => Bson::String(s.clone()),
        Node::Leaf(Value::Bool(b)) => Bson::Boolean(*b),
        Node::Leaf(_) => Bson::Null,
    })
}

fn plain(n: &Node) -> Value {
    match n {
        Node::Object(o) => o.iter().map(|(k, v)| (k.clone(), plain(v))).collect(),
        Node::Array(a) => a.iter().map(plain).collect(),
        Node::Leaf(v) => v.clone(),
    }
}

/// The value of `customer.name`: a field of that name, else a nested one.
fn at(d: &Document, path: &str) -> Value {
    if let Some(v) = d.get(path) {
        return value(v.clone());
    }
    match path.split_once('.') {
        Some((head, rest)) => match d.get(head) {
            Some(Bson::Document(d)) => at(d, rest),
            _ => Value::Null,
        },
        None => Value::Null,
    }
}

fn flat(d: Document, under: &str, out: &mut Map<String, Value>) {
    for (k, v) in d {
        match v {
            Bson::Document(d) if !d.is_empty() => flat(d, &format!("{under}{k}."), out),
            v => {
                out.insert(format!("{under}{k}"), value(v));
            }
        }
    }
}

/// A value as JSON, without the types JSON lacks: an id as its text, a date in UTC.
fn value(v: Bson) -> Value {
    match v {
        Bson::Double(f) => json!(f),
        Bson::String(s) | Bson::Symbol(s) | Bson::JavaScriptCode(s) => json!(s),
        Bson::Array(a) => a.into_iter().map(value).collect(),
        Bson::Document(d) => d.into_iter().map(|(k, v)| (k, value(v))).collect(),
        Bson::Boolean(b) => json!(b),
        Bson::Int32(i) => json!(i),
        Bson::Int64(i) => json!(i),
        Bson::ObjectId(id) => json!(id.to_hex()),
        Bson::DateTime(t) => chrono::DateTime::from_timestamp_millis(t.timestamp_millis())
            .map_or(Value::Null, |t| {
                json!(t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            }),
        // Its digits are kept; `NaN` and `Infinity` are texts.
        Bson::Decimal128(d) => {
            let text = d.to_string();
            text.parse::<serde_json::Number>()
                .map_or_else(|_| json!(text), Value::Number)
        }
        Bson::Binary(b) => match (b.subtype, uuid::Uuid::from_slice(&b.bytes)) {
            (BinarySubtype::Uuid, Ok(id)) => json!(id.to_string()),
            _ => {
                use base64::Engine;
                json!(base64::engine::general_purpose::STANDARD.encode(b.bytes))
            }
        },
        Bson::RegularExpression(r) => json!(r.pattern.to_string()),
        Bson::Timestamp(t) => chrono::DateTime::from_timestamp(t.time.into(), 0)
            .map_or(Value::Null, |t| {
                json!(t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            }),
        _ => Value::Null,
    }
}
