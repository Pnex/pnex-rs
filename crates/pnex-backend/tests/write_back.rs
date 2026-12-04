//! Write-back validated on PneX data (ontology.md D1069): a proposal shows its values
//! before and after; once a person accepts it, the server writes it to the outside tool
//! through a consumer's write mapping and a `rest` connector, refuses to write over a
//! record that moved (conflict), and creates a note on the linked record of an object
//! the tool does not know. Only an accepted proposal writes.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use std::sync::{Arc, Mutex};

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::ontology::external_ids::{attach_new, Target};
use pnex_backend::services::ontology::proposals::propose;
use pnex_backend::services::ontology::write_back::drain;
use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

/// What the mock tool holds: the record's version and every call it took.
#[derive(Default)]
struct Tool {
    version: String,
    calls: Vec<(String, Value)>,
}

/// An outside tool shaped like Odoo's JSON-2 API: `POST /json/2/<model>/<method>`, a
/// bearer key and the database in a header.
async fn spawn_tool(tool: Arc<Mutex<Tool>>) -> u16 {
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::post;
    let app = axum::Router::new()
        .route(
            "/json/2/{model}/{method}",
            post(
                |State(tool): State<Arc<Mutex<Tool>>>,
                 Path((model, method)): Path<(String, String)>,
                 headers: HeaderMap,
                 axum::Json(body): axum::Json<Value>| async move {
                    let ok = headers.get("authorization").and_then(|v| v.to_str().ok())
                        == Some("Bearer key")
                        && headers.get("x-odoo-database").and_then(|v| v.to_str().ok())
                            == Some("acme");
                    if !ok {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    let mut t = tool.lock().unwrap();
                    t.calls.push((format!("{model}/{method}"), body));
                    match method.as_str() {
                        "read" => axum::Json(json!([{ "id": 42, "write_date": t.version }]))
                            .into_response(),
                        "write" => {
                            t.version = format!("{}+", t.version);
                            axum::Json(json!(true)).into_response()
                        }
                        "message_post" => axum::Json(json!([7])).into_response(),
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            ),
        )
        .with_state(tool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

async fn call(
    server: &axum_test::TestServer,
    method: &str,
    path: &str,
    token: &str,
    org: i64,
    body: Option<Value>,
) -> (u16, Value) {
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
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

fn mapping(connector: &str) -> Value {
    json!({
        "key": "odoo",
        "object_types": ["opportunity", "activity"],
        "write_back": {
            "connector": connector,
            "system": "odoo",
            "types": {
                "opportunity": {
                    "fields": { "probability": "probability" },
                    "version": { "path": "/json/2/crm.lead/read",
                        "body": { "ids": ["$id:number"], "fields": ["write_date"] },
                        "pointer": "/0/write_date" },
                    "update": { "path": "/json/2/crm.lead/write",
                        "body": { "ids": ["$id:number"], "vals": "$fields" } }
                },
                "activity": { "create": { "link": "activity_on", "id_pointer": "/0",
                    "calls": { "opportunity": { "path": "/json/2/crm.lead/message_post",
                        "body": { "ids": ["$linked_id:number"], "body": "$prop.content",
                                  "message_type": "comment", "subtype_xmlid": "mail.mt_note" } } } } }
            }
        }
    })
}

#[tokio::test]
#[serial]
async fn an_accepted_proposal_is_written_to_the_outside_tool() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let bob = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000b",
        "bob",
        "bob@example.com",
    );
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            pnex_backend::services::markets::init(&ctx);
            let db = ctx.db.clone();
            let org = server
                .get("/api/v1/user-info")
                .add_header("Authorization", format!("Bearer {alice}"))
                .await
                .json::<Value>()["orgs"][0]["id"]
                .as_i64()
                .unwrap();
            for pack in ["prospecting_b2b", "watch", "crm"] {
                let (st, e) = call(&server, "POST", &format!("/api/v1/ontology/packs/{pack}/install"), &alice, org, None).await;
                assert_eq!(st, 200, "{pack}: {e}");
            }
            let tool = Arc::new(Mutex::new(Tool { version: "v1".into(), ..Default::default() }));
            let port = spawn_tool(tool.clone()).await;
            let (st, c) = call(&server, "POST", "/api/v1/connectors", &alice, org, Some(json!({
                "name": "odoo", "kind": "rest", "host": "127.0.0.1", "port": port, "tls": false,
                "rest": { "base_path": "/", "auth": "bearer", "headers": { "X-Odoo-Database": "acme" } },
                "password": { "value": "key" } }))).await;
            assert_eq!(st, 201, "{c}");
            let connector = c["id"].as_str().unwrap().to_string();

            // A mapping decides what PneX writes to a tool: a member without
            // `connectors:use` may not set it (R2), and a bad mark is refused.
            common::join_org(&server, &alice, &bob, org, "bob@example.com", "member").await;
            let (st, e) = call(&server, "POST", "/api/v1/ontology/outbox-consumers", &bob, org, Some(mapping(&connector))).await;
            assert_eq!(st, 403, "{e}");
            let mut bad = mapping(&connector);
            bad["write_back"]["types"]["opportunity"]["update"]["body"]["vals"] = json!("$secret");
            let (st, e) = call(&server, "POST", "/api/v1/ontology/outbox-consumers", &alice, org, Some(bad)).await;
            assert_eq!(st, 400, "{e}");
            let (st, e) = call(&server, "POST", "/api/v1/ontology/outbox-consumers", &alice, org, Some(mapping(&connector))).await;
            assert_eq!(st, 201, "{e}");
            assert_eq!(e["write_back"]["system"], "odoo", "{e}");

            let (st, o) = call(&server, "POST", "/api/v1/ontology/objects", &alice, org, Some(json!({
                "type_key": "opportunity", "title": "Deal",
                "properties": { "ref": "o1", "stage": "discovery", "probability": 20 } }))).await;
            assert_eq!(st, 201, "{o}");
            let opp = o["id"].as_str().unwrap().to_string();
            attach_new(&db, org, Target::Object(Uuid::parse_str(&opp).unwrap()), "odoo", "42").await.unwrap();

            // An update shows « before → after » and the tool it will go to.
            let update = |p: i64| ProposalInput {
                kind: Some(ProposalKind::ObjectUpdate),
                type_key: "opportunity".into(),
                target_id: Some(opp.clone()),
                base_version: o["version"].as_i64().map(|v| v as i32),
                values: json!({ "probability": p }).as_object().cloned().unwrap(),
                origin: "flow:1@1:n".into(),
                ..Default::default()
            };
            let id = propose(&db, org, &update(60)).await.unwrap().expect("new");
            let (_, p) = call(&server, "GET", &format!("/api/v1/proposals/{id}"), &alice, org, None).await;
            assert_eq!(p["changes"], json!([{ "key": "probability", "before": 20, "after": 60 }]), "{p}");
            assert_eq!(p["writes_to"], json!(["odoo"]), "{p}");

            // Nothing goes to the tool before a person accepts.
            assert_eq!(drain(&db).await.unwrap(), 0);
            let (st, p) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &alice, org, Some(json!({ "decision": "accept" }))).await;
            assert_eq!(st, 200, "{p}");
            assert_eq!(p["write_backs"][0]["state"], "waiting", "{p}");
            assert_eq!(drain(&db).await.unwrap(), 1);
            let (_, p) = call(&server, "GET", &format!("/api/v1/proposals/{id}"), &alice, org, None).await;
            assert_eq!(p["write_backs"][0]["state"], "written", "{p}");
            {
                let t = tool.lock().unwrap();
                let write = t.calls.iter().find(|(m, _)| m == "crm.lead/write").expect("written");
                assert_eq!(write.1, json!({ "ids": [42], "vals": { "probability": 60 } }));
            }
            // An edit made in PneX without a proposal writes nothing to the tool.
            let (_, cur) = call(&server, "GET", &format!("/api/v1/ontology/objects/{opp}"), &alice, org, None).await;
            let (st, _) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{opp}"), &alice, org, Some(json!({
                "type_key": "opportunity", "title": "Deal", "expected_version": cur["version"],
                "properties": { "ref": "o1", "stage": "discovery", "probability": 70 } }))).await;
            assert_eq!(st, 200);
            assert_eq!(drain(&db).await.unwrap(), 0);

            // The record moved in the tool: nothing is written, the state says why.
            tool.lock().unwrap().version = "changed-in-odoo".into();
            let (_, cur) = call(&server, "GET", &format!("/api/v1/ontology/objects/{opp}"), &alice, org, None).await;
            let mut again = update(80);
            again.base_version = cur["version"].as_i64().map(|v| v as i32);
            let id = propose(&db, org, &again).await.unwrap().expect("new");
            let (st, _) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &alice, org, Some(json!({ "decision": "accept" }))).await;
            assert_eq!(st, 200);
            let writes = tool.lock().unwrap().calls.iter().filter(|(m, _)| m == "crm.lead/write").count();
            drain(&db).await.unwrap();
            let (_, p) = call(&server, "GET", &format!("/api/v1/proposals/{id}"), &alice, org, None).await;
            assert_eq!(p["write_backs"][0]["state"], "conflict", "{p}");
            assert_eq!(p["write_backs"][0]["reason"], "write-back-conflict", "{p}");
            assert_eq!(tool.lock().unwrap().calls.iter().filter(|(m, _)| m == "crm.lead/write").count(), writes);

            // A meeting summary the tool does not know becomes a note on the linked
            // record; the id the tool gives back is kept.
            let note = ProposalInput {
                kind: Some(ProposalKind::ObjectCreate),
                type_key: "activity".into(),
                title: Some("Meeting".into()),
                link_type: Some("activity_on".into()),
                link_target_id: Some(opp.clone()),
                values: json!({ "ref": "n1", "kind": "note", "state": "done", "content": "Summary" })
                    .as_object().cloned().unwrap(),
                origin: "flow:1@1:n".into(),
                ..Default::default()
            };
            let id = propose(&db, org, &note).await.unwrap().expect("new");
            let (_, p) = call(&server, "GET", &format!("/api/v1/proposals/{id}"), &alice, org, None).await;
            assert_eq!(p["writes_to"], json!(["odoo"]), "{p}");
            let (st, p) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &alice, org, Some(json!({ "decision": "accept" }))).await;
            assert_eq!(st, 200, "{p}");
            drain(&db).await.unwrap();
            let (_, p) = call(&server, "GET", &format!("/api/v1/proposals/{id}"), &alice, org, None).await;
            assert_eq!(p["write_backs"][0]["state"], "written", "{p}");
            {
                let t = tool.lock().unwrap();
                let post = t.calls.iter().find(|(m, _)| m == "crm.lead/message_post").expect("posted");
                assert_eq!(post.1["ids"], json!([42]));
                assert_eq!(post.1["body"], "Summary");
            }
            let applied = p["applied"].as_str().unwrap();
            let (_, ids) = call(&server, "GET", &format!("/api/v1/ontology/objects/{applied}/external-ids"), &alice, org, None).await;
            assert!(ids.to_string().contains("\"7\""), "{ids}");
        },
    )
    .await;
}
