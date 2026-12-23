//! `pnex-named-request` node acceptance (connectors.md D1165): `inject →
//! pnex-named-request → debug` against a canned backend (zero dep, std TcpListener).

mod common;

use std::time::Duration;

use common::start_canned_server;

/// Projected JSON flows (mirror of `to_red_flows_json`): inject →
/// pnex-named-request → debug.
fn flows(output: &str, on_error: &str) -> String {
    serde_json::json!([
        { "id": "pnexflow1", "type": "tab", "label": "named-request", "pnex_flow_id": 1 },
        {
            "id": "i1", "type": "inject", "z": "pnexflow1",
            "props": [{ "p": "payload" }],
            "repeat": "", "once": true, "onceDelay": 0.1,
            "payloadType": "json",
            "payload": "{\"project\":\"a/b\"}",
            "wires": [["h1"]]
        },
        {
            "id": "h1", "type": "pnex-named-request", "z": "pnexflow1",
            "params": { "project": "$msg.payload.project", "size": 3 },
            "after": "$msg.next",
            "output": output,
            "on_error": on_error,
            "pnex_node_id": "h1", "pnex_flow_id": 1, "pnex_version": 2, "pnex_org_id": 7,
            "wires": [["d1"]]
        },
        {
            "id": "d1", "type": "debug", "z": "pnexflow1",
            "active": true, "tosidebar": true, "console": false,
            "complete": "true", "wires": []
        }
    ])
    .to_string()
}

fn start(name: &str, flow: String, addr: &str) -> common::RuntimeProc {
    let home = common::tmp_home(name);
    let file = home.join("flows.json");
    std::fs::write(&file, flow).unwrap();
    let url = format!("http://{addr}/internal/flow/ontology");
    let rt = common::RuntimeProc::spawn_with_env(
        &file,
        &home,
        [
            ("PNEX_FLOW_ONTOLOGY_URL", url.as_str()),
            ("PNEX_FLOW_WRITE_TOKEN", "token"),
        ],
    );
    wait_started(&rt);
    rt
}

/// Waits for the runtime's `started` event.
fn wait_started(rt: &common::RuntimeProc) {
    rt.wait_for(
        |v| v.get("event").and_then(|e| e.as_str()) == Some("started"),
        Duration::from_secs(30),
    );
}

/// Waits for the debug event containing `needle`, returns its msg field.
fn wait_debug(rt: &common::RuntimeProc, needle: &str) -> String {
    let line = rt.wait_for(
        |v| {
            // A node status comes as a debug event without a message.
            v.get("event").and_then(|e| e.as_str()) == Some("debug")
                && v["msg"].as_str().is_some_and(|m| m.contains(needle))
        },
        Duration::from_secs(30),
    );
    line["msg"].as_str().unwrap_or_default().to_string()
}

#[test]
fn the_rows_replace_the_payload_and_the_runtime_names_only_its_node() {
    let (addr, requests) = start_canned_server(|_| {
        let body = r#"{"rows": [{"id": 41}, {"id": 42}], "truncated": true, "next": "k.n.c",
                       "status": 200, "duration_ms": 5}"#;
        (200, "application/json", body.to_string())
    });
    let rt = start("named-request", flows("array", "reject"), &addr);
    let msg = wait_debug(&rt, "k.n.c");
    assert!(msg.contains("42") && msg.contains("truncated"), "{msg}");

    let recs = requests.lock().expect("lock");
    let first = recs.first().expect("no request recorded");
    assert_eq!(
        (first.method.as_str(), first.path.as_str()),
        ("POST", "/internal/flow/named-request")
    );
    assert!(first
        .head
        .to_lowercase()
        .contains(pnex_core::flow::FLOW_TOKEN_HEADER));
    let body: serde_json::Value = serde_json::from_str(&first.body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "node": {"org_id": 7, "flow_id": 1, "version": 2, "node_id": "h1"},
            "params": {"project": "a/b", "size": 3}
        })
    );
}

#[test]
fn a_refusal_passed_through_says_why() {
    let (addr, _requests) = start_canned_server(|_| {
        let body = r#"{"code": "connector-rest-status", "args": null}"#;
        (422, "application/json", body.to_string())
    });
    let rt = start("named-request-refused", flows("each", "passthrough"), &addr);
    let msg = wait_debug(&rt, "connector-rest-status");
    assert!(msg.contains("error"), "{msg}");
}
