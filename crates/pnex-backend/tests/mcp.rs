//! MCP server (D245). Guards of the exposure table: every operation of the
//! spec is exposed or excluded with a reason, exactly once; nothing exposed
//! deletes, acts physically or speaks anything but JSON. Then a live run:
//! handshake, listing, calls with the caller's rights, secrets masked.
//!
//! The live test needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use std::collections::BTreeMap;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::mcp::exposure::{EXCLUDED, EXPOSED, EXTERNAL};
use serde_json::{json, Value};
use serial_test::serial;

/// operationId → (method, operation) of the generated spec.
fn operations() -> BTreeMap<String, (String, Value)> {
    let spec: Value = serde_json::from_str(&pnex_backend::openapi::spec_json()).unwrap();
    let mut ops = BTreeMap::new();
    for (_, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            if let Some(id) = op["operationId"].as_str() {
                ops.insert(id.to_string(), (method.clone(), op.clone()));
            }
        }
    }
    ops
}

#[test]
fn every_operation_is_exposed_or_excluded_once() {
    let ops = operations();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for id in EXPOSED
        .iter()
        .chain(EXCLUDED.iter().flat_map(|(_, ids)| ids.iter()))
    {
        *seen.entry(id).or_default() += 1;
    }
    let missing: Vec<_> = ops
        .keys()
        .filter(|id| !seen.contains_key(id.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "operations neither exposed nor excluded in pnex-api-contract/src/exposure.rs \
         (add each to EXPOSED, or to EXCLUDED under its reason): {missing:?}"
    );
    let stale: Vec<_> = seen.keys().filter(|id| !ops.contains_key(**id)).collect();
    assert!(stale.is_empty(), "not in the spec any more: {stale:?}");
    let twice: Vec<_> = seen.iter().filter(|(_, n)| **n > 1).collect();
    assert!(twice.is_empty(), "listed more than once: {twice:?}");
    for (reason, ids) in EXCLUDED {
        assert!(
            reason.contains(": ") && !ids.is_empty(),
            "bad exclusion `{reason}`"
        );
    }
}

#[test]
fn exposed_operations_are_safe_and_json() {
    let ops = operations();
    // Words of the writes the MCP never runs (D123, D144, D245).
    let forbidden = [
        "delete",
        "purge",
        "archive",
        "ota",
        "deploy",
        "stop",
        "restart",
        "rollback",
        "commands",
        "flash",
        "enroll",
        "enrollment",
        "secrets",
        "approve",
        "value",
    ];
    for id in EXPOSED {
        let (method, op) = &ops[*id];
        assert_ne!(method, "delete", "{id}: a DELETE is never exposed");
        assert!(
            method == "get" || !id.split('_').any(|w| forbidden.contains(&w)),
            "{id}: looks destructive or physical, exclude it with its reason"
        );
        let json_only = |content: &Value| {
            content
                .as_object()
                .is_none_or(|c| c.keys().all(|k| k == "application/json"))
        };
        assert!(
            json_only(&op["requestBody"]["content"]),
            "{id}: non-JSON request"
        );
        for (status, res) in op["responses"].as_object().unwrap() {
            if status.starts_with('2') {
                assert!(json_only(&res["content"]), "{id}: non-JSON answer");
            }
        }
    }
}

/// An exposed update says which state it was made on (D1569): a script or a second
/// tab never overwrites what it has not read.
#[test]
fn exposed_updates_say_what_they_read() {
    let spec: Value = serde_json::from_str(&pnex_backend::openapi::spec_json()).unwrap();
    let says = |name: &str| name.starts_with("expected_") || name == "base_version";
    let ops = operations();
    let blind: Vec<_> = EXPOSED
        .iter()
        .filter(|id| {
            let (method, op) = &ops[**id];
            let query = op["parameters"].as_array().into_iter().flatten();
            let schema = &op["requestBody"]["content"]["application/json"]["schema"]["$ref"];
            let body = schema
                .as_str()
                .and_then(|r| spec.pointer(r.trim_start_matches('#')))
                .and_then(|s| s["properties"].as_object());
            (method == "put" || method == "patch")
                && !query.filter_map(|p| p["name"].as_str()).any(says)
                && !body.is_some_and(|b| b.keys().any(|k| says(k)))
        })
        .collect();
    assert!(
        blind.is_empty(),
        "updates that overwrite blindly (take `item_revision::Expected`): {blind:?}"
    );
}

/// A script that read one of them writes nothing more by itself (D1530).
#[test]
fn outside_content_is_marked() {
    let mut seen = std::collections::BTreeSet::new();
    for op in EXTERNAL {
        assert!(EXPOSED.contains(op) && seen.insert(op), "{op}");
    }
    // What the assistant's untrusted tools read, as operations.
    for op in [
        "revisions_list",
        "mailboxes_messages_list",
        "cases_reads",
        "extension_missions_get",
        "media_search",
        "media_chunks_get",
        "navigations_get",
        "docs_text",
        "analysis_queries_get",
    ] {
        assert!(EXTERNAL.contains(&op), "{op}");
    }
}

struct Env {
    alice: String,
    bob: String,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let env = Env {
        alice: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000a",
            "alice",
            "alice@example.com",
        ),
        bob: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000b",
            "bob",
            "bob@example.com",
        ),
    };
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, env).await;
        },
    )
    .await;
}

