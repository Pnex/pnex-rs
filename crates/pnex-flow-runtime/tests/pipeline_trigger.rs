//! Acceptance of `pnex-pipeline-trigger` in the real runtime against a live Valkey:
//! the events the server publishes reach the flow, filtered by pipeline and event (D1082).
//!
//! Gated on `PNEX_TEST_VALKEY_URL` (e.g. `redis://127.0.0.1:6379`, compose valkey,
//! set in CI): skips cleanly when absent.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pnex_core::pipelines::{
    pipeline_channel, PipelineEvent, PIPELINE_CAUGHT_UP, PIPELINE_RUN_FINISHED,
};

fn node(id: &str, on: &str, to: &str, org: i64) -> serde_json::Value {
    serde_json::json!({
        "id": id, "type": "pnex-pipeline-trigger", "z": "pnexflow1",
        "pipeline": "markets/histdata_m1", "on": on, "pnex_org_id": org, "wires": [[to]]
    })
}

fn debug(id: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "type": "debug", "z": "pnexflow1",
        "active": true, "tosidebar": true, "console": false,
        "complete": "true", "wires": []
    })
}

fn event(kind: &str, pipeline: &str, reference: &str) -> String {
    serde_json::to_string(&PipelineEvent {
        event: kind.into(),
        pipeline: pipeline.into(),
        payload: serde_json::json!({ "run": reference }),
        ts_ms: 5,
    })
    .unwrap()
}

#[test]
fn events_reach_the_flow_filtered_by_pipeline_and_event() {
    let Ok(valkey) = std::env::var("PNEX_TEST_VALKEY_URL") else {
        eprintln!("skip: PNEX_TEST_VALKEY_URL absent (no compose valkey)");
        return;
    };
    // Other runs and other tests must not hear this org.
    let org = 900_000 + i64::from(std::process::id());
    let flows = serde_json::json!([
        { "id": "pnexflow1", "type": "tab", "label": "pipelines", "pnex_flow_id": 1 },
        node("finished", "run_finished", "d_finished", org),
        node("caught", "caught_up", "d_caught", org),
        debug("d_finished"),
        debug("d_caught"),
    ]);
    let home = common::tmp_home("pipeline-trigger");
    let path = home.join("flows.json");
    std::fs::write(&path, flows.to_string()).unwrap();
    let rt = common::RuntimeProc::spawn_with_env(&path, &home, [("VALKEY_URL", valkey.as_str())]);
    rt.wait_for(
        |v| v.get("event").and_then(|e| e.as_str()) == Some("started"),
        Duration::from_secs(30),
    );

    // Nothing says when the subscription is live, and a missed frame is gone by design:
    // publish until it answers.
    let done = Arc::new(AtomicBool::new(false));
    let publisher = {
        let done = done.clone();
        let mut conn = redis::Client::open(valkey.as_str())
            .unwrap()
            .get_connection()
            .unwrap();
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                for frame in [
                    event(PIPELINE_RUN_FINISHED, "markets/other", "wrong-pipeline"),
                    event(PIPELINE_RUN_FINISHED, "markets/histdata_m1", "r-finished"),
                    event(PIPELINE_CAUGHT_UP, "markets/histdata_m1", "r-caught"),
                ] {
                    let _: () = redis::cmd("PUBLISH")
                        .arg(pipeline_channel(org))
                        .arg(frame)
                        .query(&mut conn)
                        .unwrap();
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        })
    };
    let from = |node: &'static str| {
        move |v: &serde_json::Value| {
            v.get("event").and_then(|e| e.as_str()) == Some("debug") && v["node_red"] == node
        }
    };
    let finished = rt.wait_for(from("d_finished"), Duration::from_secs(30));
    let caught = rt.wait_for(from("d_caught"), Duration::from_secs(30));
    done.store(true, Ordering::Relaxed);
    publisher.join().unwrap();

    let finished = finished["msg"].as_str().unwrap();
    assert!(finished.contains("r-finished"), "{finished}");
    assert!(
        finished.contains(PIPELINE_RUN_FINISHED),
        "topic: {finished}"
    );
    let caught = caught["msg"].as_str().unwrap();
    assert!(caught.contains("r-caught"), "{caught}");
    assert!(!format!("{finished}{caught}").contains("wrong-pipeline"));
}
