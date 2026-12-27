//! An action that writes by itself (ontology-evolution.md D1438, D1439): its conditions, its writes
//! all or nothing, its dry run, and its undo while nothing moved.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
use pnex_backend::services::ontology::{action_run, Actor, OntologyError};
use pnex_core::ontology::schema::Performer;
use sea_orm::DatabaseConnection;
use serde_json::{json, Value};
use serial_test::serial;

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, String, DatabaseConnection) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, alice, ctx.db.clone()).await;
        },
    )
    .await;
}

async fn call(
    server: &axum_test::TestServer,
    method: &str,
    path: &str,
    token: &str,
    org: i64,
    body: Option<Value>,
) -> (u16, Value) {
    let path = &common::fresh(
        server,
        method,
        path,
        format!("Bearer {token}"),
        org.to_string(),
    )
    .await;
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
        "PATCH" => server.patch(path),
        "DELETE" => server.delete(path),
        _ => unreachable!(),
    }
    .add_header("Authorization", format!("Bearer {token}"))
    .add_header("X-Org-Id", org.to_string());
    let res = match body {
        Some(b) => req.json(&b).await,
        None => req.await,
    };
    let status = res.status_code().as_u16();
    let text = res.text();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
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

struct Org {
    id: i64,
    order: String,
    ann: String,
}

async fn object(server: &axum_test::TestServer, token: &str, org: i64, ty: &str) -> String {
    let properties = if ty == "test_order" {
        json!({ "status": "open" })
    } else {
        json!({})
    };
    let body = json!({ "type_key": ty, "title": ty, "properties": properties });
    let (st, o) = call(
        server,
        "POST",
        "/api/v1/ontology/objects",
        token,
        org,
        Some(body),
    )
    .await;
    assert_eq!(st, 201, "{o}");
    o["id"].as_str().unwrap().to_string()
}

/// An order an action assigns to a worker: status, note and link in one go.
async fn seed(server: &axum_test::TestServer, token: &str) -> Org {
    let org = personal_org(server, token).await;
    let worker = json!({ "key": "test_worker", "name": "Worker", "properties": [] });
    let order = json!({ "key": "test_order", "name": "Order",
        "properties": [
            { "key": "status", "kind": "enum", "values": ["open", "assigned"] },
            { "key": "note", "kind": "text" }
        ],
        "actions": [{
            "key": "assign", "name": "Assign",
            "params": [{ "key": "who", "kind": "ref", "to_type": "test_worker", "required": true },
                       { "key": "note", "kind": "text" }],
            "conditions": [{ "all": [{ "key": "status", "op": "eq", "value": "open" }],
                "message": "Only an open order can be assigned.",
                "messages": { "fr": "Seul un ordre ouvert peut être affecté." } }],
            "writes": [{ "set": { "status": "assigned", "note": "$note" } },
                       { "link": "test_assigned_to", "target": "$who" }]
        }, {
            "key": "broken", "name": "Broken",
            "params": [{ "key": "who", "kind": "ref", "to_type": "test_worker", "required": true }],
            "writes": [{ "set": { "status": "assigned" } },
                       { "link": "test_made_by", "target": "$who" }]
        }, {
            "key": "release", "name": "Release",
            "writes": [{ "set": { "status": "open" } }, { "unlink": "test_assigned_to" }]
        }] });
    for def in [worker, order] {
        let body = json!({ "def": def });
        let (st, e) = call(
            server,
            "POST",
            "/api/v1/ontology/types",
            token,
            org,
            Some(body),
        )
        .await;
        assert_eq!(st, 201, "{e}");
    }
    for (key, to) in [
        ("test_assigned_to", "test_worker"),
        ("test_made_by", "test_order"),
    ] {
        let body = json!({ "key": key, "name": key, "from_types": ["test_order"],
            "to_types": [to], "one_target": true, "attributes": [] });
        let (st, e) = call(
            server,
            "POST",
            "/api/v1/ontology/link-types",
            token,
            org,
            Some(body),
        )
        .await;
        assert_eq!(st, 201, "{e}");
    }
    Org {
        id: org,
        order: object(server, token, org, "test_order").await,
        ann: object(server, token, org, "test_worker").await,
    }
}

async fn act(
    server: &axum_test::TestServer,
    token: &str,
    o: &Org,
    action: &str,
    params: Value,
) -> (u16, Value) {
    let path = format!("/api/v1/ontology/objects/{}/actions/{action}", o.order);
    call(
        server,
        "POST",
        &path,
        token,
        o.id,
        Some(json!({ "params": params })),
    )
    .await
}

