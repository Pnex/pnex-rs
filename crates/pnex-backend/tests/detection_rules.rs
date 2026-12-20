//! Detection rules (detection-rules.md D1453-D1461): documents saved in versions, a Sigma
//! rule kept word for word, a try on one event, and what a machine may not do.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use loco_rs::testing::request::RequestConfigBuilder;
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

struct Api<'a> {
    server: &'a axum_test::TestServer,
    token: &'a str,
    org: i64,
}

impl Api<'_> {
    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let path = format!("/api/v1{path}");
        let req = match method {
            "GET" => self.server.get(&path),
            "POST" => self.server.post(&path),
            "PATCH" => self.server.patch(&path),
            "DELETE" => self.server.delete(&path),
            _ => unreachable!(),
        }
        .add_header("Authorization", format!("Bearer {}", self.token))
        .add_header("X-Org-Id", self.org.to_string());
        let res = if body.is_null() {
            req.await
        } else {
            req.json(&body).await
        };
        let text = res.text();
        (
            res.status_code().as_u16(),
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn save(&self, document: &str) -> (u16, Value) {
        self.call("POST", "/detection-rules", json!({ "document": document }))
            .await
    }
}

async fn personal_org(server: &axum_test::TestServer, token: &str) -> i64 {
    server
        .get("/api/v1/user-info")
        .add_header("Authorization", format!("Bearer {token}"))
        .await
        .json::<Value>()["orgs"][0]["id"]
        .as_i64()
        .unwrap()
}

const SIGMA: &str = "# kept as written\ntitle: Security log cleared\nauthor: A. Writer\n\
logsource:\n    product: windows\n    service: security\ndetection:\n    selection:\n        \
EventID: 1102\n    condition: selection\nlevel: high\ntags:\n    - attack.t1070.001\n";

