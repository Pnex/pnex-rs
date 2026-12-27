//! Pages (pages.md #21): REST CRUD, org isolation (R1), viewer read-only on
//! the API and on the websocket (R2), named versions, and live sync over
//! `/ws/doc/{id}` (y-protocols, persisted before relay, schema allowlist).
//!
//! Needs PostgreSQL (TEST_DATABASE_URL) and Valkey (websocket tickets).

mod common;

use std::time::Duration;

use axum_test::WsMessage;
use base64::Engine as _;
use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;
use yrs::sync::{Message, SyncMessage};
use yrs::types::xml::{XmlElementPrelim, XmlTextPrelim};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{Doc, GetString, ReadTxn, Transact, Update, XmlFragment};

struct Env {
    alice: String,
    bob: String,
    db: sea_orm::DatabaseConnection,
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
    let (alice, bob) = (
        common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000a",
            "alice",
            "alice@example.com",
        ),
        common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000b",
            "bob",
            "bob@example.com",
        ),
    );
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let db = ctx.db.clone();
            f(server, Env { alice, bob, db }).await;
        },
    )
    .await;
}

async fn personal_org(server: &axum_test::TestServer, token: &str) -> i64 {
    server
        .get("/api/v1/user-info")
        .add_header("Authorization", format!("Bearer {token}"))
        .await
        .json::<Value>()["orgs"][0]["id"]
        .as_i64()
        .expect("personal org")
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
    (
        status,
        serde_json::from_str(&res.text()).unwrap_or(Value::Null),
    )
}

async fn add_viewer(server: &axum_test::TestServer, owner: &str, bob: &str, org: i64) {
    common::join_org(server, owner, bob, org, "bob@example.com", "viewer").await;
}

/// A page may start from Markdown (2026-10-18), as the editor's import
/// does: a profile sheet imported from files lands as rich text.
/// A page reads back as markdown with its latest version; another org gets
/// a 404, never the text.
#[tokio::test]
#[serial]
async fn a_page_reads_as_markdown() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let md = "# Summary\n\n- a **firm** order\n- a visit";
        let (st, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org,
            Some(json!({ "title": "Meeting", "markdown": md })),
        )
        .await;
        assert_eq!(st, 201, "{d}");
        let path = format!("/api/v1/docs/{}/text", d["id"].as_str().unwrap());
        let (st, t) = call(&server, "GET", &path, &env.alice, org, None).await;
        assert_eq!(st, 200, "{t}");
        assert_eq!(
            t,
            json!({ "title": "Meeting", "version_number": null, "markdown": md })
        );
        let versions = path.replace("/text", "/versions");
        let (st, _) = call(
            &server,
            "POST",
            &versions,
            &env.alice,
            org,
            Some(json!({ "label": "v" })),
        )
        .await;
        assert_eq!(st, 201);
        let (_, t) = call(&server, "GET", &path, &env.alice, org, None).await;
        assert_eq!(t["version_number"], 1);
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &path, &env.bob, org_b, None).await;
        assert_eq!(st, 404);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn create_from_markdown() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let md = "# Fiche\n\nRésumé **factuel**.\n\n## Parcours\n- 2014 : matinale\n";
        let (st, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org,
            Some(json!({ "title": "Fiche", "markdown": md })),
        )
        .await;
        assert_eq!(st, 201, "{d}");
        let path = format!("/api/v1/docs/{}", d["id"].as_str().unwrap());
        let (st, _) = call(
            &server,
            "POST",
            &format!("{path}/versions"),
            &env.alice,
            org,
            Some(json!({ "label": "import" })),
        )
        .await;
        assert_eq!(st, 201);
        let (_, state) = call(
            &server,
            "GET",
            &format!("{path}/versions/1"),
            &env.alice,
            org,
            None,
        )
        .await;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(state["state_b64"].as_str().unwrap())
            .unwrap();
        assert!(Update::decode_v1(&bytes).is_ok());
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.contains("Parcours") && text.contains("matinale"),
            "{text}"
        );

        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org,
            Some(json!({ "title": "X", "markdown": md, "template": "five_whys" })),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["markdown"].as_str()),
            (400, Some("invalid")),
            "{e}"
        );
        let big = "a".repeat(256 * 1024 + 1);
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org,
            Some(json!({ "title": "X", "markdown": big })),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["markdown"].as_str()),
            (400, Some("max_length:262144")),
            "{e}"
        );
        // Viewer cannot write (R2).
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.bob,
            org,
            Some(json!({ "title": "X", "markdown": md })),
        )
        .await;
        assert!(st == 403 || st == 404, "{st}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn crud_versions_isolation_and_viewer() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;

        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            Some(json!({ "title": "  " })),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["title"].as_str()),
            (400, Some("required"))
        );
        let long = "x".repeat(256);
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            Some(json!({ "title": long })),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["title"].as_str()),
            (400, Some("max_length:255"))
        );

        let (st, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            Some(json!({ "title": "Procédure P-12" })),
        )
        .await;
        assert_eq!(st, 201, "{d}");
        let path = format!("/api/v1/docs/{}", d["id"].as_str().unwrap());
        let (st, list) = call(&server, "GET", "/api/v1/docs", &env.alice, org_a, None).await;
        assert_eq!((st, list["count"].as_i64()), (200, Some(1)));
        let (st, r) = call(
            &server,
            "PATCH",
            &path,
            &env.alice,
            org_a,
            Some(json!({ "title": "Procédure P-12 v2" })),
        )
        .await;
        assert_eq!((st, r["title"].as_str()), (200, Some("Procédure P-12 v2")));

        let (st, v) = call(
            &server,
            "POST",
            &format!("{path}/versions"),
            &env.alice,
            org_a,
            Some(json!({ "label": "draft" })),
        )
        .await;
        assert_eq!((st, v["version_number"].as_i64()), (201, Some(1)), "{v}");
        let (st, v2) = call(
            &server,
            "POST",
            &format!("{path}/versions"),
            &env.alice,
            org_a,
            Some(json!({ "label": "final" })),
        )
        .await;
        assert_eq!((st, v2["version_number"].as_i64()), (201, Some(2)));
        let (_, vs) = call(
            &server,
            "GET",
            &format!("{path}/versions"),
            &env.alice,
            org_a,
            None,
        )
        .await;
        assert_eq!(vs["results"][0]["label"], "final");
        let (st, state) = call(
            &server,
            "GET",
            &format!("{path}/versions/1"),
            &env.alice,
            org_a,
            None,
        )
        .await;
        assert_eq!(st, 200);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(state["state_b64"].as_str().unwrap())
            .unwrap();
        assert!(Update::decode_v1(&bytes).is_ok());
        let (st, _) = call(
            &server,
            "GET",
            &format!("{path}/versions/9"),
            &env.alice,
            org_a,
            None,
        )
        .await;
        assert_eq!(st, 404);

        // Another org never sees the page (404, not 403).
        let (_, other) = call(&server, "GET", "/api/v1/docs", &env.bob, org_b, None).await;
        assert_eq!(other["count"], 0);
        for (m, body) in [
            ("GET", None),
            ("PATCH", Some(json!({ "title": "x" }))),
            ("DELETE", None),
        ] {
            let (st, _) = call(&server, m, &path, &env.bob, org_b, body).await;
            assert_eq!(st, 404, "{m}");
        }

        // Viewer: reads, never writes.
        add_viewer(&server, &env.alice, &env.bob, org_a).await;
        let (st, _) = call(&server, "GET", &path, &env.bob, org_a, None).await;
        assert_eq!(st, 200);
        for (m, p, body) in [
            (
                "POST",
                "/api/v1/docs".to_string(),
                Some(json!({ "title": "v" })),
            ),
            ("PATCH", path.clone(), Some(json!({ "title": "v" }))),
            ("DELETE", path.clone(), None),
            (
                "POST",
                format!("{path}/versions"),
                Some(json!({ "label": "v" })),
            ),
        ] {
            let (st, e) = call(&server, m, &p, &env.bob, org_a, body).await;
            assert_eq!(st, 403, "{m} {p}");
            assert_eq!(e["error"], "access-denied");
        }

        let (st, _) = call(&server, "DELETE", &path, &env.alice, org_a, None).await;
        assert_eq!(st, 204);
        let (st, _) = call(&server, "GET", &path, &env.alice, org_a, None).await;
        assert_eq!(st, 404);

        // Page templates of the installed packs (O43): unknown → invalid,
        // a template of an installed pack seeds the page.
        let tpl = |key: &str| Some(json!({ "title": "5 whys on P2", "template": key }));
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            tpl("five_whys"),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["template"].as_str()),
            (400, Some("invalid")),
            "{e}"
        );
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/investigation/install",
            &env.alice,
            org_a,
            None,
        )
        .await;
        assert!(st == 200 || st == 201, "{st}");
        let (st, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            tpl("five_whys"),
        )
        .await;
        assert_eq!(st, 201, "{d}");
    })
    .await;
}

