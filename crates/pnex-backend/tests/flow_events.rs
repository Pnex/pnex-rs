//! Durable flow events (flow-engine.md §3.12, D1294): the cursor of a trigger node, its
//! filter, what comes back after a stop, and who may read.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL) and the compose `rustfs` service, database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
use pnex_backend::services::flow_events;
use pnex_backend::services::ontology::{changes, flow_nodes, links, Actor, OntologyError};
use pnex_core::ontology::api::LinkInput;
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use serde_json::{json, Value};
use serial_test::serial;

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, i64, DatabaseConnection, String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    with_app_ctx(|server, org, ctx, token| f(server, org, ctx.db.clone(), token)).await;
}

async fn with_app_ctx<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, i64, loco_rs::app::AppContext, String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-fe-1") };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            let org = server
                .get("/api/v1/user-info")
                .add_header("Authorization", format!("Bearer {alice}"))
                .await
                .json::<Value>()["orgs"][0]["id"]
                .as_i64()
                .unwrap();
            f(server, org, ctx, alice).await
        },
    )
    .await;
}

/// A deployed flow with a trigger `t` on the commits of the table `clean`.
async fn deploy(db: &DatabaseConnection, org: i64) -> i64 {
    deploy_trigger(db, org, "dataset_trigger", json!({ "dataset": "clean" })).await
}

