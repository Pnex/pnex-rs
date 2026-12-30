//! At-least-once delivery of the flow events (flow-engine.md §3.12, D1294) on the real
//! binary: a flow killed while it is behind finishes every event after its restart. A
//! small server stands for the backend and keeps the events and the cursor.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::start_canned_server;
use pnex_core::flow_events::{FlowEvent, FlowEventsAck, FlowEventsReply, FlowEventsRequest};
use serde_json::{json, Value};

const EVENTS: i64 = 300;

#[derive(Default)]
struct Backend {
    cursor: i64,
    /// Event → times its flow reached the end.
    finished: BTreeMap<i64, u32>,
}

fn pid_of(home: &std::path::Path) -> Option<i32> {
    let file = home.join("flow-1").join("flow.json");
    std::fs::read_dir("/proc").unwrap().flatten().find_map(|e| {
        let pid = e.file_name().to_str()?.parse().ok()?;
        let cmdline = std::fs::read(e.path().join("cmdline")).ok()?;
        cmdline
            .split(|b| *b == 0)
            .any(|arg| arg == file.to_str().unwrap().as_bytes())
            .then_some(pid)
    })
}

#[test]
fn a_flow_killed_while_behind_finishes_every_event() {
    let state = Arc::new(Mutex::new(Backend::default()));
    let shared = state.clone();
    let (addr, _) = start_canned_server(move |req| {
        let ok = |v: Value| (200, "application/json", v.to_string());
        match req.path.rsplit('/').next().unwrap() {
            "read" => {
                let r: FlowEventsRequest = serde_json::from_str(&req.body).unwrap();
                let after = r.after.unwrap_or(shared.lock().unwrap().cursor);
                let next = (after + r.limit as i64).min(EVENTS);
                let events = (after + 1..=next)
                    .map(|position| FlowEvent {
                        position,
                        payload: json!({
                            "event": "dataset.committed", "dataset_id": "d", "dataset": "clean",
                            "reference": position.to_string(), "counts": {}, "ts_ms": 1
                        }),
                    })
                    .collect();
                ok(json!(FlowEventsReply {
                    events,
                    next,
                    more: next < EVENTS,
                    skipped: None
                }))
            }
            "ack" => {
                let a: FlowEventsAck = serde_json::from_str(&req.body).unwrap();
                let mut s = shared.lock().unwrap();
                for p in s.cursor + 1..=a.up_to {
                    assert!(
                        s.finished.contains_key(&p),
                        "{p} acknowledged, not finished"
                    );
                }
                s.cursor = s.cursor.max(a.up_to);
                ok(json!({}))
            }
            // The end of the flow, slower than the source.
            _ => {
                std::thread::sleep(Duration::from_millis(5));
                let body: Value = serde_json::from_str(&req.body).unwrap();
                let p = body["params"]["p"].as_str().unwrap().parse().unwrap();
                *shared.lock().unwrap().finished.entry(p).or_default() += 1;
                ok(json!({ "rows": [], "truncated": false, "status": 200, "duration_ms": 1 }))
            }
        }
    });

    let stamp = |id: &str, extra: Value| {
        let mut node = json!({
            "id": id, "z": "pnexflow1",
            "pnex_node_id": id, "pnex_flow_id": 1, "pnex_version": 1, "pnex_org_id": 7
        });
        node.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        node
    };
    // The script makes a new message: the event must wait for it too.
    let flows = json!([
        { "id": "pnexflow1", "type": "tab", "label": "durable", "pnex_flow_id": 1 },
        stamp("t", json!({ "type": "pnex-dataset-trigger", "dataset": "clean", "on": "committed", "wires": [["f"]] })),
        { "id": "f", "type": "function", "z": "pnexflow1", "outputs": 1, "wires": [["h"]],
          "func": "return { payload: { p: msg.payload.reference } };" },
        stamp("h", json!({ "type": "pnex-named-request", "params": { "p": "$msg.payload.p" },
                           "output": "array", "on_error": "reject", "wires": [[]] })),
    ]);
    let home = common::tmp_home("flow-events");
    let file = home.join("flows.json");
    std::fs::write(&file, flows.to_string()).unwrap();
    let (events, ontology) = (
        format!("http://{addr}/internal/flow/events"),
        format!("http://{addr}/internal/flow/ontology"),
    );
    let _rt = common::RuntimeProc::spawn_with_env(
        &file,
        &home,
        [
            ("PNEX_FLOW_EVENTS_URL", events.as_str()),
            ("PNEX_FLOW_ONTOLOGY_URL", ontology.as_str()),
            ("PNEX_FLOW_WRITE_TOKEN", "token"),
            // Nothing listens there: the wake-up is a help, never a need.
            ("VALKEY_URL", "redis://127.0.0.1:1"),
            ("IGGY_URL", "iggy://iggy:iggy@127.0.0.1:1"),
        ],
    );

    let until = |what: &str, done: &dyn Fn(&Backend) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(45);
        while !done(&state.lock().unwrap()) {
            let s = state.lock().unwrap();
            assert!(
                Instant::now() < deadline,
                "{what}: {} finished, cursor {}",
                s.finished.len(),
                s.cursor
            );
            drop(s);
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    until("half way", &|s| s.finished.len() as i64 >= EVENTS / 2);
    let pid = pid_of(&home).expect("process of the flow");
    unsafe { libc::kill(pid, libc::SIGKILL) };
    assert!(state.lock().unwrap().cursor < EVENTS, "killed while behind");
    until("all", &|s| {
        s.finished.len() as i64 == EVENTS && s.cursor == EVENTS
    });
    let s = state.lock().unwrap();
    let twice = s.finished.values().filter(|n| **n > 1).count();
    assert!(twice <= 100, "{twice} events came twice");
}

/// A `table_consumer` (pipelines.md D1241) on the real binary: the next page leaves only
/// once the flow finished the one before, and a flow killed gets its page again.
#[test]
fn a_table_is_read_one_finished_page_at_a_time() {
    const PAGES: i64 = 30;
    #[derive(Default)]
    struct Table {
        cursor: i64,
        /// Page → rows that reached the end of the flow.
        rows: BTreeMap<i64, u32>,
    }
    let state = Arc::new(Mutex::new(Table::default()));
    let shared = state.clone();
    let (addr, _) = start_canned_server(move |req| {
        let ok = |v: Value| (200, "application/json", v.to_string());
        let body: Value = serde_json::from_str(&req.body).unwrap();
        if req.path.ends_with("table-page") {
            let mut s = shared.lock().unwrap();
            if let Some(page) = body["finished"].as_i64() {
                let done = s.rows.get(&page).copied().unwrap_or(0);
                assert!(done >= 3, "page {page} finished after {done} rows");
                s.cursor = page;
            }
            let id = s.cursor + 1;
            let page = (id <= PAGES && body["last"] != true).then(|| {
                let rows: Vec<Value> = (0..3).map(|n| json!({ "p": id, "n": n })).collect();
                json!({ "id": id, "topic": "table.rows", "rows": rows })
            });
            return ok(json!({ "page": page, "behind": PAGES - s.cursor }));
        }
        std::thread::sleep(Duration::from_millis(10));
        let p = body["params"]["p"].as_str().unwrap().parse().unwrap();
        *shared.lock().unwrap().rows.entry(p).or_default() += 1;
        ok(json!({ "rows": [], "truncated": false, "status": 200, "duration_ms": 1 }))
    });
    let stamp = |id: &str, extra: Value| {
        let mut node = json!({
            "id": id, "z": "pnexflow1",
            "pnex_node_id": id, "pnex_flow_id": 1, "pnex_version": 1, "pnex_org_id": 7
        });
        node.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        node
    };
    let flows = json!([
        { "id": "pnexflow1", "type": "tab", "label": "table", "pnex_flow_id": 1 },
        stamp("t", json!({ "type": "pnex-table-consumer", "dataset": "series", "from": "now", "wires": [["f"]] })),
        { "id": "f", "type": "function", "z": "pnexflow1", "outputs": 1, "wires": [["h"]],
          "func": "return [msg.payload.map(r => ({ payload: { p: String(r.p) } }))];" },
        stamp("h", json!({ "type": "pnex-named-request", "params": { "p": "$msg.payload.p" },
                           "output": "array", "on_error": "reject", "wires": [[]] })),
    ]);
    let home = common::tmp_home("table-consumer");
    let file = home.join("flows.json");
    std::fs::write(&file, flows.to_string()).unwrap();
    let (events, ontology) = (
        format!("http://{addr}/internal/flow/events"),
        format!("http://{addr}/internal/flow/ontology"),
    );
    let _rt = common::RuntimeProc::spawn_with_env(
        &file,
        &home,
        [
            ("PNEX_FLOW_EVENTS_URL", events.as_str()),
            ("PNEX_FLOW_ONTOLOGY_URL", ontology.as_str()),
            ("PNEX_FLOW_WRITE_TOKEN", "token"),
            ("VALKEY_URL", "redis://127.0.0.1:1"),
            ("IGGY_URL", "iggy://iggy:iggy@127.0.0.1:1"),
        ],
    );
    let until = |what: &str, page: i64| {
        let deadline = Instant::now() + Duration::from_secs(45);
        while state.lock().unwrap().cursor < page {
            let cursor = state.lock().unwrap().cursor;
            assert!(Instant::now() < deadline, "{what}: cursor {cursor}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    until("half way", PAGES / 2);
    let pid = pid_of(&home).expect("process of the flow");
    unsafe { libc::kill(pid, libc::SIGKILL) };
    until("all", PAGES);
    let s = state.lock().unwrap();
    let twice = s.rows.values().filter(|n| **n > 3).count();
    assert!(twice <= 1, "{twice} pages came twice");
}