// ── Websocket helpers (a yrs client speaking y-protocols) ────────────────

async fn open(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    doc: &str,
) -> axum_test::TestWebSocket {
    server
        .get_websocket(&format!(
            "/ws/doc/{doc}?ticket={}",
            common::ws_ticket(server, token, org).await
        ))
        .await
        .into_websocket()
        .await
}

/// Next y-protocols message (binary frames only).
async fn next(ws: &mut axum_test::TestWebSocket) -> Message {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.receive_message())
            .await
            .expect("message in time");
        match msg {
            WsMessage::Binary(b) => return Message::decode_v1(&b).expect("y-protocols message"),
            WsMessage::Close(f) => panic!("closed: {f:?}"),
            _ => continue,
        }
    }
}

/// Next document update, skipping presence traffic.
async fn next_update(ws: &mut axum_test::TestWebSocket) -> Vec<u8> {
    loop {
        match next(ws).await {
            Message::Sync(SyncMessage::Update(u) | SyncMessage::SyncStep2(u)) => return u,
            _ => continue,
        }
    }
}

async fn send(ws: &mut axum_test::TestWebSocket, msg: Message) {
    ws.send_message(WsMessage::Binary(msg.encode_v1().into()))
        .await;
}

/// Client handshake: server step 1 answered, own step 1 sent, step 2 read.
async fn handshake(ws: &mut axum_test::TestWebSocket, local: &Doc) {
    match next(ws).await {
        Message::Sync(SyncMessage::SyncStep1(sv)) => {
            let diff = local.transact().encode_state_as_update_v1(&sv);
            send(ws, Message::Sync(SyncMessage::SyncStep2(diff))).await;
        }
        other => panic!("expected server step 1, got {other:?}"),
    }
    let sv = local.transact().state_vector();
    send(ws, Message::Sync(SyncMessage::SyncStep1(sv))).await;
    let u = next_update(ws).await;
    local
        .transact_mut()
        .apply_update(Update::decode_v1(&u).unwrap())
        .unwrap();
}

/// Appends a paragraph and returns the update it produced.
fn write_paragraph(doc: &Doc, text: &str) -> Vec<u8> {
    let root = doc.get_or_insert_xml_fragment("prosemirror");
    let before = doc.transact().state_vector();
    {
        let mut txn = doc.transact_mut();
        let len = root.len(&txn);
        let p = root.insert(&mut txn, len, XmlElementPrelim::empty("paragraph"));
        p.push_back(&mut txn, XmlTextPrelim::new(text));
    }
    doc.transact().encode_state_as_update_v1(&before)
}

fn text_of(doc: &Doc) -> String {
    let root = doc.get_or_insert_xml_fragment("prosemirror");
    root.get_string(&doc.transact())
}

