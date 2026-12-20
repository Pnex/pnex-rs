//! Predictive telemetry flow nodes (vision.md §3.10, roadmap P2.3):
//! `pnex-anomaly` (robust z / forecast band / changepoint) and
//! `pnex-forecast` (ETS-MSTL / linear trend, threshold breach ETA).
//!
//! Input contract (both nodes): one numeric series per `msg.topic` — a
//! scalar payload (booleans → 1/0), or the `key` field of an object
//! payload. Non-numeric input is rejected without panic. The algorithms are
//! pure ([`algo`]); windows and persistence live in [`series`].
//!
//! `msg.at` (Unix seconds) dates the value; without it, the value is of now.
//!
//! A payload that is a list is a history, not a value: it fills the windows and
//! gives no output ([`history_of`], live-monitoring.md D1395).

pub mod algo;
mod anomaly;
mod forecast;
pub mod series;

use pnex_flow_core::runtime::model::*;
use pnex_flow_core::{PnexFlowError, Result};
use serde::Deserialize;

/// Anti-stripping anchor referenced by the `pnex-flow-runtime` binary: keeps
/// this crate's `inventory` submissions at link time.
pub fn registered() {}

/// Deploy metadata stamped by the projection (series persistence key).
#[derive(Debug, Default, Deserialize)]
struct ArtifactMeta {
    #[serde(default)]
    pnex_node_id: String,
    #[serde(default)]
    pnex_flow_id: i64,
    #[serde(default)]
    pnex_org_id: i64,
}

