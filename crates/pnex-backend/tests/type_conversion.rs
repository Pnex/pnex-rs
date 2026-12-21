//! A change of a type and the values already stored (ontology.md D1437): refused with the
//! objects it touches, converted all or none, the history kept, masked and erased; a pack
//! upgrade stopped before its first write.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::ontology::{packs, OntologyError};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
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
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
        "PATCH" => server.patch(path),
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

fn pump(properties: Value) -> Value {
    json!({ "key": "test_pump", "name": "Pump", "properties": properties })
}

/// Creates the type at version 1 with one object per document; returns their ids.
async fn seed(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    properties: Value,
    docs: &[Value],
) -> Vec<String> {
    let body = json!({ "def": pump(properties) });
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
    let mut ids = Vec::new();
    for (i, d) in docs.iter().enumerate() {
        let body = json!({ "type_key": "test_pump", "title": format!("P{i}"), "properties": d });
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
        ids.push(o["id"].as_str().unwrap().to_string());
    }
    ids
}

const TYPE: &str = "/api/v1/ontology/types/test_pump";

#[tokio::test]
#[serial]
async fn a_breaking_change_needs_a_conversion_and_writes_all_or_nothing() {
    with_app(|server, alice, db| async move {
        let org = personal_org(&server, &alice).await;
        let ids = seed(
            &server,
            &alice,
            org,
            json!([
                { "key": "phone", "kind": "text", "classification": "personal" },
                { "key": "hours", "kind": "text" }
            ]),
            &[json!({ "phone": "0102", "hours": "12" }), json!({ "hours": "a dozen" })],
        )
        .await;
        let def = pump(json!([
            { "key": "hours", "kind": "number" },
            { "key": "state", "kind": "enum", "values": ["on", "off"], "required": true }
        ]));
        let put = |version: i32, conversions: Value| {
            let body = json!({ "def": def.clone(), "expected_version": version, "conversions": conversions });
            call(&server, "PUT", TYPE, &alice, org, Some(body))
        };
        let (st, e) = put(1, json!([])).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-type-breaking")), "{e}");
        let found: Vec<(&str, &str, i64)> = e["errors"]["args"]["breaking"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                (
                    b["property"].as_str().unwrap(),
                    b["reason"].as_str().unwrap(),
                    b["count"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [("hours", "invalid", 2), ("phone", "removed", 1), ("state", "missing", 2)]
        );
        // Never a value: the reader opens the object with their own rights.
        assert!(!e.to_string().contains("0102"), "{e}");

        // One value that does not convert: nothing is written, the version stays.
        let cast = json!([
            { "property": "hours", "op": "cast" },
            { "property": "phone", "op": "drop" },
            { "property": "state", "op": "fill", "value": "on" }
        ]);
        let (st, e) = put(1, cast.clone()).await;
        assert_eq!(st, 409, "{e}");
        assert_eq!(e["errors"]["args"]["breaking"][0]["examples"], json!([ids[1]]));
        let path = format!("/api/v1/ontology/objects/{}", ids[0]);
        let (_, o) = call(&server, "GET", &path, &alice, org, None).await;
        assert_eq!((&o["properties"]["hours"], &o["version"]), (&json!("12"), &json!(1)));

        let mut all = cast.as_array().unwrap().clone();
        all.insert(1, json!({ "property": "hours", "op": "drop" }));
        // Only a person converts: not an AI client, through the MCP or with its own token.
        let body = json!({ "def": def.clone(), "expected_version": 1, "conversions": all });
        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "ontology_types_update", "arguments": { "key": "test_pump", "body": body } } });
        let (st, r) = call(&server, "POST", "/api/v1/mcp", &alice, org, Some(msg)).await;
        assert!(st == 200 && r.to_string().contains("conversions"), "{r}");
        let own = common::mint_token(&common::TokenSpec {
            sub: "00000000-0000-0000-0000-00000000000a".into(),
            issuer: format!("{}/auth/v1/", std::env::var("RAUTHY_URL").unwrap()),
            audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
            ..Default::default()
        });
        let (st, r) = call(&server, "PUT", TYPE, &own, org, Some(body)).await;
        assert!(st >= 400 && r.to_string().contains("conversions"), "{st} {r}");
        // Nor through the YAML of a pack.
        let yaml = json!({ "key": "other_pack", "name": "Other", "version": "1.0.0",
            "types": [{ "key": "other", "name": "Other", "properties": [] }],
            "conversions": { "type:other": [{ "property": "a", "op": "drop" }] } });
        let res = server
            .post("/api/v1/ontology/import")
            .add_header("Authorization", format!("Bearer {own}"))
            .add_header("X-Org-Id", org.to_string())
            .text(yaml.to_string())
            .await;
        assert!(res.status_code() == 400 && res.text().contains("conversions"), "{}", res.text());
        let (_, t) = call(&server, "GET", TYPE, &alice, org, None).await;
        assert_eq!(t["version"], 1, "{t}");

        let (st, t) = put(1, Value::Array(all)).await;
        assert_eq!((st, &t["version"]), (200, &json!(2)), "{t}");
        let (_, o) = call(&server, "GET", &path, &alice, org, None).await;
        assert_eq!(o["properties"], json!({ "hours": 12, "state": "on" }));
        assert_eq!((&o["type_version"], &o["version"]), (&json!(2), &json!(2)));
        let (_, o) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{}", ids[1]),
            &alice,
            org,
            None,
        )
        .await;
        assert_eq!(o["properties"], json!({ "state": "on" }));

        // The value that left is in the recorded states, and the later ones follow.
        let states = |id: String, db: DatabaseConnection| async move {
            db.query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT properties FROM object_versions WHERE object_id = $1::uuid ORDER BY at",
                [id.into()],
            ))
            .await
            .unwrap()
            .iter()
            .map(|r| r.try_get::<Value>("", "properties").unwrap())
            .collect::<Vec<_>>()
        };
        let body = json!({ "type_key": "test_pump", "title": "P0", "expected_version": 2,
            "properties": { "hours": 13, "state": "off" } });
        let (st, e) = call(&server, "PUT", &path, &alice, org, Some(body)).await;
        assert_eq!(st, 200, "{e}");
        let kept = states(ids[0].clone(), db.clone()).await;
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert_eq!(kept[0]["phone"], "0102");
        assert_eq!(kept[2]["hours"], 13);

        // An erasure takes the value whose property is gone too.
        let (st, e) = call(&server, "POST", &format!("{path}/erase"), &alice, org, Some(json!({}))).await;
        assert!(st < 300, "{st} {e}");
        for s in states(ids[0].clone(), db.clone()).await {
            assert!(s.get("phone").is_none(), "{s}");
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_renamed_value_and_a_new_unit_reach_every_object() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        let props = |values: [&str; 2], unit: &str| {
            json!([{ "key": "state", "kind": "enum", "values": values },
                   { "key": "pressure", "kind": "number", "unit": unit }])
        };
        let docs = [
            json!({ "state": "open", "pressure": 1.1 }),
            json!({ "state": "done" }),
        ];
        let old = props(["open", "done"], "bar");
        let ids = seed(&server, &alice, org, old, &docs).await;
        let def = pump(props(["started", "done"], "kPa"));
        let put = |conversions: Value| {
            let body =
                json!({ "def": def.clone(), "expected_version": 1, "conversions": conversions });
            call(&server, "PUT", TYPE, &alice, org, Some(body))
        };
        let (st, e) = put(json!([])).await;
        assert_eq!(st, 409, "{e}");
        let found = &e["errors"]["args"]["breaking"];
        assert_eq!(found[0]["reason"], "unit", "{e}");
        assert_eq!(
            (&found[0]["count"], &found[1]["reason"]),
            (&json!(1), &json!("invalid"))
        );
        let (st, e) = put(json!([
            { "property": "state", "op": "map", "values": { "open": "started" } },
            { "property": "pressure", "op": "scale", "from": "bar", "factor": 100 }
        ]))
        .await;
        assert_eq!(st, 200, "{e}");
        for (id, want) in ids.iter().zip([
            json!({ "state": "started", "pressure": 110 }),
            json!({ "state": "done" }),
        ]) {
            let path = format!("/api/v1/ontology/objects/{id}");
            let (_, o) = call(&server, "GET", &path, &alice, org, None).await;
            assert_eq!(o["properties"], want);
        }
    })
    .await;
}