async fn rpc(server: &axum_test::TestServer, token: &str, org: Option<i64>, msg: Value) -> Value {
    let mut req = server
        .post("/api/v1/mcp")
        .add_header("Authorization", format!("Bearer {token}"));
    if let Some(org) = org {
        req = req.add_header("X-Org-Id", org.to_string());
    }
    let res = req.json(&msg).await;
    assert_eq!(res.status_code(), 200, "{}", res.text());
    res.json()
}

/// Runs a script: what it printed, then the report (`trace`, `error`).
async fn execute(
    server: &axum_test::TestServer,
    token: &str,
    org: Option<i64>,
    script: &str,
) -> (String, Value) {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": "execute", "arguments": {"script": script}}});
    let r = rpc(server, token, org, msg).await;
    let texts = r["result"]["content"].as_array();
    let texts = texts.unwrap_or_else(|| panic!("{r}"));
    let text = |i: usize| texts[i]["text"].as_str().unwrap().to_string();
    let report: Value = serde_json::from_str(&text(texts.len() - 1)).unwrap();
    assert_eq!(r["result"]["isError"], !report["error"].is_null(), "{r}");
    let printed = if texts.len() > 1 {
        text(0)
    } else {
        String::new()
    };
    (printed.trim_end().to_string(), report)
}