#[tokio::test]
#[serial]
async fn live_sync_persists_and_enforces_schema_and_roles() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org,
            Some(json!({ "title": "Live" })),
        )
        .await;
        let id = d["id"].as_str().unwrap().to_string();

        // Two editors: what one writes reaches the other.
        let (a_doc, b_doc) = (Doc::new(), Doc::new());
        let mut a = open(&server, &env.alice, org, &id).await;
        handshake(&mut a, &a_doc).await;
        let mut b = open(&server, &env.alice, org, &id).await;
        handshake(&mut b, &b_doc).await;
        let u = write_paragraph(&a_doc, "torque 45 Nm");
        send(&mut a, Message::Sync(SyncMessage::Update(u))).await;
        let got = next_update(&mut b).await;
        b_doc
            .transact_mut()
            .apply_update(Update::decode_v1(&got).unwrap())
            .unwrap();
        assert!(
            text_of(&b_doc).contains("torque 45 Nm"),
            "{}",
            text_of(&b_doc)
        );

        // Content outside the schema closes the session, nothing is stored.
        let evil = Doc::new();
        let before = evil.transact().state_vector();
        {
            let root = evil.get_or_insert_xml_fragment("prosemirror");
            let mut txn = evil.transact_mut();
            root.push_back(&mut txn, XmlElementPrelim::empty("script"));
        }
        let bad = evil.transact().encode_state_as_update_v1(&before);
        send(&mut b, Message::Sync(SyncMessage::Update(bad))).await;
        loop {
            match tokio::time::timeout(Duration::from_secs(5), b.receive_message())
                .await
                .expect("close")
            {
                WsMessage::Close(Some(f)) => {
                    assert_eq!(u16::from(f.code), 4422);
                    break;
                }
                WsMessage::Close(None) => panic!("close without code"),
                _ => continue,
            }
        }

        // A viewer reads the page live but its updates are dropped.
        personal_org(&server, &env.bob).await; // provisions bob
        add_viewer(&server, &env.alice, &env.bob, org).await;
        let v_doc = Doc::new();
        let mut v = open(&server, &env.bob, org, &id).await;
        handshake(&mut v, &v_doc).await;
        assert!(text_of(&v_doc).contains("torque 45 Nm"));
        let sneaky = write_paragraph(&v_doc, "viewer edit");
        send(&mut v, Message::Sync(SyncMessage::Update(sneaky))).await;

        // Everyone leaves: the room closes and compacts; a fresh client
        // rebuilds the page from the database alone.
        drop(a);
        drop(v);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let fresh = Doc::new();
        let mut c = open(&server, &env.alice, org, &id).await;
        handshake(&mut c, &fresh).await;
        let text = text_of(&fresh);
        assert!(text.contains("torque 45 Nm"), "{text}");
        assert!(!text.contains("viewer edit"), "{text}");
        assert!(!text.contains("script"), "{text}");

        // A named version freezes that content.
        let (st, _) = call(
            &server,
            "POST",
            &format!("/api/v1/docs/{id}/versions"),
            &env.alice,
            org,
            Some(json!({ "label": "v1" })),
        )
        .await;
        assert_eq!(st, 201);
        let (_, state) = call(
            &server,
            "GET",
            &format!("/api/v1/docs/{id}/versions/1"),
            &env.alice,
            org,
            None,
        )
        .await;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(state["state_b64"].as_str().unwrap())
            .unwrap();
        let frozen = Doc::new();
        frozen
            .transact_mut()
            .apply_update(Update::decode_v1(&bytes).unwrap())
            .unwrap();
        assert!(text_of(&frozen).contains("torque 45 Nm"));
    })
    .await;
}

#[tokio::test]
#[serial]
async fn ws_refuses_bad_ticket_and_foreign_page() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        let (_, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            Some(json!({ "title": "Private" })),
        )
        .await;
        let id = d["id"].as_str().unwrap();
        for (path, code) in [
            (format!("/ws/doc/{id}"), 4002),
            (format!("/ws/doc/{id}?ticket=nope"), 4001),
            (
                format!(
                    "/ws/doc/{id}?ticket={}",
                    common::ws_ticket(&server, &env.bob, org_b).await
                ),
                4004,
            ),
        ] {
            let mut ws = server.get_websocket(&path).await.into_websocket().await;
            match tokio::time::timeout(Duration::from_secs(5), ws.receive_message())
                .await
                .expect("close")
            {
                WsMessage::Close(Some(f)) => assert_eq!(u16::from(f.code), code, "{path}"),
                other => panic!("{path}: expected close, got {other:?}"),
            }
        }
    })
    .await;
}

async fn add_member(server: &axum_test::TestServer, owner: &str, bob: &str, org: i64, role: &str) {
    common::join_org(server, owner, bob, org, "bob@example.com", role).await;
}

