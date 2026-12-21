//! `pnex-outpost-read` node acceptance (it-operations.md D1500): `inject →
//! pnex-outpost-read → debug` against a canned backend.

mod common;

use std::time::Duration;

use common::start_canned_server;
use serde_json::json;

/// Runs one message through the node; gives the message after it and the body it sent.
fn play(name: &str, status: u16, answer: serde_json::Value) -> (String, serde_json::Value) {
    let (addr, requests) =
        start_canned_server(move |_| (status, "application/json", answer.to_string()));
    let flows = json!([
        { "id": "pnexflow1", "type": "tab", "label": "outpost", "pnex_flow_id": 1 },
        {
            "id": "i1", "type": "inject", "z": "pnexflow1", "props": [{ "p": "payload" }],
            "repeat": "", "once": true, "onceDelay": 0.1, "payloadType": "json",
            "payload": "{\"ns\":\"a\",\"id\":12}", "wires": [["h1"]]
        },
        {
            "id": "h1", "type": "pnex-outpost-read", "z": "pnexflow1",
            "params": { "namespace": "$msg.payload.ns" },
            "case_key": "$msg.payload.id", "case_title": "Ticket", "on_error": "passthrough",
            "pnex_node_id": "h1", "pnex_flow_id": 1, "pnex_version": 2, "pnex_org_id": 7,
            "wires": [["d1"]]
        },
        {
            "id": "d1", "type": "debug", "z": "pnexflow1", "active": true, "tosidebar": true,
            "console": false, "complete": "true", "wires": []
        }
    ]);
    let home = common::tmp_home(name);
    let file = home.join("flows.json");
    std::fs::write(&file, flows.to_string()).unwrap();
    let url = format!("http://{addr}/internal/flow/ontology");
    let rt = common::RuntimeProc::spawn_with_env(
        &file,
        &home,
        [
            ("PNEX_FLOW_ONTOLOGY_URL", url.as_str()),
            ("PNEX_FLOW_WRITE_TOKEN", "token"),
        ],
    );
    let line = rt.wait_for(
        |v| {
            v["event"].as_str() == Some("debug")
                && v["msg"].as_str().is_some_and(|m| m.contains("case_id"))
        },
        Duration::from_secs(30),
    );
    let recs = requests.lock().expect("lock");
    let first = recs.first().expect("no request recorded");
    assert_eq!(first.path, "/internal/flow/outpost-read");
    (
        line["msg"].as_str().unwrap().to_string(),
        serde_json::from_str(&first.body).unwrap(),
    )
}

#[test]
fn the_message_gets_the_rows_and_the_runtime_names_only_its_node() {
    let (msg, body) = play(
        "outpost-read",
        200,
        json!({ "state": "succeeded", "code": null, "case_id": "c-1", "read_id": "r-1",
                "proposal_id": null, "row_count": 1, "truncated": false, "rows": [{ "pod": "p-1" }] }),
    );
    assert!(msg.contains("p-1") && msg.contains("succeeded"), "{msg}");
    assert_eq!(
        body,
        json!({
            "node": { "org_id": 7, "flow_id": 1, "version": 2, "node_id": "h1" },
            "params": { "namespace": "a" }, "case_key": "12", "case_title": "Ticket"
        })
    );
}

#[test]
fn without_an_answer_the_message_goes_on_and_says_why() {
    let read = json!({ "state": "not_read", "code": "outpost-offline", "case_id": "c-1",
                       "read_id": null, "proposal_id": null, "row_count": null });
    let (msg, _) = play(
        "outpost-read-offline",
        422,
        json!({ "code": "outpost-offline", "read": read }),
    );
    assert!(
        msg.contains("not_read") && msg.contains("outpost-offline"),
        "{msg}"
    );
}
