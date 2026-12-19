//! SV0 (live-monitoring.md): events per second one thread adds up, on sign-in events of
//! about 600 bytes from 10 000 accounts, with a point written per account and minute.
//!
//!   cargo run --release -p pnex-aggregate --example throughput

use std::time::Instant;

use pnex_aggregate::{Aggregator, Spec};
use serde_json::json;

const EVENTS: usize = 200_000;
const ROUNDS: i64 = 10;
const START: i64 = 1_797_674_400;

fn main() {
    let spec: Spec = serde_json::from_value(json!({
        "time": "@timestamp", "by": [{"name": "account", "field": "user.name"}], "step_secs": 60, "max_entities": 10_000,
        "measures": [
            {"name": "failures", "function": "count", "only": {"field": "event.outcome", "in": ["failure"]}},
            {"name": "bytes", "function": "sum", "field": "network.bytes"}
        ]
    }))
    .expect("spec");
    // Two seconds of traffic at 100 000 events per second, played again in other minutes.
    let events: Vec<Vec<u8>> = (0..EVENTS)
        .map(|i| {
            let at = chrono::DateTime::from_timestamp(START + (i / 100_000) as i64, 0).expect("time");
            json!({
                "@timestamp": at.to_rfc3339(),
                "event": {"category": ["authentication"], "action": "ssh_login", "kind": "event",
                          "outcome": if i % 20 == 0 { "failure" } else { "success" }},
                "user": {"name": format!("account-{}", i * 7919 % 10_000), "id": i, "domain": "corp.example.com"},
                "source": {"ip": format!("10.0.{}.{}", i % 250, i % 199), "port": 40_000 + i % 9_000},
                "host": {"name": format!("node-{}", i % 400), "os": {"family": "debian", "version": "13"}},
                "process": {"name": "sshd", "pid": i % 30_000},
                "network": {"bytes": i % 1500, "transport": "tcp"},
                "message": "Accepted publickey for the account from the address, port and key written in the fields of this event",
                "tags": ["datacenter", "linux", "production"]
            })
            .to_string()
            .into_bytes()
        })
        .collect();
    let size = events.iter().map(Vec::len).sum::<usize>() / EVENTS;
    for round in 0..ROUNDS {
        // A fresh position each time: the same minute is counted again.
        let mut a = Aggregator::new(spec.clone(), 0).expect("aggregator");
        let began = Instant::now();
        for e in &events {
            a.push(e, START + 60);
        }
        let pushed = began.elapsed();
        let points = a.close(START + 60).len();
        let closed = began.elapsed() - pushed;
        assert_eq!((a.stats().counted, points), (EVENTS as u64, 10_000));
        println!(
            "round {round}: {:>9.0} events/s, {size} bytes each, {points} rows closed in {closed:?}",
            EVENTS as f64 / pushed.as_secs_f64()
        );
    }
}
