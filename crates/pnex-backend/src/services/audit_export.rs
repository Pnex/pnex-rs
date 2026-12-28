//! The audit trail sent out (governance.md §2.6, D1580–D1582): to a SIEM over HTTP
//! or syslog, and one file a day into a bucket of the org. A person chooses each
//! destination; the worker only moves its position forward.

use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::connectors::ConnectorKind;
use pnex_core::err_codes;
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, QueryResult, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::services::connectors::{self, Payload, Target};
use crate::services::governance::{self, AUDIT_EXPORT_MAX, AUDIT_STREAMS};

/// Events of one HTTP or syslog send (D1580).
pub const BATCH: usize = 500;
/// Events reach the telemetry store late: only those older than this are sent.
const LAG_US: i64 = 5 * 60 * 1_000_000;
/// Period read at once by an HTTP or syslog destination.
const WINDOW_US: i64 = 3_600 * 1_000_000;
const DAY_US: i64 = 86_400 * 1_000_000;
const TICK: Duration = Duration::from_secs(60);

/// The body an HTTP destination sends (D1580).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// One JSON event per line (Graylog, Wazuh, Vector, Fluent Bit).
    Jsonl,
    /// One `{"event": …}` per line, for a Splunk HTTP Event Collector.
    SplunkHec,
    /// The `_bulk` body of Elastic and OpenSearch, `event_id` as the document id.
    ElasticBulk,
}

impl Format {
    fn wire(self) -> &'static str {
        match self {
            Self::Jsonl => "jsonl",
            Self::SplunkHec => "splunk_hec",
            Self::ElasticBulk => "elastic_bulk",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Self::Jsonl, Self::SplunkHec, Self::ElasticBulk]
            .into_iter()
            .find(|f| f.wire() == s)
    }
}

/// A destination of the audit trail, as read.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Destination {
    #[schema(value_type = String, format = "uuid")]
    pub id: Uuid,
    #[schema(value_type = String, format = "uuid")]
    pub connector_id: Uuid,
    pub connector_name: String,
    /// `rest`, `syslog` or `s3`: how the events leave.
    pub connector_kind: String,
    /// For a `rest` connector only.
    pub format: Option<Format>,
    /// Path on a `rest` connector.
    pub path: String,
    /// Events before this instant are sent (a bucket: the next day to write).
    #[schema(value_type = String, format = DateTime)]
    pub sent_until: chrono::DateTime<chrono::Utc>,
    pub sent: i64,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_sent_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Machine code of the last failure; `None` once a send works again.
    pub last_error: Option<String>,
}

/// A destination as written.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
pub struct DestinationInput {
    #[schema(value_type = String, format = "uuid")]
    pub connector_id: Uuid,
    /// Required for a `rest` connector, refused for the others.
    #[serde(default)]
    pub format: Option<Format>,
    /// Path on a `rest` connector, as `/services/collector/event` or `/audit/_bulk`.
    #[serde(default)]
    pub path: String,
}

#[derive(Debug)]
pub enum DestError {
    Invalid(&'static str),
    NotFound,
    Taken,
    Db(DbErr),
}

impl From<DbErr> for DestError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const SELECT: &str =
    "SELECT d.id, d.connector_id, c.name AS connector_name, c.kind AS connector_kind, \
    d.format, d.path, d.position_us, d.sent, d.last_sent_at, d.last_error \
    FROM audit_destinations d JOIN connectors c ON c.id = d.connector_id";

fn view(r: &QueryResult) -> Result<Destination, DbErr> {
    let position: i64 = r.try_get("", "position_us")?;
    Ok(Destination {
        id: r.try_get("", "id")?,
        connector_id: r.try_get("", "connector_id")?,
        connector_name: r.try_get("", "connector_name")?,
        connector_kind: r.try_get("", "connector_kind")?,
        format: r
            .try_get::<Option<String>>("", "format")?
            .as_deref()
            .and_then(Format::parse),
        path: r.try_get("", "path")?,
        sent_until: chrono::DateTime::from_timestamp_micros(position).unwrap_or_default(),
        sent: r.try_get("", "sent")?,
        last_sent_at: r.try_get("", "last_sent_at")?,
        last_error: r.try_get("", "last_error")?,
    })
}

pub async fn list<C: ConnectionTrait>(db: &C, org_id: i64) -> Result<Vec<Destination>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            &format!("{SELECT} WHERE d.org_id = $1 ORDER BY d.created_at"),
            vec![org_id.into()],
        ))
        .await?;
    rows.iter().map(view).collect()
}

