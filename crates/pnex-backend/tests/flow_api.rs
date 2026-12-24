//! Exposed flows (business-automation.md §3.4–3.6, D1417–D1425): a call starts a run, the
//! `api_in` node reads it as a durable event, `api_out` gives its answer, and the run acts
//! with the caller's rights. The runtime is played by hand through its internal routes.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{json, Value};
use serial_test::serial;

const TOKEN: &str = "tok-api-1";

struct Env {
    alice: String,
    bob: String,
    db: DatabaseConnection,
    ring: pnex_backend::services::secrets::Keyring,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", TOKEN) };
    // The callbacks go to a listener on this machine, which `lan` refuses.
    unsafe { std::env::set_var("PNEX_EGRESS", "open") };
    let token = |sub: &str, name: &str| {
        common::valid_token(&base, sub, name, &format!("{name}@example.com"))
    };
    let (alice, bob) = (
        token("00000000-0000-0000-0000-00000000000a", "alice"),
        token("00000000-0000-0000-0000-00000000000b", "bob"),
    );
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            let db = ctx.db.clone();
            let ring = pnex_backend::services::secrets::Keyring::from_config(&ctx.config).unwrap();
            f(
                server,
                Env {
                    alice,
                    bob,
                    db,
                    ring,
                },
            )
            .await;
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
    key: Option<&str>,
) -> (u16, Value, Option<String>) {
    let mut req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
        _ => unreachable!(),
    }
    .add_header("Authorization", format!("Bearer {token}"))
    .add_header("X-Org-Id", org.to_string());
    if let Some(k) = key {
        req = req.add_header("Idempotency-Key", k);
    }
    let res = match body {
        Some(b) => req.json(&b).await,
        None => req.await,
    };
    let location = res
        .maybe_header("location")
        .and_then(|v| v.to_str().ok().map(str::to_string));
    let body = serde_json::from_str(&res.text()).unwrap_or(Value::Null);
    (res.status_code().as_u16(), body, location)
}