/// Numeric value of a scalar (booleans → 1/0).
fn scalar_of(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        serde_json::Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// When a value was measured: `msg.at` in Unix seconds, else now.
fn time_of(at: Option<&Variant>) -> std::result::Result<f64, String> {
    let Some(at) = at else {
        return Ok(series::now_secs());
    };
    let at = serde_json::to_value(at).map_err(|e| e.to_string())?;
    at.as_f64()
        .filter(|t| t.is_finite())
        .ok_or_else(|| format!("msg.at : expected Unix seconds, got {at}"))
}

/// Topic and sample of an incoming message.
async fn read_input(node: &str, msg: &MsgHandle, key: &str) -> Result<(String, series::Sample)> {
    let m = msg.read().await;
    let t = time_of(m.get("at"))
        .map_err(|e| PnexFlowError::InvalidOperation(format!("{node} : {e}")))?;
    let topic = m
        .get("topic")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let payload = match m.get("payload") {
        Some(v) => serde_json::to_value(v).map_err(|e| {
            PnexFlowError::InvalidOperation(format!("{node} : payload not serializable : {e}"))
        })?,
        None => serde_json::Value::Null,
    };
    let value = match (&payload, key.is_empty()) {
        (serde_json::Value::Object(map), false) => {
            map.get(key).and_then(scalar_of).ok_or_else(|| {
                PnexFlowError::InvalidOperation(format!(
                    "{node} : payload field \"{key}\" is missing or not numeric"
                ))
            })?
        }
        (p, _) => scalar_of(p).ok_or_else(|| {
            let hint = if key.is_empty() {
                " (set the key field for object payloads)"
            } else {
                ""
            };
            PnexFlowError::InvalidOperation(format!("{node} : expected a numeric payload{hint}"))
        })?,
    };
    let sample = series::Sample {
        t,
        v: value,
        ..Default::default()
    };
    Ok((topic, sample))
}

/// The numbers of a history field: one, a list, or the text `1,2` of a `string_agg`.
fn numbers(v: Option<&serde_json::Value>) -> Option<Vec<f64>> {
    match v? {
        serde_json::Value::Array(a) => a.iter().map(|x| x.as_f64()).collect(),
        serde_json::Value::String(s) => s
            .split(',')
            .map(|x| x.trim().parse().ok().filter(|x: &f64| x.is_finite()))
            .collect(),
        one => Some(vec![one.as_f64()?]),
    }
}

/// D1395: the past samples by topic of rows `{topic, at, value}`, `at` in Unix seconds;
/// `at` and `value` are numbers, or two lists of the same length.
fn history_of(
    rows: &[serde_json::Value],
) -> std::result::Result<std::collections::BTreeMap<String, Vec<series::Sample>>, String> {
    let mut out = std::collections::BTreeMap::<String, Vec<series::Sample>>::new();
    for (i, row) in rows.iter().enumerate() {
        let bad = || format!("history row {i} : expected topic, at (Unix seconds) and value");
        let topic = row["topic"].as_str().ok_or_else(bad)?;
        let at = numbers(row.get("at")).ok_or_else(bad)?;
        let value = numbers(row.get("value")).ok_or_else(bad)?;
        if at.len() != value.len() {
            return Err(format!("history row {i} : at and value differ in length"));
        }
        let samples = at.into_iter().zip(value).map(|(t, v)| series::Sample {
            t,
            v,
            ..Default::default()
        });
        out.entry(topic.to_string()).or_default().extend(samples);
    }
    Ok(out)
}

/// Fills the windows when the payload is a history; `false` when it is a value.
async fn seeded(node: &str, msg: &MsgHandle, store: &series::SeriesStore) -> Result<bool> {
    let rows = match msg.read().await.get("payload") {
        Some(Variant::Array(rows)) => serde_json::to_value(rows),
        _ => return Ok(false),
    };
    let history = rows
        .map_err(|e| e.to_string())
        .and_then(|r| history_of(r.as_array().map_or(&[][..], Vec::as_slice)))
        .map_err(|e| PnexFlowError::InvalidOperation(format!("{node} : {e}")))?;
    for (topic, samples) in history {
        store.seed(&topic, samples).await;
    }
    Ok(true)
}

fn to_variant(node: &str, v: serde_json::Value) -> Result<Variant> {
    serde_json::from_value(v).map_err(|e| {
        PnexFlowError::InvalidOperation(format!("{node} : result not convertible : {e}")).into()
    })
}

/// Builds the port-0 envelope (the incoming msg, payload replaced) and one
/// fresh msg per extra `(port, value)`, all tagged with the series topic.
/// Ports beyond the artifact's wires array are skipped.
async fn envelopes(
    node: &str,
    msg: MsgHandle,
    topic: &str,
    detail: serde_json::Value,
    extra: Vec<(usize, serde_json::Value)>,
    port_count: usize,
) -> Result<smallvec::SmallVec<[Envelope; 4]>> {
    let mut out = smallvec::SmallVec::new();
    msg.write()
        .await
        .set("payload".to_string(), to_variant(node, detail)?);
    out.push(Envelope { port: 0, msg });
    for (port, value) in extra {
        if port >= port_count {
            continue;
        }
        let mut m = Msg::default();
        m.set("payload".to_string(), to_variant(node, value)?);
        if !topic.is_empty() {
            m.set("topic".to_string(), Variant::String(topic.to_string()));
        }
        out.push(Envelope {
            port,
            msg: MsgHandle::new(m),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_value_keeps_the_time_it_was_measured() {
        let read = |body: serde_json::Value| async move {
            let msg = MsgHandle::with_properties(serde_json::from_value(body).unwrap());
            read_input("n", &msg, "").await
        };
        let (topic, s) = read(json!({"topic": "a", "payload": 5, "at": 1_700_000_000}))
            .await
            .unwrap();
        assert_eq!((topic.as_str(), s.t, s.v), ("a", 1_700_000_000.0, 5.0));
        let (_, s) = read(json!({"payload": 5})).await.unwrap();
        assert!(series::now_secs() - s.t < 60.0);
        assert!(read(json!({"payload": 5, "at": "2026-01-01T00:00:00Z"}))
            .await
            .is_err());
        assert!(read(json!({"payload": 5, "at": null})).await.is_err());
    }

    #[test]
    fn a_history_is_read_by_row_by_list_and_as_a_sql_answer_writes_it() {
        let rows = [
            json!({"topic": "a", "at": 1, "value": 10.5}),
            json!({"topic": "a", "at": 2, "value": 11}),
            json!({"topic": "b", "at": [1, 2], "value": [3, 4]}),
            json!({"topic": "c", "at": "1,2", "value": "5.0, 6.5"}),
        ];
        let h = history_of(&rows).unwrap();
        let values = |t: &str| h[t].iter().map(|s| (s.t, s.v)).collect::<Vec<_>>();
        assert_eq!(values("a"), [(1.0, 10.5), (2.0, 11.0)]);
        assert_eq!(values("b"), [(1.0, 3.0), (2.0, 4.0)]);
        assert_eq!(values("c"), [(1.0, 5.0), (2.0, 6.5)]);
        for bad in [
            json!({"topic": "a", "at": "2026-01-01", "value": 1}),
            json!({"topic": "a", "at": [1, 2], "value": [1]}),
            json!({"topic": "a", "at": "1,2", "value": "1,NaN"}),
            json!({"at": 1, "value": 1}),
            json!(3),
        ] {
            assert!(history_of(&[bad]).is_err());
        }
        assert!(history_of(&[]).unwrap().is_empty());
    }
}
