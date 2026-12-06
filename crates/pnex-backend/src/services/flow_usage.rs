//! Consumption of a flow's functions (flow-engine.md §3.9, D1100): CPU time,
//! calls and memory peak. The runtime sends one `flow_usage` per flow and
//! window on stdout; the supervisor checks and bounds it ([`accept`]), then
//! the flusher writes the points per org, in batches, to the O2 stream
//! `flow_usage`. The reads group by flow in one query.

use std::collections::HashMap;
use std::sync::Mutex;

use loco_rs::app::AppContext;
use serde_json::{json, Value};

use crate::services::openobserve::{
    ensure_org_credentials, provisioned_credentials, Client, OpenobserveSettings,
};

pub const STREAM: &str = "flow_usage";
/// Window of the reads, in days.
pub const WINDOW_DAYS: i32 = 7;
const FLUSH_SECS: u64 = 60;

/// Points waiting for the next flush: (org, event).
static PENDING: Mutex<Vec<(i64, Value)>> = Mutex::new(Vec::new());

/// Checks a runtime `flow_usage` line and turns it into the stored event.
/// `owners` maps the flows of this worker's artifact to their org: a flow
/// outside it is refused. Values are bounded: never negative, CPU at most
/// the window times the CPU count, memory at most `mem_max`.
pub fn accept(
    v: &Value,
    owners: &HashMap<i64, i64>,
    cpus: u64,
    mem_max: Option<u64>,
) -> Option<(i64, Value)> {
    let flow_id = v.get("flow")?.as_i64()?;
    let org_id = *owners.get(&flow_id)?;
    let window_s = v
        .get("window_s")?
        .as_u64()
        .filter(|w| (1..=3600).contains(w))?;
    let cpu_ms = v.get("cpu_ms")?.as_f64().filter(|c| c.is_finite())?;
    let cpu_ms = cpu_ms.clamp(0.0, (window_s * 1000 * cpus.max(1)) as f64);
    let calls = v.get("calls")?.as_u64()?;
    let mem = v
        .get("mem_peak_bytes")
        .and_then(Value::as_u64)
        .map(|m| mem_max.map_or(m, |max| m.min(max)));
    let mut event = json!({
        "_timestamp": chrono::Utc::now().timestamp_micros(),
        "flow_id": flow_id,
        "cpu_ms": cpu_ms,
        "calls": calls,
        "window_s": window_s,
    });
    if let Some(m) = mem {
        event["mem_peak_bytes"] = json!(m);
    }
    Some((org_id, event))
}

/// Queues an accepted point for the next flush.
pub fn push(org_id: i64, event: Value) {
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((org_id, event));
}

/// Writes the queued points every minute, one request per org.
pub fn spawn_flusher(ctx: &AppContext) {
    let Some(settings) = OpenobserveSettings::from_config(&ctx.config) else {
        return;
    };
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let client = Client::new(&settings);
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(FLUSH_SECS));
        loop {
            tick.tick().await;
            let points = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
            let mut per_org: HashMap<i64, Vec<Value>> = HashMap::new();
            for (org, e) in points {
                per_org.entry(org).or_default().push(e);
            }
            for (org_id, docs) in per_org {
                let written = async {
                    let creds = ensure_org_credentials(&db, &client, org_id).await?;
                    client
                        .ingest_json(&creds.o2_org, STREAM, &docs, &creds.email_passcode)
                        .await
                };
                if let Err(e) = written.await {
                    tracing::warn!(error = %e, org_id, "flow usage not recorded");
                }
            }
        }
    });
}

fn totals_sql(flow_id: Option<i64>) -> String {
    let filter = flow_id.map_or(String::new(), |id| format!(" WHERE flow_id = {id}"));
    format!(
        "SELECT flow_id, sum(cpu_ms) AS cpu_ms, sum(calls) AS calls, \
         max(mem_peak_bytes) AS mem_peak_bytes FROM \"{STREAM}\"{filter} GROUP BY flow_id"
    )
}

fn hourly_sql(flow_id: i64) -> String {
    format!(
        "SELECT _timestamp / 3600000000 AS hour, sum(cpu_ms) AS cpu_ms, \
         sum(calls) AS calls, max(mem_peak_bytes) AS mem_peak_bytes FROM \"{STREAM}\" \
         WHERE flow_id = {flow_id} GROUP BY hour ORDER BY hour"
    )
}

fn num(h: &Value, k: &str) -> Option<f64> {
    h.get(k).and_then(Value::as_f64)
}

fn totals_of(h: &Value, since: &str) -> pnex_core::FlowUsageTotals {
    let cpu_seconds = num(h, "cpu_ms").unwrap_or(0.0) / 1000.0;
    pnex_core::FlowUsageTotals {
        cpu_seconds,
        core_percent: cpu_seconds / f64::from(WINDOW_DAYS * 86_400) * 100.0,
        calls: num(h, "calls").unwrap_or(0.0) as i64,
        mem_peak_bytes: num(h, "mem_peak_bytes").map(|m| m as i64),
        since: since.to_string(),
    }
}