/// A path of a REST connector: no host, query or way out of its base.
fn path_ok(p: &str) -> bool {
    p.starts_with('/')
        && p.len() <= 255
        && !p.contains("//")
        && !p.split('/').any(|s| s == "..")
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-~".contains(c))
}

/// Sends from now on: the download covers what came before (D1579).
pub async fn create<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    by: i64,
    input: &DestinationInput,
) -> Result<Destination, DestError> {
    let kind = db
        .query_one_raw(stmt(
            "SELECT kind FROM connectors WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), input.connector_id.into()],
        ))
        .await?
        .map(|r| r.try_get::<String>("", "kind"))
        .transpose()?
        .and_then(|k| ConnectorKind::parse(&k))
        .ok_or(DestError::Invalid("connector_id"))?;
    let now = chrono::Utc::now().timestamp_micros();
    let (format, path, position) = match kind {
        ConnectorKind::Rest => {
            let format = input.format.ok_or(DestError::Invalid("format"))?;
            if !path_ok(&input.path) {
                return Err(DestError::Invalid("path"));
            }
            (Some(format.wire()), input.path.as_str(), now)
        }
        ConnectorKind::Syslog | ConnectorKind::S3 => {
            if input.format.is_some() {
                return Err(DestError::Invalid("format"));
            }
            if !input.path.is_empty() {
                return Err(DestError::Invalid("path"));
            }
            // A bucket gets whole days: the first one is today.
            let position = match kind {
                ConnectorKind::S3 => now - now.rem_euclid(DAY_US),
                _ => now,
            };
            (None, "", position)
        }
        _ => return Err(DestError::Invalid("connector_id")),
    };
    let row = db
        .query_one_raw(stmt(
            "INSERT INTO audit_destinations (org_id, connector_id, format, path, position_us, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING RETURNING id",
            vec![
                org_id.into(),
                input.connector_id.into(),
                format.map(str::to_string).into(),
                path.into(),
                position.into(),
                by.into(),
            ],
        ))
        .await?
        .ok_or(DestError::Taken)?;
    let id: Uuid = row.try_get("", "id")?;
    governance::journal(
        org_id,
        by,
        "audit_destination_added",
        serde_json::json!({"destination_id": id.to_string(), "connector_id": input.connector_id.to_string()}),
    );
    get(db, org_id, id).await
}