#[tokio::test]
#[serial]
async fn comments_threads_roles_and_live_notice() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        let (_, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            Some(json!({ "title": "Review" })),
        )
        .await;
        let id = d["id"].as_str().unwrap().to_string();
        let base = format!("/api/v1/docs/{id}/comments");

        // An open editor hears about comment changes.
        let mut ws = open(&server, &env.alice, org_a, &id).await;
        handshake(&mut ws, &Doc::new()).await;

        let (st, e) = call(
            &server,
            "POST",
            &base,
            &env.alice,
            org_a,
            Some(json!({ "body": " " })),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["body"].as_str()),
            (400, Some("required"))
        );
        let long_quote = "q".repeat(400);
        let (st, root) = call(
            &server,
            "POST",
            &base,
            &env.alice,
            org_a,
            Some(json!({ "body": "Check this value", "anchor": "AAE.AAI", "quote": long_quote })),
        )
        .await;
        assert_eq!(st, 201, "{root}");
        let root_id = root["id"].as_i64().unwrap();
        loop {
            if let Message::Custom(100, _) = next(&mut ws).await {
                break;
            }
        }
        let (st, reply) = call(
            &server,
            "POST",
            &base,
            &env.alice,
            org_a,
            Some(json!({ "body": "Done", "parent_id": root_id })),
        )
        .await;
        assert_eq!(st, 201);
        let (st, e) = call(
            &server,
            "POST",
            &base,
            &env.alice,
            org_a,
            Some(json!({ "body": "nested", "parent_id": reply["id"] })),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["parent_id"].as_str()),
            (400, Some("invalid"))
        );

        let (_, list) = call(&server, "GET", &base, &env.alice, org_a, None).await;
        assert_eq!(list["count"], 2);
        assert_eq!(
            list["results"][0]["quote"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            300
        );
        assert_eq!(list["results"][0]["mine"], true);
        assert!(list["results"][1]["anchor"].is_null());

        let root_path = format!("{base}/{root_id}");
        let (st, _) = call(
            &server,
            "PATCH",
            &root_path,
            &env.alice,
            org_a,
            Some(json!({ "resolved": true })),
        )
        .await;
        assert_eq!(st, 204);
        let (_, list) = call(&server, "GET", &base, &env.alice, org_a, None).await;
        assert_eq!(list["results"][0]["resolved"], true);

        // Another org: 404 everywhere.
        for (m, p, body) in [
            ("GET", base.clone(), None),
            ("POST", base.clone(), Some(json!({ "body": "x" }))),
            ("DELETE", root_path.clone(), None),
        ] {
            let (st, _) = call(&server, m, &p, &env.bob, org_b, body).await;
            assert_eq!(st, 404, "{m} {p}");
        }

        // Viewer: reads, never writes.
        add_member(&server, &env.alice, &env.bob, org_a, "viewer").await;
        let (st, _) = call(&server, "GET", &base, &env.bob, org_a, None).await;
        assert_eq!(st, 200);
        for (m, p, body) in [
            ("POST", base.clone(), Some(json!({ "body": "v" }))),
            (
                "PATCH",
                root_path.clone(),
                Some(json!({ "resolved": false })),
            ),
            ("DELETE", root_path.clone(), None),
        ] {
            let (st, e) = call(&server, m, &p, &env.bob, org_a, body).await;
            assert_eq!(
                (st, e["error"].as_str()),
                (403, Some("access-denied")),
                "{m} {p}"
            );
        }

        // Member: comments, but cannot edit or delete alice's comment.
        let (st, _) = call(
            &server,
            "PATCH",
            &format!(
                "/api/v1/orgs/{org_a}/members/{}",
                member_id(&server, &env.alice, org_a, "bob@example.com").await
            ),
            &env.alice,
            org_a,
            Some(json!({ "role": "member" })),
        )
        .await;
        assert!(st == 200 || st == 204, "{st}");
        let (st, _) = call(
            &server,
            "POST",
            &base,
            &env.bob,
            org_a,
            Some(json!({ "body": "me too", "parent_id": root_id })),
        )
        .await;
        assert_eq!(st, 201);
        let (st, e) = call(
            &server,
            "PATCH",
            &root_path,
            &env.bob,
            org_a,
            Some(json!({ "body": "hijack" })),
        )
        .await;
        assert_eq!(
            (st, e["error"].as_str()),
            (403, Some("doc-comment-not-author"))
        );
        let (st, e) = call(&server, "DELETE", &root_path, &env.bob, org_a, None).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (403, Some("doc-comment-not-author"))
        );

        // The owner deletes the thread, replies included.
        let (st, _) = call(&server, "DELETE", &root_path, &env.alice, org_a, None).await;
        assert_eq!(st, 204);
        let (_, list) = call(&server, "GET", &base, &env.alice, org_a, None).await;
        assert_eq!(list["count"], 0);
    })
    .await;
}

/// User id of a member, from the org's member list.
async fn member_id(server: &axum_test::TestServer, token: &str, org: i64, email: &str) -> i64 {
    let (_, members) = call(
        server,
        "GET",
        &format!("/api/v1/orgs/{org}/members"),
        token,
        org,
        None,
    )
    .await;
    let rows = members
        .as_array()
        .cloned()
        .or_else(|| members["results"].as_array().cloned())
        .unwrap_or_default();
    rows.iter()
        .find(|m| m["email"] == email)
        .and_then(|m| m["user_id"].as_i64().or_else(|| m["id"].as_i64()))
        .unwrap_or_else(|| panic!("member {email} in {members}"))
}

fn presence(client: u64, clock: u32, json: &str) -> Message {
    use yrs::sync::awareness::{AwarenessUpdate, AwarenessUpdateEntry};
    let entry = AwarenessUpdateEntry {
        clock,
        json: json.into(),
    };
    Message::Awareness(AwarenessUpdate {
        clients: std::collections::HashMap::from([(yrs::block::ClientID::new(client), entry)]),
    })
}

/// Next presence frame, skipping document traffic.
async fn next_presence(ws: &mut axum_test::TestWebSocket) -> Vec<(u64, String)> {
    loop {
        if let Message::Awareness(u) = next(ws).await {
            return u
                .clients
                .into_iter()
                .map(|(id, e)| (id.get(), e.json.to_string()))
                .collect();
        }
    }
}