fn point_of(h: &Value) -> Option<pnex_core::FlowUsagePoint> {
    // Hours since the epoch: an integer bucket, no date format to parse.
    let hour = chrono::DateTime::from_timestamp(num(h, "hour")? as i64 * 3600, 0)?.to_rfc3339();
    Some(pnex_core::FlowUsagePoint {
        hour,
        cpu_seconds: num(h, "cpu_ms").unwrap_or(0.0) / 1000.0,
        calls: num(h, "calls").unwrap_or(0.0) as i64,
        mem_peak_bytes: num(h, "mem_peak_bytes").map(|m| m as i64),
    })
}

/// Runs one SQL read over the window. `None` = the org has no O2.
async fn search(ctx: &AppContext, org_id: i64, sql: &str) -> Option<(Vec<Value>, String)> {
    let settings = OpenobserveSettings::from_config(&ctx.config)?;
    let creds = provisioned_credentials(&ctx.db, org_id).await.ok()??;
    let end = chrono::Utc::now();
    let start = end - chrono::Duration::days(i64::from(WINDOW_DAYS));
    let page = Client::new(&settings)
        .search_logs(
            &creds.o2_org,
            sql,
            start.timestamp_micros(),
            end.timestamp_micros(),
            0,
            1000,
            &creds.email_passcode,
        )
        .await;
    match page {
        Ok(p) => Some((p.hits, start.to_rfc3339())),
        // No point yet: the stream does not exist.
        Err(e) if e.contains("not found") => Some((Vec::new(), start.to_rfc3339())),
        Err(e) => {
            // A read failure shows "no data", never fails the page.
            tracing::warn!(error = %e, org_id, "flow usage unreadable");
            None
        }
    }
}

/// 7-day totals of the org's flows, in one query. A flow without points is absent.
pub async fn totals_by_flow(
    ctx: &AppContext,
    org_id: i64,
) -> HashMap<i64, pnex_core::FlowUsageTotals> {
    let Some((hits, since)) = search(ctx, org_id, &totals_sql(None)).await else {
        return HashMap::new();
    };
    hits.iter()
        .filter_map(|h| Some((num(h, "flow_id")? as i64, totals_of(h, &since))))
        .collect()
}

/// Totals and hourly points of one flow.
pub async fn flow_usage(ctx: &AppContext, org_id: i64, flow_id: i64) -> pnex_core::FlowUsage {
    let totals = search(ctx, org_id, &totals_sql(Some(flow_id)))
        .await
        .and_then(|(hits, since)| hits.first().map(|h| totals_of(h, &since)));
    let points = match totals {
        Some(_) => search(ctx, org_id, &hourly_sql(flow_id))
            .await
            .map(|(hits, _)| hits.iter().filter_map(point_of).collect())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    pnex_core::FlowUsage {
        window_days: WINDOW_DAYS,
        totals,
        points,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owners() -> HashMap<i64, i64> {
        HashMap::from([(12, 3)])
    }

    #[test]
    fn accept_refuses_a_flow_outside_the_artifact_and_bad_lines() {
        let line = json!({"flow": 99, "cpu_ms": 1.0, "calls": 1, "window_s": 60});
        assert!(accept(&line, &owners(), 4, None).is_none());
        for bad in [
            json!({"flow": 12, "calls": 1, "window_s": 60}),
            json!({"flow": 12, "cpu_ms": 1.0, "calls": -1, "window_s": 60}),
            json!({"flow": 12, "cpu_ms": 1.0, "calls": 1, "window_s": 0}),
            json!({"flow": "12", "cpu_ms": 1.0, "calls": 1, "window_s": 60}),
        ] {
            assert!(accept(&bad, &owners(), 4, None).is_none(), "{bad}");
        }
    }

    #[test]
    fn accept_bounds_the_values_and_keeps_the_org() {
        let line = json!({"flow": 12, "cpu_ms": 1e12, "calls": 5, "window_s": 60,
                          "mem_peak_bytes": 1u64 << 40});
        let (org, e) = accept(&line, &owners(), 4, Some(1 << 30)).expect("accepted");
        assert_eq!(org, 3);
        assert_eq!(e["cpu_ms"], 240_000.0);
        assert_eq!(e["mem_peak_bytes"], 1u64 << 30);
        let neg = json!({"flow": 12, "cpu_ms": -5.0, "calls": 0, "window_s": 60});
        let (_, e) = accept(&neg, &owners(), 4, None).expect("accepted");
        assert_eq!(e["cpu_ms"], 0.0);
        assert!(e.get("mem_peak_bytes").is_none());
    }

    #[test]
    fn reads_group_by_flow_and_map_rows() {
        assert!(
            totals_sql(None).contains("GROUP BY flow_id") && !totals_sql(None).contains("WHERE")
        );
        assert!(totals_sql(Some(5)).contains("WHERE flow_id = 5"));
        let t = totals_of(
            &json!({"flow_id": 5, "cpu_ms": 604_800.0, "calls": 10}),
            "s",
        );
        assert_eq!(t.cpu_seconds, 604.8);
        assert!((t.core_percent - 0.1).abs() < 1e-9);
        assert_eq!(t.mem_peak_bytes, None);
        let p = point_of(&json!({"hour": 491_026, "cpu_ms": 500.0, "calls": 2,
                                 "mem_peak_bytes": 1024}))
        .expect("point");
        assert_eq!(p.hour, "2026-01-06T10:00:00+00:00");
        assert_eq!(p.mem_peak_bytes, Some(1024));
    }
}