pub async fn get<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
) -> Result<Destination, DestError> {
    let row = db
        .query_one_raw(stmt(
            &format!("{SELECT} WHERE d.org_id = $1 AND d.id = $2"),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(DestError::NotFound)?;
    Ok(view(&row)?)
}

pub async fn delete<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    by: i64,
    id: Uuid,
) -> Result<(), DestError> {
    let gone = db
        .execute_raw(stmt(
            "DELETE FROM audit_destinations WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(DestError::NotFound);
    }
    governance::journal(
        org_id,
        by,
        "audit_destination_removed",
        serde_json::json!({"destination_id": id.to_string()}),
    );
    Ok(())
}

/// One event as a syslog line (RFC 5424): facility 13 (log audit), severity 6.
pub fn syslog_line(at_us: i64, line: &str) -> String {
    let at = chrono::DateTime::from_timestamp_micros(at_us)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S%.6fZ");
    let stream = serde_json::from_str::<serde_json::Value>(line)
        .ok()
        .and_then(|v| v["stream"].as_str().map(str::to_string))
        .unwrap_or_else(|| "-".into());
    format!("<110>1 {at} pnex pnex - {stream} - {line}")
}

/// The HTTP body of a batch.
pub fn http_body(format: Format, events: &[(i64, String)]) -> String {
    let mut out = String::new();
    for (at, line) in events {
        match format {
            Format::Jsonl => out.push_str(line),
            Format::SplunkHec => {
                let event: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
                let wrapped = serde_json::json!({
                    "time": *at as f64 / 1e6,
                    "sourcetype": "pnex:audit",
                    "event": event,
                });
                out.push_str(&wrapped.to_string());
            }
            Format::ElasticBulk => {
                let id = serde_json::from_str::<serde_json::Value>(line)
                    .ok()
                    .and_then(|v| v["event_id"].as_str().map(str::to_string))
                    .unwrap_or_default();
                out.push_str(&serde_json::json!({"index": {"_id": id}}).to_string());
                out.push('\n');
                out.push_str(line);
            }
        }
        out.push('\n');
    }
    out
}

/// Cuts after `BATCH` events, never inside a group of one instant, so that the
/// position after a batch says exactly which events left.
pub fn batches(events: &[(i64, String)]) -> Vec<&[(i64, String)]> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < events.len() {
        let mut end = (start + BATCH).min(events.len());
        while end < events.len() && events[end].0 == events[end - 1].0 {
            end += 1;
        }
        out.push(&events[start..end]);
        start = end;
    }
    out
}

/// Every event of a period: a period that fills one read is read again in halves.
async fn read_all(
    ctx: &AppContext,
    org_id: i64,
    from: i64,
    to: i64,
) -> Result<Vec<(i64, String)>, &'static str> {
    let mut out = Vec::new();
    let mut todo = vec![(from, to)];
    while let Some((a, b)) = todo.pop() {
        let events = governance::read_events(ctx, org_id, a, b, &AUDIT_STREAMS)
            .await
            .map_err(|e| {
                tracing::info!(error = %e, "audit trail not read");
                err_codes::AUDIT_UNAVAILABLE
            })?
            .ok_or(err_codes::AUDIT_UNAVAILABLE)?;
        if events.len() >= AUDIT_EXPORT_MAX && b - a > 1 {
            let mid = a + (b - a) / 2;
            // The later half first on the stack: the earlier one comes out first.
            todo.push((mid, b));
            todo.push((a, mid));
            continue;
        }
        out.extend(events);
    }
    Ok(out)
}

struct Claimed {
    id: Uuid,
    org_id: i64,
    connector_id: Uuid,
    position: i64,
}

async fn claim(ctx: &AppContext) -> Result<Option<Claimed>, DbErr> {
    let row = ctx
        .db
        .query_one_raw(stmt(
            "UPDATE audit_destinations SET claimed_until = now() + interval '10 minutes' \
             WHERE id = (SELECT id FROM audit_destinations \
               WHERE claimed_until IS NULL OR claimed_until < now() \
               ORDER BY last_sent_at NULLS FIRST LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, org_id, connector_id, position_us",
            vec![],
        ))
        .await?;
    row.map(|r| {
        Ok(Claimed {
            id: r.try_get("", "id")?,
            org_id: r.try_get("", "org_id")?,
            connector_id: r.try_get("", "connector_id")?,
            position: r.try_get("", "position_us")?,
        })
    })
    .transpose()
}

/// Moves the position after a send that worked.
async fn advance(ctx: &AppContext, id: Uuid, position: i64, sent: usize) -> Result<(), DbErr> {
    ctx.db
        .execute_raw(stmt(
            "UPDATE audit_destinations SET position_us = $2, sent = sent + $3, \
             last_sent_at = now(), last_error = NULL WHERE id = $1",
            vec![id.into(), position.into(), (sent as i64).into()],
        ))
        .await?;
    Ok(())
}

/// One round of one destination; an error keeps the position, so the same events
/// leave again at the next round (at least once, D1580).
async fn run(
    ctx: &AppContext,
    d: &Claimed,
    ring: &crate::services::secrets::Keyring,
) -> Result<(), &'static str> {
    let until = chrono::Utc::now().timestamp_micros() - LAG_US;
    let kind = connector_kind(ctx, d).await?;
    if kind == ConnectorKind::S3 {
        let mut day = d.position;
        while day + DAY_US <= until {
            let events = read_all(ctx, d.org_id, day, day + DAY_US - 1).await?;
            deliver(ctx, ring, d.org_id, d.id, events, day + DAY_US).await?;
            day += DAY_US;
        }
        return Ok(());
    }
    let to = until.min(d.position + WINDOW_US);
    if to <= d.position {
        return Ok(());
    }
    let events = read_all(ctx, d.org_id, d.position, to).await?;
    deliver(ctx, ring, d.org_id, d.id, events, to).await
}

