//! A change of a type and the values already stored (ontology-evolution.md D1437): refused with the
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

/// [`once`], by someone who reads the plan when the change of a type asks for it (D1510).
async fn call(
    server: &axum_test::TestServer,
    method: &str,
    path: &str,
    token: &str,
    org: i64,
    body: Option<Value>,
) -> (u16, Value) {
    let (st, e) = once(server, method, path, token, org, body.clone()).await;
    if e["error"] != "ontology-type-plan-required" {
        return (st, e);
    }
    let mut body = body.unwrap();
    let plan = format!("{path}/plan");
    let (st, p) = once(server, "POST", &plan, token, org, Some(body.clone())).await;
    assert_eq!(st, 200, "{p}");
    body["plan"] = p["fingerprint"].clone();
    once(server, method, path, token, org, Some(body)).await
}

async fn once(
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

/// A draft (D1447): a PUT without `lifecycle` would publish it.
fn pump(properties: Value) -> Value {
    json!({ "key": "test_pump", "name": "Pump", "properties": properties,
        "lifecycle": { "state": "experimental" } })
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

/// Alice through an AI client: not a person who decides.
fn machine_token() -> String {
    common::mint_token(&common::TokenSpec {
        sub: "00000000-0000-0000-0000-00000000000a".into(),
        issuer: format!("{}/auth/v1/", std::env::var("RAUTHY_URL").unwrap()),
        audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
        ..Default::default()
    })
}

async fn sql(db: &DatabaseConnection, sql: &str, values: Vec<sea_orm::Value>) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        sql,
        values,
    ))
    .await
    .unwrap();
}

/// A deployed flow and a rule that name `phone`, and a filter Alice may not see.
async fn dependents(db: &DatabaseConnection, org: i64) {
    let graph = json!({ "nodes": [
        { "id": "q", "kind": "ontology_query",
          "config": { "object_type": "test_pump", "filters": [{ "key": "phone", "op": "exists" }] } }
    ] });
    sql(
        db,
        "WITH f AS (INSERT INTO flows (name, status, org_id) VALUES ('Call the site', 'draft', $1) \
           RETURNING id), \
         v AS (INSERT INTO flow_versions (version_number, graph, flow_id, source_ref) \
           SELECT 1, $2, id, 'manual:1' FROM f RETURNING id, flow_id) SELECT 1",
        vec![org.into(), graph.into()],
    )
    .await;
    sql(
        db,
        "UPDATE flows SET deployed_version_id = (SELECT id FROM flow_versions v \
           WHERE v.flow_id = flows.id) WHERE org_id = $1 AND name = 'Call the site'",
        vec![org.into()],
    )
    .await;
    sql(
        db,
        "INSERT INTO object_sets (id, org_id, key, name, query, shared) \
         VALUES (gen_random_uuid(), $1, NULL, 'Secret filter', $2, '[]')",
        vec![
            org.into(),
            json!({ "type_key": "test_pump", "filters": [{ "key": "phone", "op": "exists" }] })
                .into(),
        ],
    )
    .await;
}

const PLAN: &str = "/api/v1/ontology/types/test_pump/plan";
const LOCK: &str = "/api/v1/ontology/types/test_pump/lock";
const PROPOSE: &str = "/api/v1/ontology/types/test_pump/propose";

fn two() -> Value {
    json!([{ "key": "phone", "kind": "text" }, { "key": "hours", "kind": "number" }])
}

