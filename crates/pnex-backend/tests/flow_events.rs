//! Durable flow events (flow-engine.md §3.12, D1294): the cursor of a trigger node, its
//! filter, what comes back after a stop, and who may read.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
use pnex_backend::services::flow_events;
use pnex_backend::services::ontology::{links, Actor, OntologyError};
use pnex_core::ontology::api::LinkInput;
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use serde_json::{json, Value};
use serial_test::serial;

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, i64, DatabaseConnection, String) -> Fut,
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
            f(server, org, ctx.db.clone(), alice).await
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
