//! Stations (stations.md D1615-D1629): the routes, the relay link, and the view that only
//! the owner opens, with VNC bytes going both ways over the bus.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), the compose `valkey` service and Iggy.

mod common;

use std::time::Duration;

use axum_test::WsMessage;
use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_core::stations::{Envelope, Kind};
use serde_json::{json, Value};
use serial_test::serial;

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, String, String) -> Fut,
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
    let bob = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000b",
        "bob",
        "bob@example.com",
    );
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, alice, bob).await;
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
        .unwrap()
}

async fn call(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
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

async fn next(ws: &mut axum_test::TestWebSocket) -> WsMessage {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.receive_message())
            .await
            .expect("a frame in time");
        if !matches!(m, WsMessage::Ping(_) | WsMessage::Pong(_)) {
            return m;
        }
    }
}

async fn closed_with(ws: &mut axum_test::TestWebSocket) -> u16 {
    match next(ws).await {
        WsMessage::Close(Some(f)) => u16::from(f.code),
        other => panic!("expected a close, got {other:?}"),
    }
}

async fn relay(server: &axum_test::TestServer, token: &str) -> axum_test::TestWebSocket {
    server
        .get_websocket("/ws/stations/link")
        .add_header("Authorization", format!("Bearer {token}"))
        .await
        .into_websocket()
        .await
}

async fn view(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    id: &str,
) -> axum_test::TestWebSocket {
    let ticket = common::ws_ticket(server, token, org).await;
    server
        .get_websocket(&format!("/ws/stations/{id}/view?ticket={ticket}"))
        .await
        .into_websocket()
        .await
}

#[tokio::test]
#[serial]
async fn only_the_owner_sees_the_screen_and_bytes_go_both_ways() {
    with_app(|server, alice, bob| async move {
        let org = personal_org(&server, &alice).await;
        let (s, bad) = call(
            &server,
            &alice,
            org,
            "POST",
            "/api/v1/stations",
            Some(json!({ "name": "phone", "flavor": "vlc" })),
        )
        .await;
        assert_eq!(s, 400, "{bad}");
        let (s, made) = call(
            &server,
            &alice,
            org,
            "POST",
            "/api/v1/stations",
            Some(json!({ "name": "phone", "flavor": "firefox" })),
        )
        .await;
        assert_eq!(s, 200, "{made}");
        let id = made["station"]["id"].as_str().unwrap().to_string();
        let token = made["token"].as_str().unwrap().to_string();
        assert!(token.starts_with("pnex_st_"));
        assert!(made["link_url"]
            .as_str()
            .unwrap()
            .ends_with("/ws/stations/link"));
        assert_eq!(made["station"]["mine"], true);
        assert_eq!(made["station"]["online"], false);

        // Offline: the view does not open.
        let mut early = view(&server, &alice, org, &id).await;
        assert_eq!(closed_with(&mut early).await, 4010);

        let mut wrong = relay(&server, "pnex_st_nope").await;
        assert_eq!(closed_with(&mut wrong).await, 4001);
        let mut link = relay(&server, &token).await;
        let (_, got) = call(
            &server,
            &alice,
            org,
            "GET",
            &format!("/api/v1/stations/{id}"),
            None,
        )
        .await;
        assert_eq!(got["online"], true, "{got}");

        let mut screen = view(&server, &alice, org, &id).await;
        let WsMessage::Binary(open) = next(&mut link).await else {
            panic!("the relay is told the view opens")
        };
        let open = Envelope::decode(&open).expect("an envelope");
        assert_eq!(open.kind, Kind::Open);
        let banner = Envelope::new(open.session, Kind::Data, b"RFB 003.008\n");
        link.send_message(WsMessage::Binary(banner.encode().into()))
            .await;
        assert_eq!(
            next(&mut screen).await,
            WsMessage::Binary(b"RFB 003.008\n".to_vec().into())
        );
        screen
            .send_message(WsMessage::Binary(b"RFB 003.008\n".to_vec().into()))
            .await;
        let WsMessage::Binary(key) = next(&mut link).await else {
            panic!("the relay gets the bytes of the view")
        };
        assert_eq!(
            Envelope::decode(&key),
            Some(Envelope::new(open.session, Kind::Data, b"RFB 003.008\n"))
        );
        // The relay ends the view.
        let end = Envelope::new(open.session, Kind::Close, b"");
        link.send_message(WsMessage::Binary(end.encode().into()))
            .await;
        assert_eq!(closed_with(&mut screen).await, 4410);

        // Another member: reads the list, never the screen, may not create nor delete.
        common::join_org(&server, &alice, &bob, org, "bob@example.com", "viewer").await;
        let (s, list) = call(&server, &bob, org, "GET", "/api/v1/stations", None).await;
        assert_eq!((s, list["count"].as_i64()), (200, Some(1)), "{list}");
        assert_eq!(list["results"][0]["mine"], false);
        let mut spy = view(&server, &bob, org, &id).await;
        assert_eq!(closed_with(&mut spy).await, 4006);
        let (s, _) = call(
            &server,
            &bob,
            org,
            "POST",
            "/api/v1/stations",
            Some(json!({ "name": "mine", "flavor": "firefox" })),
        )
        .await;
        assert_eq!(s, 403);
        let (s, _) = call(
            &server,
            &bob,
            org,
            "DELETE",
            &format!("/api/v1/stations/{id}"),
            None,
        )
        .await;
        assert_eq!(s, 403);

        // Deleted: its token opens nothing any more.
        let (s, _) = call(
            &server,
            &alice,
            org,
            "DELETE",
            &format!("/api/v1/stations/{id}"),
            None,
        )
        .await;
        assert_eq!(s, 204);
        let mut gone = relay(&server, &token).await;
        assert_eq!(closed_with(&mut gone).await, 4001);
        let (s, e) = call(
            &server,
            &alice,
            org,
            "GET",
            &format!("/api/v1/stations/{id}"),
            None,
        )
        .await;
        assert_eq!((s, e["error"].as_str()), (404, Some("station-not-found")));
    })
    .await;
}