/// A deployed flow of `nodes`, put in the database as a deploy leaves it.
async fn deployed(db: &DatabaseConnection, org: i64, name: &str, nodes: Value) -> i64 {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use sea_orm::{ActiveModelTrait, Set};
    let flow = flows::ActiveModel {
        name: Set(name.into()),
        status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
        org_id: Set(org),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let version = flow_versions::ActiveModel {
        source_ref: Set("test".into()),
        flow_id: Set(flow.id),
        version_number: Set(1),
        graph: Set(json!({ "nodes": nodes })),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let id = flow.id;
    let mut am: flows::ActiveModel = flow.into();
    am.deployed_version_id = Set(Some(version.id));
    am.update(db).await.unwrap();
    id
}

fn exposed(route: &str, mode: &str, timeout: u32, map: Value, next: &str) -> Value {
    json!({"id": "in", "kind": "api_in", "config": {
        "route": route, "method": "get", "mode": mode, "sync_timeout_s": timeout, "map": map},
        "outputs": [{"port": 0, "targets": [next]}]})
}

/// The runtime side of one deployed flow.
struct Runtime<'a> {
    server: &'a axum_test::TestServer,
    org: i64,
    flow: i64,
}

impl Runtime<'_> {
    fn node(&self, id: &str, run: Option<&str>) -> Value {
        json!({"org_id": self.org, "flow_id": self.flow, "version": 1, "node_id": id,
               "run_id": run})
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let res = self
            .server
            .post(&format!("/internal/flow/{path}"))
            .add_header("x-pnex-flow-token", TOKEN)
            .json(&body)
            .await;
        let body = serde_json::from_str(&res.text()).unwrap_or(Value::Null);
        (res.status_code().as_u16(), body)
    }

    /// The calls handed to `api_in`, from its first read.
    async fn calls(&self) -> Vec<Value> {
        let body = json!({"node": self.node("in", None), "after": null, "limit": 10});
        let (s, r) = self.post("events/read", body).await;
        assert_eq!(s, 200, "{r}");
        r["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["payload"].clone())
            .collect()
    }

    async fn answer(&self, run: &str, body: Value) {
        let req = json!({"node": self.node("out", Some(run)), "body": body});
        let (s, r) = self.post("api-out", req).await;
        assert_eq!(s, 200, "{r}");
    }
}

async fn org_of(server: &axum_test::TestServer, token: &str) -> i64 {
    let (_, me, _) = call(server, "GET", "/api/v1/user-info", token, 0, None, None).await;
    me["orgs"][0]["id"].as_i64().unwrap()
}

#[tokio::test]
#[serial]
async fn a_call_starts_a_run_that_the_flow_answers() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        let map = json!({"customer_id": "path.customer_id", "limit": "query.limit | max(500)"});
        let flow = deployed(
            &env.db,
            org,
            "orders",
            json!([exposed("orders/{customer_id}", "async", 5, map, "out"),
                   {"id": "out", "kind": "api_out", "config": {"body": {"orders": "payload"}}}]),
        )
        .await;
        let rt = Runtime {
            server: &server,
            org,
            flow,
        };
        let get = async |path: &str, key: Option<&str>| {
            call(&server, "GET", path, &env.alice, org, None, key).await
        };

        // Async: 202 at once, then the flow reads the call, with its run.
        let (s, run, location) = get("/api/v1/x/orders/c-1?limit=20", Some("k1")).await;
        assert_eq!((s, run["status"].as_str()), (202, Some("queued")), "{run}");
        let id = run["id"].as_str().unwrap().to_string();
        assert_eq!(location, Some(format!("/api/v1/runs/{id}")));
        let calls = rt.calls().await;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["run_id"], json!(id));
        assert_eq!(
            calls[0]["input"],
            json!({"customer_id": "c-1", "limit": 20})
        );
        let (_, read, _) = get(&format!("/api/v1/runs/{id}"), None).await;
        assert_eq!(read["status"], "running");

        // The same key gives the same run, and starts no other.
        let (s, again, _) = get("/api/v1/x/orders/c-1?limit=20", Some("k1")).await;
        assert_eq!((s, &again["id"]), (202, &json!(id)));

        rt.answer(&id, json!({"orders": [1, 2]})).await;
        let (_, read, _) = get(&format!("/api/v1/runs/{id}"), None).await;
        assert_eq!(read["status"], "succeeded");
        assert_eq!(read["output"], json!({"orders": [1, 2]}));
        // A second answer does not replace the first.
        rt.answer(&id, json!({"orders": []})).await;
        let (_, read, _) = get(&format!("/api/v1/runs/{id}"), None).await;
        assert_eq!(read["output"], json!({"orders": [1, 2]}));
        // The key of a run that ended gives its answer.
        let (s, body, _) = get("/api/v1/x/orders/c-1?limit=20", Some("k1")).await;
        assert_eq!((s, body), (200, json!({"orders": [1, 2]})));

        // Out of the schema: 422 and no run (requirement 3).
        let (s, e, _) = get("/api/v1/x/orders/c-1?limit=900", None).await;
        assert_eq!(s, 422, "{e}");
        assert_eq!(e["errors"]["fields"]["query.limit"], "max:500");
        let (s, e, _) = get("/api/v1/x/orders/c-1?limit=x", None).await;
        assert_eq!(
            (s, &e["errors"]["fields"]["query.limit"]),
            (422, &json!("format:number"))
        );
        let runs = env
            .db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT count(*) AS n FROM flow_runs",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(runs.try_get::<i64>("", "n").unwrap(), 1);

        // No flow takes the route, nor the method.
        let (s, e, _) = get("/api/v1/x/nope", None).await;
        assert_eq!((s, &e["error"]), (404, &json!("flow-api-not-found")));
        let (s, _, _) = call(
            &server,
            "POST",
            "/api/v1/x/orders/c-1",
            &env.alice,
            org,
            None,
            None,
        )
        .await;
        assert_eq!(s, 404);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_sync_call_waits_for_the_answer_or_cancels_the_run() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        let out = json!({"id": "out", "kind": "api_out"});
        let flow = deployed(&env.db, org, "sync", json!([exposed("ping", "sync", 2, json!({}), "out"), out])).await;
        let rt = Runtime {
            server: &server,
            org,
            flow,
        };
        // The flow answers while the call waits.
        let caller = call(&server, "GET", "/api/v1/x/ping", &env.alice, org, None, None);
        let flow_side = async {
            for _ in 0..40 {
                if let Some(c) = rt.calls().await.first() {
                    rt.answer(c["run_id"].as_str().unwrap(), json!({"pong": true})).await;
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            panic!("no call reached the flow");
        };
        let ((s, body, _), ()) = tokio::join!(caller, flow_side);
        assert_eq!((s, body), (200, json!({"pong": true})));

        // Nobody answers: 504, and the run is cancelled; a late answer changes nothing.
        let (s, e, _) = call(&server, "GET", "/api/v1/x/ping", &env.alice, org, None, None).await;
        assert_eq!((s, &e["error"]), (504, &json!("flow-api-timeout")), "{e}");
        let run = e["errors"]["args"]["run_id"].as_str().unwrap().to_string();
        rt.answer(&run, json!({"late": true})).await;
        let (_, read, _) = call(&server, "GET", &format!("/api/v1/runs/{run}"), &env.alice, org, None, None).await;
        assert_eq!((read["status"].as_str(), read.get("output")), (Some("cancelled"), None));

        // Auto: after the wait, 202 and the run goes on.
        env.db
            .execute_unprepared(&format!(
                "UPDATE flow_versions SET graph = jsonb_set(graph, '{{nodes,0,config,mode}}', '\"auto\"') \
                 WHERE flow_id = {flow}"
            ))
            .await
            .unwrap();
        let (s, run, _) = call(&server, "GET", "/api/v1/x/ping", &env.alice, org, None, None).await;
        assert_eq!((s, run["status"].as_str()), (202, Some("queued")), "{run}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn an_exposed_flow_acts_with_the_rights_of_its_caller() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let (_, bob, _) = call(&server, "GET", "/api/v1/user-info", &env.bob, 0, None, None).await;
        let ok = async |method: &str, path: &str, body: Value| {
            let (s, r, _) = call(&server, method, path, &env.alice, org, Some(body), None).await;
            assert!((200..300).contains(&s), "{path}: {s} {r}");
            r
        };
        let def = json!({"key": "job", "name": "Job", "properties": [
            {"key": "region", "kind": "enum", "values": ["north", "south"]}]});
        ok("POST", "/api/v1/ontology/types", json!({"def": def})).await;
        for region in ["north", "south"] {
            let job = json!({"type_key": "job", "title": format!("Job {region}"),
                "properties": {"region": region}});
            ok("POST", "/api/v1/ontology/objects", job).await;
        }
        let attributes = format!("/api/v1/iam/members/{}/attributes", bob["id"]);
        ok("PUT", &attributes, json!({"attributes": {"area": ["north"]}})).await;
        ok("PUT", "/api/v1/iam/row-policies/job", json!({"property": "region", "attribute": "area"})).await;
        let flow = deployed(
            &env.db,
            org,
            "jobs",
            json!([exposed("jobs", "async", 5, json!({}), "q"),
                   {"id": "q", "kind": "ontology_query", "config": {"object_type": "job"},
                    "outputs": [{"port": 0, "targets": ["out"]}]},
                   {"id": "out", "kind": "api_out"}]),
        )
        .await;
        let rt = Runtime {
            server: &server,
            org,
            flow,
        };
        let titles = |r: &Value| -> Vec<String> {
            let mut t: Vec<String> = r["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["object"]["title"].as_str().unwrap().to_string())
                .collect();
            t.sort();
            t
        };
        let query = async |run: Option<&str>| {
            rt.post("ontology/query", json!({"node": rt.node("q", run), "values": []})).await
        };

        // Bob calls: the query reads his rows only.
        let (s, run, _) = call(&server, "GET", "/api/v1/x/jobs", &env.bob, org, None, None).await;
        assert_eq!(s, 202, "{run}");
        let bob_run = run["id"].as_str().unwrap().to_string();
        let (s, r) = query(Some(&bob_run)).await;
        assert_eq!((s, titles(&r)), (200, vec!["Job north".to_string()]), "{r}");
        // Alice, owner, reads both.
        let (_, run, _) = call(&server, "GET", "/api/v1/x/jobs", &env.alice, org, None, None).await;
        let (_, r) = query(run["id"].as_str()).await;
        assert_eq!(titles(&r), vec!["Job north".to_string(), "Job south".to_string()]);
        // Outside a run, the node of an exposed flow does nothing: never the rights of
        // who deployed.
        let (s, e) = query(None).await;
        assert_eq!((s, &e["code"]), (403, &json!("flow-api-outside-run")));
        // A run that ended lends nobody its rights.
        rt.answer(&bob_run, json!({})).await;
        let (s, e) = query(Some(&bob_run)).await;
        assert_eq!((s, &e["code"]), (403, &json!("flow-api-outside-run")));
        // Bob reads his own run, not the one of Alice.
        let other = run["id"].as_str().unwrap();
        let (s, _, _) = call(&server, "GET", &format!("/api/v1/runs/{other}"), &env.bob, org, None, None).await;
        assert_eq!(s, 404);

        // A role the node does not name may not call.
        env.db
            .execute_unprepared(&format!(
                "UPDATE flow_versions SET graph = jsonb_set(graph, '{{nodes,0,config,callers}}', '[\"role:admin\"]') \
                 WHERE flow_id = {flow}"
            ))
            .await
            .unwrap();
        let (s, e, _) = call(&server, "GET", "/api/v1/x/jobs", &env.bob, org, None, None).await;
        assert_eq!((s, &e["error"]), (403, &json!("access-denied")), "{e}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn the_deploy_refuses_what_an_exposed_flow_may_not_do() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        // Another flow takes the route already.
        deployed(
            &env.db,
            org,
            "first",
            json!([exposed("orders/{id}", "async", 5, json!({}), "out"),
            {"id": "out", "kind": "api_out"}]),
        )
        .await;
        let graph = json!({"nodes": [exposed("orders/{other}", "async", 5, json!({}), "w"),
            {"id": "w", "kind": "inject", "config": {"repeat_secs": 5}}]});
        let deploy = async |token: &str| {
            let (s, f, _) = call(
                &server,
                "POST",
                "/api/v1/flows",
                token,
                org,
                Some(json!({"name": "second", "graph": graph})),
                None,
            )
            .await;
            assert_eq!(s, 201, "{f}");
            let path = format!("/api/v1/flows/{}/deploy", f["id"]);
            let (s, e, _) = call(&server, "POST", &path, token, org, Some(json!({})), None).await;
            assert_eq!(s, 400, "{e}");
            let mut codes: Vec<(String, Value)> = e["errors"]["violations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| (v["code"].as_str().unwrap().to_string(), v["args"].clone()))
                .collect();
            codes.sort_by(|a, b| a.0.cmp(&b.0));
            codes
        };
        assert_eq!(
            deploy(&env.alice).await,
            vec![
                (
                    "flow-api-node-not-allowed".to_string(),
                    json!({"kind": "inject"})
                ),
                ("flow-api-route-taken".to_string(), json!({"flow": "first"})),
            ]
        );
        // A member may write the flow, not expose it.
        let codes = deploy(&env.bob).await;
        assert!(
            codes.contains(&(
                "access-denied".to_string(),
                json!({"permission": "flows:expose"})
            )),
            "{codes:?}"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_run_waits_for_the_person_who_decides_its_proposal() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        let def =
            json!({"key": "job", "name": "Job", "properties": [{"key": "ref", "kind": "text"}]});
        let (s, r, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/types",
            &env.alice,
            org,
            Some(json!({"def": def})),
            None,
        )
        .await;
        assert!((200..300).contains(&s), "{r}");
        let flow = deployed(
            &env.db,
            org,
            "jobs",
            json!([exposed("jobs", "auto", 1, json!({}), "w"),
                   {"id": "w", "kind": "object_upsert",
                    "config": {"object_type": "job", "key": "ref", "propose": true},
                    "outputs": [{"port": 0, "targets": ["out"]}]},
                   {"id": "out", "kind": "api_out"}]),
        )
        .await;
        let rt = Runtime {
            server: &server,
            org,
            flow,
        };
        let (_, me, _) = call(
            &server,
            "GET",
            "/api/v1/user-info",
            &env.alice,
            0,
            None,
            None,
        )
        .await;
        let alice = me["id"].as_i64().unwrap();
        let key = pnex_backend::services::flow_runs::callback_key(
            &env.db, &env.ring, org, alice, flow, false,
        )
        .await
        .unwrap()
        .expect("a first key");

        // The callback listener: each request it gets, headers and body.
        let got = std::sync::Arc::new(std::sync::Mutex::new(
            Vec::<(axum::http::HeaderMap, String)>::new(),
        ));
        let sink = got.clone();
        let app = axum::Router::new().route(
            "/cb",
            axum::routing::post(move |h: axum::http::HeaderMap, b: String| {
                let sink = sink.clone();
                async move { sink.lock().unwrap().push((h, b)) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let callback = format!("http://{}/cb", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let start = async |cb: &str| {
            let res = server
                .get("/api/v1/x/jobs")
                .add_header("Authorization", format!("Bearer {}", env.alice))
                .add_header("X-Org-Id", org.to_string())
                .add_header("Callback-Url", cb.to_string())
                .await;
            let body: Value = serde_json::from_str(&res.text()).unwrap_or(Value::Null);
            (res.status_code().as_u16(), body)
        };
        // A callback address outside http(s), or with credentials, is refused: no run.
        for bad in ["ftp://example.com/cb", "https://u:p@example.com/cb"] {
            let (s, e) = start(bad).await;
            assert_eq!(s, 422, "{bad}: {e}");
            assert_eq!(e["errors"]["fields"]["header.callback-url"], "invalid");
        }

        // The write becomes a proposal: the run waits, and says for what.
        let (s, run) = start(&callback).await;
        assert_eq!(s, 202, "{run}");
        let id = run["id"].as_str().unwrap().to_string();
        let upsert = async |run: &str, r: &str| {
            let req = json!({"node": rt.node("w", Some(run)), "title": format!("Job {r}"),
                             "properties": {"ref": r}});
            rt.post("ontology/upsert", req).await
        };
        let (s, ack) = upsert(&id, "A1").await;
        assert_eq!((s, &ack["proposed"]), (200, &json!(true)), "{ack}");
        let proposal = ack["proposal_id"].as_str().unwrap().to_string();
        let read = async |id: &str| {
            call(
                &server,
                "GET",
                &format!("/api/v1/runs/{id}"),
                &env.alice,
                org,
                None,
                None,
            )
            .await
            .1
        };
        let r = read(&id).await;
        assert_eq!(r["status"], "waiting_human", "{r}");
        assert_eq!(r["proposal"]["id"], json!(proposal));
        assert!(r["proposal"].get("assignee_ref").is_none());
        // A waiting run lends no rights: the next nodes of this pass do nothing.
        let (s, _) = upsert(&id, "A2").await;
        assert_eq!(s, 403);

        // The caller hears that the run waits, signed with the key of the flow.
        let sent = pnex_backend::services::flow_runs::send_callbacks(&env.db, &env.ring)
            .await
            .unwrap();
        assert_eq!(sent, 1);
        {
            let got = got.lock().unwrap();
            let (h, body) = &got[0];
            let ts: i64 = h["x-pnex-timestamp"].to_str().unwrap().parse().unwrap();
            let want = pnex_notify::channels::webhook::signature(&key, ts, body.as_bytes());
            assert_eq!(h["x-pnex-signature"].to_str().unwrap(), want);
            let view: Value = serde_json::from_str(body).unwrap();
            assert_eq!(view["status"], "waiting_human");
        }
        // Nothing new: nothing sent again.
        let sent = pnex_backend::services::flow_runs::send_callbacks(&env.db, &env.ring)
            .await
            .unwrap();
        assert_eq!(sent, 0);

        // Accepted: the same call comes back to api_in, with the decision.
        let decide = async |p: &str, d: &str| {
            let (s, r, _) = call(
                &server,
                "POST",
                &format!("/api/v1/proposals/{p}/decision"),
                &env.alice,
                org,
                Some(json!({"decision": d})),
                None,
            )
            .await;
            assert_eq!(s, 200, "{r}");
        };
        decide(&proposal, "accept").await;
        // The trigger writes the call; the server sweep numbers it within its tick.
        pnex_backend::services::flow_events::sweep(&env.db, None)
            .await
            .unwrap();
        let r = read(&id).await;
        assert_eq!(r["status"], "running", "{r}");
        let calls = rt.calls().await;
        let back: Vec<_> = calls.iter().filter(|c| c["run_id"] == json!(id)).collect();
        assert_eq!(back.len(), 2);
        assert!(back[0].get("decision").is_none());
        assert_eq!(back[1]["decision"]["status"], "accepted");
        assert_eq!(back[1]["decision"]["proposal_id"], json!(proposal));
        rt.answer(&id, json!({"done": true})).await;
        assert_eq!(read(&id).await["status"], "succeeded");
        pnex_backend::services::flow_runs::send_callbacks(&env.db, &env.ring)
            .await
            .unwrap();
        let last: Value = serde_json::from_str(&got.lock().unwrap().last().unwrap().1).unwrap();
        assert_eq!(last["status"], "succeeded");

        // Rejected: the run fails, with the reason.
        let (_, run) = start(&callback).await;
        let other = run["id"].as_str().unwrap().to_string();
        let (_, ack) = upsert(&other, "B1").await;
        decide(ack["proposal_id"].as_str().unwrap(), "reject").await;
        let r = read(&other).await;
        assert_eq!(
            (r["status"].as_str(), r["error"].as_str()),
            (Some("failed"), Some("proposal rejected")),
            "{r}"
        );

        // Live stream: the run as it is, then the stream ends since it is over.
        let res = server
            .get(&format!("/api/v1/runs/{other}/events"))
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 200);
        let text = res.text();
        assert!(
            text.contains("event: run") && text.contains("\"failed\""),
            "{text}"
        );
        // Someone else follows nothing.
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        let res = server
            .get(&format!("/api/v1/runs/{other}/events"))
            .add_header("Authorization", format!("Bearer {}", env.bob))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 404);

        // A member may not renew the key; the owner gets a new one, and the old one stops.
        let path = format!("/api/v1/flows/{flow}/callback-key");
        let (s, _, _) = call(&server, "POST", &path, &env.bob, org, None, None).await;
        assert_eq!(s, 403);
        let (s, k, _) = call(&server, "POST", &path, &env.alice, org, None, None).await;
        assert_eq!(s, 200, "{k}");
        let renewed = k["callback_key"].as_str().unwrap();
        assert!(renewed.starts_with("pnexcb_") && renewed != key);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_run_as_its_service_account_only_proposes() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let ok = async |path: &str, body: Value| {
            let (s, r, _) = call(&server, "POST", path, &env.alice, org, Some(body), None).await;
            assert!((200..300).contains(&s), "{path}: {s} {r}");
            r
        };
        let def = json!({"key": "job", "name": "Job", "properties": [{"key": "ref", "kind": "text", "unique": true}]});
        ok("/api/v1/ontology/types", json!({"def": def})).await;
        // One account that may propose, one that only reads.
        let account = async |name: &str, permissions: Value| {
            let sa = ok("/api/v1/iam/service-accounts", json!({"name": name})).await;
            let role = ok("/api/v1/iam/roles", json!({"key": format!("{name}-role"), "name": name,
                "statements": [{"effect": "allow", "permissions": permissions}]})).await;
            ok("/api/v1/iam/assignments", json!({"service_account_id": sa["id"], "role_id": role["id"]})).await;
        };
        account("jobs-api", json!(["ontology:read", "ontology.actions:ask"])).await;
        account("reader-api", json!(["ontology:read"])).await;
        let graph = |route: &str, account: &str| {
            let mut input = exposed(route, "async", 5, json!({}), "w");
            input["config"]["run_as"] = json!(format!("service_account:{account}"));
            json!([input,
                   {"id": "w", "kind": "object_upsert", "config": {"object_type": "job", "key": "ref"},
                    "outputs": [{"port": 0, "targets": ["out"]}]},
                   {"id": "out", "kind": "api_out", "config": {"body": {"done": "payload"}}}])
        };
        let flow = deployed(&env.db, org, "jobs", graph("jobs", "jobs-api")).await;
        let rt = Runtime { server: &server, org, flow };
        let upsert = async |rt: &Runtime<'_>, run: &str| {
            let req = json!({"node": rt.node("w", Some(run)), "title": "Job A1", "properties": {"ref": "A1"}});
            rt.post("ontology/upsert", req).await
        };

        // The node writes, but the run acts as the account: a proposal, and the run waits.
        let (s, run, _) = call(&server, "GET", "/api/v1/x/jobs", &env.bob, org, None, None).await;
        assert_eq!(s, 202, "{run}");
        let id = run["id"].as_str().unwrap().to_string();
        let (s, ack) = upsert(&rt, &id).await;
        assert_eq!((s, &ack["proposed"]), (200, &json!(true)), "{ack}");
        let (_, r, _) = call(&server, "GET", &format!("/api/v1/runs/{id}"), &env.bob, org, None, None).await;
        assert_eq!(r["status"], "waiting_human", "{r}");

        // An account without the right to propose writes nothing.
        let other = deployed(&env.db, org, "readers", graph("readers", "reader-api")).await;
        let rt2 = Runtime { server: &server, org, flow: other };
        let (_, run, _) = call(&server, "GET", "/api/v1/x/readers", &env.bob, org, None, None).await;
        let (s, e) = upsert(&rt2, run["id"].as_str().unwrap()).await;
        assert_eq!(s, 403, "{e}");

        // The deploy checks the account: known, and serving this exposure alone.
        let deploy = async |route: &str, account: &str| {
            let f = ok("/api/v1/flows", json!({"name": route, "graph": {"nodes": graph(route, account)}})).await;
            let path = format!("/api/v1/flows/{}/deploy", f["id"]);
            let (_, e, _) = call(&server, "POST", &path, &env.alice, org, Some(json!({})), None).await;
            e["errors"]["violations"].as_array().cloned().unwrap_or_default()
                .iter().map(|v| (v["code"].as_str().unwrap_or("").to_string(), v["args"].clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(deploy("ghost", "nobody").await,
            vec![("flow-api-run-as-unknown".to_string(), json!({"name": "nobody"}))]);
        assert_eq!(deploy("twice", "jobs-api").await,
            vec![("flow-api-run-as-taken".to_string(), json!({"flow": "jobs"}))]);

        // The contract lists what the reader may call.
        env.db
            .execute_unprepared(&format!(
                "UPDATE flow_versions SET graph = jsonb_set(graph, '{{nodes,0,config,callers}}', '[\"role:owner\"]') \
                 WHERE flow_id = {other}"
            ))
            .await
            .unwrap();
        let paths = async |token: &str| {
            let (s, doc, _) = call(&server, "GET", "/api/v1/x/openapi.json", token, org, None, None).await;
            assert_eq!(s, 200, "{doc}");
            assert_eq!(doc["openapi"], "3.1.0");
            let mut p: Vec<String> = doc["paths"].as_object().unwrap().keys().cloned().collect();
            p.sort();
            p
        };
        assert_eq!(paths(&env.alice).await, vec!["/api/v1/x/jobs", "/api/v1/x/readers"]);
        assert_eq!(paths(&env.bob).await, vec!["/api/v1/x/jobs"]);

        // A link the outside system moved: the account neither closes it nor opens another.
        ok("/api/v1/ontology/link-types", json!({"key": "next", "name": "Next",
            "from_types": ["job"], "to_types": ["job"]})).await;
        let mut ids = Vec::new();
        for r in ["B1", "B2", "B3"] {
            let job = json!({"type_key": "job", "title": r, "properties": {"ref": r}});
            ids.push(ok("/api/v1/ontology/objects", job).await["id"].clone());
        }
        let join = async |route: &str, run_as: Option<&str>, target: &Value| {
            let mut input = exposed(route, "async", 5, json!({}), "l");
            if let Some(a) = run_as {
                input["config"]["run_as"] = json!(a);
            }
            let flow = deployed(&env.db, org, route, json!([input,
                {"id": "l", "kind": "link_upsert", "config": {"link_type": "next", "link_key": "@external:erp"}},
                {"id": "out", "kind": "api_out"}])).await;
            let rt = Runtime { server: &server, org, flow };
            let (s, run, _) = call(&server, "GET", &format!("/api/v1/x/{route}"), &env.alice, org, None, None).await;
            assert_eq!(s, 202, "{run}");
            rt.post("ontology/link", json!({"node": rt.node("l", run["id"].as_str()), "source_id": ids[0],
                "target_id": target, "link_external_id": "L-1"})).await
        };
        let (s, link) = join("links", None, &ids[1]).await;
        assert_eq!(s, 200, "{link}");
        let (s, e) = join("moves", Some("service_account:jobs-api"), &ids[2]).await;
        assert_eq!(s, 403, "{e}");
        let (s, l) = join("again", None, &ids[1]).await;
        assert_eq!((s, &l["id"]), (200, &link["id"]), "still the open one");
    })
    .await;
}

/// What a write of an exposed flow answers, and what it leaves, stay within what the caller
/// of the run may read (business-automation.md D1422).
#[tokio::test]
#[serial]
async fn a_write_of_a_run_stays_within_the_rights_of_its_caller() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let (_, bob, _) = call(&server, "GET", "/api/v1/user-info", &env.bob, 0, None, None).await;
        let ok = async |method: &str, path: &str, body: Value| {
            let (s, r, _) = call(&server, method, path, &env.alice, org, Some(body), None).await;
            assert!((200..300).contains(&s), "{path}: {s} {r}");
            r
        };
        let secret = json!("sensitive");
        ok("POST", "/api/v1/ontology/types", json!({"def": {"key": "job", "name": "Job", "properties": [
            {"key": "ref", "kind": "text"}, {"key": "iban", "kind": "text", "classification": secret},
            {"key": "region", "kind": "enum", "values": ["north", "south"]}]}})).await;
        ok("POST", "/api/v1/ontology/link-types", json!({"key": "next", "name": "Next",
            "from_types": ["job"], "to_types": ["job"], "attributes": [
                {"key": "cost", "kind": "text", "classification": secret}]})).await;
        let attributes = format!("/api/v1/iam/members/{}/attributes", bob["id"]);
        ok("PUT", &attributes, json!({"attributes": {"area": ["north"]}})).await;
        ok("PUT", "/api/v1/iam/row-policies/job", json!({"property": "region", "attribute": "area"})).await;
        let link = |id: &str, close: bool| json!({"id": id, "kind": "link_upsert", "config": {
            "link_type": "next", "link_key": "@external:erp", "close": close}});
        let flow = deployed(&env.db, org, "jobs", json!([
            exposed("jobs", "async", 5, json!({}), "w"),
            {"id": "w", "kind": "object_upsert", "config": {"object_type": "job", "key": "ref"}},
            link("open", false), link("close", true), {"id": "out", "kind": "api_out"}])).await;
        let rt = Runtime { server: &server, org, flow };
        let run_of = async |token: &str| {
            let (s, run, _) = call(&server, "GET", "/api/v1/x/jobs", token, org, None, None).await;
            assert_eq!(s, 202, "{run}");
            run["id"].as_str().unwrap().to_string()
        };
        let (alice, bob) = (run_of(&env.alice).await, run_of(&env.bob).await);
        let write = async |run: &str, r: &str, region: &str| {
            rt.post("ontology/upsert", json!({"node": rt.node("w", Some(run)), "title": r,
                "properties": {"ref": r, "region": region, "iban": "FR76"}})).await
        };
        let mut ids = Vec::new();
        for (run, r, region) in [(&alice, "s1", "south"), (&alice, "s2", "south"), (&bob, "n1", "north"), (&bob, "n2", "north")] {
            let (s, a) = write(run, r, region).await;
            assert_eq!(s, 200, "{a}");
            // The owner reads the value, a member does not.
            assert_eq!(a["object"]["properties"].get("iban").is_some(), run == &alice, "{a}");
            ids.push(a["object"]["id"].clone());
        }
        // Neither made out of their rows, nor sent out of them.
        for r in ["new", "n1"] {
            let (s, e) = write(&bob, r, "south").await;
            assert_eq!(s, 400, "{e}");
        }

        let join = async |run: &str, node: &str, ends: [&Value; 2], id: &str| {
            rt.post("ontology/link", json!({"node": rt.node(node, Some(run)), "source_id": ends[0],
                "target_id": ends[1], "link_external_id": id, "attributes": {"cost": "9"}})).await
        };
        let (s, l) = join(&alice, "open", [&ids[0], &ids[1]], "L-1").await;
        assert_eq!((s, &l["attributes"]["cost"]), (200, &json!("9")), "{l}");
        let (s, l) = join(&bob, "open", [&ids[2], &ids[3]], "L-2").await;
        assert_eq!((s, l["attributes"].get("cost")), (200, None), "{l}");
        // The identity names a link between objects they do not see.
        for node in ["close", "open"] {
            let (s, e) = join(&bob, node, [&ids[2], &ids[3]], "L-1").await;
            assert_eq!(s, 404, "{e}");
        }
        let (s, _) = join(&alice, "close", [&ids[0], &ids[1]], "L-1").await;
        assert_eq!(s, 200, "still open");
    })
    .await;
}

/// A change asked for again answers the decision it has; a caller hears each state, and an
/// ended run does not stay for good (business-automation.md D1424, D1425).
#[tokio::test]
#[serial]
async fn a_run_follows_the_decision_already_made_and_is_purged() {
    use pnex_backend::services::flow_runs;
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        let api = async |method: &str, path: &str, body: Option<Value>| {
            let (s, r, _) = call(&server, method, path, &env.alice, org, body, None).await;
            assert!((200..300).contains(&s), "{path}: {s} {r}");
            r
        };
        let def = json!({"key": "job", "name": "Job", "properties": [{"key": "ref", "kind": "text"}]});
        api("POST", "/api/v1/ontology/types", Some(json!({"def": def}))).await;
        let flow = deployed(&env.db, org, "jobs", json!([
            exposed("jobs", "async", 5, json!({}), "w"),
            {"id": "w", "kind": "object_upsert", "config": {"object_type": "job", "key": "ref", "propose": true}},
            {"id": "out", "kind": "api_out"}])).await;
        let rt = Runtime { server: &server, org, flow };
        // A new run that asks for job `r`: its id and its state after.
        let ask = async |r: &str| {
            let run = api("GET", "/api/v1/x/jobs", None).await["id"].as_str().unwrap().to_string();
            let (s, a) = rt.post("ontology/upsert", json!({"node": rt.node("w", Some(&run)), "title": r,
                "properties": {"ref": r}})).await;
            assert_eq!(s, 200, "{a}");
            let state = api("GET", &format!("/api/v1/runs/{run}"), None).await;
            (run, state, a["proposal_id"].clone())
        };
        let decide = async |p: &Value, d: &str| {
            let path = format!("/api/v1/proposals/{}/decision", p.as_str().unwrap());
            api("POST", &path, Some(json!({"decision": d}))).await
        };
        let (_, first, p) = ask("A").await;
        let (second, again, same) = ask("A").await;
        assert_eq!((&first["status"], &again["status"]), (&json!("waiting_human"), &json!("waiting_human")));
        assert_eq!(p, same);
        // Its caller was not there while it waited: the end is told all the same.
        let tries = async |sql: &str| {
            env.db.execute_unprepared(&format!("UPDATE flow_runs SET {sql} WHERE id = '{second}'")).await.unwrap()
        };
        tries("callback_url = 'http://127.0.0.1:9/', callback_attempts = 8").await;
        assert_eq!(flow_runs::send_callbacks(&env.db, &env.ring).await.unwrap(), 0);
        decide(&p, "reject").await;
        let count = async |of: &str| {
            let sql = format!("SELECT count(*) AS n FROM flow_runs WHERE {of}");
            let row = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, sql));
            row.await.unwrap().unwrap().try_get::<i64>("", "n").unwrap()
        };
        assert_eq!(count(&format!("id = '{second}' AND callback_attempts = 0")).await, 1);
        let (_, refused, _) = ask("A").await;
        assert_eq!((&refused["status"], &refused["error"]), (&json!("failed"), &json!("proposal rejected")));

        // Ended for longer than the retention: gone, and the others stay.
        tries("finished_at = now() - interval '91 days'").await;
        assert_eq!(flow_runs::purge(&env.db).await.unwrap(), 1);
        // A run that names an erased person goes with them.
        env.db.execute_unprepared("UPDATE flow_runs SET input = '{\"mail\": \"Ann@example.com\"}'").await.unwrap();
        flow_runs::forget(&env.db, org, vec!["ann@example.com".into()]).await.unwrap();
        assert_eq!(count("true").await, 0);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn an_exposed_agent_runs_for_its_caller_and_ends_in_its_run() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        let spec = json!({ "level": "internal", "timeout_secs": 120, "llm_calls_max": 5,
                           "tools": ["query_ontology"], "max_steps": 3 });
        let (s, agent, _) = call(&server, "POST", "/api/v1/agents", &env.alice, org,
            Some(json!({ "name": "triage", "role": "viewer", "spec": spec })), None).await;
        assert_eq!(s, 201, "{agent}");
        let agent_id = agent["id"].as_str().unwrap().to_string();
        let flow = deployed(
            &env.db,
            org,
            "triage",
            json!([exposed("triage", "async", 5, json!({}), "agent"),
                   {"id": "agent", "kind": "agent_run", "config": {"agent_id": agent_id}},
                   {"id": "done", "kind": "agent_run_finished", "config": {"agent_id": agent_id},
                    "outputs": [{"port": 0, "targets": ["out"]}]},
                   {"id": "out", "kind": "api_out", "config": {"body": {"run": "payload"}}}]),
        )
        .await;
        let sql = |q: String| {
            let db = env.db.clone();
            async move {
                db.query_one_raw(sea_orm::Statement::from_string(
                    sea_orm::DatabaseBackend::Postgres,
                    q,
                ))
                .await
                .unwrap()
            }
        };
        let alice: i64 = sql("SELECT id FROM users WHERE email = 'alice@example.com'".into())
            .await
            .unwrap()
            .try_get("", "id")
            .unwrap();
        sql(format!("UPDATE flows SET deployed_by = {alice} WHERE id = {flow} RETURNING id")).await;
        let rt = Runtime { server: &server, org, flow };

        let (s, run, _) = call(&server, "GET", "/api/v1/x/triage", &env.alice, org, None, None).await;
        assert_eq!(s, 202, "{run}");
        let id = run["id"].as_str().unwrap().to_string();

        // Outside a run, the node of an exposed flow starts nothing.
        let (s, r) = rt.post("agent-run", json!({"node": rt.node("agent", None)})).await;
        assert_eq!((s, r["port"].as_i64(), r["code"].as_str()), (200, Some(1), Some("flow-api-outside-run")), "{r}");

        // In the run, the agent run answers its caller.
        let (s, r) = rt.post("agent-run", json!({"node": rt.node("agent", Some(&id))})).await;
        assert_eq!((s, r["port"].as_i64()), (200, Some(0)), "{r}");
        let agent_run = r["run_id"].as_str().unwrap().to_string();
        let row = sql(format!(
            "SELECT flow_run_id::text AS f, acts_for, job_id FROM agent_runs WHERE id = '{agent_run}'"
        ))
        .await
        .unwrap();
        assert_eq!(row.try_get::<String>("", "f").unwrap(), id);
        assert_eq!(row.try_get::<i64>("", "acts_for").unwrap(), alice);

        // Its end goes back to this flow, as a message of the run.
        let job: uuid::Uuid = row.try_get("", "job_id").unwrap();
        sql(format!("UPDATE runner_jobs SET state = 'succeeded' WHERE id = '{job}' RETURNING id")).await;
        let ev = pnex_backend::services::agent_chains::claim_finished(&env.db, org, job)
            .await
            .unwrap()
            .expect("an ended run");
        assert_eq!((ev.flow_id, ev.flow_run_id.as_deref()), (Some(flow), Some(id.as_str())));
        let wanted = pnex_core::agent_chains::AgentRunFinishedConfig {
            agent_id: agent_id.clone(),
            ..Default::default()
        };
        assert!(ev.matches_in(&wanted, flow) && !ev.matches_in(&wanted, flow + 1));
    })
    .await;
}

async fn mcp(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    set: &str,
    msg: Value,
) -> Value {
    let res = server
        .post(&format!("/api/v1/mcp{set}"))
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .json(&msg)
        .await;
    assert_eq!(res.status_code(), 200, "{}", res.text());
    res.json::<Value>()["result"].clone()
}

#[tokio::test]
#[serial]
async fn mcp_serves_each_exposed_flow_as_a_tool() {
    with_app(|server, env| async move {
        let org = org_of(&server, &env.alice).await;
        let map = json!({"customer_id": "path.customer_id", "limit": "query.limit | max(500)"});
        let flow = deployed(
            &env.db,
            org,
            "Orders of a customer",
            json!([exposed("orders/{customer_id}", "async", 1, map, "out"),
                   {"id": "out", "kind": "api_out", "config": {"body": {"orders": "payload"}}}]),
        )
        .await;
        let rt = Runtime {
            server: &server,
            org,
            flow,
        };
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let names = |r: &Value| -> Vec<String> {
            r["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect()
        };
        let name = "flow_get_orders_customer_id";

        // One tool per flow, with the schema of its mapping, in the full list and its set.
        let all = mcp(&server, &env.alice, org, "", list.clone()).await;
        let tool = all["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{name} missing"));
        assert_eq!(tool["title"], "Orders of a customer");
        assert_eq!(tool["annotations"]["readOnlyHint"], false);
        assert_eq!(
            tool["inputSchema"]["required"],
            json!(["customer_id", "limit"])
        );
        assert_eq!(tool["inputSchema"]["properties"]["limit"]["maximum"], 500.0);
        let flows = names(&mcp(&server, &env.alice, org, "?set=flows", list.clone()).await);
        assert_eq!(flows.len(), 3, "{flows:?}");
        assert!(flows.contains(&name.to_string()) && flows.contains(&"flows_runs_get".into()));
        let records = names(&mcp(&server, &env.alice, org, "?set=records", list.clone()).await);
        assert!(
            !records.iter().any(|n| n.starts_with("flow_")),
            "{records:?}"
        );

        // An async flow waits like auto, then answers its run, read later by its id.
        let ask = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": name, "arguments": {"customer_id": "c-1", "limit": 20}}});
        let started = std::time::Instant::now();
        let r = mcp(&server, &env.alice, org, "", ask).await;
        assert!(started.elapsed() >= std::time::Duration::from_secs(1));
        assert_eq!(r["isError"], false, "{r}");
        let run: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        let id = run["id"].as_str().unwrap().to_string();
        let calls = rt.calls().await;
        assert_eq!(
            calls[0]["input"],
            json!({"customer_id": "c-1", "limit": 20})
        );
        rt.answer(&id, json!({"orders": [1]})).await;
        let read = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "flows_runs_get", "arguments": {"id": id}}});
        let r = mcp(&server, &env.alice, org, "", read).await;
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("succeeded"),
            "{r}"
        );

        // A mapping refusal stays a tool error, and no run starts.
        let bad = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
            "name": name, "arguments": {"customer_id": "c-1", "limit": 900}}});
        let r = mcp(&server, &env.alice, org, "", bad).await;
        assert_eq!(r["isError"], true, "{r}");

        // Bob is in no org of alice: alice's flows are no tool of his.
        let bob_org = org_of(&server, &env.bob).await;
        let his = names(&mcp(&server, &env.bob, bob_org, "?set=flows", list).await);
        assert!(!his.contains(&name.to_string()), "{his:?}");
    })
    .await;
}