/// A decision rule (business-automation.md D1412) follows its value; an automatic one ends.
#[tokio::test]
#[serial]
async fn decision_rules_follow_a_renamed_value() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        let props = |first: &str| {
            json!([{ "key": "state", "kind": "enum", "values": [first, "sent", "done"],
                "transitions": [
                    { "to": first },
                    { "from": first, "to": "sent", "by": "agent" },
                    { "from": "sent", "to": "done", "by": "agent" }
                ] }])
        };
        let docs = [json!({ "state": "open" })];
        seed(&server, &alice, org, props("open"), &docs).await;
        let process = format!("{}.state", TYPE.rsplit('/').next().unwrap());
        let path = format!("/api/v1/ontology/processes/{process}");
        let rules = json!({ "key": process, "due_hours": { "open": 24, "sent": 48 }, "decisions": [
            { "from": "open", "to": "sent", "routing": { "expires_in_s": 172800 } },
            { "from": "sent", "to": "done", "automatic": true }
        ] });
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/ontology/processes",
            &alice,
            org,
            Some(rules),
        )
        .await;
        assert!(st < 300, "{e}");
        let body = json!({ "def": pump(props("new")), "expected_version": 1, "conversions": [
            { "property": "state", "op": "map", "values": { "open": "new" } }
        ] });
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(body)).await;
        assert_eq!(st, 200, "{e}");
        let (_, r) = call(&server, "GET", &path, &alice, org, None).await;
        assert_eq!(r["due_hours"], json!({ "new": 24, "sent": 48 }), "{r}");
        let rules = r["decisions"].as_array().unwrap();
        assert_eq!((rules.len(), &rules[0]["from"]), (1, &json!("new")), "{r}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_harmless_change_and_an_empty_type_need_no_conversion() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        seed(
            &server,
            &alice,
            org,
            json!([{ "key": "a", "kind": "text" }, { "key": "unused", "kind": "text" }]),
            &[json!({ "a": "x" })],
        )
        .await;
        let def = pump(
            json!([{ "key": "a", "kind": "text", "name": "A" }, { "key": "b", "kind": "date" }]),
        );
        let body = json!({ "def": def, "expected_version": 1 });
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(body)).await;
        assert_eq!(st, 200, "{e}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_link_type_stays_true_to_its_open_links() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        let ids = seed(
            &server,
            &alice,
            org,
            json!([]),
            &[json!({}), json!({}), json!({})],
        )
        .await;
        let def = json!({ "key": "test_feeds", "name": "Feeds", "from_types": ["test_pump"],
            "to_types": ["test_pump"], "attributes": [{ "key": "flow", "kind": "text" }] });
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/ontology/link-types",
            &alice,
            org,
            Some(def.clone()),
        )
        .await;
        assert_eq!(st, 201, "{e}");
        for target in &ids[1..] {
            let body = json!({ "link_type": "test_feeds", "source_id": ids[0], "target_id": target,
                "attributes": { "flow": "7" } });
            let (st, e) = call(
                &server,
                "POST",
                "/api/v1/ontology/links",
                &alice,
                org,
                Some(body),
            )
            .await;
            assert_eq!(st, 201, "{e}");
        }
        let path = "/api/v1/ontology/link-types/test_feeds";
        let mut strict = def.clone();
        strict["one_target"] = json!(true);
        strict["attributes"][0]["kind"] = json!("number");
        let (st, e) = call(
            &server,
            "PUT",
            path,
            &alice,
            org,
            Some(json!({ "def": strict, "expected_version": 1 })),
        )
        .await;
        assert_eq!(st, 409, "{e}");
        assert_eq!(
            e["errors"]["args"]["properties"],
            "flow (2), one_target (1)"
        );
        strict["one_target"] = json!(false);
        let conv = json!([{ "property": "flow", "op": "cast" }]);
        let (st, e) = call(
            &server,
            "PUT",
            path,
            &alice,
            org,
            Some(json!({ "def": strict, "expected_version": 1, "conversions": conv })),
        )
        .await;
        assert_eq!(st, 200, "{e}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_pack_ships_its_conversions_or_does_not_upgrade() {
    with_app(|server, alice, db| async move {
        let org = personal_org(&server, &alice).await;
        let pack = |version: &str, properties: Value, conversions: Value| {
            let yaml = json!({ "key": "test_pack", "name": "Test", "version": version,
                "types": [{ "key": "test_pump", "name": "Pump", "properties": properties }],
                "conversions": conversions });
            serde_json::from_value::<pnex_core::ontology::api::Pack>(yaml).unwrap()
        };
        let v1 = pack("1.0.0", json!([{ "key": "model", "kind": "text" }, { "key": "hours", "kind": "text" }]), json!({}));
        packs::install(&db, org, None, &v1).await.unwrap();
        let body = json!({ "type_key": "test_pump", "title": "P", "properties": { "model": "X1", "hours": "12" } });
        let (st, o) = call(&server, "POST", "/api/v1/ontology/objects", &alice, org, Some(body)).await;
        assert_eq!(st, 201, "{o}");
        let next = json!([{ "key": "reference", "kind": "text" }, { "key": "hours", "kind": "number" }]);
        match packs::install(&db, org, None, &pack("2.0.0", next.clone(), json!({}))).await {
            Err(OntologyError::TypeBreaking { breaking }) => {
                assert_eq!(breaking[0].property, "test_pump.hours");
            }
            other => panic!("{other:?}"),
        }
        let (_, t) = call(&server, "GET", TYPE, &alice, org, None).await;
        assert_eq!(t["def"]["properties"][0]["key"], "model", "nothing written: {t}");
        let conv = json!({ "type:test_pump": [
            { "property": "model", "op": "move", "to": "reference" },
            { "property": "hours", "op": "cast" }
        ] });
        let v2 = pack("2.0.0", next.clone(), conv.clone());
        assert!(packs::install(&db, org, None, &v2).await.unwrap().retired.is_empty());
        let path = format!("/api/v1/ontology/objects/{}", o["id"].as_str().unwrap());
        let (_, o) = call(&server, "GET", &path, &alice, org, None).await;
        assert_eq!(o["properties"], json!({ "reference": "X1", "hours": 12 }));

        // The org then makes its own `model`: a later upgrade leaves it alone.
        let (_, t) = call(&server, "GET", TYPE, &alice, org, None).await;
        let mut def = t["def"].clone();
        def["properties"].as_array_mut().unwrap().push(json!({ "key": "model", "kind": "text" }));
        let body = json!({ "def": def, "expected_version": t["version"] });
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(body)).await;
        assert_eq!(st, 200, "{e}");
        let body = json!({ "type_key": "test_pump", "title": "P", "expected_version": o["version"],
            "properties": { "reference": "X1", "hours": 12, "model": "mine" } });
        let (st, e) = call(&server, "PUT", &path, &alice, org, Some(body)).await;
        assert_eq!(st, 200, "{e}");
        packs::install(&db, org, None, &pack("2.1.0", next, conv)).await.unwrap();
        let (_, o) = call(&server, "GET", &path, &alice, org, None).await;
        assert_eq!(o["properties"]["model"], "mine", "{o}");
    })
    .await;
}

