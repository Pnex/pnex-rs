//! Audit 2026-12-05 finding 2 (D1101): a Starlark call that asks for a huge
//! allocation in one builtin kills its child process only: the runtime and
//! the next calls keep running. In-process, the abort stopped the runtime.

mod common;

use std::time::Duration;

const CODE: &str = r#"
def handle(inputs, msg):
    if msg["payload"] == "bomb":
        s = "x" * 1000000
        return {"payload": "".join([s] * 8000000)}
    return {"payload": "ok:" + msg["payload"]}
"#;

#[test]
fn huge_allocation_kills_the_child_only() {
    let home = common::tmp_home("star_iso");
    let flows = home.join("flows.json");
    let inject = |id: &str, payload: &str, delay: f64, repeat: &str| {
        serde_json::json!({
            "id": id, "type": "inject", "z": "pnexflow11",
            "props": [{ "p": "payload" }], "repeat": repeat, "once": true, "onceDelay": delay,
            "payload": payload, "payloadType": "str", "x": 100, "y": 100, "wires": [["s1"]]
        })
    };
    let flow = serde_json::json!([
        { "id": "pnexflow11", "type": "tab", "label": "isolation", "pnex_flow_id": 11 },
        inject("i1", "bomb", 0.1, ""),
        inject("i2", "fine", 2.0, "1"),
        {
            "id": "s1", "type": "pnex-starlark", "z": "pnexflow11",
            "code": CODE, "x": 200, "y": 100, "wires": [["d1"]]
        },
        {
            "id": "d1", "type": "debug", "z": "pnexflow11", "active": true,
            "tosidebar": true, "console": false, "complete": "payload",
            "x": 300, "y": 100, "wires": []
        },
    ]);
    std::fs::write(&flows, flow.to_string()).unwrap();

    let rt = common::RuntimeProc::spawn(&flows, &home);
    // The bomb runs at 0.1 s, the first fine message at 2 s.
    rt.wait_for(
        |v| common::is_debug_with(v, "ok:fine"),
        Duration::from_secs(30),
    );
}

/// A Luau function runs in a deployed flow; one that never ends stops at its
/// own time limit and the next messages still run.
#[test]
fn luau_runs_and_an_endless_call_stops_alone() {
    let home = common::tmp_home("luau_iso");
    let flows = home.join("flows.json");
    let code = "function handle(inputs, msg)\n  while msg.payload == 'loop' do end\n  return { payload = 'ok:' .. msg.payload }\nend";
    let inject = |id: &str, payload: &str, delay: f64, repeat: &str| {
        serde_json::json!({
            "id": id, "type": "inject", "z": "pnexflow12",
            "props": [{ "p": "payload" }], "repeat": repeat, "once": true, "onceDelay": delay,
            "payload": payload, "payloadType": "str", "x": 100, "y": 100, "wires": [["s1"]]
        })
    };
    let flow = serde_json::json!([
        { "id": "pnexflow12", "type": "tab", "label": "luau", "pnex_flow_id": 12 },
        inject("i1", "loop", 0.1, ""),
        inject("i2", "fine", 2.0, "1"),
        {
            "id": "s1", "type": "pnex-starlark", "language": "luau", "z": "pnexflow12",
            "code": code, "x": 200, "y": 100, "wires": [["d1"]]
        },
        {
            "id": "d1", "type": "debug", "z": "pnexflow12", "active": true,
            "tosidebar": true, "console": false, "complete": "payload",
            "x": 300, "y": 100, "wires": []
        },
    ]);
    std::fs::write(&flows, flow.to_string()).unwrap();
    let rt = common::RuntimeProc::spawn(&flows, &home);
    rt.wait_for(
        |v| common::is_debug_with(v, "ok:fine"),
        Duration::from_secs(30),
    );
}
