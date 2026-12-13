//! `pnex-named-request` node acceptance (pipelines.md D1165): `inject →
//! pnex-named-request → debug` against a canned backend (zero dep, std TcpListener).

mod common;

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A request received by the canned server (for assertions).
#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    /// Raw request head (request line + headers).
    head: String,
    body: String,
}

/// Canned mini HTTP server: parses request line + Content-Length, answers
/// according to `responder`, records each request. No dep.
fn start_canned_server(
    responder: impl Fn(&RecordedRequest) -> (u16, &'static str, String) + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<RecordedRequest>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr").to_string();
    let requests: Arc<Mutex<Vec<RecordedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let responder = Arc::new(responder);
    let shared = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let shared = shared.clone();
            let responder = responder.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let mut raw = Vec::new();
                // Headers up to \r\n\r\n.
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let header_end = raw
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .map(|p| p + 4)
                    .unwrap_or(raw.len());
                let text = String::from_utf8_lossy(&raw).into_owned();
                let request_line = text.lines().next().unwrap_or_default();
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                let content_length =
                    text.to_ascii_lowercase()
                        .find("content-length:")
                        .and_then(|i| {
                            text[i + 15..]
                                .trim_start()
                                .chars()
                                .take_while(|c| c.is_ascii_digit())
                                .collect::<String>()
                                .parse::<usize>()
                                .ok()
                        });
                // Remaining body according to Content-Length.
                let mut body = raw[header_end..].to_vec();
                while let Some(target) = content_length {
                    if body.len() >= target {
                        break;
                    }
                    let Ok(n) = stream.read(&mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&buf[..n]);
                }
                let rec = RecordedRequest {
                    method,
                    path,
                    head: text[..header_end.min(text.len())].to_string(),
                    body: String::from_utf8_lossy(&body).into_owned(),
                };
                shared.lock().expect("lock").push(rec.clone());
                let (status, content_type, resp_body) = responder(&rec);
                let reason = match status {
                    200 => "OK",
                    404 => "Not Found",
                    _ => "Error",
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            });
        }
    });
    (addr, requests)
}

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