#[tokio::test]
#[serial]
async fn ws_refuses_dangling_updates_and_owns_presence() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org,
            Some(json!({ "title": "Edge" })),
        )
        .await;
        let id = d["id"].as_str().unwrap().to_string();

        let mut a = open(&server, &env.alice, org, &id).await;
        handshake(&mut a, &Doc::new()).await;
        let mut b = open(&server, &env.alice, org, &id).await;
        handshake(&mut b, &Doc::new()).await;

        // a announces client 42; b sees it; b cannot rewrite it.
        send(&mut a, presence(42, 1, r#"{"user":{"name":"Alice"}}"#)).await;
        assert_eq!(
            next_presence(&mut b).await,
            vec![(42, r#"{"user":{"name":"Alice"}}"#.into())]
        );
        send(&mut b, presence(42, 2, "null")).await;
        send(&mut b, presence(7, 1, r#"{"user":{"name":"Bob"}}"#)).await;
        assert_eq!(
            next_presence(&mut a).await,
            vec![(7, r#"{"user":{"name":"Bob"}}"#.into())]
        );

        // a leaves: its presence is cleared for b.
        drop(a);
        assert_eq!(next_presence(&mut b).await, vec![(42, "null".into())]);

        // An update that depends on content the page does not have is refused.
        let local = Doc::new();
        let _first = write_paragraph(&local, "first");
        let second = write_paragraph(&local, "second");
        send(&mut b, Message::Sync(SyncMessage::Update(second))).await;
        loop {
            match tokio::time::timeout(Duration::from_secs(5), b.receive_message())
                .await
                .expect("close")
            {
                WsMessage::Close(Some(f)) => {
                    assert_eq!(u16::from(f.code), 4422);
                    break;
                }
                WsMessage::Close(None) => panic!("close without code"),
                _ => continue,
            }
        }
    })
    .await;
}

/// Pages written by flows (D209/D210): a new page per message, then an
/// append to it, each freezing a named version stamped with the flow and
/// its AI provenance; approval by an editor (idempotent), refused to a
/// viewer; another org's page is not found; the internal route needs the
/// service token.
#[tokio::test]
#[serial]
async fn flow_writes_pages_and_versions_get_approved() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let a = &env.alice;
        let flow = common::deploy_nodes(
            &env.db,
            org,
            json!([{"id": "page", "kind": "page_write"}, {"id": "pdf", "kind": "page_pdf"}]),
        )
        .await;
        let node = |id: &str| json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": id});
        let body = json!({
            "node": node("page"), "mode": "new_page", "title": "Weekly {date}",
            "markdown": "# Weekly\n\nA **calm** week.", "version_label": "week {week}",
            "ai_generated": true, "ai_model": "m-test"
        });
        let denied = server.post("/internal/flow/page-write").json(&body).await;
        assert_eq!(denied.status_code(), 401);
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pages") };
        let post = |b: serde_json::Value| {
            let server = &server;
            async move {
                let res = server
                    .post("/internal/flow/page-write")
                    .add_header("x-pnex-flow-token", "tok-pages")
                    .json(&b)
                    .await;
                (res.status_code().as_u16(), res.json::<serde_json::Value>())
            }
        };
        let (st, created) = post(body.clone()).await;
        assert_eq!(st, 201, "{created}");
        assert!(created["title"].as_str().unwrap().starts_with("Weekly 20"));
        assert_eq!(created["version"], 1);
        let page = created["page_id"].as_str().unwrap().to_string();
        let mut append = body.clone();
        append["mode"] = json!("append");
        append["page_id"] = json!(page);
        append["markdown"] = json!("## Monday\n\n- one alert");
        append["ai_generated"] = json!(false);
        let (st, appended) = post(append.clone()).await;
        assert_eq!(st, 201, "{appended}");
        assert_eq!(appended["version"], 2);
        // Another org's page is not found; a node that is not deployed writes nothing.
        let other = personal_org(&server, &env.bob).await;
        let other_flow = common::deploy_nodes(
            &env.db,
            other,
            json!([{"id": "page", "kind": "page_write"}]),
        )
        .await;
        let mut foreign = append.clone();
        foreign["node"] =
            json!({"org_id": other, "flow_id": other_flow, "version": 1, "node_id": "page"});
        let (st, _) = post(foreign).await;
        assert_eq!(st, 404);
        for wrong in [
            node("pdf"),
            node("ghost"),
            json!({"org_id": org, "flow_id": flow, "version": 2, "node_id": "page"}),
        ] {
            let mut forged = append.clone();
            forged["node"] = wrong;
            let (st, e) = post(forged).await;
            assert_eq!(
                (st, e["code"].as_str()),
                (403, Some("flow-node-not-deployed")),
                "{e}"
            );
        }

        let (_, versions) = call(
            &server,
            "GET",
            &format!("/api/v1/docs/{page}/versions"),
            a,
            org,
            None,
        )
        .await;
        let v1 = versions["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["version_number"] == 1)
            .unwrap()
            .clone();
        // D1066: the version names the deployed node and the model.
        assert_eq!(v1["ai_generated"], true);
        assert_eq!(v1["ai_model"], "m-test");
        assert_eq!(v1["source_ref"], format!("flow:{flow}@1:page"), "{v1}");
        assert_eq!(v1["flow_id"], flow);
        assert!(v1["label"].as_str().unwrap().starts_with("week 20"));
        assert!(v1.get("approved_at").is_none());

        let bob_org = personal_org(&server, &env.bob).await;
        add_viewer(&server, a, &env.bob, org).await;
        let (st, _) = call(
            &server,
            "POST",
            &format!("/api/v1/docs/{page}/versions/1/approve"),
            &env.bob,
            org,
            None,
        )
        .await;
        assert_eq!(st, 403);
        let (st, approved) = call(
            &server,
            "POST",
            &format!("/api/v1/docs/{page}/versions/1/approve"),
            a,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{approved}");
        assert!(approved["approved_at"].is_string());
        let first = approved["approved_at"].clone();
        let (_, again) = call(
            &server,
            "POST",
            &format!("/api/v1/docs/{page}/versions/1/approve"),
            a,
            org,
            None,
        )
        .await;
        assert_eq!(again["approved_at"], first, "the first approval is kept");
        // page_pdf (D209/D210).
        let pdf_req = |source: &str, version: Option<i64>| {
            json!({"node": node("pdf"), "source": source,
                   "page_id": page, "version": version, "require_approval": true, "language": "fr"})
        };
        let post_pdf = |b: serde_json::Value| {
            let server = &server;
            async move {
                let res = server
                    .post("/internal/flow/page-pdf")
                    .add_header("x-pnex-flow-token", "tok-pages")
                    .json(&b)
                    .await;
                (res.status_code().as_u16(), res.json::<serde_json::Value>())
            }
        };
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pages") };
        // Version 3: written by the flow with AI text, not approved yet.
        let mut ai = body.clone();
        ai["mode"] = json!("append");
        ai["page_id"] = json!(page);
        ai["markdown"] = json!("Tuesday: calm.");
        let (_, v3) = post(ai).await;
        assert_eq!(v3["version"], 3);
        let (st, waiting) = post_pdf(pdf_req("message", Some(3))).await;
        assert_eq!(st, 200, "{waiting}");
        assert_eq!(waiting["status"], "needs_approval");
        assert!(waiting.get("asset_id").is_none());
        // Version 1 was approved above: its PDF goes to the media library.
        let (st, ready) = post_pdf(pdf_req("message", Some(1))).await;
        assert_eq!(st, 200, "{ready}");
        assert_eq!(ready["status"], "ready");
        let asset = ready["asset_id"].as_str().unwrap();
        let (st, media) = call(
            &server,
            "GET",
            &format!("/api/v1/media/{asset}"),
            a,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{media}");
        assert_eq!(media["kind"], "document");
        // Served as an opaque attachment (SEC-5), named .pdf.
        assert!(media["name"].as_str().unwrap().ends_with(".pdf"), "{media}");
        // The runtime reads the export to attach it (pnex-notify, D209):
        // token required, never another org's file.
        let media_url = |o: i64| format!("/internal/flow/media/{asset}?org_id={o}");
        let res = server.get(&media_url(org)).await;
        assert_eq!(res.status_code(), 401);
        let res = server
            .get(&media_url(org))
            .add_header("x-pnex-flow-token", "tok-pages")
            .await;
        assert_eq!(res.status_code(), 200);
        let file = res.json::<serde_json::Value>();
        assert_eq!(file["content_type"], "application/pdf");
        assert!(file["filename"].as_str().unwrap().ends_with(".pdf"));
        let bytes = {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(file["data"].as_str().unwrap())
                .unwrap()
        };
        assert!(bytes.starts_with(b"%PDF-"));
        let res = server
            .get(&media_url(bob_org))
            .add_header("x-pnex-flow-token", "tok-pages")
            .await;
        assert_eq!(res.status_code(), 404);
        // Any other file of the library stays out of reach of the runtime.
        let other = server
            .post("/api/v1/media?name=notes.txt&filename=notes.txt&content_type=text%2Fplain")
            .add_header("Authorization", format!("Bearer {a}"))
            .add_header("X-Org-Id", org.to_string())
            .add_header("Content-Type", "application/octet-stream")
            .bytes(b"private".to_vec().into())
            .await;
        assert_eq!(other.status_code(), 201, "{}", other.text());
        let other = other.json::<serde_json::Value>()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let res = server
            .get(&format!("/internal/flow/media/{other}?org_id={org}"))
            .add_header("x-pnex-flow-token", "tok-pages")
            .await;
        assert_eq!(res.status_code(), 404);
        // Latest sendable: version 2 (no AI text), once.
        let (_, first) = post_pdf(pdf_req("latest_sendable", None)).await;
        assert_eq!(first["status"], "ready", "{first}");
        assert_eq!(first["version"], 2);
        let (_, again) = post_pdf(pdf_req("latest_sendable", None)).await;
        assert_eq!(again["status"], "nothing_new");
        unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
        // PDF of a version (D209): A4, attachment, other orgs' pages not found.
        let res = server
            .get(&format!("/api/v1/docs/{page}/versions/1/pdf?lang=fr"))
            .add_header("Authorization", format!("Bearer {a}"))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(res.status_code(), 200);
        assert_eq!(res.header("content-type"), "application/pdf");
        assert!(res.as_bytes().starts_with(b"%PDF-"));
        let res = server
            .get(&format!("/api/v1/docs/{page}/versions/1/pdf"))
            .add_header("Authorization", format!("Bearer {}", env.bob))
            .add_header("X-Org-Id", bob_org.to_string())
            .await;
        assert_eq!(res.status_code(), 404);
        unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
    })
    .await;
}

/// D1066: a version names its author as `manual:<user>` and its approver
/// by user id, in the approval answer and in the list alike.
#[tokio::test]
#[serial]
async fn approve_records_author_and_approver() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        personal_org(&server, &env.bob).await;
        add_member(&server, &env.alice, &env.bob, org_a, "member").await;
        let (_, d) = call(
            &server,
            "POST",
            "/api/v1/docs",
            &env.alice,
            org_a,
            Some(json!({ "title": "Report" })),
        )
        .await;
        let path = format!("/api/v1/docs/{}/versions", d["id"].as_str().unwrap());
        let (st, v) = call(
            &server,
            "POST",
            &path,
            &env.alice,
            org_a,
            Some(json!({ "label": "v1" })),
        )
        .await;
        assert_eq!(st, 201, "{v}");
        let (st, approved) = call(
            &server,
            "POST",
            &format!("{path}/1/approve"),
            &env.bob,
            org_a,
            None,
        )
        .await;
        assert_eq!(st, 200, "{approved}");
        let author = approved["source_ref"].as_str().expect("author").to_string();
        assert!(author.starts_with("manual:"), "{approved}");
        let approver = approved["approved_by"].as_i64().expect("approver");
        assert_ne!(author, format!("manual:{approver}"), "{approved}");
        assert!(approved["approved_at"].is_string(), "{approved}");
        let (_, list) = call(&server, "GET", &path, &env.alice, org_a, None).await;
        assert_eq!(list["results"][0]["source_ref"], author.as_str(), "{list}");
        assert_eq!(list["results"][0]["approved_by"], approver, "{list}");
    })
    .await;
}

/// D1066: an AI version of a flow is not deployed until approved; the person
/// who launched the AI write never approves it, another writer does (once);
/// a viewer and an unknown kind are refused.
#[tokio::test]
#[serial]
async fn an_ai_version_waits_for_another_person() {
    with_app(|server, env| async move {
        use sea_orm::ConnectionTrait;
        let org = personal_org(&server, &env.alice).await;
        personal_org(&server, &env.bob).await;
        let (st, flow) = call(&server, "POST", "/api/v1/flows", &env.alice, org,
            Some(json!({ "name": "ai flow", "graph": { "nodes": [{"id": "i", "kind": "inject", "config": {"repeat_secs": 60}}] } }))).await;
        assert_eq!(st, 201, "{flow}");
        let id = flow["id"].as_i64().unwrap();
        env.db
            .execute_unprepared(&format!(
                "UPDATE flow_versions SET ai_generated = true, ai_model = 'm', \
                   source_ref = 'assistant:' || (SELECT id FROM users WHERE email = 'alice@example.com') \
                 WHERE flow_id = {id}"
            ))
            .await
            .unwrap();
        let (st, e) = call(&server, "POST", &format!("/api/v1/flows/{id}/deploy"), &env.alice, org,
            Some(json!({}))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("version-needs-review")), "{e}");

        let approve = format!("/api/v1/resources/flow/{id}/versions/1/approve");
        let (st, e) = call(&server, "POST", &approve, &env.alice, org, None).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("version-approver-is-launcher")), "{e}");
        add_viewer(&server, &env.alice, &env.bob, org).await;
        let (st, e) = call(&server, "POST", &approve, &env.bob, org, None).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("access-denied")), "{e}");
        env.db
            .execute_unprepared(&format!(
                "UPDATE organization_members SET role = 'member' WHERE org_id = {org} \
                   AND user_id = (SELECT id FROM users WHERE email = 'bob@example.com')"
            ))
            .await
            .unwrap();
        let (st, p) = call(&server, "POST", &approve, &env.bob, org, None).await;
        assert_eq!(st, 200, "{p}");
        assert!(p["approved_by"].as_i64().is_some() && p["approved_at"].is_string(), "{p}");
        let (_, again) = call(&server, "POST", &approve, &env.bob, org, None).await;
        assert_eq!(again["approved_at"], p["approved_at"], "the first approval is kept");
        // The creation and the approval reach the change journal (D1066).
        let journal = pnex_backend::services::ontology::changes::drain_versions(&env.db).await.unwrap();
        let mine: Vec<_> = journal
            .iter()
            .filter(|c| c.type_key == "flow" && c.object_id == id.to_string())
            .map(|c| (c.org_id, c.action.as_str(), c.after.to_string().contains("\"number\":1")))
            .collect();
        assert_eq!(mine, [(org, "version.create", true), (org, "version.approve", true)]);
        let (st, e) = call(&server, "POST", "/api/v1/resources/device/1/versions/1/approve",
            &env.bob, org, None).await;
        assert_eq!((st, e["error"].as_str()), (400, Some("resource-kind-unknown")), "{e}");
        let (st, _) = call(&server, "POST", &format!("/api/v1/resources/flow/{id}/versions/9/approve"),
            &env.bob, org, None).await;
        assert_eq!(st, 404);
    })
    .await;
}