/// Properties of the order and its open links.
async fn state(server: &axum_test::TestServer, token: &str, o: &Org) -> (Value, usize) {
    let path = format!("/api/v1/ontology/objects/{}", o.order);
    let (_, v) = call(server, "GET", &path, token, o.id, None).await;
    let (st, l) = call(server, "GET", &format!("{path}/links"), token, o.id, None).await;
    assert_eq!(st, 200, "{l}");
    let open = l["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["valid_to"].is_null())
        .count();
    (v["properties"].clone(), open)
}

async fn undo(server: &axum_test::TestServer, token: &str, o: &Org, run: &Value) -> (u16, Value) {
    let path = format!(
        "/api/v1/ontology/action-runs/{}/undo",
        run["invocation_id"].as_str().unwrap()
    );
    call(server, "POST", &path, token, o.id, None).await
}

#[tokio::test]
#[serial]
async fn an_action_writes_all_then_comes_back() {
    with_app(|server, alice, db| async move {
        let o = seed(&server, &alice).await;
        let open = (json!({ "status": "open" }), 0);
        let who = json!({ "who": o.ann, "note": "urgent" });

        let (st, c) = act(&server, &alice, &o, "assign/check", who.clone()).await;
        assert_eq!(st, 200, "{c}");
        assert_eq!(c["set"], json!({ "status": "assigned", "note": "urgent" }));
        assert_eq!(c["opens"][0]["target_id"], json!(o.ann));
        assert_eq!(c["refused"], json!([]));
        assert_eq!(
            state(&server, &alice, &o).await,
            open,
            "a dry run writes nothing"
        );

        // No flow is deployed: the writes are enough.
        let (st, run) = act(&server, &alice, &o, "assign", who.clone()).await;
        assert_eq!((st, &run["written"]), (202, &json!(true)), "{run}");
        let done = (json!({ "status": "assigned", "note": "urgent" }), 1);
        assert_eq!(state(&server, &alice, &o).await, done);

        let (st, e) = act(&server, &alice, &o, "assign", who.clone()).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("ontology-action-refused")),
            "{e}"
        );
        let refused = &e["errors"]["args"]["refused"][0];
        assert_eq!(
            refused["messages"]["fr"],
            "Seul un ordre ouvert peut être affecté."
        );

        // Another member is neither its author nor an admin.
        let id: uuid::Uuid = run["invocation_id"].as_str().unwrap().parse().unwrap();
        let other = Actor {
            performer: Some(Performer::Human),
            ..Actor::manual(-1, OrgMemberRole::Member)
        };
        let r = action_run::undo(&db, o.id, &other, id).await;
        assert!(matches!(r, Err(OntologyError::WriteForbidden)), "{r:?}");
        let r = action_run::undo(&db, o.id + 1, &other, id).await;
        assert!(
            matches!(r, Err(OntologyError::NotFound)),
            "another org: {r:?}"
        );

        assert_eq!(undo(&server, &alice, &o, &run).await.0, 204);
        assert_eq!(state(&server, &alice, &o).await, open);
        let (st, e) = undo(&server, &alice, &o, &run).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("ontology-action-changed-since")),
            "{e}"
        );

        // A link the action closed opens again.
        assert_eq!(act(&server, &alice, &o, "assign", who).await.0, 202);
        let (st, run) = act(&server, &alice, &o, "release", json!({})).await;
        assert_eq!(st, 202, "{run}");
        assert_eq!(state(&server, &alice, &o).await.1, 0);
        assert_eq!(undo(&server, &alice, &o, &run).await.0, 204);
        assert_eq!(state(&server, &alice, &o).await, done);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_failed_write_leaves_nothing_and_a_later_change_blocks_the_undo() {
    with_app(|server, alice, _| async move {
        let o = seed(&server, &alice).await;
        let (st, e) = act(&server, &alice, &o, "broken", json!({ "who": o.ann })).await;
        assert!(st >= 400, "{e}");
        assert_eq!(
            state(&server, &alice, &o).await,
            (json!({ "status": "open" }), 0)
        );

        let (_, run) = act(&server, &alice, &o, "assign", json!({ "who": o.ann })).await;
        let path = format!("/api/v1/ontology/objects/{}", o.order);
        let (_, v) = call(&server, "GET", &path, &alice, o.id, None).await;
        let body = json!({ "type_key": "test_order", "title": "Renamed",
            "expected_version": v["version"], "properties": v["properties"] });
        let (st, e) = call(&server, "PUT", &path, &alice, o.id, Some(body)).await;
        assert_eq!(st, 200, "{e}");
        let (st, e) = undo(&server, &alice, &o, &run).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("ontology-action-changed-since")),
            "{e}"
        );
        assert_eq!(state(&server, &alice, &o).await.1, 1);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_machine_asks_for_an_action_and_a_person_runs_it() {
    with_app(|server, alice, _| async move {
        let o = seed(&server, &alice).await;
        let own = common::mint_token(&common::TokenSpec {
            sub: "00000000-0000-0000-0000-00000000000a".into(),
            issuer: format!("{}/auth/v1/", std::env::var("RAUTHY_URL").unwrap()),
            audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
            ..Default::default()
        });
        let who = json!({ "who": o.ann });
        let open = state(&server, &alice, &o).await;
        let decide = async |token: &str, id: &Value, decision: &str| {
            let path = format!("/api/v1/proposals/{}/decision", id.as_str().unwrap());
            let body = json!({ "decision": decision, "reason": "seen" });
            call(&server, "POST", &path, token, o.id, Some(body)).await
        };

        // One proposal for the whole action; asked again, the same one.
        let (st, asked) = act(&server, &own, &o, "assign", who.clone()).await;
        assert_eq!(
            (st, &asked["proposed"], &asked["written"]),
            (202, &json!(true), &json!(false)),
            "{asked}"
        );
        assert_eq!(state(&server, &alice, &o).await, open);
        let id = asked["invocation_id"].clone();
        let (_, again) = act(&server, &own, &o, "assign", who.clone()).await;
        assert_eq!(again["invocation_id"], id);

        // Refused: the same request does not come back to a person.
        assert_eq!(decide(&alice, &id, "reject").await.0, 200);
        let (_, again) = act(&server, &own, &o, "assign", who.clone()).await;
        assert_eq!(again["invocation_id"], id);

        // The object moved since: another request is needed.
        let noted = json!({ "who": o.ann, "note": "soon" });
        let (_, stale) = act(&server, &own, &o, "assign", noted.clone()).await;
        let path = format!("/api/v1/ontology/objects/{}", o.order);
        let (_, v) = call(&server, "GET", &path, &alice, o.id, None).await;
        let body = json!({ "type_key": "test_order", "title": "Renamed",
            "expected_version": v["version"], "properties": v["properties"] });
        assert_eq!(
            call(&server, "PUT", &path, &alice, o.id, Some(body))
                .await
                .0,
            200
        );
        let (st, e) = decide(&alice, &stale["invocation_id"], "accept").await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("ontology-version-conflict")),
            "{e}"
        );
        assert_eq!(state(&server, &alice, &o).await, open);

        // Accepted by a person, never by the machine: every write, once.
        let (_, run) = act(&server, &own, &o, "assign", noted).await;
        let id = run["invocation_id"].clone();
        assert_eq!(decide(&own, &id, "accept").await.0, 403);
        let (st, p) = decide(&alice, &id, "accept").await;
        assert_eq!(
            (st, &p["status"], &p["applied"]),
            (200, &json!("accepted"), &id),
            "{p}"
        );
        let done = (json!({ "status": "assigned", "note": "soon" }), 1);
        assert_eq!(state(&server, &alice, &o).await, done);
        assert_eq!(decide(&alice, &id, "accept").await.0, 200);
        assert_eq!(state(&server, &alice, &o).await, done);

        assert_eq!(undo(&server, &own, &o, &run).await.0, 403);
        assert_eq!(state(&server, &alice, &o).await.1, 1);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_condition_names_the_team_that_may_act() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let token = |n: u8, name: &str| {
        let sub = format!("00000000-0000-0000-0000-0000000000{n:02x}");
        common::valid_token(&base, &sub, name, &format!("{name}@example.com"))
    };
    let (alice, bob) = (token(10, "alice"), token(11, "bob"));
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let org = personal_org(&server, &alice).await;
            common::join_org(&server, &alice, &bob, org, "bob@example.com", "member").await;
            let post = async |path: &str, token: &str, body: Value| {
                call(&server, "POST", path, token, org, Some(body)).await
            };
            let (st, team) = post(
                "/api/v1/iam/teams",
                &alice,
                json!({ "name": "Maintenance" }),
            )
            .await;
            assert_eq!(st, 201, "{team}");
            let team = team["id"].as_str().unwrap();
            let def = json!({ "key": "test_order", "name": "Order",
                "properties": [{ "key": "status", "kind": "enum", "values": ["open", "done"] }],
                "actions": [{ "key": "close", "name": "Close",
                    "conditions": [{ "all": [{ "key": "$me.teams", "op": "eq", "value": team }],
                                     "message": "Only Maintenance closes an order." }],
                    "writes": [{ "set": { "status": "done" } }] }] });
            let (st, e) = post("/api/v1/ontology/types", &alice, json!({ "def": def })).await;
            assert_eq!(st, 201, "{e}");
            let order = object(&server, &alice, org, "test_order").await;
            let close = format!("/api/v1/ontology/objects/{order}/actions/close");
            for t in [&alice, &bob] {
                let (st, e) = post(&close, t, json!({ "params": {} })).await;
                assert_eq!(
                    (st, &e["error"]),
                    (409, &json!("ontology-action-refused")),
                    "{e}"
                );
            }
            let (_, page) = call(
                &server,
                "GET",
                &format!("/api/v1/orgs/{org}/members"),
                &alice,
                org,
                None,
            )
            .await;
            let id = page["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m.to_string().contains("bob@example.com"))
                .unwrap()["user_id"]
                .clone();
            let members = format!("/api/v1/iam/teams/{team}/members");
            let (st, e) = post(&members, &alice, json!({ "user_id": id })).await;
            assert_eq!(st, 200, "{e}");
            let (st, e) = post(&close, &bob, json!({ "params": {} })).await;
            assert_eq!(st, 202, "{e}");
        },
    )
    .await;
}