#[tokio::test]
#[serial]
async fn detection_rules_are_versioned_documents() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let token = |n: &str, name: &str| {
        common::valid_token(
            &base,
            &format!("00000000-0000-0000-0000-00000000000{n}"),
            name,
            &format!("{name}@example.com"),
        )
    };
    let (alice, bob) = (token("a", "alice"), token("b", "bob"));
    loco_rs::testing::request::request_with_config::<App, _, _>(
        RequestConfigBuilder::new().build(),
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let api = Api {
                server: &server,
                token: &alice,
                org: personal_org(&server, &alice).await,
            };
            let other = Api {
                server: &server,
                token: &bob,
                org: personal_org(&server, &bob).await,
            };

            // A Sigma rule alone: wrapped, off, word for word.
            let (s, r) = api.save(SIGMA).await;
            assert_eq!(s, 201, "{r}");
            assert_eq!(r["key"], "security_log_cleared");
            assert_eq!(
                (&r["enabled"], &r["level"]),
                (&json!(false), &json!("high"))
            );
            assert_eq!(r["author"], "A. Writer");
            assert_eq!(r["source"], "windows / security");
            assert_eq!(r["tags"], json!(["attack.t1070.001"]));
            let off = r["document"].as_str().unwrap().to_string();
            assert!(off.contains("    # kept as written\n"), "{off}");
            let (s, e) = api.save(&off).await;
            assert_eq!((s, &e["error"]), (409, &json!("detection-rule-key-taken")));

            // Turned on: a second version, on the one that was read.
            let path = format!("/detection-rules/{}", r["id"].as_str().unwrap());
            let on = off.replace("enabled: false", "enabled: true");
            let change =
                |doc: &str, n: i32| json!({ "document": doc, "expected_version_number": n });
            let (s, v2) = api.call("PATCH", &path, change(&on, 1)).await;
            assert_eq!((s, &v2["enabled"]), (200, &json!(true)), "{v2}");
            let (s, e) = api.call("PATCH", &path, change(&off, 1)).await;
            assert_eq!(
                (s, &e["error"]),
                (409, &json!("detection-rule-version-conflict"))
            );
            let renamed = on.replace("security_log_cleared", "other");
            let (s, e) = api.call("PATCH", &path, change(&renamed, 2)).await;
            assert_eq!(s, 400);
            assert_eq!(e["errors"]["violations"][0]["code"], "immutable");
            let (_, all) = api
                .call("GET", &format!("{path}/versions"), Value::Null)
                .await;
            assert_eq!(all["count"], 2);
            let (_, first) = api
                .call("GET", &format!("{path}/versions/1"), Value::Null)
                .await;
            assert_eq!(first["document"], json!(off));

            // The list, and what it filters on.
            let mut more = SIGMA.replace("Security log cleared", "Odd login");
            more = more.replace("level: high", "level: low");
            assert_eq!(api.save(&more).await.0, 201);
            for (query, n) in [
                ("", 2),
                ("?level=high", 1),
                ("?enabled=true", 1),
                ("?enabled=false&level=high", 0),
                ("?search=LOGIN", 1),
                ("?search=windows", 2),
            ] {
                let (s, l) = api
                    .call("GET", &format!("/detection-rules{query}"), Value::Null)
                    .await;
                assert_eq!((s, &l["count"]), (200, &json!(n)), "{query} {l}");
            }

            // A try keeps nothing and says which fields are absent.
            let test = |doc: &str, event: Value| json!({ "document": doc, "event": event });
            let hit = test(&on, json!({ "EventID": 1102 }));
            let (s, t) = api.call("POST", "/detection-rules/test", hit).await;
            assert_eq!((s, &t["matched"]), (200, &json!(true)), "{t}");
            let miss = test(SIGMA, json!({ "event_id": 1102 }));
            let (_, t) = api.call("POST", "/detection-rules/test", miss).await;
            assert_eq!(
                (&t["matched"], &t["missing"]),
                (&json!(false), &json!(["EventID"]))
            );

            // Refused with its place and its reason.
            let wrong = SIGMA.replace("condition: selection", "condition: nothing");
            let (s, e) = api.save(&wrong).await;
            assert_eq!(
                (s, &e["error"]),
                (400, &json!("detection-rule-invalid")),
                "{e}"
            );
            assert_eq!(e["errors"]["violations"][0]["path"], "spec.rule");

            // Another org sees none of it (R1).
            let (_, l) = other.call("GET", "/detection-rules", Value::Null).await;
            assert_eq!(l["count"], 0);
            for (method, path) in [("GET", path.clone()), ("DELETE", path.clone())] {
                assert_eq!(other.call(method, &path, Value::Null).await.0, 404);
            }
            assert_eq!(other.call("PATCH", &path, change(&on, 2)).await.0, 404);

            // A model writes a draft; it neither turns a rule on nor changes one that is.
            let mcp = async |name: &str, args: Value| {
                let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": name, "arguments": args } });
                api.call("POST", "/mcp", msg).await.1.to_string()
            };
            let draft = on.replace("security_log_cleared", "by_a_model");
            let said = mcp(
                "detection_rules_create",
                json!({ "body": { "document": draft } }),
            )
            .await;
            assert!(said.contains("person_only"), "{said}");
            let off_again = json!({ "rule": v2["id"], "body": change(&off, 2) });
            let said = mcp("detection_rules_update", off_again).await;
            assert!(said.contains("person_only"), "{said}");
            let draft = off.replace("security_log_cleared", "by_a_model");
            let said = mcp(
                "detection_rules_create",
                json!({ "body": { "document": draft } }),
            )
            .await;
            assert!(
                said.contains("by_a_model") && !said.contains("person_only"),
                "{said}"
            );

            // Its own token on the route itself changes nothing to that.
            let own = common::mint_token(&common::TokenSpec {
                sub: "00000000-0000-0000-0000-00000000000a".into(),
                issuer: format!("{base}/auth/v1/"),
                audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
                ..Default::default()
            });
            let model = Api { token: &own, ..api };
            for (s, e) in [
                model
                    .save(&on.replace("security_log_cleared", "again"))
                    .await,
                model.call("PATCH", &path, change(&off, 2)).await,
            ] {
                assert_eq!(s, 400, "{e}");
                assert!(e.to_string().contains("person_only"), "{e}");
            }

            // Who may only read neither writes, tries nor deletes (R2).
            common::join_org(&server, &alice, &bob, api.org, "bob@example.com", "viewer").await;
            let reader = Api { token: &bob, ..api };
            assert_eq!(reader.call("GET", &path, Value::Null).await.0, 200);
            let tried = json!({ "document": SIGMA, "event": {} });
            for (method, path, body) in [
                ("POST", "/detection-rules", json!({ "document": SIGMA })),
                ("POST", "/detection-rules/test", tried),
                ("PATCH", path.as_str(), change(&on, 2)),
                ("DELETE", path.as_str(), Value::Null),
            ] {
                let (s, e) = reader.call(method, path, body).await;
                assert_eq!(
                    (s, &e["error"]),
                    (403, &json!("access-denied")),
                    "{method} {path}"
                );
            }
            let event = json!({ "EventID": 1102, "pad": "x".repeat(300 * 1024) });
            let body = json!({ "document": SIGMA, "event": event });
            let (s, e) = api.call("POST", "/detection-rules/test", body).await;
            assert_eq!(s, 400, "{e}");
            assert_eq!(e["errors"]["violations"][0]["path"], "event");

            assert_eq!(api.call("DELETE", &path, Value::Null).await.0, 204);
            assert_eq!(api.call("GET", &path, Value::Null).await.0, 404);
        },
    )
    .await;
}
