//! SEC-67 regression pin on the real binary: an endless user loop in a
//! deployed function node is interrupted by its call budget, and the same
//! node keeps serving the next messages.

mod common;

use std::time::Duration;

#[test]
fn endless_loop_is_interrupted_and_node_keeps_running() {
    let home = common::tmp_home("fn_budget");
    let flows = home.join("flows.json");
    let flow = serde_json::json!([
        { "id": "pnexflow9", "type": "tab", "label": "budget", "pnex_flow_id": 9 },
        {
            "id": "b1", "type": "inject", "z": "pnexflow9",
            "props": [{ "p": "payload" }],
            "repeat": "1", "once": true,
            "payload": "x", "payloadType": "str",
            "x": 100, "y": 100, "wires": [["b2"]]
        },
        {
            "id": "b2", "type": "function", "z": "pnexflow9", "outputs": 1,
            "func": "globalThis.__n = (globalThis.__n || 0) + 1; if (globalThis.__n === 1) { while (true) {} } msg.payload = 'after:' + globalThis.__n; return msg;",
            "x": 200, "y": 100, "wires": [["b3"]]
        },
        {
            "id": "b3", "type": "debug", "z": "pnexflow9",
            "active": true, "tosidebar": true, "console": false,
            "complete": "payload", "x": 300, "y": 100, "wires": []
        }
    ]);
    std::fs::write(&flows, flow.to_string()).unwrap();

    let rt = common::RuntimeProc::spawn(&flows, &home);
    rt.wait_for(
        |v| common::is_debug_with(v, "after:"),
        Duration::from_secs(40),
    );
}

/// Audit 2026-12-05, finding 4: endless JS loops must not hold the tokio
/// workers. Three looping nodes on a two-worker runtime, and an
/// inject -> debug path that must keep its 0.5 s pace.
#[test]
fn endless_loops_do_not_stall_other_nodes() {
    let home = common::tmp_home("fn_busy");
    let flows = home.join("flows.json");
    let mut nodes = vec![
        serde_json::json!({ "id": "pnexflow10", "type": "tab", "label": "busy", "pnex_flow_id": 10 }),
        serde_json::json!({
            "id": "a1", "type": "inject", "z": "pnexflow10",
            "props": [{ "p": "payload" }], "repeat": "0.5", "once": true,
            "payload": "alive", "payloadType": "str", "x": 100, "y": 50, "wires": [["a2"]]
        }),
        serde_json::json!({
            "id": "a2", "type": "debug", "z": "pnexflow10", "active": true,
            "tosidebar": true, "console": false, "complete": "payload",
            "x": 200, "y": 50, "wires": []
        }),
    ];
    for i in 0..3 {
        nodes.push(serde_json::json!({
            "id": format!("l{i}"), "type": "inject", "z": "pnexflow10",
            "props": [{ "p": "payload" }], "repeat": "1", "once": true,
            "payload": "x", "payloadType": "str", "x": 100, "y": 100 + i * 50,
            "wires": [[format!("f{i}")]]
        }));
        nodes.push(serde_json::json!({
            "id": format!("f{i}"), "type": "function", "z": "pnexflow10", "outputs": 1,
            "func": "while (true) {}", "x": 200, "y": 100 + i * 50, "wires": [[]]
        }));
    }
    std::fs::write(&flows, serde_json::Value::Array(nodes).to_string()).unwrap();

    let rt = common::RuntimeProc::spawn_with_env(&flows, &home, [("TOKIO_WORKER_THREADS", "2")]);
    rt.wait_for(
        |v| common::is_debug_with(v, "alive"),
        Duration::from_secs(20),
    );
    // Let the loops start. At most ~5 lines are buffered meanwhile, so the
    // last waits only pass on lines that arrive live.
    std::thread::sleep(Duration::from_secs(2));
    for _ in 0..12 {
        rt.wait_for(
            |v| common::is_debug_with(v, "alive"),
            Duration::from_secs(3),
        );
    }
}

/// Audit 2026-12-05, finding 3 (SEC-104): `context.set` copies values out of
/// the QuickJS heap into the engine's context store. A script that stores
/// 10 MB under a new key per message must be refused past the store budget
/// (16 MiB), and keep running, instead of filling the worker's memory.
#[test]
fn context_set_is_refused_past_the_store_budget() {
    let home = common::tmp_home("fn_ctx_budget");
    let flows = home.join("flows.json");
    let flow = serde_json::json!([
        { "id": "pnexflow11", "type": "tab", "label": "ctx", "pnex_flow_id": 11 },
        {
            "id": "c1", "type": "inject", "z": "pnexflow11",
            "props": [{ "p": "payload" }], "repeat": "0.5", "once": true,
            "payload": "x", "payloadType": "str", "x": 100, "y": 100, "wires": [["c2"]]
        },
        {
            "id": "c2", "type": "function", "z": "pnexflow11", "outputs": 1,
            "func": "const n = (context.get('n') || 0) + 1; context.set('n', n); try { context.set('k' + n, 'x'.repeat(10e6)); msg.payload = 'stored:' + n; } catch (e) { msg.payload = 'refused:' + n + ':' + e; } return msg;",
            "x": 200, "y": 100, "wires": [["c3"]]
        },
        {
            "id": "c3", "type": "debug", "z": "pnexflow11", "active": true,
            "tosidebar": true, "console": false, "complete": "payload",
            "x": 300, "y": 100, "wires": []
        }
    ]);
    std::fs::write(&flows, flow.to_string()).unwrap();

    let rt = common::RuntimeProc::spawn(&flows, &home);
    rt.wait_for(
        |v| common::is_debug_with(v, "stored:1"),
        Duration::from_secs(40),
    );
    rt.wait_for(
        |v| common::is_debug_with(v, "refused:2:"),
        Duration::from_secs(10),
    );
    // The node keeps serving messages after a refusal.
    rt.wait_for(
        |v| common::is_debug_with(v, "refused:3:"),
        Duration::from_secs(10),
    );
}