#[tokio::test]
#[serial]
async fn scripts_run_with_the_callers_rights() {
    common::use_real_runtime();
    with_app(|server, env| async move {
        // No token: 401 before any JSON-RPC.
        let res = server.post("/api/v1/mcp").json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await;
        assert_eq!(res.status_code(), 401);

        // OAuth discovery probes these before the issuer's own URL: a 404,
        // never the SPA's index.html (a 200 that is not JSON aborts the client).
        for probe in [
            "/.well-known/oauth-authorization-server/auth/v1",
            "/.well-known/openid-configuration/auth/v1",
            "/.well-known/oauth-protected-resource",
        ] {
            assert_eq!(server.get(probe).await.status_code(), 404, "{probe}");
        }

        let init = rpc(&server, &env.alice, None, json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}})).await;
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(init["result"]["capabilities"]["tools"].is_object());

        let note = server
            .post("/api/v1/mcp")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        assert_eq!(note.status_code(), 202);

        let list = rpc(&server, &env.alice, None, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
        let tools = list["result"]["tools"].as_array().unwrap();
        let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["search", "execute"]);
        // Its cost does not grow with the API (D1526).
        assert!(list["result"].to_string().len() < 5_000);

        // A search answers signatures the caller may call.
        let ask = |query: &str| json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "search", "arguments": {"query": query}}});
        let found = rpc(&server, &env.alice, None, ask("create a dashboard widget")).await;
        let found = found["result"]["content"][0]["text"].as_str().unwrap();
        assert!(found.contains("pnex.call(\"viz_widgets_create\", args: {"), "{found}");
        let none = rpc(&server, &env.alice, None, ask("devices_delete")).await;
        assert!(!none.to_string().contains("pnex.call(\\\"devices_delete"), "{none}");

        // Alone in one org, the caller names none.
        let (org, _) = execute(&server, &env.alice, None,
            "return (await pnex.call('user_info_get')).orgs[0].id").await;
        let org: i64 = org.parse().unwrap();

        // The example that every client reads runs as written.
        let example = tools[1]["description"].as_str().unwrap().split('`').nth(1).unwrap();
        assert!(example.contains("pnex.call"), "{example}");
        let (out, report) = execute(&server, &env.alice, Some(org), example).await;
        assert_eq!(out, "[]", "{report}");

        // Writes and reads chain in one script; the trace counts them.
        let widget = json!({"name": "Gauge", "kind": "gauge", "config": widget_config()});
        let (out, report) = execute(&server, &env.alice, Some(org), &format!(
            "const body = {widget};
             await pnex.call('viz_widgets_create', {{ body }});
             try {{ await pnex.call('viz_widgets_create', {{ body }}) }} catch (e) {{ console.log(e.status) }}
             for (const n of [1, 2]) await pnex.call('viz_widgets_list', {{ kind: 'gauge' }});
             return (await pnex.call('viz_widgets_list', {{ kind: 'gauge' }})).count;")).await;
        assert_eq!(out, "400\n1", "{report}");
        let trace = report["trace"].as_array().unwrap();
        assert_eq!(trace.len(), 3, "{report}");
        assert!(!trace[0]["id"].is_null() && trace[1]["status"] == 400, "{report}");
        assert_eq!(trace[2], json!({"operation": "viz_widgets_list", "status": 200, "times": 3}));

        // A write gives the page of what it made; a widget has none.
        assert!(trace[0]["link"].is_null(), "{report}");
        let (id, report) = execute(&server, &env.alice, Some(org),
            "return (await pnex.call('docs_create', { body: { title: 'Linked' } })).id").await;
        let link = report["trace"][0]["link"].as_str().unwrap_or_default();
        assert!(link.ends_with(&format!("/pages?id={id}")), "{report}");

        // Bob is no member: the org is refused before any script.
        let theirs = rpc(&server, &env.bob, Some(org), common::mcp_call("viz_widgets_list", json!({}))).await;
        assert!(theirs["error"]["message"].as_str().unwrap().contains("not a member"), "{theirs}");

        // Secrets never reach the script.
        server
            .post("/api/v1/devices")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({"device_id": "esp-001", "predefined_device_name": "temp_sensor"}))
            .await;
        let (device, _) = execute(&server, &env.alice, Some(org),
            "return (await pnex.call('devices_list')).results[0]").await;
        let device: Value = serde_json::from_str(&device).unwrap();
        assert_eq!(device["device_id"], "esp-001", "{device}");
        assert!(device["device_token"].is_null() || device["device_token"] == "[redacted]", "{device}");

        // An excluded operation does not exist; an update tells the version it read.
        let (codes, _) = execute(&server, &env.alice, Some(org),
            "const codes = [];
             for (const [op, args] of [['devices_delete', { id: 1 }], ['ontology_objects_update', { id: 'x', body: {} }], ['pois_update', { id: 'x', body: {} }]])
               try { await pnex.call(op, args) } catch (e) { codes.push(e.code) }
             return codes.join(' ')").await;
        assert_eq!(codes, "mcp-operation-unknown mcp-version-required mcp-version-required");
        // The former tools are gone.
        let msg = json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
                         "params": {"name": "viz_widgets_list", "arguments": {}}});
        assert_eq!(rpc(&server, &env.alice, Some(org), msg).await["error"]["code"], -32602);

        // A route that replays in turn holds the router there too: it answers its own refusal.
        let (code, report) = execute(&server, &env.alice, Some(org),
            "try { await pnex.call('kits_folder_query', { body: { files: [] } }) } catch (e) { return e.code }").await;
        assert_eq!(code, "kit-folder-invalid", "{report}");

        // Limits: what was done before stays in the trace.
        let (_, report) = execute(&server, &env.alice, Some(org),
            "for (;;) try { await pnex.call('viz_widgets_list') } catch {}").await;
        assert_eq!(report["error"]["args"]["limit"], "calls", "{report}");
        assert_eq!(report["trace"][0]["times"], 200);
        let (_, report) = execute(&server, &env.alice, Some(org), "for (;;) {}").await;
        assert_eq!(report["error"]["args"]["limit"], "cpu", "{report}");

        // Once it read a document, a script proposes each of its writes (D1530).
        let api = |method: axum::http::Method, path: String, token: &str, body: Value| {
            server
                .method(method, &path)
                .add_header("Authorization", format!("Bearer {token}"))
                .add_header("X-Org-Id", org.to_string())
                .json(&body)
        };
        let post = axum::http::Method::POST;
        let doc: Value = api(post.clone(), "/api/v1/docs".into(), &env.alice, json!({"title": "Note"})).await.json();
        let (held, report) = execute(&server, &env.alice, Some(org), &format!(
            "await pnex.call('docs_get', {{ id: '{}' }});
             const held = [];
             for (const name of ['A', 'B']) held.push(await pnex.call('viz_widgets_create', {{ body: {{ ...{widget}, name }} }}));
             try {{ await pnex.call('profile_update', {{ expected_revision: 'x', body: {{}} }}) }} catch (e) {{ held.push(e.code) }}
             return held;", doc["id"].as_str().unwrap())).await;
        let held: Value = serde_json::from_str(&held).unwrap();
        assert!(held[0]["held"] == true && held[1]["held"] == true, "{held}");
        assert_eq!(held[2], "mcp-script-tainted", "{held}");
        assert_eq!(report["trace"][1]["status"], "proposed", "{report}");
        assert!(report["trace"][1]["link"].as_str().unwrap_or_default().ends_with("/proposals"), "{report}");
        let (count, _) = execute(&server, &env.alice, Some(org),
            "return (await pnex.call('viz_widgets_list')).count").await;
        assert_eq!(count, "1", "nothing written yet");
        // A person accepts one: it is written with their rights.
        let decision = format!("/api/v1/proposals/{}/decision", held[0]["proposal"].as_str().unwrap());
        let done = api(post.clone(), decision, &env.alice, json!({"decision": "accept"})).await;
        assert_eq!(done.status_code(), 200, "{}", done.text());
        let done: Value = done.json();
        assert_eq!(done["status"], "accepted", "{done}");
        let (names, _) = execute(&server, &env.alice, Some(org),
            "return (await pnex.call('viz_widgets_list')).results.map((w) => w.name).sort()").await;
        assert_eq!(names, "[\"A\",\"Gauge\"]");

        // Prompts are the org's skills with an active text (D1157), read with the caller's rights.
        let prompts = |token: &str| {
            let token = token.to_string();
            let server = &server;
            async move {
                rpc(server, &token, Some(org), json!({"jsonrpc": "2.0", "id": 5, "method": "prompts/list"})).await
            }
        };
        let created = server
            .post("/api/v1/instructions")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({"kind": "skill", "name": "company-card", "description": "Shape of a company card",
                          "body": "Search the company before you create it."}))
            .await;
        assert_eq!(created.status_code(), 201, "{}", created.text());
        let skill: Value = created.json();
        assert_eq!(prompts(&env.alice).await["result"]["prompts"], json!([]), "a draft is no prompt");
        let id = skill["id"].as_str().unwrap();
        let activated = server
            .post(&format!("/api/v1/instructions/{id}/activate"))
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({"number": 1, "expected_version": skill["version"]}))
            .await;
        assert!(activated.status_code().is_success(), "{}", activated.text());
        let listed = prompts(&env.alice).await;
        assert_eq!(listed["result"]["prompts"][0]["name"], "company-card", "{listed}");
        let got = rpc(&server, &env.alice, Some(org), json!({"jsonrpc": "2.0", "id": 6,
            "method": "prompts/get", "params": {"name": "company-card"}})).await;
        assert_eq!(
            got["result"]["messages"][0]["content"]["text"],
            "Search the company before you create it."
        );
        let missing = rpc(&server, &env.alice, Some(org), json!({"jsonrpc": "2.0", "id": 7,
            "method": "prompts/get", "params": {"name": "nope"}})).await;
        assert_eq!(missing["error"]["code"], -32602);

        // An org prompt lists its parameters as arguments and renders them as tagged data (D1174).
        let created = server
            .post("/api/v1/instructions")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({"kind": "prompt", "name": "intro-mail", "body": "Introduce us to {{company}}.",
                          "params": [{"name": "company", "type": "text", "description": "Who to write to"}]}))
            .await;
        assert_eq!(created.status_code(), 201, "{}", created.text());
        let prompt: Value = created.json();
        let activated = server
            .post(&format!("/api/v1/instructions/{}/activate", prompt["id"].as_str().unwrap()))
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({"number": 1, "expected_version": prompt["version"]}))
            .await;
        assert!(activated.status_code().is_success(), "{}", activated.text());
        let listed = prompts(&env.alice).await;
        let intro = listed["result"]["prompts"].as_array().unwrap().iter()
            .find(|p| p["name"] == "intro-mail").cloned().expect("listed");
        assert_eq!(intro["arguments"], json!([{"name": "company", "description": "Who to write to", "required": true}]));
        let got = rpc(&server, &env.alice, Some(org), json!({"jsonrpc": "2.0", "id": 8,
            "method": "prompts/get", "params": {"name": "intro-mail", "arguments": {"company": "<b>ACME</b>"}}})).await;
        let text = got["result"]["messages"][0]["content"]["text"].as_str().unwrap_or_default().to_string();
        assert!(text.ends_with("Introduce us to <param name=\"company\">&lt;b&gt;ACME&lt;/b&gt;</param>."), "{got}");
        let no_arg = rpc(&server, &env.alice, Some(org), json!({"jsonrpc": "2.0", "id": 9,
            "method": "prompts/get", "params": {"name": "intro-mail"}})).await;
        assert_eq!(no_arg["error"]["code"], -32602, "{no_arg}");
        let theirs = prompts(&env.bob).await;
        assert!(theirs["error"]["message"].as_str().unwrap().contains("HTTP 403"), "{theirs}");
    })
    .await;
}

fn widget_config() -> Value {
    json!({"type": "gauge", "title": "T",
           "source": [{"role": "primary", "metric": "m", "device_id": "d", "window": "1h"}],
           "options": {"unit": "C", "min": 0.0, "max": 50.0, "decimals": 1}})
}