#[tokio::test]
#[serial]
async fn a_service_account_asks_for_an_action_and_never_runs_one() {
    with_app(|server, alice, _| async move {
        let o = seed(&server, &alice).await;
        let post = async |path: &str, token: &str, body: Value| {
            let path = format!("/api/v1{path}");
            call(&server, "POST", &path, token, o.id, Some(body)).await
        };
        let (_, sa) = post("/iam/service-accounts", &alice, json!({ "name": "script" })).await;
        let id = sa["id"].as_str().unwrap();
        let expires = (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339();
        let keys = format!("/iam/service-accounts/{id}/keys");
        let (_, key) = post(&keys, &alice, json!({ "expires_at": expires })).await;
        let key = key["secret"].as_str().unwrap();
        let run = format!("/ontology/objects/{}/actions/assign", o.order);
        let ask = format!("{run}/ask");
        let body = json!({ "params": { "who": o.ann } });
        assert_eq!(post(&ask, key, body.clone()).await.0, 403, "no role yet");
        let role = json!({ "service_account_id": id, "managed_role": "member" });
        assert_eq!(post("/iam/assignments", &alice, role).await.0, 201);

        let open = state(&server, &alice, &o).await;
        assert_eq!(post(&run, key, body.clone()).await.0, 403);
        let (st, asked) = post(&ask, key, body.clone()).await;
        assert_eq!((st, &asked["proposed"]), (202, &json!(true)), "{asked}");
        assert_eq!(state(&server, &alice, &o).await, open);
        let path = format!(
            "/api/v1/proposals/{}",
            asked["invocation_id"].as_str().unwrap()
        );
        let (_, p) = call(&server, "GET", &path, &alice, o.id, None).await;
        assert_eq!(p["origin_name"], "script", "{p}");
        let decision = format!(
            "/proposals/{}/decision",
            asked["invocation_id"].as_str().unwrap()
        );
        let accept = json!({ "decision": "accept" });
        assert_eq!(post(&decision, key, accept.clone()).await.0, 403);
        assert_eq!(post(&decision, &alice, accept).await.0, 200);
        assert_eq!(state(&server, &alice, &o).await.1, 1);

        // The object no longer meets the condition: refused at once, with its message.
        let (st, e) = post(&ask, key, body.clone()).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("ontology-action-refused")),
            "{e}"
        );

        // A marking the caller is not cleared for closes the object to its actions.
        let marking = json!({ "key": "hr", "name": "HR" });
        assert_eq!(post("/governance/markings", &alice, marking).await.0, 201);
        let marks = format!("/ontology/objects/{}/markings", o.order);
        let (st, e) = post(&marks, &alice, json!({ "markings": ["hr"] })).await;
        assert!(st < 300, "{st} {e}");
        for path in [ask.clone(), format!("{run}/check"), run.clone()] {
            for token in [key, alice.as_str()] {
                let (st, e) = post(&path, token, body.clone()).await;
                let known = [Some("marking-required"), Some("access-denied")];
                assert!(
                    st == 403 && known.contains(&e["error"].as_str()),
                    "{path} {e}"
                );
            }
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_type_with_the_longest_key_can_be_linked() {
    with_app(|server, alice, _| async move {
        let o = seed(&server, &alice).await;
        let post = async |path: &str, body: Value| {
            let path = format!("/api/v1/ontology/{path}");
            call(&server, "POST", &path, &alice, o.id, Some(body)).await
        };
        let key = "k".repeat(64);
        let def = json!({ "key": key, "name": "Long", "icon": "cube", "properties": [] });
        let (st, e) = post("types", json!({ "def": def })).await;
        assert_eq!(st, 201, "{e}");
        let link = json!({ "key": "test_long", "name": "Long", "from_types": [key],
            "to_types": [key], "attributes": [] });
        let (st, e) = post("link-types", link).await;
        assert_eq!(st, 201, "{e}");
        let (a, b) = (
            object(&server, &alice, o.id, &key).await,
            object(&server, &alice, o.id, &key).await,
        );
        let ends = json!({ "link_type": "test_long", "source_id": a, "target_id": b });
        let (st, e) = post("links", ends).await;
        assert_eq!(st, 201, "{e}");
    })
    .await;
}

/// D1448: a scenario plays actions over the real data and writes nothing until a person
/// accepts its merge; then every action runs, in order, in one transaction.
#[tokio::test]
#[serial]
async fn a_scenario_writes_nothing_until_its_merge() {
    with_app(|server, alice, _db| async move {
        let o = seed(&server, &alice).await;
        let go = async |method: &str, path: &str, body: Option<Value>| {
            call(&server, method, path, &alice, o.id, body).await
        };
        let (st, sc) = go("POST", "/api/v1/ontology/scenarios", Some(json!({ "name": "Plan B" }))).await;
        assert_eq!(st, 200, "{sc}");
        let base = format!("/api/v1/ontology/scenarios/{}", sc["id"].as_str().unwrap());
        let play = |action: &str, params: Value| {
            json!({ "object_id": o.order, "action": action, "params": params })
        };
        let assign = play("assign", json!({ "who": o.ann, "note": "in the scenario" }));
        let (st, v) = go("POST", &format!("{base}/steps"), Some(assign.clone())).await;
        assert_eq!((st, v["steps"].as_array().map(Vec::len)), (200, Some(1)), "{v}");

        // The real order did not move; read in the scenario, it is assigned.
        assert_eq!(state(&server, &alice, &o).await, (json!({ "status": "open" }), 0));
        let inside = format!("{base}/objects/{}", o.order);
        let (st, seen) = go("GET", &inside, None).await;
        assert_eq!((st, &seen["properties"]["status"]), (200, &json!("assigned")), "{seen}");

        // A query reads the scenario the same way; without it, the real data.
        let assigned = |scenario: Option<&Value>| {
            let mut q = json!({ "type_key": "test_order",
                "filters": [{ "key": "status", "op": "eq", "value": "assigned" }] });
            if let Some(id) = scenario {
                q["scenario"] = id.clone();
            }
            q
        };
        let (st, r) = go("POST", "/api/v1/ontology/query", Some(assigned(Some(&sc["id"])))).await;
        assert_eq!((st, &r["count"]), (200, &json!(1)), "{r}");
        let (_, r) = go("POST", "/api/v1/ontology/query", Some(assigned(None))).await;
        assert_eq!(r["count"], 0, "{r}");
        let mut dated = assigned(Some(&sc["id"]));
        dated["as_of"] = json!("2026-01-01T00:00:00Z");
        assert_eq!(go("POST", "/api/v1/ontology/query", Some(dated)).await.0, 400);

        // Each action reads the scenario as the earlier ones left it.
        let (st, e) = go("POST", &format!("{base}/steps"), Some(assign.clone())).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-action-refused")), "{e}");
        assert_eq!(go("POST", &format!("{base}/steps"), Some(play("release", json!({})))).await.0, 200);
        let (_, v) = go("POST", &format!("{base}/steps"), Some(assign)).await;
        assert_eq!(v["steps"].as_array().map(Vec::len), Some(3), "{v}");

        // Its actions never reach To validate.
        for status in ["proposed", "draft"] {
            let (st, list) = go("GET", &format!("/api/v1/proposals?status={status}"), None).await;
            assert_eq!((st, &list["count"]), (200, &json!(0)), "{status}: {list}");
        }

        // Compared with an empty scenario: the order, real and in each, and what differs.
        let (_, empty) = go("POST", "/api/v1/ontology/scenarios", Some(json!({ "name": "Nothing" }))).await;
        let compare = format!("{base}/compare/{}", empty["id"].as_str().unwrap());
        let (st, c) = go("GET", &compare, None).await;
        assert_eq!((st, c["objects"].as_array().map(Vec::len)), (200, Some(1)), "{c}");
        let o0 = &c["objects"][0];
        assert_eq!((&o0["real"]["status"], &o0["left"]["status"], &o0["right"]["status"]), (&json!("open"), &json!("assigned"), &json!("open")), "{o0}");
        assert!(o0["differs"].as_array().unwrap().contains(&json!("status")), "{o0}");

        // A real change since the actions shows as the gap before the merge.
        let (_, g) = go("GET", &format!("{base}/gap"), None).await;
        assert_eq!(g["objects"], json!([]), "{g}");
        let (_, real) = go("GET", &format!("/api/v1/ontology/objects/{}", o.order), None).await;
        let mut props = real["properties"].clone();
        props["note"] = json!("changed outside");
        let edit = json!({ "title": real["title"], "properties": props, "expected_version": real["version"] });
        let (st, e) = go("PUT", &format!("/api/v1/ontology/objects/{}", o.order), Some(edit)).await;
        assert_eq!(st, 200, "{e}");
        let (st, g) = go("GET", &format!("{base}/gap"), None).await;
        assert_eq!((st, &g["objects"][0]["differs"]), (200, &json!(["note"])), "{g}");
        assert_eq!(g["objects"][0]["now"]["note"], "changed outside", "{g}");

        // Submitted, it takes no more actions; accepted, it writes them all.
        let (st, v) = go("POST", &format!("{base}/submit"), None).await;
        assert_eq!((st, v["status"].as_str()), (200, Some("submitted")), "{v}");
        let (st, e) = go("POST", &format!("{base}/steps"), Some(play("release", json!({})))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-scenario-closed")), "{e}");
        let merge = format!("/api/v1/proposals/{}/decision", v["proposal_id"].as_str().unwrap());
        let (st, p) = go("POST", &merge, Some(json!({ "decision": "accept" }))).await;
        assert_eq!((st, p["status"].as_str()), (200, Some("accepted")), "{p}");
        let (props, links) = state(&server, &alice, &o).await;
        assert_eq!((&props["status"], &props["note"], links), (&json!("assigned"), &json!("in the scenario"), 1));
        assert_eq!(go("GET", &base, None).await.1["status"], "merged");

        // A rejected merge writes nothing and throws the scenario away.
        let (_, sc) = go("POST", "/api/v1/ontology/scenarios", Some(json!({ "name": "Undo" }))).await;
        let other = format!("/api/v1/ontology/scenarios/{}", sc["id"].as_str().unwrap());
        assert_eq!(go("POST", &format!("{other}/steps"), Some(play("release", json!({})))).await.0, 200);
        let (_, v) = go("POST", &format!("{other}/submit"), None).await;
        let merge = format!("/api/v1/proposals/{}/decision", v["proposal_id"].as_str().unwrap());
        let refuse = json!({ "decision": "reject", "reason": "Not now" });
        assert_eq!(go("POST", &merge, Some(refuse)).await.0, 200);
        assert_eq!(state(&server, &alice, &o).await.1, 1, "still assigned");
        assert_eq!(go("GET", &other, None).await.1["status"], "discarded");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_branch_changes_definitions_only_at_its_merge() {
    with_app(|server, alice, _db| async move {
        let o = seed(&server, &alice).await;
        let go = async |method: &str, path: &str, body: Option<Value>| {
            call(&server, method, path, &alice, o.id, body).await
        };
        let (_, held) = go("GET", "/api/v1/ontology/types/test_order", None).await;
        let mut def = held["def"].clone();
        def["properties"][0]["values"] = json!(["open", "assigned", "closed"]);
        def["actions"].as_array_mut().unwrap().push(json!({
            "key": "close", "name": "Close",
            "conditions": [{ "all": [{ "key": "status", "op": "eq", "value": "assigned" }],
                "message": "Only an assigned order can be closed." }],
            "writes": [{ "set": { "status": "closed" } }] }));
        let (st, b) = go("POST", "/api/v1/ontology/branches", Some(json!({ "name": "Closing" }))).await;
        assert_eq!(st, 200, "{b}");
        let base = format!("/api/v1/ontology/branches/{}", b["id"].as_str().unwrap());
        let order = json!({ "kind": "type", "key": "test_order", "def": { "def": def } });
        let (st, v) = go("POST", &format!("{base}/changes"), Some(order.clone())).await;
        assert_eq!((st, v["changes"].as_array().map(Vec::len)), (200, Some(1)), "{v}");
        let site = json!({ "kind": "type", "key": "test_site",
            "def": { "def": { "key": "test_site", "name": "Site", "properties": [] } } });
        assert_eq!(go("POST", &format!("{base}/changes"), Some(site)).await.0, 200);
        // The same definition again replaces the change.
        let (_, v) = go("POST", &format!("{base}/changes"), Some(order)).await;
        assert_eq!(v["changes"].as_array().map(Vec::len), Some(2), "{v}");
        let order_change = v["changes"][1]["id"].as_str().unwrap().to_string();
        // A change that breaks the branch is refused.
        let bad = json!({ "kind": "type", "key": "test_order", "def": { "def": { "key": "other" } } });
        assert_eq!(go("POST", &format!("{base}/changes"), Some(bad)).await.0, 400);

        // Real types do not move; read as the branch, they do.
        let (_, real) = go("GET", "/api/v1/ontology/types/test_order", None).await;
        assert_eq!(real["def"]["actions"].as_array().map(Vec::len), Some(3), "{real}");
        let (st, seen) = go("GET", &format!("{base}/types?limit=100"), None).await;
        assert_eq!(st, 200, "{seen}");
        let keys: Vec<&str> = seen["results"].as_array().unwrap().iter().filter_map(|t| t["def"]["key"].as_str()).collect();
        assert!(keys.contains(&"test_site"), "{keys:?}");
        assert_eq!(go("GET", "/api/v1/ontology/types/test_site", None).await.0, 404);

        // A scenario plays the new action over the branch.
        let (st, sc) = go("POST", "/api/v1/ontology/scenarios", Some(json!({ "name": "Try", "branch": b["id"] }))).await;
        assert_eq!((st, &sc["branch_id"]), (200, &b["id"]), "{sc}");
        let scenario = format!("/api/v1/ontology/scenarios/{}", sc["id"].as_str().unwrap());
        let play = |action: &str, params: Value| json!({ "object_id": o.order, "action": action, "params": params });
        assert_eq!(go("POST", &format!("{scenario}/steps"), Some(play("assign", json!({ "who": o.ann })))).await.0, 200);
        let (st, v) = go("POST", &format!("{scenario}/steps"), Some(play("close", json!({})))).await;
        assert_eq!(st, 200, "{v}");
        let (_, seen) = go("GET", &format!("{scenario}/objects/{}", o.order), None).await;
        assert_eq!(seen["properties"]["status"], "closed", "{seen}");
        let (_, v) = go("POST", &format!("{scenario}/submit"), None).await;
        let scenario_merge = format!("/api/v1/proposals/{}/decision", v["proposal_id"].as_str().unwrap());
        let (st, e) = go("POST", &scenario_merge, Some(json!({ "decision": "accept" }))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-scenario-branch-open")), "{e}");

        // Submitted, each change waits in To validate; the merge waits for them all.
        let (st, v) = go("POST", &format!("{base}/submit"), None).await;
        assert_eq!((st, v["status"].as_str()), (200, Some("submitted")), "{v}");
        let (_, inbox) = go("GET", "/api/v1/proposals?status=proposed&kind=branch_change", None).await;
        assert_eq!(inbox["count"], 2, "{inbox}");
        let (st, e) = go("POST", &format!("{base}/merge"), Some(json!({}))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-branch-waiting")), "{e}");
        for c in v["changes"].as_array().unwrap() {
            let decide = format!("/api/v1/proposals/{}/decision", c["id"].as_str().unwrap());
            let (st, p) = go("POST", &decide, Some(json!({ "decision": "accept" }))).await;
            assert_eq!((st, p["status"].as_str()), (200, Some("accepted")), "{p}");
        }
        assert_eq!(go("GET", "/api/v1/ontology/types/test_site", None).await.0, 404, "nothing before the merge");

        // The order changed on the main version meanwhile: a person keeps one version.
        let (_, held) = go("GET", "/api/v1/ontology/types/test_order", None).await;
        let mut renamed = held["def"].clone();
        renamed["name"] = json!("Work order");
        let put = json!({ "def": renamed, "expected_version": held["version"] });
        let (st, e) = go("PUT", "/api/v1/ontology/types/test_order", Some(put)).await;
        assert_eq!(st, 200, "{e}");
        let (st, e) = go("POST", &format!("{base}/merge"), Some(json!({}))).await;
        assert_eq!((st, &e["error"], &e["errors"]["args"]["changes"]), (409, &json!("ontology-branch-conflict"), &json!([order_change])), "{e}");
        let keep = json!({ "keep": { order_change.clone(): "branch" } });
        let (st, v) = go("POST", &format!("{base}/merge"), Some(keep)).await;
        assert_eq!((st, v["status"].as_str()), (200, Some("merged")), "{v}");
        let (_, merged) = go("GET", "/api/v1/ontology/types/test_order", None).await;
        assert_eq!(merged["def"]["actions"].as_array().map(Vec::len), Some(4), "{merged}");
        assert_eq!(go("GET", "/api/v1/ontology/types/test_site", None).await.0, 200);

        // The branch merged, the scenario merges and writes its actions.
        let (st, p) = go("POST", &scenario_merge, Some(json!({ "decision": "accept" }))).await;
        assert_eq!((st, p["status"].as_str()), (200, Some("accepted")), "{p}");
        assert_eq!(state(&server, &alice, &o).await.0["status"], "closed");

        // A refused change sends the branch back to its author, with its reason.
        let (_, b) = go("POST", "/api/v1/ontology/branches", Some(json!({ "name": "Later" }))).await;
        let other = format!("/api/v1/ontology/branches/{}", b["id"].as_str().unwrap());
        let worker = json!({ "kind": "type", "key": "test_crew",
            "def": { "def": { "key": "test_crew", "name": "Crew", "properties": [] } } });
        assert_eq!(go("POST", &format!("{other}/changes"), Some(worker)).await.0, 200);
        let (_, v) = go("POST", &format!("{other}/submit"), None).await;
        let decide = format!("/api/v1/proposals/{}/decision", v["changes"][0]["id"].as_str().unwrap());
        assert_eq!(go("POST", &decide, Some(json!({ "decision": "reject", "reason": "Not this name" }))).await.0, 200);
        let (_, v) = go("GET", &other, None).await;
        assert_eq!((v["status"].as_str(), v["changes"][0]["status"].as_str()), (Some("open"), Some("rejected")), "{v}");
        assert_eq!(go("POST", &format!("{other}/discard"), None).await.0, 204);
    })
    .await;
}

/// D1448: the org sets how long a new open scenario lives; a member cannot change it.
#[tokio::test]
#[serial]
async fn the_org_sets_how_long_a_scenario_lives() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let token = |n: u8, name: &str| {
        let sub = format!("00000000-0000-0000-0000-0000000000{n:02x}");
        common::valid_token(&base, &sub, name, &format!("{name}@example.com"))
    };
    let (alice, bob) = (token(10, "alice"), token(11, "bob"));
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let org = personal_org(&server, &alice).await;
            common::join_org(&server, &alice, &bob, org, "bob@example.com", "member").await;
            let path = "/api/v1/ontology/scenarios/duration";
            let (st, d) = call(&server, "GET", path, &alice, org, None).await;
            assert_eq!(
                (st, &d["days"], &d["editable"]),
                (200, &json!(31), &json!(true)),
                "{d}"
            );
            for bad in [0, 366] {
                let (st, _) = call(
                    &server,
                    "PUT",
                    path,
                    &alice,
                    org,
                    Some(json!({ "days": bad })),
                )
                .await;
                assert_eq!(st, 400, "{bad} days");
            }
            let (st, d) = call(
                &server,
                "PUT",
                path,
                &alice,
                org,
                Some(json!({ "days": 7 })),
            )
            .await;
            assert_eq!(
                (st, &d["days"], &d["org_days"]),
                (200, &json!(7), &json!(7)),
                "{d}"
            );
            let (st, d) = call(&server, "GET", path, &bob, org, None).await;
            assert_eq!(
                (st, &d["days"], &d["editable"]),
                (200, &json!(7), &json!(false)),
                "{d}"
            );
            let (st, _) = call(&server, "PUT", path, &bob, org, Some(json!({ "days": 30 }))).await;
            assert_eq!(st, 403);

            let new = Some(json!({ "name": "Short" }));
            let (st, sc) = call(
                &server,
                "POST",
                "/api/v1/ontology/scenarios",
                &alice,
                org,
                new,
            )
            .await;
            assert_eq!(st, 200, "{sc}");
            let left = chrono::DateTime::parse_from_rfc3339(sc["expires_at"].as_str().unwrap())
                .unwrap()
                .signed_duration_since(chrono::Utc::now());
            assert!(
                left > chrono::Duration::days(6) && left <= chrono::Duration::days(7),
                "{sc}"
            );
        },
    )
    .await;
}

/// A flow tried in a scenario (D1449): its writes are steps, its reads see the scenario, its
/// blocked nodes never run, and only the merge writes, with the objects it created.
#[tokio::test]
#[serial]
async fn a_flow_trial_writes_in_its_scenario_only() {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use pnex_backend::services::ontology::flow_trials;
    use pnex_core::flow::{FlowTrialInput, FlowTrialStatus};
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait};
    with_app(|server, alice, db| async move {
        let o = seed(&server, &alice).await;
        let go = async |method: &str, path: &str, body: Option<Value>| {
            call(&server, method, path, &alice, o.id, body).await
        };
        let note = json!({ "def": { "key": "test_note", "name": "Note",
            "properties": [{ "key": "code", "kind": "text" }] } });
        assert_eq!(go("POST", "/api/v1/ontology/types", Some(note)).await.0, 201);
        let noted = json!({ "key": "test_noted", "name": "Noted", "from_types": ["test_order"],
            "to_types": ["test_note"], "attributes": [] });
        assert_eq!(go("POST", "/api/v1/ontology/link-types", Some(noted)).await.0, 201);
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-trial-1") };
        // On a cluster a worker is registered; the trial runs outside it, with no fence.
        pnex_backend::services::flow_cluster::store::register_worker(&db, "trial-pod", 1, "", 0)
            .await
            .unwrap();
        let graph = json!({ "nodes": [
            { "id": "t", "kind": "ontology_trigger", "config": { "object_type": "test_order" } },
            { "id": "u1", "kind": "object_upsert", "config": { "object_type": "test_order", "key": "id" } },
            { "id": "u2", "kind": "object_upsert", "config": { "object_type": "test_note", "key": "code" } },
            { "id": "l", "kind": "link_upsert", "config": { "link_type": "test_noted" } },
            { "id": "q", "kind": "ontology_query", "config": { "object_type": "test_note" } },
            { "id": "m", "kind": "mail_send", "name": "Tell the client" },
        ]});
        let flow = flows::ActiveModel {
            name: Set("tried".into()),
            status: Set("draft".into()),
            org_id: Set(o.id),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
        flow_versions::ActiveModel {
            source_ref: Set("test".into()),
            flow_id: Set(flow.id),
            version_number: Set(1),
            graph: Set(graph),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
        let (_, sc) = go("POST", "/api/v1/ontology/scenarios", Some(json!({ "name": "Try" }))).await;
        let scenario = uuid::Uuid::parse_str(sc["id"].as_str().unwrap()).unwrap();
        let user: i64 = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT id FROM users WHERE email = 'alice@example.com'",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "id")
            .unwrap();
        let person = Actor::manual(user, OrgMemberRole::Owner);
        let input = |trigger: &str| FlowTrialInput {
            flow_id: flow.id,
            trigger: trigger.into(),
            object_id: o.order.clone(),
        };
        assert!(flow_trials::create(&db, o.id, &person, scenario, &input("u1")).await.is_err());
        let trial = flow_trials::create(&db, o.id, &person, scenario, &input("t")).await.unwrap();
        let blocked: Vec<_> = trial.blocked.iter().map(|b| b.node_id.as_str()).collect();
        assert_eq!(blocked, ["m"]);

        let node = |id: &str| {
            json!({ "org_id": o.id, "flow_id": flow.id, "version": 1, "node_id": id,
                    "trial_id": trial.id })
        };
        let post = async |path: &str, body: Value| {
            let res = server
                .post(&format!("/internal/flow/ontology/{path}"))
                .add_header("x-pnex-flow-token", "tok-trial-1")
                .json(&body)
                .await;
            let st = res.status_code().as_u16();
            (st, serde_json::from_str::<Value>(&res.text()).unwrap_or_default())
        };
        let (st, a) = post("upsert", json!({ "node": node("u1"), "object_id": o.order,
            "properties": { "note": "from the flow" } })).await;
        assert_eq!(st, 200, "{a}");
        let (st, a) = post("upsert", json!({ "node": node("u2"), "properties": { "code": "N1" } })).await;
        assert_eq!((st, &a["created"]), (200, &json!(true)), "{a}");
        let made = a["object"]["id"].as_str().unwrap().to_string();
        let (st, l) = post("link", json!({ "node": node("l"), "source_id": o.order,
            "target_id": made })).await;
        assert_eq!(st, 200, "{l}");
        // A read of the trial sees what it wrote; the real data does not hold it.
        let (st, r) = post("query", json!({ "node": node("q") })).await;
        assert_eq!((st, &r["count"]), (200, &json!(1)), "{r}");
        let real = json!({ "type_key": "test_note" });
        assert_eq!(go("POST", "/api/v1/ontology/query", Some(real.clone())).await.1["count"], 0);
        assert_eq!(state(&server, &alice, &o).await, (json!({ "status": "open" }), 0));
        // A blocked node is no node of the trial, and a trial that ended takes nothing more.
        assert_eq!(post("upsert", json!({ "node": node("m"), "properties": {} })).await.0, 403);
        flow_trials::finish(&db, o.id, uuid::Uuid::parse_str(&trial.id).unwrap(), FlowTrialStatus::Done)
            .await
            .unwrap();
        let again = json!({ "node": node("u2"), "properties": { "code": "N2" } });
        assert_eq!(post("upsert", again).await.0, 403);
        // Without a trial, an unfenced call is still refused while a worker is registered.
        let plain = json!({ "node": { "org_id": o.id, "flow_id": flow.id, "version": 1,
            "node_id": "u2" }, "properties": { "code": "N3" } });
        assert_eq!(post("upsert", plain).await.0, 409);
        sea_orm::ConnectionTrait::execute_unprepared(&db, "DELETE FROM flow_workers WHERE id = 'trial-pod'")
            .await
            .unwrap();

        // Through the API: the trial answers at once with the nodes it blocks.
        let base = format!("/api/v1/ontology/scenarios/{scenario}");
        let ask = json!({ "flow_id": flow.id, "trigger": "t", "object_id": o.order });
        let (st, t) = go("POST", &format!("{base}/flow-trials"), Some(ask)).await;
        assert_eq!((st, &t["status"], &t["blocked"][0]["node_id"]), (200, &json!("running"), &json!("m")), "{t}");
        let wrong = json!({ "flow_id": flow.id, "trigger": "q", "object_id": o.order });
        assert_eq!(go("POST", &format!("{base}/flow-trials"), Some(wrong)).await.0, 400);
        let (st, list) = go("GET", &format!("{base}/flow-trials"), None).await;
        assert_eq!((st, &list["count"]), (200, &json!(2)), "{list}");
        // Each write is a step, the note created only in the scenario too.
        let (_, v) = go("GET", &base, None).await;
        let nodes: Vec<_> = v["steps"].as_array().unwrap().iter().map(|s| s["flow_node"].clone()).collect();
        assert_eq!(nodes, [json!("object_upsert"), json!("object_upsert"), json!("link_upsert")], "{v}");
        assert_eq!(v["steps"][1]["object"]["title"], "N1", "{v}");

        // The merge writes the steps for real: the note keeps the id the trial gave it.
        let (_, v) = go("POST", &format!("{base}/submit"), None).await;
        let merge = format!("/api/v1/proposals/{}/decision", v["proposal_id"].as_str().unwrap());
        let (st, p) = go("POST", &merge, Some(json!({ "decision": "accept" }))).await;
        assert_eq!((st, p["status"].as_str()), (200, Some("accepted")), "{p}");
        let (props, links) = state(&server, &alice, &o).await;
        assert_eq!((&props["note"], links), (&json!("from the flow"), 1));
        let (st, n) = go("GET", &format!("/api/v1/ontology/objects/{made}"), None).await;
        assert_eq!((st, &n["properties"]["code"]), (200, &json!("N1")), "{n}");
    })
    .await;
}
