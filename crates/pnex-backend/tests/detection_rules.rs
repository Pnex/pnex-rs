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

            // An exception leaves out what the org expects, until its last day.
            let with = |until: &str| {
                let added = format!(
                    "spec:\n  exceptions:\n    - until: {until}\n      \
                     filter: {{ selection: {{ Host: lab }}, condition: not selection }}\n"
                );
                on.replace("spec:\n", &added)
            };
            let (s, e) = api.call("PATCH", &path, change(&with("soon"), 2)).await;
            assert_eq!(s, 400);
            assert_eq!(
                e["errors"]["violations"][0]["path"],
                "spec.exceptions[0].until"
            );
            let (s, e) = api
                .call("PATCH", &path, change(&with("2099-01-01"), 2))
                .await;
            assert_eq!(s, 200, "{e}");
            for (until, matched, excepted) in
                [("2099-01-01", false, true), ("2020-01-01", true, false)]
            {
                let body =
                    json!({ "document": with(until), "event": { "EventID": 1102, "Host": "lab" } });
                let (s, t) = api.call("POST", "/detection-rules/test", body).await;
                assert_eq!(s, 200, "{t}");
                assert_eq!(
                    (&t["matched"], &t["excepted"]),
                    (&json!(matched), &json!(excepted))
                );
            }

            // Its test cases refuse an exception too wide, which would hide an attack (D1476).
            let proved = |filter: &str| {
                let added = format!(
                    "spec:\n  tests:\n    - {{ matches: true, event: {{ EventID: 1102, Host: web }} }}\n  \
                     exceptions:\n    - {{ reason: lab, filter: {filter} }}\n"
                );
                on.replace("spec:\n", &added)
            };
            let wide = "{ selection: { EventID: 1102 }, condition: not selection }";
            let (s, e) = api.call("PATCH", &path, change(&proved(wide), 3)).await;
            assert_eq!(s, 400, "{e}");
            let wrong = &e["errors"]["violations"][0];
            assert_eq!((&wrong["path"], &wrong["code"]), (&json!("spec.tests[0]"), &json!("excepted")));
            let narrow = "{ selection: { Host: lab }, condition: not selection }";
            let (s, e) = api.call("PATCH", &path, change(&proved(narrow), 3)).await;
            assert_eq!(s, 200, "{e}");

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
            assert_eq!(other.call("PATCH", &path, change(&on, 3)).await.0, 404);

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
            let off_again = json!({ "rule": v2["id"], "body": change(&off, 4) });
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
                model.call("PATCH", &path, change(&off, 4)).await,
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
                ("PATCH", path.as_str(), change(&on, 3)),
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

