//! The business relations pack (business-relations.md D1260-D1270): a symmetric link is one
//! link per pair read from either end, and the Ecosystem of a subsidiary shows its whole
//! group, what its parents belong to, and only its own people and relations.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{json, Value};
use serial_test::serial;

struct Env {
    alice: String,
    db: DatabaseConnection,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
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
            f(
                server,
                Env {
                    alice,
                    db: ctx.db.clone(),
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

async fn me(server: &axum_test::TestServer, token: &str) -> Value {
    server
        .get("/api/v1/user-info")
        .add_header("Authorization", format!("Bearer {token}"))
        .await
        .json::<Value>()
}

async fn object(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    type_key: &str,
    title: &str,
    props: Value,
) -> String {
    let (st, o) = call(
        server,
        "POST",
        "/api/v1/ontology/objects",
        token,
        org,
        Some(json!({"type_key": type_key, "title": title, "properties": props})),
    )
    .await;
    assert_eq!(st, 201, "{o}");
    o["id"].as_str().unwrap().to_string()
}

async fn link(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    link_type: &str,
    from: &str,
    to: &str,
    attributes: Value,
) -> (u16, Value) {
    call(
        server,
        "POST",
        "/api/v1/ontology/links",
        token,
        org,
        Some(json!({"link_type": link_type, "source_id": from, "target_id": to, "attributes": attributes})),
    )
    .await
}

/// Titles of the rows an ontology query returns, sorted.
async fn titles(server: &axum_test::TestServer, token: &str, org: i64, q: Value) -> Vec<String> {
    let (st, r) = call(
        server,
        "POST",
        "/api/v1/ontology/query",
        token,
        org,
        Some(q),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    let mut out: Vec<String> = r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            o["title"]
                .as_str()
                .or(o["object"]["title"].as_str())
                .unwrap()
                .to_string()
        })
        .collect();
    out.sort();
    out
}

#[tokio::test]
#[serial]
async fn the_ecosystem_places_a_subsidiary_among_the_others() {
    with_app(|server, env| async move {
        let (server, t) = (&server, env.alice.as_str());
        let org = me(server, t).await["orgs"][0]["id"].as_i64().unwrap();
        let (st, e) = call(server, "POST", "/api/v1/ontology/packs/crm/install", t, org, None).await;
        assert_eq!(st, 200, "{e}");

        let mut ids = std::collections::HashMap::new();
        for name in ["Holding", "East", "West", "East Parts", "Rival", "City", "Federation"] {
            ids.insert(name, object(server, t, org, "organization", name, json!({})).await);
        }
        for name in ["Ann", "Walter"] {
            ids.insert(name, object(server, t, org, "person", name, json!({})).await);
        }
        let first = object(server, t, org, "tender", "Cooling plant", json!({"state": "awarded"})).await;
        let second = object(server, t, org, "tender", "Heating plant", json!({"state": "awarded"})).await;
        ids.insert("first", first);
        ids.insert("second", second);
        for (ty, from, to, attrs) in [
            ("subsidiary_of", "East", "Holding", json!({})),
            ("subsidiary_of", "West", "Holding", json!({})),
            ("subsidiary_of", "East Parts", "East", json!({})),
            ("member_of", "Holding", "Federation", json!({})),
            ("employs", "East", "Ann", json!({})),
            ("employs", "West", "Walter", json!({})),
            ("supplier_of", "East", "City", json!({"kind": "goods", "what": "Pumps"})),
            ("buys_through", "City", "first", json!({"role": "buyer"})),
            ("bids_on", "East", "first", json!({"result": "won"})),
            ("bids_on", "Rival", "first", json!({"result": "lost", "price": {"amount": 1000.0, "currency": "EUR"}})),
            ("bids_on", "East", "second", json!({"result": "lost"})),
            ("bids_on", "Rival", "second", json!({"result": "won"})),
            ("competes_with", "East", "Rival", json!({"strength": "direct", "certainty": "reported"})),
        ] {
            let (st, l) = link(server, t, org, ty, &ids[from], &ids[to], attrs).await;
            assert_eq!(st, 201, "{ty} {from} {to}: {l}");
        }

        // One link per pair, whichever end writes it; read from both ends.
        let (st, e) = link(server, t, org, "competes_with", &ids["Rival"], &ids["East"], json!({})).await;
        assert_eq!(st, 409, "{e}");
        for (from, to) in [("East", "Rival"), ("Rival", "East")] {
            for direction in ["out", "in"] {
                let q = json!({"ids": [ids[from]], "traverse": [{"link_type": "competes_with", "direction": direction}]});
                assert_eq!(titles(server, t, org, q).await, [to], "{from} {direction}");
            }
        }
        // A link with a direction keeps it.
        let q = json!({"ids": [ids["City"]], "traverse": [{"link_type": "supplier_of", "direction": "out"}]});
        assert!(titles(server, t, org, q).await.is_empty());

        let path = format!("/api/v1/ontology/objects/{}/hierarchy?key=ecosystem", ids["East"]);
        let (st, h) = call(server, "GET", &path, t, org, None).await;
        assert_eq!(st, 200, "{h}");
        let tree: Vec<(&str, u64, bool)> = h["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (n["title"].as_str().unwrap(), n["depth"].as_u64().unwrap(), n["current"] == true))
            .collect();
        assert_eq!(
            tree,
            [("Holding", 0, false), ("East", 1, true), ("East Parts", 2, false), ("West", 1, false)]
        );
        // The trade body of the parent holds for the subsidiary, and says by whom.
        assert_eq!(h["inherited"][0]["object"]["title"], "Federation", "{h}");
        assert_eq!(h["inherited"][0]["via"]["title"], "Holding", "{h}");

        let group = |name: &str| {
            h["around"].as_array().unwrap().iter().find(|g| g["name"] == name).cloned()
        };
        let people = group("People").unwrap();
        assert_eq!((people["total"].as_u64(), &people["links"][0]["target"]["title"]), (Some(1), &json!("Ann")), "{people}");
        assert_eq!(group("Customers").unwrap()["links"][0]["attributes"]["what"], "Pumps");
        assert!(group("Suppliers").is_none(), "an empty group is left out");
        // Met twice, one win each: computed from the tenders, no link says it.
        let met = group("Met on tenders").unwrap();
        assert_eq!(met["total"], 1, "{met}");
        assert_eq!(met["peers"][0]["object"]["title"], "Rival");
        assert_eq!(met["peers"][0]["count"], 2);
        assert_eq!(
            met["peers"][0]["outcomes"],
            json!([{"own": "lost", "other": "won", "count": 1}, {"own": "won", "other": "lost", "count": 1}])
        );

        // Opened from the top, the same tree, and the parent is the one marked.
        let path = format!("/api/v1/ontology/objects/{}/hierarchy?key=ecosystem", ids["Holding"]);
        let (_, h) = call(server, "GET", &path, t, org, None).await;
        assert_eq!((h["nodes"].as_array().unwrap().len(), &h["nodes"][0]["current"]), (4, &json!(true)), "{h}");
        assert!(h["inherited"][0].get("via").is_none(), "{h}");

        // Two companies that own each other: the walk ends, and both stay in the tree.
        let (st, l) = link(server, t, org, "subsidiary_of", &ids["Holding"], &ids["East"], json!({})).await;
        assert_eq!(st, 201, "{l}");
        let path = format!("/api/v1/ontology/objects/{}/hierarchy?key=ecosystem", ids["East"]);
        let (st, h) = call(server, "GET", &path, t, org, None).await;
        assert_eq!((st, &h["nodes"][0]["title"], &h["nodes"][1]["title"]), (200, &json!("Holding"), &json!("East")), "{h}");

        // A competitor is a link, no longer a status.
        let (st, e) = call(server, "POST", "/api/v1/ontology/objects", t, org,
            Some(json!({"type_key": "organization", "title": "X", "properties": {"account_status": "competitor"}}))).await;
        assert_eq!(st, 400, "{e}");
        let _ = &env.db;
    })
    .await;
}