async fn new_page(
    server: &axum_test::TestServer,
    env: &Env,
    org: i64,
    title: &str,
    markdown: &str,
) -> uuid::Uuid {
    let (st, d) = call(
        server,
        "POST",
        "/api/v1/docs",
        &env.alice,
        org,
        Some(json!({ "title": title, "markdown": markdown })),
    )
    .await;
    assert_eq!(st, 201, "{d}");
    d["id"].as_str().unwrap().parse().unwrap()
}

fn titles(list: &Value) -> Vec<&str> {
    let rows = list["results"].as_array().expect("a page of results");
    rows.iter().map(|r| r["title"].as_str().unwrap()).collect()
}

/// The pages citing a page, the ones naming it without a link, and the link added to
/// their text, from what the index pass reads (pages.md P6).
#[tokio::test]
#[serial]
async fn pages_know_who_mentions_them() {
    use pnex_backend::services::pages::{self, links};
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let manual = new_page(
            &server,
            &env,
            org,
            "Pump manual",
            "# Start\n\nOpen the valve.",
        )
        .await;
        let log = new_page(
            &server,
            &env,
            org,
            "Shift log",
            "Read the pump manual before the **start**.",
        )
        .await;
        new_page(
            &server,
            &env,
            org,
            "Index",
            &format!("See [the guide](/pages?id={manual}) first."),
        )
        .await;
        links::index_due(&env.db).await.unwrap();

        let base = format!("/api/v1/docs/{manual}");
        let get = |path: String| {
            let (server, alice) = (&server, &env.alice);
            async move { call(server, "GET", &path, alice, org, None).await }
        };
        let (st, back) = get(format!("{base}/backlinks")).await;
        assert_eq!((st, titles(&back)), (200, vec!["Index"]), "{back}");
        assert_eq!(
            back["results"][0]["snippets"],
            json!([{ "before": "See ", "highlight": "the guide", "after": " first." }])
        );
        let (_, loose) = get(format!("{base}/unlinked-mentions")).await;
        assert_eq!(titles(&loose), ["Shift log"], "{loose}");

        // One call links the name where it is written; the text stays.
        let body = Some(json!({ "page_id": log }));
        let path = format!("{base}/unlinked-mentions");
        let (st, r) = call(&server, "POST", &path, &env.alice, org, body.clone()).await;
        assert_eq!((st, &r["linked"]), (200, &json!(1)), "{r}");
        let (_, r) = call(&server, "POST", &path, &env.alice, org, body.clone()).await;
        assert_eq!(r["linked"], 0, "already linked");
        links::index_due(&env.db).await.unwrap();
        let (_, back) = get(format!("{base}/backlinks")).await;
        assert_eq!(back["count"], 2, "{back}");
        let (_, loose) = get(path.clone()).await;
        assert_eq!(loose["count"], 0, "{loose}");
        let (_, text) = get(format!("/api/v1/docs/{log}/text")).await;
        assert_eq!(
            text["markdown"],
            format!("Read the [pump manual](/pages?id={manual}) before the **start**.")
        );
        let (_, cited) = get(format!("/api/v1/docs/{log}/mentions")).await;
        assert_eq!(titles(&cited), ["Pump manual"]);
        assert_eq!(cited["results"][0]["native_id"], manual.to_string());

        // The same reading from the object sheet, for any type of object.
        let object = cited["results"][0]["id"].as_str().unwrap().to_owned();
        let of_object = format!("/api/v1/ontology/objects/{object}/pages");
        let (st, pages) = get(format!("{of_object}?limit=1")).await;
        assert_eq!((st, &pages["count"]), (200, &json!(2)), "{pages}");
        assert_eq!(titles(&pages), ["Shift log"]);

        // A rename shows at once; a text without the link closes it.
        let (st, _) = call(
            &server,
            "PATCH",
            &base,
            &env.alice,
            org,
            Some(json!({ "title": "Pump P-12" })),
        )
        .await;
        assert_eq!(st, 200);
        let (_, cited) = get(format!("/api/v1/docs/{log}/mentions")).await;
        assert_eq!(titles(&cited), ["Pump P-12"]);
        let doc = pages::load(&env.db, log).await.unwrap();
        let before = doc.transact().state_vector();
        {
            let root = doc.get_or_insert_xml_fragment(pnex_core::pages::FRAGMENT);
            root.remove_range(&mut doc.transact_mut(), 0, 1);
        }
        let update = doc.transact().encode_state_as_update_v1(&before);
        pages::write_server(&env.db, None, log, update)
            .await
            .unwrap();
        links::index_due(&env.db).await.unwrap();
        let (_, back) = get(format!("{base}/backlinks")).await;
        assert_eq!(titles(&back), ["Index"]);

        // Another org sees nothing, a viewer links nothing.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &of_object, &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        for p in ["mentions", "backlinks", "unlinked-mentions"] {
            let path = format!("{base}/{p}");
            let (st, _) = call(&server, "GET", &path, &env.bob, org_b, None).await;
            assert_eq!(st, 404, "{p}");
        }
        add_viewer(&server, &env.alice, &env.bob, org).await;
        let (st, _) = call(
            &server,
            "GET",
            &format!("{base}/backlinks"),
            &env.bob,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200);
        let (st, _) = call(&server, "POST", &path, &env.bob, org, body).await;
        assert_eq!(st, 403);
    })
    .await;
}