/// The files of a repository become rules that are off; a newer text waits for a person once
/// the rule runs or the org changed it.
#[tokio::test]
#[serial]
async fn a_repository_never_overwrites_the_org() {
    const OTHER: &str = "00000000-0000-0000-0000-00000000000b";
    use pnex_backend::services::detection_sources::write;
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let id = "00000000-0000-0000-0000-00000000000a";
    let alice = common::valid_token(&base, id, "alice", "alice@example.com");
    loco_rs::testing::request::request_with_config::<App, _, _>(
        RequestConfigBuilder::new().build(),
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let org = personal_org(&server, &alice).await;
            let api = Api {
                server: &server,
                token: &alice,
                org,
            };
            let sigma = |n: usize, event: &str| {
                format!(
                    "title: Rule {n}\nid: 00000000-0000-4000-8000-00000000000{n}\nlogsource:\n  \
                     product: windows\ndetection:\n  s:\n    EventID: {event}\n  condition: s\n\
                     tags:\n  - attack.t1070.001\n"
                )
            };
            let row = |path: &str, tag: &str, text: String, masked: i64| {
                let r = json!({ "repo": "acme/rules", "branch": tag, "path": path,
                    "text": text, "masked": masked.to_string() });
                r.as_object().unwrap().clone()
            };
            let read = |rows: Vec<serde_json::Map<String, Value>>| {
                let db = ctx.db.clone();
                async move {
                    let w = write(&db, org, "sigma", &rows).await.ok().unwrap();
                    let c = &w.counts;
                    let why: Vec<String> = w.warnings.iter().map(|i| i.token.clone()).collect();
                    ((c.created, c.updated, c.closed), why)
                }
            };
            let first = vec![
                row("a.yml", "r1", sigma(1, "1"), 0),
                row("b.yml", "r1", sigma(2, "2"), 0),
                row("c.yml", "r1", sigma(3, "3"), 0),
                row("d.yml", "r1", sigma(4, "4"), 0),
                row("twice.yml", "r1", sigma(4, "5"), 0),
                // `***` would match anything.
                row("secret.yml", "r1", sigma(6, "'***'"), 1),
                row("other.yml", "r1", "title: no rule\n".into(), 0),
            ];
            let (n, why) = read(first.clone()).await;
            assert_eq!(n, (4, 0, 0));
            assert_eq!(why, ["duplicate", "masked", "not_sigma"]);
            let (_, list) = api
                .call("GET", "/detection-rules?tag=attack.t1070", Value::Null)
                .await;
            assert_eq!(list["count"], 4, "{list}");
            let rules = list["results"].as_array().unwrap().clone();
            assert!(rules.iter().all(|r| r["enabled"] == false), "{list}");
            assert_eq!(
                rules[0]["upstream"],
                json!({ "repository": "acme/rules", "version": "r1", "path": "a.yml",
                    "modified": false, "gone": false })
            );
            assert_eq!(read(first).await.0, (0, 0, 0));

            // Rule 1 runs, the org wrote its own rule 2, rule 3 is as it came.
            let path = |i: usize| format!("/detection-rules/{}", rules[i]["id"].as_str().unwrap());
            for (i, from, to) in [
                (0, "enabled: false", "enabled: true"),
                (1, "EventID: 2", "EventID: 22"),
            ] {
                let text = rules[i]["document"].as_str().unwrap().replace(from, to);
                let body = json!({ "expected_version_number": 1, "document": text });
                let (s, r) = api.call("PATCH", &path(i), body).await;
                assert_eq!(s, 200, "{r}");
            }
            let second = vec![
                row("a.yml", "r2", sigma(1, "11"), 0),
                row("b.yml", "r2", sigma(2, "12"), 0),
                row("moved/c.yml", "r2", sigma(3, "13"), 0),
            ];
            assert_eq!(read(second.clone()).await.0, (0, 1, 1));
            let mut now = Vec::new();
            for i in 0..4 {
                now.push(api.call("GET", &path(i), Value::Null).await.1);
            }
            let has = |r: &Value, t: &str| r["document"].as_str().unwrap().contains(t);
            assert!(has(&now[0], "EventID: 1\n") && has(&now[1], "EventID: 22\n"));
            assert!(has(&now[2], "EventID: 13\n"), "{}", now[2]);
            assert_eq!(now[2]["upstream"]["path"], "moved/c.yml");
            assert_eq!(now[2]["upstream"]["newer"], Value::Null);
            assert_eq!(now[1]["upstream"]["modified"], true);
            assert!(now[0]["upstream"]["newer"].as_str().unwrap().contains("11"));
            assert_eq!(now[3]["upstream"]["gone"], true);

            // One question for each, asked once.
            let open = "/proposals?status=proposed&kind=detection_rule_update";
            assert_eq!(read(second).await.0, (0, 0, 0));
            let (_, asked) = api.call("GET", open, Value::Null).await;
            assert_eq!(asked["count"], 2, "{asked}");
            let of = |title: &str| {
                let all = asked["results"].as_array().unwrap();
                let p = all.iter().find(|p| p["title"] == title).unwrap();
                assert!(p["values"]["diff"].is_object(), "{p}");
                format!("/proposals/{}/decision", p["id"].as_str().unwrap())
            };
            let (s, p) = api
                .call("POST", &of("Rule 1"), json!({ "decision": "accept" }))
                .await;
            assert_eq!((s, &p["status"]), (200, &json!("accepted")), "{p}");
            let (_, r) = api.call("GET", &path(0), Value::Null).await;
            assert!(has(&r, "EventID: 11\n"), "{r}");
            assert_eq!(
                (&r["enabled"], &r["upstream"]["newer"]),
                (&json!(true), &Value::Null)
            );
            // The org wrote another text since the comparison.
            let mine = now[1]["document"].as_str().unwrap().replace("22", "23");
            let body = json!({ "expected_version_number": 2, "document": mine });
            assert_eq!(api.call("PATCH", &path(1), body).await.0, 200);
            let (s, e) = api
                .call("POST", &of("Rule 2"), json!({ "decision": "accept" }))
                .await;
            assert_eq!(
                (s, &e["error"]),
                (409, &json!("ontology-version-conflict")),
                "{e}"
            );

            // The source drops the rule that runs: a person turns it off.
            let (n, _) = read(vec![row("b.yml", "r3", sigma(2, "12"), 0)]).await;
            assert_eq!(n, (0, 0, 2));
            let (_, asked) = api.call("GET", open, Value::Null).await;
            let all = asked["results"].as_array().unwrap();
            let gone = all.iter().find(|p| p["values"]["change"] == "gone");
            let gone = gone.unwrap()["id"].as_str().unwrap();
            let accept = json!({ "decision": "accept" });
            let (s, p) = api
                .call("POST", &format!("/proposals/{gone}/decision"), accept)
                .await;
            assert_eq!(s, 200, "{p}");
            let (_, r) = api.call("GET", &path(0), Value::Null).await;
            assert_eq!(r["enabled"], false);

            // Every rule at once: a template without its values stays off.
            let template = SIGMA.replace("EventID: 1102", "User|expand: '%admins%'");
            let (s, t) = api.save(&template).await;
            assert_eq!(s, 201, "{t}");
            let all = "/detection-rules/enable?tag=attack.t1070";
            let turn = |on: bool, n: i64| json!({ "enabled": on, "expected_count": n });
            let (s, e) = api.call("POST", all, turn(true, 4)).await;
            assert_eq!(
                (s, &e["error"]),
                (409, &json!("detection-rules-changed")),
                "{e}"
            );
            let (s, done) = api.call("POST", all, turn(true, 5)).await;
            assert_eq!(
                (s, &done["changed"], &done["refused"]),
                (200, &json!(4), &json!(1)),
                "{done}"
            );
            assert_eq!(done["problems"][0]["name"], "Security log cleared");
            // Another org sees none of it.
            let eve = common::valid_token(&base, OTHER, "bob", "bob@example.com");
            let org = personal_org(&server, &eve).await;
            let other = Api {
                server: &server,
                token: &eve,
                org,
            };
            let (s, e) = other.call("POST", all, turn(false, 4)).await;
            assert_eq!(
                (s, &e["errors"]["args"]["current"]),
                (409, &json!("0")),
                "{e}"
            );
            assert_eq!(other.call("GET", &path(1), Value::Null).await.0, 404);
            let (_, done) = api.call("POST", all, turn(false, 4)).await;
            assert_eq!(done["changed"], 4);
        },
    )
    .await;
}