#[tokio::test]
#[serial]
async fn a_change_with_an_effect_needs_the_plan_that_was_read() {
    with_app(|server, alice, db| async move {
        let org = personal_org(&server, &alice).await;
        seed(&server, &alice, org, two(), &[json!({ "hours": 3 })]).await;
        dependents(&db, org).await;
        let put = |token: String, body: Value| {
            let server = &server;
            async move { once(server, "PUT", TYPE, &token, org, Some(body)).await }
        };
        // Nothing depends on one more optional property: no plan.
        let mut more = two();
        more.as_array_mut()
            .unwrap()
            .push(json!({ "key": "note", "kind": "text" }));
        let (st, t) = put(
            alice.clone(),
            json!({ "def": pump(more), "expected_version": 1 }),
        )
        .await;
        assert_eq!((st, &t["version"]), (200, &json!(2)), "{t}");

        let def =
            pump(json!([{ "key": "hours", "kind": "number" }, { "key": "note", "kind": "text" }]));
        let mut body = json!({ "def": def, "expected_version": 2 });
        let (st, p) = once(&server, "POST", PLAN, &alice, org, Some(body.clone())).await;
        assert_eq!(st, 200, "{p}");
        assert_eq!(
            (&p["effect"], &p["needs_person"], &p["base_version"]),
            (&json!("broken"), &json!(true), &json!(2))
        );
        assert_eq!(
            (&p["removed"], &p["objects"]),
            (&json!(["phone"]), &json!(1))
        );
        assert_eq!(p["dependents"].as_array().unwrap().len(), 1, "{p}");
        let d = &p["dependents"][0];
        assert_eq!(
            (&d["kind"], &d["name"], &d["effect"]),
            (&json!("flow"), &json!("Call the site"), &json!("broken"))
        );
        assert_eq!(p["hidden"], json!({ "broken": 1, "changed": 0, "none": 0 }));
        assert!(!p.to_string().contains("Secret"), "{p}");
        let (_, t) = call(&server, "GET", TYPE, &alice, org, None).await;
        assert_eq!(t["version"], 2, "a plan writes nothing");

        let refused = |r: (u16, Value), code: &str| {
            assert_eq!((r.0, r.1["error"].as_str()), (409, Some(code)), "{}", r.1)
        };
        refused(
            put(alice.clone(), body.clone()).await,
            "ontology-type-plan-required",
        );
        body["plan"] = json!("other");
        refused(
            put(alice.clone(), body.clone()).await,
            "ontology-type-plan-stale",
        );
        // One more object does not void the plan, one dependent less does.
        body["plan"] = p["fingerprint"].clone();
        refused(
            put(machine_token(), body.clone()).await,
            "ontology-type-person",
        );
        sql(
            &db,
            "DELETE FROM object_sets WHERE org_id = $1",
            vec![org.into()],
        )
        .await;
        refused(
            put(alice.clone(), body.clone()).await,
            "ontology-type-plan-stale",
        );
        let (_, p) = once(&server, "POST", PLAN, &alice, org, Some(body.clone())).await;
        let o = json!({ "type_key": "test_pump", "title": "P9", "properties": { "hours": 4 } });
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/objects",
            &alice,
            org,
            Some(o),
        )
        .await;
        assert_eq!(st, 201);
        body["plan"] = p["fingerprint"].clone();
        let (st, t) = put(alice.clone(), body.clone()).await;
        assert_eq!((st, &t["version"]), (200, &json!(3)), "{t}");
        // The version moved.
        refused(put(alice.clone(), body).await, "ontology-version-conflict");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_machine_proposes_and_a_person_applies_the_plan_of_today() {
    with_app(|server, alice, db| async move {
        let org = personal_org(&server, &alice).await;
        let ids = seed(
            &server,
            &alice,
            org,
            two(),
            &[json!({ "phone": "0102", "hours": 3 })],
        )
        .await;
        let conv = json!([{ "property": "phone", "op": "drop" }]);
        let def =
            pump(json!([{ "key": "hours", "kind": "number" }, { "key": "call", "kind": "text" }]));
        let body = json!({ "def": def, "conversions": conv, "expected_version": 1 });
        let machine = machine_token();
        let (st, p) = once(&server, "POST", PROPOSE, &machine, org, Some(body.clone())).await;
        assert_eq!(
            (st, &p["kind"], &p["status"]),
            (202, &json!("type_change"), &json!("proposed")),
            "{p}"
        );
        let (st, again) = once(&server, "POST", PROPOSE, &machine, org, Some(body.clone())).await;
        assert_eq!((st, &again["id"]), (202, &p["id"]), "{again}");

        let decide = format!("/api/v1/proposals/{}/decision", p["id"].as_str().unwrap());
        let accept = |token: String, more: Value| {
            let (server, decide) = (&server, decide.clone());
            let mut d = json!({ "decision": "accept" });
            d.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            async move { once(server, "POST", &decide, &token, org, Some(d)).await }
        };
        let (st, e) = accept(alice.clone(), json!({})).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("ontology-type-plan-required")),
            "{e}"
        );
        let read = p["values"]["plan"].clone();
        let (st, e) = accept(machine.clone(), json!({ "seen": read })).await;
        assert!(st == 403 || st == 409, "{st} {e}");
        // The type moves: what was read then is refused, the plan of today is not.
        dependents(&db, org).await;
        let (st, e) = accept(alice.clone(), json!({ "seen": read })).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("ontology-type-plan-stale")),
            "{e}"
        );
        // The person corrects the conversion: the value is kept.
        let fixed = json!([{ "property": "phone", "op": "move", "to": "call" }]);
        let mut now = body.clone();
        now["conversions"] = fixed.clone();
        let (st, plan) = once(&server, "POST", PLAN, &alice, org, Some(now)).await;
        assert_eq!((st, &plan["unresolved"]), (200, &Value::Null), "{plan}");
        let seen = json!({ "seen": plan["fingerprint"], "values": { "conversions": fixed } });
        let mut other = seen.clone();
        other["values"]["def"] = json!({});
        assert_eq!(accept(alice.clone(), other).await.0, 400);
        let (st, v) = accept(alice.clone(), seen).await;
        assert_eq!((st, &v["status"]), (200, &json!("accepted")), "{v}");
        let path = format!("/api/v1/ontology/objects/{}", ids[0]);
        let (_, o) = call(&server, "GET", &path, &alice, org, None).await;
        assert_eq!(o["properties"], json!({ "hours": 3, "call": "0102" }));
        let versions = format!("{TYPE}/versions");
        let (_, vs) = call(&server, "GET", &versions, &alice, org, None).await;
        assert!(
            vs["results"][0]["source_ref"]
                .as_str()
                .unwrap()
                .starts_with("proposal:"),
            "{vs}"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_locked_type_refuses_what_breaks_it_even_from_a_pack() {
    with_app(|server, alice, db| async move {
        let org = personal_org(&server, &alice).await;
        let pack = |version: &str, properties: Value| {
            let yaml = json!({ "key": "test_pack", "name": "Test", "version": version,
                "types": [{ "key": "test_pump", "name": "Pump", "properties": properties }] });
            serde_json::from_value::<pnex_core::ontology::api::Pack>(yaml).unwrap()
        };
        packs::install(&db, org, None, &pack("1.0.0", two()))
            .await
            .unwrap();
        dependents(&db, org).await;
        let lock = |token: String, locked: bool, reason: &str| {
            let (server, body) = (&server, json!({ "locked": locked, "reason": reason }));
            async move { once(server, "PUT", LOCK, &token, org, Some(body)).await }
        };
        assert_eq!(lock(alice.clone(), true, " ").await.0, 400);
        assert_eq!(lock(machine_token(), true, "mine").await.0, 409);
        let (st, t) = lock(alice.clone(), true, "Read by the audit").await;
        assert_eq!(
            (st, &t["lock"]["reason"]),
            (200, &json!("Read by the audit")),
            "{t}"
        );

        let v = t["version"].clone();
        let locked = |r: (u16, Value)| {
            assert_eq!(
                (r.0, r.1["error"].as_str()),
                (409, Some("ontology-type-locked")),
                "{}",
                r.1
            );
            assert_eq!(r.1["errors"]["args"]["reason"], "Read by the audit");
        };
        let less = json!([{ "key": "hours", "kind": "number" }]);
        let mut body = json!({ "def": pump(less.clone()), "expected_version": v });
        let (_, p) = once(&server, "POST", PLAN, &alice, org, Some(body.clone())).await;
        body["plan"] = p["fingerprint"].clone();
        locked(once(&server, "PUT", TYPE, &alice, org, Some(body.clone())).await);
        locked(
            once(
                &server,
                "POST",
                PROPOSE,
                &machine_token(),
                org,
                Some(body.clone()),
            )
            .await,
        );
        locked(once(&server, "DELETE", TYPE, &alice, org, None).await);
        // The definition stays, its values would not.
        let drop = json!([{ "property": "phone", "op": "drop" }]);
        let same = json!({ "def": pump(two()), "expected_version": v, "conversions": drop });
        locked(once(&server, "PUT", TYPE, &alice, org, Some(same)).await);
        // No stored value is wrong: the flow that names `phone` is what breaks.
        match packs::install(&db, org, None, &pack("2.0.0", less.clone())).await {
            Err(OntologyError::TypeLocked { types }) => assert_eq!(types[0].type_key, "test_pump"),
            other => panic!("{other:?}"),
        }
        // What breaks nothing still passes.
        let mut more = two();
        more.as_array_mut()
            .unwrap()
            .push(json!({ "key": "note", "kind": "text" }));
        packs::install(&db, org, None, &pack("1.1.0", more))
            .await
            .unwrap();

        let (st, t) = lock(alice.clone(), false, "Audit over").await;
        assert_eq!((st, &t["lock"]), (200, &Value::Null), "{t}");
        packs::install(&db, org, None, &pack("2.0.0", less))
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_value_a_member_holds_breaks_the_policy_that_shows_them_objects() {
    with_app(|server, alice, db| async move {
        let org = personal_org(&server, &alice).await;
        let area = |values: Value| json!([{ "key": "area", "kind": "enum", "values": values }]);
        let all = json!(["north", "south", "west"]);
        seed(
            &server,
            &alice,
            org,
            area(all),
            &[json!({ "area": "north" })],
        )
        .await;
        for statement in [
            "INSERT INTO row_policies (object_type_id, org_id, property, attribute) \
             SELECT id, org_id, 'area', 'region' FROM object_types \
             WHERE org_id = $1 AND key = 'test_pump'",
            "UPDATE organization_members SET attributes = '{\"region\": [\"south\"]}' \
             WHERE org_id = $1",
        ] {
            sql(&db, statement, vec![org.into()]).await;
        }
        for (left, effect) in [
            (json!(["north", "south"]), "changed"),
            (json!(["north", "west"]), "broken"),
        ] {
            let body = json!({ "def": pump(area(left)), "expected_version": 1 });
            let (st, p) = once(&server, "POST", PLAN, &alice, org, Some(body)).await;
            assert_eq!((st, &p["effect"]), (200, &json!(effect)), "{p}");
            let d = &p["dependents"][0];
            assert_eq!(
                (&d["kind"], &d["name"]),
                (&json!("row_policy"), &json!("region"))
            );
            assert_eq!(p["needs_person"], json!(effect == "broken"));
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_pack_imported_again_at_the_same_version_still_needs_a_person() {
    with_app(|server, alice, db| async move {
        let org = personal_org(&server, &alice).await;
        let pack = |properties: Value| {
            let yaml = json!({ "key": "test_pack", "name": "Test", "version": "1.0.0",
                "types": [{ "key": "test_pump", "name": "Pump", "properties": properties }] });
            serde_json::from_value::<pnex_core::ontology::api::Pack>(yaml).unwrap()
        };
        packs::install(&db, org, None, &pack(two())).await.unwrap();
        dependents(&db, org).await;
        let less = pack(json!([{ "key": "hours", "kind": "number" }]));
        // Its definition is kept: the same version is not installed again.
        packs::check_person(&db, org, None, &less).await.unwrap();
        let forget = "UPDATE packs SET definition = NULL WHERE org_id = $1";
        sql(&db, forget, vec![org.into()]).await;
        let refused = packs::check_person(&db, org, None, &less).await;
        assert!(
            matches!(refused, Err(OntologyError::TypePerson)),
            "{refused:?}"
        );
    })
    .await;
}

fn deprecated(ends_on: &str) -> Value {
    json!({ "state": "deprecated", "reason": "replaced", "ends_on": ends_on })
}

/// D1447: a type made by hand starts as a draft. Published, it never goes back and keeps its
/// properties; deprecated, it warns; blocked, it takes nothing new, and its objects stay
/// correctable. Only then is it deleted.
#[tokio::test]
#[serial]
async fn a_type_lives_from_a_draft_to_blocked() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        let ids = seed(
            &server,
            &alice,
            org,
            json!([{ "key": "serial", "kind": "text" }, { "key": "site", "kind": "text" }]),
            &[json!({ "serial": "A1" }), json!({})],
        )
        .await;
        let (_, t) = once(&server, "GET", TYPE, &alice, org, None).await;
        assert_eq!(t["def"]["lifecycle"]["state"], "experimental", "{t}");
        let mut def = t["def"].clone();
        def["lifecycle"] = json!({ "state": "active" });
        let put = |def: &Value, v: i64| json!({ "def": def, "expected_version": v });
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(put(&def, 1))).await;
        assert_eq!(st, 200, "{e}");
        let mut back = def.clone();
        back["lifecycle"] = json!({ "state": "experimental" });
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(put(&back, 2))).await;
        assert_eq!((st, &e["errors"]["fields"]["def.lifecycle"]), (400, &json!("invalid")), "{e}");
        let mut fewer = def.clone();
        fewer["properties"].as_array_mut().unwrap().pop();
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(put(&fewer, 2))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-still-active")), "{e}");
        assert_eq!(e["errors"]["args"]["key"], "site", "{e}");
        // The plan says it first: a clean plan is never refused at apply.
        let plan = format!("{TYPE}/plan");
        let (st, e) = call(&server, "POST", &plan, &alice, org, Some(put(&fewer, 2))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-still-active")), "{e}");

        // Deprecated: every write works, the create says when it ends.
        def["lifecycle"] = deprecated("2999-01-31");
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(put(&def, 2))).await;
        assert_eq!(st, 200, "{e}");
        let res = server
            .post("/api/v1/ontology/objects")
            .add_header("Authorization", format!("Bearer {alice}"))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({ "type_key": "test_pump", "title": "P2", "properties": {} }))
            .await;
        assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
        assert_eq!(res.header("sunset").to_str().unwrap(), "Thu, 31 Jan 2999 00:00:00 GMT");
        let (st, e) = once(&server, "DELETE", TYPE, &alice, org, None).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-type-in-use")), "{e}");

        // Blocked: no new object, no first value; a value already there is corrected.
        def["lifecycle"] = deprecated("2000-01-31");
        def["properties"][0]["lifecycle"] = deprecated("2000-01-31");
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(put(&def, 3))).await;
        assert_eq!(st, 200, "{e}");
        let new = json!({ "type_key": "test_pump", "title": "P3", "properties": {} });
        let (st, e) = once(&server, "POST", "/api/v1/ontology/objects", &alice, org, Some(new)).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-retired")), "{e}");
        assert_eq!(e["errors"]["args"]["kind"], "type", "{e}");
        let fix = |title: &str, serial: &str| {
            json!({ "title": title, "properties": { "serial": serial }, "expected_version": 1 })
        };
        let path = |id: &str| format!("/api/v1/ontology/objects/{id}");
        let (st, e) = once(&server, "PUT", &path(&ids[0]), &alice, org, Some(fix("P0", "A2"))).await;
        assert_eq!(st, 200, "{e}");
        let (st, e) = once(&server, "PUT", &path(&ids[1]), &alice, org, Some(fix("P1", "B1"))).await;
        assert_eq!((st, e["errors"]["args"]["kind"].as_str()), (409, Some("property")), "{e}");

        // A link type made by hand is a draft too; blocked, it makes no new link.
        let link = json!({ "key": "test_feeds", "name": "Feeds", "from_types": ["test_pump"],
            "to_types": ["test_pump"] });
        let (st, l) = call(&server, "POST", "/api/v1/ontology/link-types", &alice, org, Some(link)).await;
        assert_eq!((st, &l["def"]["lifecycle"]["state"]), (201, &json!("experimental")), "{l}");
        let mut ldef = l["def"].clone();
        ldef["lifecycle"] = json!({ "state": "active" });
        let lpath = "/api/v1/ontology/link-types/test_feeds";
        let (st, e) = call(&server, "PUT", lpath, &alice, org, Some(put(&ldef, 1))).await;
        assert_eq!(st, 200, "{e}");
        let (st, e) = once(&server, "DELETE", lpath, &alice, org, None).await;
        assert_eq!((st, e["errors"]["args"]["kind"].as_str()), (409, Some("link_type")), "{e}");
        assert_eq!(e["error"], "ontology-still-active", "{e}");
        ldef["lifecycle"] = deprecated("2000-01-31");
        let (st, e) = call(&server, "PUT", lpath, &alice, org, Some(put(&ldef, 2))).await;
        assert_eq!(st, 200, "{e}");
        let body = json!({ "link_type": "test_feeds", "source_id": ids[0], "target_id": ids[1] });
        let (st, e) = once(&server, "POST", "/api/v1/ontology/links", &alice, org, Some(body)).await;
        assert_eq!((st, e["errors"]["args"]["kind"].as_str()), (409, Some("link_type")), "{e}");
        let (st, e) = once(&server, "DELETE", lpath, &alice, org, None).await;
        assert!(st < 300, "{st} {e}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_list_property_is_filtered_on_one_or_all_of_its_values() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        let codes = json!([{ "key": "codes", "kind": "text", "many": true }]);
        let docs = [json!({ "codes": ["A", "B"] }), json!({ "codes": ["B"] }), json!({ "codes": ["C"] })];
        seed(&server, &alice, org, codes, &docs).await;
        let titles = |filter: Value| {
            let server = &server;
            let alice = &alice;
            async move {
                let body = json!({ "type_key": "test_pump", "filters": [filter] });
                let (st, r) = call(server, "POST", "/api/v1/ontology/query", alice, org, Some(body)).await;
                let mut t: Vec<String> = r["rows"]
                    .as_array()
                    .map(|a| a.iter().map(|o| o["object"]["title"].as_str().unwrap().to_string()).collect())
                    .unwrap_or_default();
                t.sort();
                (st, t, r)
            }
        };
        let any = json!({ "key": "codes", "op": "contains_any", "value": ["A", "C"] });
        assert_eq!(titles(any).await.1, ["P0", "P2"]);
        let all = json!({ "key": "codes", "op": "contains_all", "value": ["B", "A"] });
        assert_eq!(titles(all).await.1, ["P0"]);
        let (st, _, r) = titles(json!({ "key": "codes", "op": "eq", "value": "B" })).await;
        assert_eq!(st, 400, "{r}");
        let body = json!({ "type_key": "test_pump", "title": "P3", "properties": { "codes": ["A", "A"] } });
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &alice, org, Some(body)).await;
        assert_eq!((st, &e["errors"]["fields"]["codes"]), (400, &json!("duplicate")), "{e}");
    })
    .await;
}

/// D1447: a client that does not know `lifecycle` sends none; the draft stays a draft, type
/// and property alike, and the plan reads the same body.
#[tokio::test]
#[serial]
async fn a_lifecycle_left_out_keeps_the_draft() {
    with_app(|server, alice, _| async move {
        let org = personal_org(&server, &alice).await;
        seed(
            &server,
            &alice,
            org,
            json!([{ "key": "serial", "kind": "text", "lifecycle": { "state": "experimental" } }]),
            &[],
        )
        .await;
        let (_, t) = once(&server, "GET", TYPE, &alice, org, None).await;
        let mut def = t["def"].clone();
        def.as_object_mut().unwrap().remove("lifecycle");
        def["properties"][0]
            .as_object_mut()
            .unwrap()
            .remove("lifecycle");
        def["name"] = json!("Water pump");
        let body = json!({ "def": def, "expected_version": 1 });
        let (st, e) = call(
            &server,
            "POST",
            &format!("{TYPE}/plan"),
            &alice,
            org,
            Some(body.clone()),
        )
        .await;
        assert_eq!(st, 200, "{e}");
        let (st, e) = call(&server, "PUT", TYPE, &alice, org, Some(body)).await;
        assert_eq!(st, 200, "{e}");
        let (_, t) = once(&server, "GET", TYPE, &alice, org, None).await;
        assert_eq!(t["def"]["name"], "Water pump", "{t}");
        assert_eq!(t["def"]["lifecycle"]["state"], "experimental", "{t}");
        assert_eq!(
            t["def"]["properties"][0]["lifecycle"]["state"], "experimental",
            "{t}"
        );
    })
    .await;
}
