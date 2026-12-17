//! One process per flow (SEC-114) on the real binary: a flow that dies stops
//! alone and comes back, and no flow outlives the runtime.

mod common;

use std::time::{Duration, Instant};

fn flows() -> String {
    let mut nodes = Vec::new();
    for (id, payload) in [(1, "healthy"), (2, "victim")] {
        let tab = format!("pnexflow{id}");
        nodes.push(
            serde_json::json!({ "id": tab, "type": "tab", "label": tab, "pnex_flow_id": id }),
        );
        nodes.push(serde_json::json!({
            "id": format!("i{id}"), "type": "inject", "z": tab,
            "props": [{ "p": "payload" }], "repeat": "0.1", "once": false,
            "payload": payload, "payloadType": "str",
            "x": 100, "y": 100, "wires": [[format!("d{id}")]]
        }));
        nodes.push(serde_json::json!({
            "id": format!("d{id}"), "type": "debug", "z": tab, "active": true,
            "tosidebar": true, "console": false, "complete": "payload",
            "x": 200, "y": 100, "wires": []
        }));
    }
    serde_json::Value::Array(nodes).to_string()
}

/// Pid of the process of a flow, found by the file it runs.
fn pid_of(home: &std::path::Path, flow: i64) -> Option<i32> {
    let file = home.join(format!("flow-{flow}")).join("flow.json");
    let file = file.to_str().unwrap();
    std::fs::read_dir("/proc").unwrap().flatten().find_map(|e| {
        let pid = e.file_name().to_str()?.parse().ok()?;
        let cmdline = std::fs::read(e.path().join("cmdline")).ok()?;
        cmdline
            .split(|b| *b == 0)
            .any(|arg| arg == file.as_bytes())
            .then_some(pid)
    })
}

fn start(tag: &str) -> (std::path::PathBuf, common::RuntimeProc) {
    let home = common::tmp_home(tag);
    let file = home.join("flows.json");
    std::fs::write(&file, flows()).unwrap();
    let rt = common::RuntimeProc::spawn(&file, &home);
    rt.wait_for(
        |v| common::is_debug_with(v, "victim"),
        Duration::from_secs(30),
    );
    (home, rt)
}

#[test]
fn a_flow_that_dies_stops_alone_and_comes_back() {
    let (home, rt) = start("proc_crash");
    let healthy = pid_of(&home, 1).expect("process of flow 1");
    let victim = pid_of(&home, 2).expect("process of flow 2");
    unsafe { libc::kill(victim, libc::SIGKILL) };

    let error = rt.wait_for(|v| v["event"] == "flow_error", Duration::from_secs(10));
    assert_eq!(error["flow"], 2, "{error}");
    rt.wait_for(
        |v| v["event"] == "flow_started" && v["flow"] == 2,
        Duration::from_secs(10),
    );
    rt.wait_for(
        |v| common::is_debug_with(v, "victim"),
        Duration::from_secs(10),
    );
    rt.wait_for(
        |v| common::is_debug_with(v, "healthy"),
        Duration::from_secs(10),
    );
    assert_eq!(pid_of(&home, 1), Some(healthy), "flow 1 never restarted");
    assert_ne!(pid_of(&home, 2), Some(victim));
}

/// Fencing (D106): a worker that lost its orgs kills its runtime, and another
/// worker runs the flows at once.
#[test]
fn no_flow_outlives_the_runtime() {
    let (home, rt) = start("proc_orphan");
    unsafe { libc::kill(rt.child.id() as libc::pid_t, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_of(&home, 1).is_some() || pid_of(&home, 2).is_some() {
        assert!(Instant::now() < deadline, "a flow still runs");
        std::thread::sleep(Duration::from_millis(50));
    }
}
