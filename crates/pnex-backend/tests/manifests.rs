//! `GET /api/v1/manifests/{kind}/{name}` (D1356): an object as the YAML `pnex apply` takes,
//! read with the caller's rights.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use axum_test::TestServer;
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

async fn call(
    s: &TestServer,
    token: &str,
    org: i64,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let req = match &body {
        Some(b) => s.post(path).json(b),
        None => s.get(path),
    };
    let res = req
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .await;
    let body = serde_json::from_slice(res.as_bytes()).unwrap_or(Value::Null);
    (res.status_code().as_u16(), body)
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_object_is_read_as_a_manifest_with_the_rights_of_the_caller() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let token =
        |id: &str, name: &str| common::valid_token(&base, id, name, &format!("{name}@example.com"));
    let alice = token("00000000-0000-0000-0000-00000000000a", "alice");
    let bob = token("00000000-0000-0000-0000-00000000000b", "bob");
    loco_rs::testing::request::request::<App, _, _>(move |s, ctx| async move {
        common::seed_catalogue(&ctx.db).await;
        let (_, info) = call(&s, &alice, 0, "/api/v1/user-info", None).await;
        let org = info["orgs"][0]["id"].as_i64().expect("personal org");
        let org_name = info["orgs"][0]["name"].clone();
        let (_, info) = call(&s, &bob, 0, "/api/v1/user-info", None).await;
        let other = info["orgs"][0]["id"].as_i64().expect("personal org");

        let secret = json!({ "name": "erp-password", "value": "hunter2" });
        let (code, secret) = call(&s, &alice, org, "/api/v1/secrets", Some(secret)).await;
        assert!(code < 300, "{secret}");
        let connector = json!({
            "name": "erp", "kind": "postgres", "host": "localhost", "port": 5432,
            "database": "erp", "username": "reader", "tls": false,
            "password": { "secret_id": secret["id"] },
        });
        let (code, made) = call(&s, &alice, org, "/api/v1/connectors", Some(connector)).await;
        assert!(code < 300, "{made}");

        let by_id = format!(
            "/api/v1/manifests/Connector/{}",
            made["id"].as_str().unwrap()
        );
        let (code, read) = call(&s, &alice, org, &by_id, None).await;
        assert_eq!(code, 200, "{read}");
        assert_eq!(read["name"], "erp");
        let text = read["document"].as_str().unwrap();
        assert!(
            text.contains("kind: Connector") && text.contains("secret: erp-password"),
            "{text}"
        );
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("port: 5432\n"), "{text}");
        let inject = json!({ "id": "n1", "kind": "inject", "config": { "repeat_secs": 0.5, "payload": { "k": 1 } } });
        let flow = json!({ "name": "Night check", "graph": { "nodes": [inject] } });
        let (code, flow) = call(&s, &alice, org, "/api/v1/flows", Some(flow)).await;
        assert!(code < 300, "{flow}");
        let path = "/api/v1/manifests/Flow/night_check";
        let (_, flow) = call(&s, &alice, org, path, None).await;
        let flow = flow["document"].as_str().unwrap();
        assert!(
            flow.contains("repeat_secs: 0.5\n") && flow.contains("k: 1\n"),
            "{flow}"
        );
        let metadata = |text: &str| serde_saphyr::from_str::<Value>(text).unwrap()["metadata"].clone();
        assert_eq!(metadata(flow)["org"], org_name);
        // Its name does as well, and gives the same file.
        let (_, named) = call(&s, &alice, org, "/api/v1/manifests/Connector/erp", None).await;
        assert_eq!(named, read);

        let none = |(code, e): (u16, Value)| {
            assert_eq!(
                (code, e["error"].as_str()),
                (404, Some("manifest-none")),
                "{e}"
            );
        };
        // Another org does not find it, and its own is the only one a member reads.
        none(call(&s, &bob, other, &by_id, None).await);
        let (code, e) = call(&s, &bob, org, &by_id, None).await;
        assert_eq!(code, 403, "{e}");
        none(call(&s, &alice, org, "/api/v1/manifests/Nothing/erp", None).await);
        none(call(&s, &alice, org, "/api/v1/manifests/Connector/nope", None).await);
        assert_eq!(s.get(&by_id).await.status_code().as_u16(), 401);
    })
    .await;
}
