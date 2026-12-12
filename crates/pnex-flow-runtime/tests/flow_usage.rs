//! D1100: the runtime reports one `flow_usage` event per flow and window: the
//! CPU time of all its nodes, its function calls, and its functions' memory peak.

mod common;

use std::time::Duration;

#[test]
fn functions_report_usage_per_flow() {
    let home = common::tmp_home("flow_usage");
    let flows = home.join("flows.json");
    let flow = serde_json::json!([
        { "id": "pnexflow21", "type": "tab", "label": "usage", "pnex_flow_id": 21 },
        {
            "id": "i1", "type": "inject", "z": "pnexflow21", "props": [{ "p": "payload" }],
            "repeat": "0.2", "once": true, "onceDelay": 0.1, "payload": "x", "payloadType": "str",
            "x": 100, "y": 100, "wires": [["s1"]]
        },
        {
            "id": "s1", "type": "pnex-starlark", "z": "pnexflow21",
            "code": "def handle(inputs, msg):\n    return {\"payload\": [i * i for i in range(2000)]}\n",
            "x": 200, "y": 100, "wires": [[]]
        },
        { "id": "pnexflow22", "type": "tab", "label": "js", "pnex_flow_id": 22 },
        {
            "id": "i2", "type": "inject", "z": "pnexflow22", "props": [{ "p": "payload" }],
            "repeat": "0.2", "once": true, "onceDelay": 0.1, "payload": "x", "payloadType": "str",
            "x": 100, "y": 100, "wires": [["f1"]]
        },
        {
            "id": "f1", "type": "function", "z": "pnexflow22",
            "func": "let s = 0; for (let i = 0; i < 20000; i++) { s += i; } msg.payload = s; return msg;",
            "outputs": 1, "x": 200, "y": 200, "wires": [[]]
        },
        { "id": "pnexflow23", "type": "tab", "label": "no function", "pnex_flow_id": 23 },
        {
            "id": "i3", "type": "inject", "z": "pnexflow23", "props": [{ "p": "payload" }],
            "repeat": "0.05", "once": true, "onceDelay": 0.1, "payload": "x", "payloadType": "str",
            "x": 100, "y": 100, "wires": [["c1"]]
        },
        // `debug`, not `change`: the runtime allowlist (SEC-1) drops `change`.
        { "id": "c1", "type": "debug", "z": "pnexflow23", "active": true, "tosidebar": true,
          "console": false, "complete": "payload", "x": 200, "y": 100, "wires": [] },
    ]);
    std::fs::write(&flows, flow.to_string()).unwrap();

    let rt =
        common::RuntimeProc::spawn_with_env(&flows, &home, [("PNEX_FLOW_USAGE_WINDOW_S", "2")]);
    // One wait keeps the first matching line of each flow: `wait_for` drops
    // the lines it skips, and flows print in any order within a window.
    let seen = std::cell::RefCell::new(std::collections::HashMap::new());
    rt.wait_for(
        |v| {
            let wanted = v["event"] == "flow_usage"
                && match v["flow"].as_i64() {
                    Some(21) => v["calls"].as_u64().unwrap_or(0) >= 4,
                    // The JS node reads its heap on its first call, then once a minute.
                    Some(22) => v.get("mem_peak_bytes").is_some(),
                    Some(23) => true,
                    _ => false,
                };
            let mut seen = seen.borrow_mut();
            if wanted {
                seen.entry(v["flow"].as_i64().unwrap())
                    .or_insert_with(|| v.clone());
            }
            seen.len() == 3
        },
        Duration::from_secs(30),
    );
    let seen = seen.into_inner();

    let ev = &seen[&21];
    assert_eq!(ev["window_s"], 2);
    assert!(ev["cpu_ms"].as_f64().unwrap() > 0.0, "{ev}");
    // Starlark reports its heap on each call: the peak is always there.
    assert!(ev["mem_peak_bytes"].as_u64().unwrap() > 0, "{ev}");

    let ev = &seen[&22];
    assert!(ev["calls"].as_u64().unwrap() > 0, "{ev}");
    assert!(ev["mem_peak_bytes"].as_u64().unwrap() > 0, "{ev}");

    // A flow without functions still counts the CPU of its nodes.
    let ev = &seen[&23];
    assert_eq!(ev["calls"], 0, "{ev}");
    assert!(ev["cpu_ms"].as_f64().unwrap() > 0.0, "{ev}");
    assert!(ev.get("mem_peak_bytes").is_none(), "{ev}");
}