/// The global search finds a page by its text, and follows its edits.
#[tokio::test]
#[serial]
async fn the_text_of_a_page_is_searched() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let id = new_page(
            &server,
            &env,
            org,
            "Night shift",
            "## Faults\n\nCode E-0457 on the compressor.",
        )
        .await;
        pnex_backend::services::pages::links::index_due(&env.db)
            .await
            .unwrap();
        let pages = |v: &Value| -> Vec<Value> {
            v["groups"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|g| g["entity_type"] == "page")
                .flat_map(|g| g["results"].as_array().unwrap().clone())
                .collect()
        };
        for q in ["E-0457", "compressor", "night"] {
            let (st, v) = call(
                &server,
                "GET",
                &format!("/api/v1/search?q={q}"),
                &env.alice,
                org,
                None,
            )
            .await;
            assert_eq!(st, 200, "{v}");
            let hits = pages(&v);
            assert_eq!(hits.len(), 1, "{q}: {v}");
            assert_eq!(hits[0]["id"], id.to_string());
        }
        let org_b = personal_org(&server, &env.bob).await;
        let (_, v) = call(
            &server,
            "GET",
            "/api/v1/search?q=E-0457",
            &env.bob,
            org_b,
            None,
        )
        .await;
        assert!(pages(&v).is_empty());
    })
    .await;
}