/// SEC-132: the YAML of a pack is not a way around a step kept to a person (D1411).
#[tokio::test]
#[serial]
async fn a_machine_imports_no_pack_that_lifts_a_step_kept_to_a_person() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        let own = common::mint_token(&common::TokenSpec {
            sub: "00000000-0000-0000-0000-00000000000a".into(),
            issuer: format!("{}/auth/v1/", std::env::var("RAUTHY_URL").unwrap()),
            audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
            ..Default::default()
        });
        let status = |by: Option<&str>| {
            let mut signed = json!({ "from": "open", "to": "signed" });
            if let Some(by) = by {
                signed["by"] = json!(by);
            }
            json!([{ "key": "status", "kind": "enum", "values": ["open", "signed"],
                "transitions": [{ "to": "open" }, signed] }])
        };
        let typed = |version: &str, by: Option<&str>| {
            json!({ "key": "claims", "name": "Claims", "version": version,
                "types": [{ "key": "claim", "name": "Claim", "properties": status(by) }] })
        };
        let extended = |version: &str, by: Option<&str>| {
            json!({ "key": "signed_media", "name": "Signed media", "version": version,
                "extends": [{ "type": "media_asset", "properties": status(by) }] })
        };
        let import = |token: &str, pack: Value| {
            let req = server
                .post("/api/v1/ontology/import")
                .add_header("Authorization", format!("Bearer {token}"))
                .add_header("X-Org-Id", org.to_string())
                .text(pack.to_string());
            async move {
                let res = req.await;
                (res.status_code().as_u16(), res.text())
            }
        };
        for pack in [&typed as &dyn Fn(&str, Option<&str>) -> Value, &extended] {
            let (st, e) = import(&alice, pack("1.0.0", Some("human"))).await;
            assert_eq!(st, 200, "{e}");
            let (st, e) = import(&own, pack("1.1.0", None)).await;
            assert!(
                st == 403 && e.contains("ontology-transition-performer"),
                "{st} {e}"
            );
            let (st, e) = import(&own, pack("1.2.0", Some("human"))).await;
            assert_eq!(st, 200, "nothing lifted: {e}");
            let (st, e) = import(&alice, pack("1.3.0", None)).await;
            assert_eq!(st, 200, "a person decides: {e}");
        }
    })
    .await;
}
