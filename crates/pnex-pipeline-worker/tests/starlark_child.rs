//! The worker binary in Starlark child mode (D1101): it runs a `call` step,
//! and a huge allocation stops this child under its memory limit.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn child() -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_pnex-pipeline-worker"))
        .env("PNEX_STARLARK_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the worker")
}

fn call(code: &str) -> serde_json::Value {
    serde_json::json!({
        "op": "call_rows", "code": code,
        "rows": [{ "a": "1" }, { "a": "2" }], "settings": {}, "timeout_ms": 5000
    })
}

#[test]
fn call_rows_runs_and_a_huge_allocation_stops_the_child() {
    let mut proc = child();
    let mut stdin = proc.stdin.take().unwrap();
    let mut stdout = BufReader::new(proc.stdout.take().unwrap());

    let ok = call("def handle(rows):\n    return [{\"n\": str(len(rows))}]\n");
    writeln!(stdin, "{ok}").unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["reply"], serde_json::json!({ "Ok": [{ "n": "2" }] }));
    assert!(reply["cpu_ns"].as_u64().is_some(), "{reply}");

    let bomb = call(
        "def handle(rows):\n    s = \"x\" * 1000000\n    return [{\"n\": \"\".join([s] * 8000000)}]\n",
    );
    writeln!(stdin, "{bomb}").unwrap();
    line.clear();
    assert_eq!(
        stdout.read_line(&mut line).unwrap(),
        0,
        "no reply expected: {line}"
    );
    let status = proc.wait().unwrap();
    assert!(!status.success(), "the child must die: {status:?}");
}