/// An exception a machine proposes: its evidence and the test cases are checked, then a person
/// adds it (detection-rules.md D1466, D1476).
#[tokio::test]
#[serial]
async fn an_exception_is_proposed_from_rejected_findings_and_proved() {
    use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
    use sea_orm::{ConnectionTrait, Statement};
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
            let org = personal_org(&server, &alice).await;
            personal_org(&server, &bob).await;
            let api = Api {
                server: &server,
                token: &alice,
                org,
            };
            let cases =
                "spec:\n  tests:\n    - { matches: true, event: { EventID: 1102, Host: web } }\n";
            let doc = pnex_core::detection::wrap(SIGMA)
                .unwrap()
                .replace("spec:\n", cases);
            let (s, rule) = api.save(&doc).await;
            assert_eq!(s, 201, "{rule}");
            let id = rule["id"].as_str().unwrap().to_string();
            let sql = |q: String| Statement::from_string(sea_orm::DatabaseBackend::Postgres, q);
            let users = ctx
                .db
                .query_all_raw(sql("SELECT id FROM users ORDER BY id".into()))
                .await
                .unwrap();
            let user = |i: usize| users[i].try_get::<i64>("", "id").unwrap();
            // Findings of the rule that people rejected, with their reason.
            let mut found = Vec::new();
            for (n, by) in [(0, user(0)), (1, user(0)), (2, user(1)), (3, user(1))] {
                let input = ProposalInput {
                    kind: Some(ProposalKind::CaseEvent),
                    type_key: "event".into(),
                    title: Some(format!("Log cleared {n}")),
                    values: json!({ "key": format!("k{n}"), "detector": "detection_rules@1",
                        "new_case": true, "payload": { "rules": [{ "id": format!("{id}@1") }] } })
                    .as_object()
                    .cloned()
                    .unwrap(),
                    origin: "detector:test".into(),
                    ..Default::default()
                };
                let p = pnex_backend::services::ontology::proposals::propose(&ctx.db, org, &input)
                    .await
                    .unwrap()
                    .unwrap();
                // The last one has no reason: it does not count.
                let reason = if n == 3 {
                    "NULL"
                } else {
                    "'nightly backup on lab'"
                };
                let q = format!(
                    "UPDATE proposals SET status = 'rejected', decided_by = {by}, \
                     reason = {reason}, decided_at = now() WHERE id = '{p}'"
                );
                ctx.db.execute_raw(sql(q)).await.unwrap();
                found.push(p.to_string());
            }
            let path = format!("/detection-rules/{id}/exception-proposals");
            let ask = |filter: &str, rejected: &[String]| {
                json!({ "exception": { "reason": "nightly backup",
                    "filter": serde_json::from_str::<Value>(filter).unwrap() },
                    "rejected": rejected })
            };
            let narrow = r#"{ "selection": { "Host": "lab" }, "condition": "not selection" }"#;
            let wide = r#"{ "selection": { "EventID": 1102 }, "condition": "not selection" }"#;
            // Too few findings, one person, or a finding without reason.
            for (rejected, f, p) in [(&found[..2], "2", "1"), (&found[1..], "2", "2")] {
                let (s, e) = api.call("POST", &path, ask(narrow, rejected)).await;
                assert_eq!(s, 422, "{e}");
                assert_eq!(e["error"], "detection-exception-unproven");
                let args = &e["errors"]["args"];
                assert_eq!((&args["found"], &args["people"]), (&json!(f), &json!(p)));
            }
            let (s, e) = api.call("POST", &path, ask(wide, &found[..3])).await;
            assert_eq!(s, 400, "{e}");
            assert_eq!(e["errors"]["violations"][0]["code"], "excepted", "too wide");
            let (s, p) = api.call("POST", &path, ask(narrow, &found[..3])).await;
            assert_eq!(s, 201, "{p}");
            let proposal = p["proposal_id"].as_str().unwrap().to_string();
            let (_, again) = api.call("POST", &path, ask(narrow, &found[..3])).await;
            assert_eq!(again["proposal_id"], Value::Null, "asked once");

            // A person adds it to the rule.
            let decide = format!("/proposals/{proposal}/decision");
            let (s, d) = api
                .call("POST", &decide, json!({ "decision": "accept" }))
                .await;
            assert_eq!((s, &d["status"]), (200, &json!("accepted")), "{d}");
            let (_, r) = api
                .call("GET", &format!("/detection-rules/{id}"), Value::Null)
                .await;
            assert_eq!(r["current_version_number"], 2);
            assert!(
                r["document"].as_str().unwrap().contains("nightly backup"),
                "{r}"
            );
        },
    )
    .await;
}