async fn deploy_trigger(db: &DatabaseConnection, org: i64, kind: &str, config: Value) -> i64 {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use sea_orm::{ActiveModelTrait, Set};
    let flow = flows::ActiveModel {
        name: Set("durable".into()),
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
        graph: Set(json!({ "nodes": [
            {"id": "t", "kind": kind, "config": config,
             "outputs": [{"port": 0, "targets": ["d"]}]},
            {"id": "d", "kind": "debug"}
        ] })),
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

async fn commit(db: &DatabaseConnection, org: i64, dataset: &str, reference: &str) {
    let event = json!({ "event": "dataset.committed", "dataset_id": "d", "dataset": dataset,
                        "reference": reference, "counts": {}, "ts_ms": 1 });
    flow_events::record(db, org, flow_events::DATASET, &event)
        .await
        .unwrap();
    flow_events::publish(db, None, org).await.unwrap();
}

struct Node<'a> {
    server: &'a axum_test::TestServer,
    node: Value,
}

impl Node<'_> {
    async fn post(&self, path: &str, token: &str, body: Value) -> (u16, Value) {
        let res = self
            .server
            .post(&format!("/internal/flow/events/{path}"))
            .add_header("x-pnex-flow-token", token)
            .json(&body)
            .await;
        let body = serde_json::from_str(&res.text()).unwrap_or(Value::Null);
        (res.status_code().as_u16(), body)
    }

    async fn read(&self, after: Option<i64>, limit: usize) -> (Vec<String>, Value) {
        let body = json!({ "node": self.node, "after": after, "limit": limit });
        let (s, r) = self.post("read", "tok-fe-1", body).await;
        assert_eq!(s, 200, "{r}");
        let refs = r["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                e["payload"]["reference"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        (refs, r)
    }

    async fn ack(&self, up_to: &Value) {
        let body = json!({ "node": self.node, "up_to": up_to });
        let (s, r) = self.post("ack", "tok-fe-1", body).await;
        assert_eq!(s, 200, "{r}");
    }
}

/// Against a real Iggy (`PNEX_TEST_IGGY_URL`).
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_new_event_wakes_the_triggers_of_its_org() {
    let Ok(url) = std::env::var("PNEX_TEST_IGGY_URL") else {
        eprintln!("PNEX_TEST_IGGY_URL unset — skipped");
        return;
    };
    with_app(|_, org, db, _| async move {
        let bus = pnex_bus::Bus::new(url);
        let channel = pnex_core::flow_events::wake_channel(org);
        let mut woken = bus.subscribe(&[&channel]).await.unwrap();
        let event = json!({ "event": "dataset.committed", "dataset": "clean" });
        flow_events::record(&db, org, flow_events::DATASET, &event)
            .await
            .unwrap();
        flow_events::publish(&db, Some(bus), org).await.unwrap();
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), woken.next()).await;
        assert!(matches!(got, Ok(Some(pnex_bus::Event::Message(_)))));
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_trigger_resumes_at_what_its_flow_did_not_finish() {
    with_app(|server, org, db, _| async move {
        let flow = deploy(&db, org).await;
        let node = Node {
            server: &server,
            node: json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": "t"}),
        };
        // A new flow gets no history.
        commit(&db, org, "clean", "before").await;
        let (refs, first) = node.read(None, 100).await;
        assert!(refs.is_empty(), "{refs:?}");

        // Written while the flow is stopped, filtered by the deployed config.
        for (dataset, r) in [
            ("clean", "a"),
            ("other", "x"),
            ("clean", "b"),
            ("clean", "c"),
        ] {
            commit(&db, org, dataset, r).await;
        }
        let (refs, all) = node.read(None, 100).await;
        assert_eq!(refs, ["a", "b", "c"]);
        // The limit stops before the next match, and says that more waits.
        let (refs, two) = node.read(first["next"].as_i64(), 2).await;
        assert_eq!((refs.len(), &two["more"]), (2, &json!(true)));

        // `a` finished, then the runtime is killed: `b` then `c` come back, one by one.
        node.ack(&all["events"][0]["position"]).await;
        let (refs, r) = node.read(None, 100).await;
        assert_eq!(refs, ["b"]);
        let after = r["next"].as_i64();
        assert!(
            node.read(after, 100).await.0.is_empty(),
            "b is not finished"
        );
        node.ack(&r["next"]).await;
        assert_eq!(node.read(after, 100).await.0, ["c"]);

        // Neither backwards, nor past what was handed out.
        node.ack(&first["next"]).await;
        node.ack(&json!(i64::MAX)).await;
        assert_eq!(node.read(None, 100).await.0, ["c"]);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn an_event_that_stops_the_runtime_five_times_is_skipped() {
    with_app(|server, org, db, _| async move {
        let flow = deploy(&db, org).await;
        let node = Node {
            server: &server,
            node: json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": "t"}),
        };
        node.read(None, 100).await;
        commit(&db, org, "clean", "poison").await;
        commit(&db, org, "clean", "good").await;
        for start in 0..5 {
            let (refs, r) = node.read(None, 100).await;
            assert_eq!(refs[0], "poison", "start {start}");
            assert!(r["skipped"].is_null(), "start {start}: {r}");
        }
        let (refs, r) = node.read(None, 100).await;
        assert_eq!(refs, ["good"]);
        assert!(r["skipped"].is_i64(), "{r}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn only_a_deployed_trigger_reads_and_old_events_leave() {
    with_app(|server, org, db, _| async move {
        let flow = deploy(&db, org).await;
        let at = |id: &str, org: i64, version: i64| Node {
            server: &server,
            node: json!({"org_id": org, "flow_id": flow, "version": version, "node_id": id}),
        };
        let trigger = at("t", org, 1);
        for path in ["read", "ack"] {
            let body = |n: &Node| json!({ "node": n.node, "limit": 1, "up_to": 1 });
            let (s, _) = trigger.post(path, "wrong", body(&trigger)).await;
            assert_eq!(s, 401);
            // Another node, another version, another org.
            for n in [at("d", org, 1), at("t", org, 2), at("t", org + 1, 1)] {
                let (s, e) = n.post(path, "tok-fe-1", body(&n)).await;
                assert_eq!((s, &e["code"]), (403, &json!("flow-node-not-deployed")));
            }
        }

        trigger.read(None, 100).await;
        commit(&db, org, "clean", "old").await;
        db.execute_unprepared("UPDATE flow_events SET created_at = now() - interval '8 days'")
            .await
            .unwrap();
        assert!(trigger.read(None, 100).await.0.is_empty());
        flow_events::sweep(&db, None).await.unwrap();
        // The table is empty: the cursor still takes what comes next.
        commit(&db, org, "clean", "new").await;
        assert_eq!(trigger.read(None, 100).await.0, ["new"]);
    })
    .await;
}

/// An ontology change and its event are one transaction: a refused write leaves none, and
/// a type no trigger follows is not kept.
#[tokio::test]
#[serial]
async fn an_ontology_change_is_kept_with_the_write_that_made_it() {
    with_app(|server, org, db, alice| async move {
        let call = |method: &'static str, path: String, body: Value| {
            let (server, alice) = (&server, &alice);
            async move {
                let req = match method {
                    "PUT" => server.put(&path),
                    "DELETE" => server.delete(&path),
                    _ => server.post(&path),
                };
                let res = req
                    .add_header("Authorization", format!("Bearer {alice}"))
                    .add_header("X-Org-Id", org.to_string())
                    .json(&body)
                    .await;
                let body = serde_json::from_str::<Value>(&res.text()).unwrap_or(Value::Null);
                (res.status_code().as_u16(), body)
            }
        };
        let packs = "/api/v1/ontology/packs/investigation/install".to_string();
        let (s, e) = call("POST", packs, Value::Null).await;
        assert_eq!(s, 200, "{e}");
        let config = json!({ "object_type": "person", "on": ["object"], "skip_own": true });
        let flow = deploy_trigger(&db, org, "ontology_trigger", config).await;
        let node = Node {
            server: &server,
            node: json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": "t"}),
        };
        let create = |type_key: &str, title: &str| {
            let body = json!({ "type_key": type_key, "title": title, "properties": {} });
            call("POST", "/api/v1/ontology/objects".into(), body)
        };
        // Before the first start nothing is kept.
        create("person", "Before").await;
        node.read(None, 100).await;

        let (s, p) = create("person", "Alice Martin").await;
        assert!((200..300).contains(&s), "{p}");
        let (s, place) = create("place", "Depot").await;
        assert!((200..300).contains(&s), "{place}");
        let path = format!("/api/v1/ontology/objects/{}", p["id"].as_str().unwrap());
        let update = |version: i64| {
            json!({ "type_key": "person", "title": "Alice M.",
                                            "properties": {}, "expected_version": version })
        };
        let (s, e) = call("PUT", path.clone(), update(9)).await;
        assert_eq!(s, 409, "{e}");
        let (s, e) = call("PUT", path, update(1)).await;
        assert_eq!(s, 200, "{e}");
        // A link already open leaves the transaction usable: what follows it is saved.
        let (_, other) = create("place", "Harbour").await;
        let actor = Actor {
            source_dates: false,
            performer: None,
            transitions: Default::default(),
            user_id: None,
            role: OrgMemberRole::Admin,
            source_ref: "test".into(),
            ai: Default::default(),
        };
        let input = |target: &Value| LinkInput {
            link_type: "located_at".into(),
            source_id: p["id"].as_str().unwrap().into(),
            target_id: target["id"].as_str().unwrap().into(),
            ..Default::default()
        };
        let txn = db.begin().await.unwrap();
        links::create(&txn, org, &actor, &input(&place))
            .await
            .unwrap();
        let twice = links::create(&txn, org, &actor, &input(&place)).await;
        assert!(matches!(twice, Err(OntologyError::KeyTaken)), "{twice:?}");
        links::create(&txn, org, &actor, &input(&other))
            .await
            .unwrap();
        txn.commit().await.unwrap();
        let open = db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT 1 FROM resource_edges WHERE relation = 'located_at' AND valid_to IS NULL",
            ))
            .await
            .unwrap();
        assert_eq!(open.len(), 2);
        // A write of the flow itself: kept, and skipped for this flow.
        let own = json!({ "event": "object", "action": "object.update", "object_id": p["id"],
            "object_type": "person", "source_ref": format!("flow:{flow}@1:x"), "ts_ms": 1 });
        flow_events::record(&db, org, flow_events::ONTOLOGY, &own)
            .await
            .unwrap();
        flow_events::publish(&db, None, org).await.unwrap();

        let (_, r) = node.read(None, 100).await;
        let actions: Vec<&str> = r["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["payload"]["action"].as_str().unwrap())
            .collect();
        assert_eq!(actions, ["object.create", "object.update"], "{r}");
        let kept = db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT 1 FROM flow_events WHERE kind = 'ontology'",
            ))
            .await
            .unwrap();
        // Two links opened, the refused one left no event.
        assert_eq!(kept.len(), 5);
    })
    .await;
}

/// A flow starts when an object enters a state (business-automation.md D1413): at its
/// creation, by a person, by a pipeline only when asked, and never told the value.
#[tokio::test]
#[serial]
async fn a_flow_hears_an_object_enter_a_state() {
    with_app(|server, org, db, alice| async move {
        let call = |method: &'static str, path: String, body: Value| {
            let (server, alice) = (&server, &alice);
            async move {
                let req = match method {
                    "PUT" => server.put(&path),
                    _ => server.post(&path),
                };
                let res = req
                    .add_header("Authorization", format!("Bearer {alice}"))
                    .add_header("X-Org-Id", org.to_string())
                    .json(&body)
                    .await;
                assert!(res.status_code().is_success(), "{path}: {}", res.text());
                res.json::<Value>()
            }
        };
        let values = json!(["asked", "planned", "done"]);
        let spec = json!({ "key": "visit", "name": "Visit", "properties": [
            { "key": "status", "name": "Status", "kind": "enum", "values": values },
            { "key": "health", "name": "Health", "kind": "enum", "values": values,
              "classification": "sensitive" },
            { "key": "note", "name": "Note", "kind": "text" },
        ] });
        call(
            "POST",
            "/api/v1/ontology/types".into(),
            json!({ "def": spec }),
        )
        .await;

        let config = |property: &str, state: &str, pipelines: bool| {
            json!({ "object_type": "visit", "properties": [property], "states": [state],
                    "include_pipelines": pipelines })
        };
        // The deploy names a state the type does not have, and refuses a personal one.
        for (property, state, ok) in [
            ("status", "planned", true),
            ("status", "plannned", false),
            ("note", "planned", false),
            ("health", "planned", false),
        ] {
            let graph = serde_json::from_value(json!({ "nodes": [
                { "id": "t", "kind": "ontology_trigger", "config": config(property, state, false) }
            ] }))
            .unwrap();
            let v = flow_nodes::deploy_violations(&db, org, &graph)
                .await
                .unwrap();
            assert_eq!(v.is_empty(), ok, "{property} {state}: {v:?}");
        }

        let mut flows = Vec::new();
        for pipelines in [false, true] {
            let config = config("status", "planned", pipelines);
            flows.push(deploy_trigger(&db, org, "ontology_trigger", config).await);
        }
        let node = |i: usize| Node {
            server: &server,
            node: json!({"org_id": org, "flow_id": flows[i], "version": 1, "node_id": "t"}),
        };
        for i in [0, 1] {
            node(i).read(None, 100).await;
        }
        let create = |title: &'static str, status: &'static str| {
            let body = json!({ "type_key": "visit", "title": title,
                               "properties": { "status": status, "health": "done" } });
            call("POST", "/api/v1/ontology/objects".into(), body)
        };
        let born = create("Born planned", "planned").await;
        let moved = create("Moved", "asked").await;
        let path = format!("/api/v1/ontology/objects/{}", moved["id"].as_str().unwrap());
        // It enters once, then changes without leaving its state, then leaves it.
        for (version, status, note) in [(1, "planned", "a"), (2, "planned", "b"), (3, "done", "b")]
        {
            let body = json!({ "type_key": "visit", "title": "Moved", "expected_version": version,
                               "properties": { "status": status, "note": note, "health": "done" } });
            call("PUT", path.clone(), body).await;
        }
        let copied = uuid::Uuid::new_v4().to_string();
        let change = changes::Change {
            org_id: org,
            action: "object.update".into(),
            object_id: copied.clone(),
            type_key: "visit".into(),
            source_ref: "pipeline:7".into(),
            before: json!({ "properties": { "status": "asked" } }).into(),
            after: json!({ "properties": { "status": "planned" } }).into(),
        };
        changes::write(&db, vec![change]).await.unwrap();
        flow_events::publish(&db, None, org).await.unwrap();

        let (born, moved) = (born["id"].as_str().unwrap(), moved["id"].as_str().unwrap());
        for (i, expected) in [(0, vec![born, moved]), (1, vec![born, moved, &copied])] {
            let (_, r) = node(i).read(None, 100).await;
            let events = r["events"].as_array().unwrap();
            let ids: Vec<&str> = events
                .iter()
                .map(|e| e["payload"]["object_id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, expected, "{r}");
            assert!(events.iter().all(|e| e["payload"].get("entered").is_none()));
        }
        // The value of a sensitive property is never kept in an event.
        let kept = db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT 1 FROM flow_events WHERE payload->'entered' ? 'health'",
            ))
            .await
            .unwrap();
        assert!(kept.is_empty());
    })
    .await;
}

/// A `table_consumer` node of a deployed flow (pipelines.md D1241), with the API of Alice.
struct Reader<'a> {
    node: Node<'a>,
    db: DatabaseConnection,
    token: String,
    org: i64,
    flow: i64,
    table: String,
}

impl Reader<'_> {
    async fn sql(&self, text: &str) {
        self.db.execute_unprepared(text).await.unwrap();
    }

    async fn load(&self, query: &str, rows: std::ops::Range<i64>) {
        let mut csv = "n;who\n".to_string();
        rows.for_each(|n| csv.push_str(&format!("{n};w{n}\n")));
        let path = format!(
            "/api/v1/datasets/{}/transactions/csv?{query}&delimiter=;",
            self.table
        );
        let res = self
            .node
            .server
            .post(&path)
            .add_header("Authorization", format!("Bearer {}", self.token))
            .add_header("X-Org-Id", self.org.to_string())
            .text(csv)
            .await;
        assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
    }

    async fn ask(&self, finished: Option<&Value>, start: bool) -> Value {
        let body = json!({ "node": self.node.node, "finished": finished, "start": start });
        let (s, r) = self.node.post("table-page", "tok-fe-1", body).await;
        assert_eq!(s, 200, "{r}");
        r
    }

    /// Finishes every page from here: `reset`, or the first and last `n` of a page.
    async fn all(&self) -> Vec<String> {
        let (mut out, mut finished) = (Vec::new(), None);
        loop {
            let r = self.ask(finished.as_ref(), false).await;
            assert_eq!(r["error"], Value::Null, "{r}");
            if r["page"].is_null() {
                assert_eq!(r["behind"], 0, "{r}");
                return out;
            }
            out.push(span(&r));
            finished = Some(r["page"]["id"].clone());
        }
    }
}

fn span(r: &Value) -> String {
    let rows = r["page"]["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("{r}"));
    match (r["page"]["topic"].as_str().unwrap(), rows.len()) {
        ("table.reset", 0) => "reset".into(),
        (_, len) => format!("{}-{}", text(&rows[0]["n"]), text(&rows[len - 1]["n"])),
    }
}

fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

async fn with_reader<F, Fut>(from: &'static str, f: F)
where
    F: FnOnce(Reader<'static>, loco_rs::app::AppContext) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    with_app_ctx(|server, org, ctx, token| async move {
        // The test process ends with the server.
        let server: &'static axum_test::TestServer = Box::leak(Box::new(server));
        let res = server
            .post("/api/v1/datasets")
            .add_header("Authorization", format!("Bearer {token}"))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({ "name": "series" }))
            .await;
        let table = res.json::<Value>()["id"].as_str().unwrap().to_string();
        let config = json!({ "dataset": "series", "from": from });
        let flow = deploy_trigger(&ctx.db, org, "table_consumer", config).await;
        let r = Reader {
            node: Node {
                server,
                node: json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": "t"}),
            },
            db: ctx.db.clone(),
            token,
            org,
            flow,
            table,
        };
        r.sql(&format!(
            "UPDATE flows SET deployed_by = (SELECT id FROM users LIMIT 1) WHERE id = {flow}"
        ))
        .await;
        f(r, ctx).await
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_consumer_reads_each_write_page_by_page_and_resumes_at_the_unfinished_one() {
    with_reader("now", |r, _| async move {
        let worker = common::spawn_pipeline_worker();
        r.load("kind=snapshot", 0..2).await;
        assert!(r.all().await.is_empty(), "a new flow gets no history");

        r.load("kind=append", 10..1210).await;
        let first = r.ask(None, false).await;
        assert_eq!(span(&first), "10-509");
        assert_eq!(first["behind"], 1);
        assert_eq!(first["page"]["rows"][0]["who"], "w10");
        // Not finished: a runtime that starts again gets the same rows.
        let again = r.ask(None, true).await;
        assert_eq!(span(&again), "10-509");
        // The page handed out before the stop no longer counts.
        let stale = r.ask(Some(&first["page"]["id"]), false).await;
        assert_eq!(span(&stale), "10-509");
        let second = r.ask(Some(&stale["page"]["id"]), false).await;
        assert_eq!(span(&second), "510-1009");
        // The node stops: its last word moves the cursor, and gets no page.
        let last = json!({ "node": r.node.node, "finished": second["page"]["id"], "last": true });
        let (s, none) = r.node.post("table-page", "tok-fe-1", last).await;
        assert_eq!((s, &none["page"]), (200, &Value::Null));
        r.load("kind=append", 2000..2001).await;
        assert_eq!(r.all().await, ["1010-1209", "2000-2000"]);

        // A write that replaces the Table says so, then gives every row.
        r.load("kind=snapshot", 5..8).await;
        assert_eq!(r.all().await, ["reset", "5-7"]);

        // The token of the runtime, and a deployed node, as every internal call.
        let body = json!({ "node": r.node.node });
        assert_eq!(r.node.post("table-page", "wrong", body).await.0, 401);
        let mut other = r.node.node.clone();
        other["org_id"] = json!(r.org + 1);
        let body = json!({ "node": other });
        assert_eq!(r.node.post("table-page", "tok-fe-1", body).await.0, 403);
        worker.abort();
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_consumer_from_the_beginning_passes_over_a_compaction() {
    use pnex_backend::services::datasets::{self, compaction};
    with_reader("beginning", |r, ctx| async move {
        let worker = common::spawn_pipeline_worker();
        for n in 0..3 {
            r.load("kind=append", n..n + 1).await;
        }
        let mut seen = r.all().await;
        seen.sort();
        assert_eq!(seen, ["0-0", "1-1", "2-2"]);
        let res = r
            .node
            .server
            .post(&format!("/api/v1/datasets/{}/compactions", r.table))
            .add_header("Authorization", format!("Bearer {}", r.token))
            .add_header("X-Org-Id", r.org.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 202, "{}", res.text());
        let store = datasets::store_of(&ctx.config).unwrap();
        for _ in 0..240 {
            compaction::tick(&ctx.db, &store).await.unwrap();
            let open = ctx
                .db
                .query_one_raw(sea_orm::Statement::from_string(
                    sea_orm::DatabaseBackend::Postgres,
                    "SELECT 1 FROM dataset_transactions WHERE state = 'open'",
                ))
                .await
                .unwrap();
            if open.is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        assert!(r.all().await.is_empty(), "the same rows in fewer files");
        r.load("kind=append", 9..10).await;
        assert_eq!(r.all().await, ["9-9"]);

        // Started over after the compaction: the rows of the Table, once each.
        r.sql("DELETE FROM flow_table_cursors").await;
        let (mut rows, mut finished) = (Vec::new(), None);
        loop {
            let page = r.ask(finished.as_ref(), false).await["page"].clone();
            let Some(some) = page["rows"].as_array() else {
                break;
            };
            rows.extend(some.iter().map(|w| text(&w["n"])));
            finished = Some(page["id"].clone());
        }
        rows.sort();
        assert_eq!(rows, ["0", "1", "2", "9"]);
        worker.abort();
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_consumer_stops_with_its_reason_until_a_person_deploys_again() {
    use pnex_backend::services::{datasets, table_consumer};
    with_reader("now", |r, ctx| async move {
        let worker = common::spawn_pipeline_worker();
        let store = datasets::store_of(&ctx.config).unwrap();
        r.load("kind=snapshot", 0..1).await;
        assert!(r.all().await.is_empty());

        // The right of the person who deployed, read again at each page.
        r.load("kind=append", 1..2).await;
        r.sql(&format!(
            "INSERT INTO markings (id, org_id, key, name) \
               VALUES ('00000000-0000-0000-0000-0000000000c1', {}, 'secret', 'Secret'); \
             INSERT INTO dataset_markings (dataset_id, marking_id) \
               VALUES ('{}', '00000000-0000-0000-0000-0000000000c1')",
            r.org, r.table
        ))
        .await;
        assert_eq!(r.ask(None, false).await["error"], "marking-required");
        r.sql("DELETE FROM dataset_markings").await;
        r.sql("UPDATE flows SET deployed_by = NULL").await;
        assert_eq!(r.ask(None, false).await["error"], "access-denied");
        r.sql("UPDATE flows SET deployed_by = (SELECT id FROM users LIMIT 1)")
            .await;

        // Handed out once, then the runtime dies on it five times.
        for _ in 0..5 {
            assert_eq!(span(&r.ask(None, true).await), "1-1");
        }
        assert_eq!(r.ask(None, true).await["error"], "table-page-stuck");
        assert_eq!(r.ask(None, false).await["error"], "table-page-stuck");
        table_consumer::resume(&r.db, r.flow).await.unwrap();
        assert_eq!(r.all().await, ["1-1"]);

        // Stopped longer than the Table keeps its versions.
        r.load("kind=append", 2..3).await;
        r.load("kind=snapshot", 3..4).await;
        r.sql(
            "UPDATE datasets SET retain_days = 1; \
             UPDATE dataset_transactions SET committed_at = now() - interval '2 days'",
        )
        .await;
        datasets::purge(&r.db, &store).await.unwrap();
        assert_eq!(r.ask(None, true).await["error"], "table-cursor-purged");
        assert_eq!(r.ask(None, false).await["error"], "table-cursor-purged");
        table_consumer::resume(&r.db, r.flow).await.unwrap();
        assert!(r.all().await.is_empty(), "starts again from now");
        r.load("kind=append", 4..5).await;
        assert_eq!(r.all().await, ["4-4"]);
        worker.abort();
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_deploy_refuses_a_consumer_that_could_never_read() {
    with_reader("now", |r, _| async move {
        let call = |path: String, body: Value| {
            let (server, token, org) = (r.node.server, r.token.clone(), r.org);
            async move {
                let res = server
                    .post(&path)
                    .add_header("Authorization", format!("Bearer {token}"))
                    .add_header("X-Org-Id", org.to_string())
                    .json(&body)
                    .await;
                (res.status_code().as_u16(), res.json::<Value>())
            }
        };
        let deploy = |name: &'static str, dataset: &'static str, nodes: usize| async move {
            let mut graph: Vec<Value> = (0..nodes)
                .map(|i| {
                    json!({ "id": format!("c{i}"), "kind": "table_consumer",
                            "config": { "dataset": dataset },
                            "outputs": [{ "port": 0, "targets": ["dbg"] }] })
                })
                .collect();
            graph.push(json!({ "id": "dbg", "kind": "debug" }));
            let body = json!({ "name": name, "graph": { "nodes": graph } });
            let (s, f) = call("/api/v1/flows".into(), body).await;
            assert_eq!(s, 201, "{f}");
            let (s, d) = call(format!("/api/v1/flows/{}/deploy", f["id"]), json!({})).await;
            (s, d["errors"]["violations"][0]["code"].clone())
        };
        assert_eq!(
            deploy("a", "", 1).await,
            (400, json!("table_consumer_unset"))
        );
        assert_eq!(
            deploy("b", "nope", 1).await,
            (400, json!("dataset-not-found"))
        );
        // One is deployed already.
        assert_eq!(
            deploy("c", "series", 20).await,
            (400, json!("table-consumer-limit"))
        );
        // The gate lets 19 more through; the engine is off in tests.
        assert_ne!(deploy("d", "series", 19).await.0, 400);
    })
    .await;
}
