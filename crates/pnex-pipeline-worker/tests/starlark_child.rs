//! The worker binary in child mode (D1101): it runs a `call` step,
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

fn call(lang: &str, code: &str) -> serde_json::Value {
    serde_json::json!({
        "op": "call_rows", "lang": lang, "code": code,
        "rows": [{ "a": "1" }, { "a": "2" }], "settings": {}, "timeout_ms": 5000
    })
}

#[test]
fn call_rows_runs_and_a_huge_allocation_stops_the_child() {
    let mut proc = child();
    let mut stdin = proc.stdin.take().unwrap();
    let mut stdout = BufReader::new(proc.stdout.take().unwrap());

    let ok = call(
        "starlark",
        "def handle(rows):\n    return [{\"n\": str(len(rows))}]\n",
    );
    writeln!(stdin, "{ok}").unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["reply"], serde_json::json!({ "Ok": [{ "n": "2" }] }));
    assert!(reply["cpu_ns"].as_u64().is_some(), "{reply}");

    let bomb = call(
        "starlark",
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

/// A Luau call answers on the same line protocol: what it prints stays out of it.
#[test]
fn luau_runs_and_cannot_write_the_reply() {
    let mut proc = child();
    let mut stdin = proc.stdin.take().unwrap();
    let mut stdout = BufReader::new(proc.stdout.take().unwrap());
    let mut ask = |code: &str| -> serde_json::Value {
        writeln!(stdin, "{}", call("luau", code)).unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let ok = ask("function handle(rows)\n  print('{\"reply\":{\"Ok\":[]},\"cpu_ns\":0}')\n  return {{ n = #rows }}\nend");
    assert_eq!(ok["reply"], serde_json::json!({ "Ok": [{ "n": 2 }] }));
    let big = ask("function handle(rows) return string.rep('x', 1e9) end");
    assert!(
        big["reply"]["Err"].as_str().unwrap().contains("memory"),
        "{big}"
    );
    // The child is still there for the next call.
    assert_eq!(
        ask("function handle(rows) return {} end")["reply"],
        serde_json::json!({ "Ok": [] })
    );
    drop(stdin);
    proc.wait().unwrap();
}