async fn connector_kind(ctx: &AppContext, d: &Claimed) -> Result<ConnectorKind, &'static str> {
    ctx.db
        .query_one_raw(stmt(
            "SELECT kind FROM connectors WHERE id = $1",
            vec![d.connector_id.into()],
        ))
        .await
        .ok()
        .flatten()
        .and_then(|r| r.try_get::<String>("", "kind").ok())
        .and_then(|k| ConnectorKind::parse(&k))
        .ok_or(err_codes::CONNECTOR_NOT_FOUND)
}

/// Sends the events of a destination read between its position and `to`, then moves
/// its position to `to`. For a bucket, the events are those of the day that starts at
/// its position, and `to` is the end of that day. Public for the tests, which have
/// no telemetry store.
pub async fn deliver(
    ctx: &AppContext,
    ring: &crate::services::secrets::Keyring,
    org_id: i64,
    id: Uuid,
    events: Vec<(i64, String)>,
    to: i64,
) -> Result<(), &'static str> {
    let row = ctx
        .db
        .query_one_raw(stmt(
            "SELECT connector_id, format, path, position_us FROM audit_destinations \
             WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await
        .ok()
        .flatten()
        .ok_or(err_codes::AUDIT_DESTINATION_NOT_FOUND)?;
    let get = |c: &str| row.try_get::<Option<String>>("", c).ok().flatten();
    let connector_id: Uuid = row
        .try_get("", "connector_id")
        .map_err(|_| err_codes::AUDIT_UNAVAILABLE)?;
    let position: i64 = row
        .try_get("", "position_us")
        .map_err(|_| err_codes::AUDIT_UNAVAILABLE)?;
    let format = get("format").as_deref().and_then(Format::parse);
    let path = get("path").unwrap_or_default();
    let db_err = |e: DbErr| {
        tracing::warn!(error = %e, "audit destination not updated");
        err_codes::AUDIT_UNAVAILABLE
    };
    match connectors::target(&ctx.db, ring, org_id, None, Some(connector_id)).await? {
        Target::S3(bucket) => {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            for (_, line) in &events {
                use std::io::Write;
                let _ = writeln!(gz, "{line}");
            }
            let bytes = gz.finish().map_err(|_| err_codes::AUDIT_UNAVAILABLE)?;
            let date = chrono::DateTime::from_timestamp_micros(position)
                .unwrap_or_default()
                .format("%Y-%m-%d");
            bucket
                .put(&format!("audit/{org_id}/{date}.jsonl.gz"), bytes)
                .await?;
            advance(ctx, id, to, events.len()).await.map_err(db_err)?;
        }
        Target::Rest(mut rest) => {
            let format = format.ok_or(err_codes::AUDIT_UNAVAILABLE)?;
            let url = rest.url(&path);
            for batch in batches(&events) {
                let body = http_body(format, batch);
                let res = rest
                    .send_payload(
                        reqwest::Method::POST,
                        url.clone(),
                        &[],
                        Some(Payload::Lines(&body)),
                    )
                    .await?;
                // `_bulk` answers 200 when some documents were refused.
                if format == Format::ElasticBulk {
                    let answer = connectors::body_up_to(res, 16 * 1024 * 1024)
                        .await?
                        .unwrap_or_default();
                    let refused = serde_json::from_slice::<serde_json::Value>(&answer)
                        .map(|v| v["errors"] == true)
                        .unwrap_or(true);
                    if refused {
                        return Err(err_codes::CONNECTOR_REST_STATUS);
                    }
                }
                let last = batch.last().map_or(position, |(at, _)| *at + 1);
                advance(ctx, id, last, batch.len()).await.map_err(db_err)?;
            }
            advance(ctx, id, to, 0).await.map_err(db_err)?;
        }
        Target::Syslog(syslog) => {
            for batch in batches(&events) {
                let lines: Vec<String> = batch.iter().map(|(at, l)| syslog_line(*at, l)).collect();
                syslog.send(&lines).await?;
                let last = batch.last().map_or(position, |(at, _)| *at + 1);
                advance(ctx, id, last, batch.len()).await.map_err(db_err)?;
            }
            advance(ctx, id, to, 0).await.map_err(db_err)?;
        }
        _ => return Err(err_codes::CONNECTOR_NOT_FOUND),
    }
    Ok(())
}

/// Runs every destination that waits, once each. Public for the tests.
pub async fn tick(ctx: &AppContext) -> Result<usize, DbErr> {
    // No vault, no secret of a connector: nothing can leave.
    let Some(ring) = crate::services::markets::keyring() else {
        return Ok(0);
    };
    let mut done = 0;
    while let Some(d) = claim(ctx).await? {
        let outcome = run(ctx, &d, ring).await;
        let error = outcome.err();
        let before: Option<String> = ctx
            .db
            .query_one_raw(stmt(
                "SELECT last_error FROM audit_destinations WHERE id = $1",
                vec![d.id.into()],
            ))
            .await?
            .and_then(|r| r.try_get("", "last_error").ok().flatten());
        // A failure, and its end, go to the governance journal once each.
        if before.as_deref() != error {
            governance::journal(
                d.org_id,
                0,
                if error.is_some() {
                    "audit_destination_failed"
                } else {
                    "audit_destination_recovered"
                },
                serde_json::json!({"destination_id": d.id.to_string(), "code": error}),
            );
        }
        ctx.db
            .execute_raw(stmt(
                "UPDATE audit_destinations SET claimed_until = now() + interval '1 minute', \
                 last_error = COALESCE($2, last_error), \
                 last_sent_at = COALESCE(last_sent_at, now()) WHERE id = $1",
                vec![d.id.into(), error.map(str::to_string).into()],
            ))
            .await?;
        done += 1;
    }
    Ok(done)
}

pub fn spawn(ctx: &AppContext) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            if let Err(e) = tick(&ctx).await {
                tracing::warn!(error = %e, "audit export round failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(at: i64, id: &str) -> (i64, String) {
        (
            at,
            format!(r#"{{"stream":"iam_decisions","event_id":"{id}","action":"x"}}"#),
        )
    }

    #[test]
    fn a_batch_never_cuts_one_instant() {
        let mut events: Vec<_> = (0..BATCH as i64 - 1).map(|i| ev(i, "a")).collect();
        events.extend((0..3).map(|_| ev(9_999, "b")));
        events.push(ev(10_000, "c"));
        let b = batches(&events);
        assert_eq!(
            b.iter().map(|b| b.len()).collect::<Vec<_>>(),
            vec![BATCH + 2, 1]
        );
        assert!(batches(&[]).is_empty());
    }

    #[test]
    fn each_format_says_what_its_tool_reads() {
        let events = [ev(1_500_000, "e1")];
        assert_eq!(
            http_body(Format::Jsonl, &events),
            format!("{}\n", events[0].1)
        );
        let hec: serde_json::Value =
            serde_json::from_str(http_body(Format::SplunkHec, &events).trim()).unwrap();
        assert_eq!(
            (hec["time"].as_f64(), &hec["event"]["event_id"]),
            (Some(1.5), &serde_json::json!("e1"))
        );
        let bulk = http_body(Format::ElasticBulk, &events);
        let lines: Vec<&str> = bulk.lines().collect();
        assert_eq!(lines[0], r#"{"index":{"_id":"e1"}}"#);
        assert_eq!(lines[1], events[0].1);
        assert!(bulk.ends_with('\n'));
        let line = syslog_line(1_500_000, &events[0].1);
        assert!(
            line.starts_with("<110>1 1970-01-01T00:00:01.500000Z pnex pnex - iam_decisions - {"),
            "{line}"
        );
    }

    #[test]
    fn a_path_stays_on_its_connector() {
        for ok in ["/services/collector/event", "/audit/_bulk", "/"] {
            assert!(path_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "services",
            "/a/../b",
            "/a?b=1",
            "//evil.example.com/x",
            "/a b",
        ] {
            assert!(!path_ok(bad), "{bad}");
        }
    }
}