/// SEC-115: a marked page reads as missing without a clearance, owner included.
#[tokio::test]
#[serial]
async fn a_marked_page_is_hidden_without_a_clearance() {
    use pnex_backend::services::pages::links;
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        add_member(&server, &env.alice, &env.bob, org, "member").await;
        let secret = new_page(&server, &env, org, "Secret plan", "Do not share.").await;
        let link = format!("See [it](/pages?id={secret}).");
        let open_page = new_page(&server, &env, org, "Open page", &link).await;
        links::index_due(&env.db).await.unwrap();
        let get = |path: String, token: &str| {
            let (server, token) = (&server, token.to_owned());
            async move { call(server, "GET", &path, &token, org, None).await }
        };
        let cited = format!("/api/v1/docs/{open_page}/mentions");
        let (_, m) = get(cited.clone(), &env.alice).await;
        let object = m["results"][0]["id"].as_str().unwrap().to_owned();

        let post = |path: String, body: Value| {
            let (server, alice) = (&server, &env.alice);
            async move { call(server, "POST", &path, alice, org, Some(body)).await }
        };
        let (st, r) = post(
            "/api/v1/governance/markings".into(),
            json!({ "key": "secret", "name": "Secret" }),
        )
        .await;
        assert_eq!(st, 201, "{r}");
        let (st, r) = post(
            format!("/api/v1/ontology/objects/{object}/markings"),
            json!({ "markings": ["secret"] }),
        )
        .await;
        assert_eq!(st, 200, "{r}");
        let bob = member_id(&server, &env.alice, org, "bob@example.com").await;
        let (st, r) = post(
            "/api/v1/governance/clearances".into(),
            json!({ "user_id": bob, "marking_key": "secret", "purpose": "review", "days": 30 }),
        )
        .await;
        assert_eq!(st, 201, "{r}");

        let base = format!("/api/v1/docs/{secret}");
        let body = Some(json!({ "label": "First" }));
        let path = format!("{base}/versions");
        let (st, v) = call(&server, "POST", &path, &env.bob, org, body).await;
        assert_eq!(st, 201, "{v}");
        let mut paths: Vec<String> = ["", "/text", "/versions", "/comments", "/mentions"]
            .map(|p| format!("{base}{p}"))
            .into();
        paths.push(format!("{base}/backlinks"));
        paths.push(format!("/api/v1/ontology/objects/{object}/pages"));
        paths.push(format!("{base}/versions/1"));
        for (token, status) in [(&env.bob, 200), (&env.alice, 404)] {
            let res = server
                .get(&format!("{base}/versions/1/pdf"))
                .add_header("Authorization", format!("Bearer {token}"))
                .add_header("X-Org-Id", org.to_string())
                .await;
            assert_eq!(res.status_code().as_u16(), status, "pdf");
        }
        for path in paths {
            let (st, r) = get(path.clone(), &env.bob).await;
            assert_eq!(st, 200, "cleared: {path} {r}");
            let (st, r) = get(path.clone(), &env.alice).await;
            assert_eq!(st, 404, "not cleared: {path} {r}");
        }
        let (_, list) = get("/api/v1/docs".into(), &env.alice).await;
        assert_eq!(
            (titles(&list), &list["count"]),
            (vec!["Open page"], &json!(1))
        );
        let (_, list) = get("/api/v1/docs".into(), &env.bob).await;
        assert_eq!(list["count"], 2);
        let (st, _) = call(&server, "DELETE", &base, &env.alice, org, None).await;
        assert_eq!(st, 404);

        let mut ws = open(&server, &env.alice, org, &secret.to_string()).await;
        match tokio::time::timeout(Duration::from_secs(5), ws.receive_message())
            .await
            .expect("close")
        {
            WsMessage::Close(Some(f)) => assert_eq!(u16::from(f.code), 4004),
            other => panic!("expected close, got {other:?}"),
        }
        let mut ws = open(&server, &env.bob, org, &secret.to_string()).await;
        assert!(matches!(next(&mut ws).await, Message::Sync(_)));
    })
    .await;
}