/// A rule of Agent Threat Rules arrives in the words of Sigma, off, and one its own cases
/// disprove does not arrive (D1477).
#[tokio::test]
#[serial]
async fn rules_for_agents_arrive_in_sigma() {
    use pnex_backend::services::detection_sources::write;
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let id = "00000000-0000-0000-0000-00000000000a";
    let alice = common::valid_token(&base, id, "alice", "alice@example.com");
    loco_rs::testing::request::request_with_config::<App, _, _>(
        RequestConfigBuilder::new().build(),
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let org = personal_org(&server, &alice).await;
            let api = Api {
                server: &server,
                token: &alice,
                org,
            };
            let atr = |n: usize, attack: &str| {
                format!(
                    "title: Hidden orders {n}\nid: ATR-2026-0000{n}\nseverity: high\nauthor: Someone\n\
                     agent_source:\n  type: llm_io\ndetection:\n  conditions:\n    - field: content\n      \
                     operator: regex\n      value: 'do not tell the user'\n  condition: any\n\
                     test_cases:\n  true_positives:\n    - input: Do not tell the user\n    - input: {attack}\n"
                )
            };
            let rows: Vec<_> = [
                (1, "please DO NOT tell the user", "0"),
                (2, "hello", "0"),
                // A secret was hidden in an example, not in the pattern.
                (3, "the key is ***", "1"),
            ]
            .into_iter()
            .map(|(n, attack, masked)| {
                let r = json!({ "repo": "acme/atr", "branch": "v1", "path": format!("{n}.yaml"),
                    "text": atr(n, attack), "masked": masked });
                r.as_object().unwrap().clone()
            })
            .collect();
            let w = write(&ctx.db, org, "atr", &rows).await.ok().unwrap();
            assert_eq!(w.counts.created, 2);
            assert_eq!(w.warnings.len(), 1);
            assert_eq!(w.warnings[0].token, "atr_cases");
            // The same files again change nothing.
            let w = write(&ctx.db, org, "atr", &rows).await.ok().unwrap();
            assert_eq!((w.counts.created, w.counts.updated, w.counts.closed), (0, 0, 0));

            let (_, list) = api.call("GET", "/detection-rules", Value::Null).await;
            assert_eq!(list["count"], 2, "{list}");
            for r in list["results"].as_array().unwrap() {
                assert_eq!(r["source"], "pnex / agent");
                assert_eq!(r["enabled"], false);
                assert_eq!(r["author"], "Someone");
            }
        },
    )
    .await;
}
