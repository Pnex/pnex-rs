//! Ontology core (ontology.md D176–D191): pack install, typed objects and
//! their validation, optimistic concurrency, temporal links and `as_of`
//! queries, sensor replacement on a series (D181), system identities and
//! their extension, graph reads, YAML round trip, org isolation (R1) and
//! roles (R2, D188).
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
    bob: String,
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
            f(
                server,
                Env {
                    alice,
                    bob,
                    db: ctx.db.clone(),
                },
            )
            .await;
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

/// A device of the org, inserted directly (the identity comes from the
/// trigger); returns its object id.
async fn device(server: &axum_test::TestServer, env: &Env, org: i64, name: &str) -> String {
    env.db
        .execute_unprepared(&format!(
            "INSERT INTO device_registries (device_id, org_id, predefined_device_id) \
             SELECT '{name}', {org}, id FROM predefined_devices ORDER BY id LIMIT 1"
        ))
        .await
        .unwrap();
    let row = env
        .db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!("SELECT id::text AS id FROM device_registries WHERE device_id = '{name}' AND org_id = {org}"),
        ))
        .await
        .unwrap()
        .unwrap();
    let native: String = row.try_get("", "id").unwrap();
    let (st, o) = call(
        server,
        "GET",
        &format!("/api/v1/ontology/resolve/device/{native}"),
        &env.alice,
        org,
        None,
    )
    .await;
    assert_eq!(st, 200, "{o}");
    assert_eq!(o["title"], name);
    o["id"].as_str().unwrap().to_string()
}

async fn object(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    type_key: &str,
    title: &str,
    props: Value,
) -> Value {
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
    o
}

async fn link(server: &axum_test::TestServer, token: &str, org: i64, body: Value) -> (u16, Value) {
    call(
        server,
        "POST",
        "/api/v1/ontology/links",
        token,
        org,
        Some(body),
    )
    .await
}

#[tokio::test]
#[serial]
async fn pack_objects_validation_and_versions() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        assert_eq!(st, 200, "{p}");
        // Re-install is an upgrade: idempotent, no conflict.
        let (st, _) = call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        assert_eq!(st, 200);
        let (_, types) = call(&server, "GET", "/api/v1/ontology/types?limit=100", &env.alice, org, None).await;
        let keys: Vec<&str> = types["results"].as_array().unwrap().iter().map(|t| t["def"]["key"].as_str().unwrap()).collect();
        for k in ["device", "folder", "site", "line", "machine", "pump"] {
            assert!(keys.contains(&k), "{k} in {keys:?}");
        }

        // Validation tokens.
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({"type_key": "pump", "title": "P12", "properties": {}}))).await;
        assert_eq!((st, e["errors"]["fields"]["serial"].as_str()), (400, Some("required")));
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({"type_key": "pump", "title": "P12", "properties": {"serial": "S1", "status": "flying"}}))).await;
        assert_eq!((st, e["errors"]["fields"]["status"].as_str()), (400, Some("invalid")));
        let (st, _) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({"type_key": "device", "title": "x"}))).await;
        assert_eq!(st, 409, "system objects are created by their own pages");

        let pump = object(&server, &env.alice, org, "pump", "P12", json!({"serial": "S-12", "rated_flow": 40, "status": "running"})).await;
        let id = pump["id"].as_str().unwrap();
        assert_eq!(pump["version"], 1);
        assert_eq!(pump["source_ref"].as_str().unwrap().split(':').next(), Some("manual"));

        // Optimistic concurrency.
        let upd = json!({"title": "P12 bis", "properties": {"serial": "S-12", "status": "maintenance"}, "expected_version": 1});
        let (st, v) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{id}"), &env.alice, org, Some(upd.clone())).await;
        assert_eq!((st, v["version"].as_i64()), (200, Some(2)), "{v}");
        let (st, e) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{id}"), &env.alice, org, Some(upd)).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-version-conflict")));

        // AI mark (D1066): an AI write marks the object and its version; a
        // person's next write clears the mark.
        {
            use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
            use pnex_backend::services::ontology::{objects, Actor, AiMark};
            use sea_orm::ConnectionTrait;
            env.db.execute_unprepared(&format!("UPDATE packs SET history = true WHERE org_id = {org} AND key = 'maintenance'")).await.unwrap();
            let uuid = uuid::Uuid::parse_str(id).unwrap();
            let ai = Actor {
                ai: AiMark { generated: true, model: Some("m".into()), approved_by: None, instructions: None },
                ..Actor::manual(1, OrgMemberRole::Owner)
            };
            let input = |v: i32, status: &str| serde_json::from_value(json!({"title": "P12 bis", "properties": {"serial": "S-12", "status": status}, "expected_version": v})).unwrap();
            objects::update(&env.db, org, &ai, uuid, &input(2, "running")).await.unwrap();
            let mark = |sql: String| {
                let db = env.db.clone();
                async move {
                    let r = db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, sql)).await.unwrap().unwrap();
                    (r.try_get::<bool>("", "ai_generated").unwrap(), r.try_get::<Option<String>>("", "ai_model").unwrap())
                }
            };
            let last = format!("SELECT ai_generated, ai_model FROM object_versions WHERE object_id = '{id}' ORDER BY at DESC LIMIT 1");
            assert_eq!(mark(format!("SELECT ai_generated, ai_model FROM objects WHERE id = '{id}'")).await, (true, Some("m".into())));
            assert_eq!(mark(last.clone()).await, (true, Some("m".into())));
            objects::update(&env.db, org, &Actor::manual(1, OrgMemberRole::Owner), uuid, &input(3, "maintenance")).await.unwrap();
            assert_eq!(mark(last).await, (false, None));
        }

        // Property query (GIN path) and title search.
        let (st, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "pump", "filters": [{"key": "status", "op": "eq", "value": "maintenance"}]}))).await;
        assert_eq!((st, r["count"].as_i64()), (200, Some(1)), "{r}");
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"filters": [{"key": "rated_flow", "op": "gt", "value": 50}]}))).await;
        assert_eq!(r["count"], 0);
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"text": "bis"}))).await;
        assert_eq!(r["count"], 1);

        // Type versions: a new version of an org type.
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/pump", &env.alice, org, None).await;
        let mut def = t["def"].clone();
        def["name"] = json!("Centrifugal pump");
        let (st, t2) = call(&server, "PUT", "/api/v1/ontology/types/pump", &env.alice, org, Some(json!({"def": def, "expected_version": t["version"]}))).await;
        assert_eq!(st, 200, "{t2}");
        assert_eq!(t2["version"].as_i64(), t["version"].as_i64().map(|v| v + 1));
        let (_, vs) = call(&server, "GET", "/api/v1/ontology/types/pump/versions", &env.alice, org, None).await;
        assert!(vs["results"].as_array().unwrap().len() >= 2);

        // Type in use, archive, then delete.
        let (st, e) = call(&server, "DELETE", "/api/v1/ontology/types/pump", &env.alice, org, None).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-type-in-use")));
        let (st, _) = call(&server, "DELETE", &format!("/api/v1/ontology/objects/{id}"), &env.alice, org, None).await;
        assert_eq!(st, 204);
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "pump"}))).await;
        assert_eq!(r["count"], 0, "archived objects leave the default view");
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "pump", "include_archived": true}))).await;
        assert_eq!(r["count"], 1);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn temporal_links_containment_and_graph() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        let site = object(&server, &env.alice, org, "site", "Plant A", json!({})).await;
        let line = object(&server, &env.alice, org, "line", "L2", json!({"code": "L2"})).await;
        let p1 = object(&server, &env.alice, org, "pump", "P1", json!({"serial": "1"})).await;
        let p2 = object(&server, &env.alice, org, "pump", "P2", json!({"serial": "2"})).await;
        let id = |o: &Value| o["id"].as_str().unwrap().to_string();

        // Containment through the D42 layer, now type-aware.
        let (st, e) = call(&server, "PUT", &format!("/api/v1/resources/line/{}/containment", id(&line)), &env.alice, org, Some(json!({"parent": {"kind": "site", "id": id(&site)}}))).await;
        assert!(st == 200 || st == 204, "{st} {e}");
        let (st, _) = call(&server, "PUT", &format!("/api/v1/resources/pump/{}/containment", id(&p1)), &env.alice, org, Some(json!({"parent": {"kind": "line", "id": id(&line)}}))).await;
        assert!(st == 200 || st == 204);
        let (st, _) = call(&server, "PUT", &format!("/api/v1/resources/site/{}/containment", id(&site)), &env.alice, org, Some(json!({"parent": {"kind": "pump", "id": id(&p1)}}))).await;
        assert_eq!(st, 400, "a pump contains nothing");
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"within": id(&site), "type_key": "pump"}))).await;
        assert_eq!(r["count"], 1, "{r}");

        // Typed links.
        let (st, e) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": id(&site), "target_id": id(&p1)})).await;
        assert_eq!((st, e["error"].as_str()), (400, Some("ontology-link-not-allowed")));
        let (st, l1) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": id(&p1), "target_id": id(&p2), "valid_from": "2026-01-01T00:00:00Z"})).await;
        assert_eq!(st, 201, "{l1}");
        let (st, _) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": id(&p2), "target_id": id(&line)})).await;
        assert_eq!(st, 201);
        let (st, e) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": id(&p1), "target_id": id(&p2)})).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-already-exists")));
        // backup_of: one target per source.
        link(&server, &env.alice, org, json!({"link_type": "backup_of", "source_id": id(&p2), "target_id": id(&p1)})).await;
        let p3 = object(&server, &env.alice, org, "pump", "P3", json!({"serial": "3"})).await;
        let (st, e) = link(&server, &env.alice, org, json!({"link_type": "backup_of", "source_id": id(&p2), "target_id": id(&p3)})).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-link-cardinality")));

        // Traversal: P1 →feeds→ P2 →feeds→ L2.
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"ids": [id(&p1)], "traverse": [{"link_type": "feeds"}, {"link_type": "feeds"}]}))).await;
        assert_eq!(r["rows"][0]["object"]["title"], "L2", "{r}");
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"ids": [id(&line)], "traverse": [{"link_type": "feeds", "direction": "in"}]}))).await;
        assert_eq!(r["rows"][0]["object"]["title"], "P2");
        let (st, _) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"traverse": [{"link_type": "feeds"}, {"link_type": "feeds"}, {"link_type": "feeds"}, {"link_type": "feeds"}, {"link_type": "feeds"}]}))).await;
        assert_eq!(st, 400, "bounded to 4 hops");
        // A filter on a link type finds the objects linked to the value, either way.
        let (st, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "pump", "filters": [{"key": "feeds", "op": "eq", "value": id(&p2)}]}))).await;
        assert_eq!((st, r["count"].clone(), r["rows"][0]["object"]["title"].clone()), (200, json!(1), json!("P1")), "{r}");
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "line", "filters": [{"key": "feeds", "op": "in", "value": [id(&p2)]}]}))).await;
        assert_eq!(r["count"], 1, "the incoming end matches too: {r}");
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "pump", "filters": [{"key": "feeds", "op": "missing"}]}))).await;
        assert_eq!(r["count"], 1, "P3 has no feeds link: {r}");
        let (st, _) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "pump", "filters": [{"key": "feeds", "op": "gt", "value": 1}]}))).await;
        assert_eq!(st, 400, "gt means nothing on a link");

        // Close P1→P2: the link stays as history, `as_of` still sees it.
        let lid = l1["id"].as_i64().unwrap();
        let (st, c) = call(&server, "POST", &format!("/api/v1/ontology/links/{lid}/close"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{c}");
        assert!(c["valid_to"].is_string());
        let (_, now) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/links", id(&p1)), &env.alice, org, None).await;
        assert!(now["results"].as_array().unwrap().iter().all(|l| l["link_type"] != "feeds"), "{now}");
        // What is known today about June: the closed link was valid then.
        let (_, then) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/links?valid_at=2026-06-01T00:00:00Z", id(&p1)), &env.alice, org, None).await;
        assert!(then["results"].as_array().unwrap().iter().any(|l| l["link_type"] == "feeds"), "{then}");
        // As known in June: recorded later, so absent (D913).
        let (_, known) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/links?as_of=2026-06-01T00:00:00Z", id(&p1)), &env.alice, org, None).await;
        assert_eq!(known["count"], 0, "{known}");
        let (_, hist) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/links?history=true", id(&p1)), &env.alice, org, None).await;
        assert!(hist["results"].as_array().unwrap().iter().any(|l| l["id"] == lid));
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"ids": [id(&p1)], "traverse": [{"link_type": "feeds"}], "as_of": "2026-06-01T00:00:00Z"}))).await;
        assert_eq!(r["count"], 0, "as_of traversal: a link recorded later is unknown then: {r}");
        let lt = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"ids": [id(&p1)], "traverse": [{"link_type": "feeds"}], "as_of": lt}))).await;
        assert_eq!(r["count"], 0, "closed now: {r}");

        // Graph: neighbourhood, impact, path.
        let (st, g) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/graph?depth=2", id(&p2)), &env.alice, org, None).await;
        assert_eq!(st, 200, "{g}");
        assert!(g["nodes"].as_array().unwrap().len() >= 3);
        let (_, imp) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/impact", id(&p2)), &env.alice, org, None).await;
        let titles: Vec<&str> = imp["objects"].as_array().unwrap().iter().map(|o| o["title"].as_str().unwrap()).collect();
        assert!(titles.contains(&"L2"), "{titles:?}");
        let (st, path) = call(&server, "GET", &format!("/api/v1/ontology/path?from={}&to={}", id(&p3), id(&line)), &env.alice, org, None).await;
        assert_eq!(st, 404, "P3 is isolated: {path}");
        let (st, path) = call(&server, "GET", &format!("/api/v1/ontology/path?from={}&to={}", id(&p1), id(&line)), &env.alice, org, None).await;
        assert_eq!(st, 200, "{path}");
        assert_eq!(path["path"].as_array().unwrap().last().unwrap()["title"], "L2");
        assert_eq!(path["truncated"], false, "{path}");
        assert_eq!(g["truncated"], false, "{g}");
        assert_eq!(imp["truncated"], false, "{imp}");
    })
    .await;
}

/// D589: too many starts flag the path as partial, and the search still walks.
#[tokio::test]
#[serial]
async fn a_path_from_too_many_starts_still_walks() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        let id = |o: &Value| o["id"].as_str().unwrap().to_string();
        let hub = id(&object(&server, &env.alice, org, "pump", "Hub", json!({"serial": "1"})).await);
        let end = id(&object(&server, &env.alice, org, "pump", "End", json!({"serial": "2"})).await);
        let (st, r) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": hub, "target_id": end})).await;
        assert_eq!(st, 201, "{r}");
        // One start over the cap of 500, each two hops from the target.
        env.db
            .execute_unprepared(&format!(
                "WITH o AS (INSERT INTO objects (org_id, type_key, title, native_id) \
                   SELECT {org}, 'pump', 'S' || g, gen_random_uuid()::text FROM generate_series(1, 501) g \
                   RETURNING id) \
                 INSERT INTO resource_edges (org_id, relation, source_kind, source_id, target_kind, target_id, source_object_id, target_object_id) \
                 SELECT {org}, 'backup_of', 'pump', o.id::text, 'pump', '{hub}', o.id, '{hub}'::uuid FROM o"
            ))
            .await
            .unwrap();
        let (st, p) = call(&server, "GET", &format!("/api/v1/ontology/path?from_links=backup_of&to={end}"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{p}");
        assert_eq!(p["truncated"], true, "{p}");
        let path = p["path"].as_array().unwrap();
        assert_eq!(path.len(), 3, "{p}");
        assert_eq!(path[1]["title"], "Hub");
        assert_eq!(path[2]["title"], "End");
        // A traversal reaches the hub 501 times: one row, one in the count.
        let (st, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "pump", "traverse": [{"link_type": "backup_of"}]}))).await;
        assert_eq!((st, r["count"].as_i64(), r["rows"].as_array().map(Vec::len)), (200, Some(1), Some(1)), "{r}");
        assert_eq!(r["rows"][0]["object"]["title"], "Hub", "{r}");
        // Back from the hub: each page in title order, the same count on all, even past the end.
        let mut seen = vec![];
        for offset in [0, 200, 400, 600] {
            let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"ids": [hub], "traverse": [{"link_type": "backup_of", "direction": "in"}], "limit": 200, "offset": offset}))).await;
            assert_eq!(r["count"], 501, "offset {offset}: {r}");
            seen.extend(r["rows"].as_array().unwrap().iter().map(|r| r["object"]["title"].as_str().unwrap().to_string()));
        }
        assert_eq!(seen.len(), 501);
        assert!(seen.is_sorted_by(|a, b| a < b), "ordered across pages, nothing twice");
    })
    .await;
}

/// D1243–D1245: a query compares money in its currency, gives the links of its rows and
/// where a point of interest is.
#[tokio::test]
#[serial]
async fn a_query_reads_money_row_links_and_positions() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        let query = |body: Value| call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(body));
        let titles = |r: &Value| -> Vec<String> {
            r["rows"].as_array().unwrap_or_else(|| panic!("{r}")).iter().map(|r| r["object"]["title"].as_str().unwrap().to_string()).collect()
        };
        env.db
            .execute_unprepared(&format!(
                "INSERT INTO objects (org_id, type_key, title, native_id, properties) VALUES \
                 ({org}, 'spare_part', 'cheap', 'c', '{{\"unit_cost\": {{\"amount\": 9, \"currency\": \"EUR\"}}}}'), \
                 ({org}, 'spare_part', 'dear', 'd', '{{\"unit_cost\": {{\"amount\": 1000, \"currency\": \"EUR\"}}}}'), \
                 ({org}, 'spare_part', 'dollars', 'u', '{{\"unit_cost\": {{\"amount\": 5000, \"currency\": \"USD\"}}}}'), \
                 ({org}, 'spare_part', 'unknown', 'x', '{{}}'); \
                 INSERT INTO map_pins (id, org_id, mode, label, latitude, longitude) VALUES \
                 ('00000000-0000-0000-0000-0000000000b1', {org}, 'geo', 'Plant', 47.41, 0.98)"
            ))
            .await
            .unwrap();
        let cost = |op: &str, value: Value| json!({"type_key": "spare_part", "filters": [{"key": "unit_cost", "op": op, "value": value}]});
        for (op, value, want) in [
            ("gt", json!({"amount": 100, "currency": "EUR"}), vec!["dear"]),
            ("lte", json!("1000 EUR"), vec!["cheap", "dear"]),
            ("eq", json!("9 EUR"), vec!["cheap"]),
            ("gt", json!("1 CHF"), vec![]),
            ("missing", Value::Null, vec!["unknown"]),
        ] {
            let (st, r) = query(cost(op, value.clone())).await;
            assert_eq!(st, 200, "{r}");
            assert_eq!(titles(&r), want, "{op} {value}");
        }
        for (op, value, field, token) in [
            ("gt", json!(100), "filters.0.value", "currency-required"),
            ("eq", json!("100"), "filters.0.value", "currency-required"),
            ("contains", json!("EUR"), "filters.0.op", "invalid"),
        ] {
            let (st, e) = query(cost(op, value)).await;
            assert_eq!(st, 400, "{e}");
            assert!(e.to_string().contains(field) && e.to_string().contains(token), "{e}");
        }

        // One query gives each row with the pumps it feeds or is fed by.
        let mut ids = vec![];
        for (n, t) in ["A", "B", "C"].iter().enumerate() {
            let o = object(&server, &env.alice, org, "pump", t, json!({"serial": n.to_string()})).await;
            ids.push(o["id"].as_str().unwrap().to_string());
        }
        for (a, b) in [(0, 1), (2, 1)] {
            let (st, r) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": ids[a], "target_id": ids[b]})).await;
            assert_eq!(st, 201, "{r}");
        }
        let (st, r) = query(json!({"type_key": "pump", "with_links": ["feeds"]})).await;
        assert_eq!(st, 200, "{r}");
        let ends = |i: usize| -> Vec<(String, String)> {
            let mut e: Vec<_> = r["rows"][i]["links"].as_array().unwrap().iter()
                .map(|l| (l["source"]["title"].as_str().unwrap().into(), l["target"]["title"].as_str().unwrap().into()))
                .collect();
            e.sort();
            e
        };
        let (ab, cb) = (("A".to_string(), "B".to_string()), ("C".to_string(), "B".to_string()));
        assert_eq!((ends(0), ends(1), ends(2)), (vec![ab.clone()], vec![ab, cb.clone()], vec![cb]), "{r}");
        // Before they were recorded, no link; an unknown type is refused.
        let (st, past) = query(json!({"type_key": "pump", "with_links": ["feeds"], "valid_at": "2020-01-01T00:00:00Z"})).await;
        assert_eq!((st, past["rows"][1].get("links")), (200, None), "{past}");
        let now = chrono::Utc::now().to_rfc3339();
        let (st, known) = query(json!({"type_key": "pump", "with_links": ["feeds"], "as_of": now})).await;
        assert_eq!((st, known["rows"][1]["links"].as_array().map(Vec::len)), (200, Some(2)), "{known}");
        let (st, e) = query(json!({"type_key": "pump", "with_links": ["nope"]})).await;
        assert_eq!(st, 400, "{e}");
        // Over the cap of 200, the row says so.
        env.db
            .execute_unprepared(&format!(
                "WITH o AS (INSERT INTO objects (org_id, type_key, title, native_id) \
                   SELECT {org}, 'pump', 'S' || g, gen_random_uuid()::text FROM generate_series(1, 200) g RETURNING id) \
                 INSERT INTO resource_edges (org_id, relation, source_kind, source_id, target_kind, target_id, source_object_id, target_object_id) \
                 SELECT {org}, 'feeds', 'pump', o.id::text, 'pump', '{b}', o.id, '{b}'::uuid FROM o",
                b = ids[1]
            ))
            .await
            .unwrap();
        let (_, r) = query(json!({"ids": [ids[1]], "with_links": ["feeds"]})).await;
        assert_eq!(r["rows"][0]["links"].as_array().map(Vec::len), Some(200));
        assert_eq!(r["rows"][0]["links_truncated"], true);

        let (st, r) = query(json!({"type_key": "map_pin"})).await;
        assert_eq!(st, 200, "{r}");
        let pin = &r["rows"][0]["object"];
        assert_eq!(pin["position"], json!({"latitude": 47.41, "longitude": 0.98}), "{r}");
        let (_, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}", pin["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!(o["position"], pin["position"], "{o}");
        // No history of positions: a dated read does not claim one.
        let (_, r) = query(json!({"type_key": "map_pin", "as_of": chrono::Utc::now().to_rfc3339()})).await;
        assert!(r["rows"][0]["object"].get("position").is_none(), "{r}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn order_by_sorts_numbers_as_numbers() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        call(
            &server,
            "POST",
            "/api/v1/ontology/packs/maintenance/install",
            &env.alice,
            org,
            None,
        )
        .await;
        env.db
            .execute_unprepared(&format!(
                "INSERT INTO objects (org_id, type_key, title, native_id, properties) VALUES \
                 ({org}, 'pump', 'nine', 'n9', '{{\"score\": 9}}'), \
                 ({org}, 'pump', 'eighty-five', 'n85', '{{\"score\": 85}}'), \
                 ({org}, 'pump', 'none', 'n0', '{{}}')"
            ))
            .await
            .unwrap();
        let body = json!({"type_key": "pump", "order_by": "score", "descending": true});
        let (st, q) = call(
            &server,
            "POST",
            "/api/v1/ontology/query",
            &env.alice,
            org,
            Some(body),
        )
        .await;
        assert_eq!(st, 200, "{q}");
        let titles: Vec<&str> = q["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["object"]["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles, ["eighty-five", "nine", "none"]);
    })
    .await;
}

/// A system link key also left in the org's rows (a pack shipped it before the
/// core took it) is listed once: the system one.
#[tokio::test]
#[serial]
async fn a_system_link_key_left_in_the_org_is_listed_once() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        env.db
            .execute_unprepared(&format!(
                "INSERT INTO link_types (org_id, key, definition, version, pack_key) \
                 VALUES ({org}, 'involves', '{{\"key\": \"involves\", \"from_types\": [\"event\"], \"to_types\": \"*\"}}', 1, 'investigation')"
            ))
            .await
            .unwrap();
        let (st, l) = call(&server, "GET", "/api/v1/ontology/link-types?limit=100", &env.alice, org, None).await;
        assert_eq!(st, 200, "{l}");
        let involves: Vec<&Value> = l["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["def"]["key"] == "involves")
            .collect();
        assert_eq!(involves.len(), 1, "{l}");
        assert_eq!(involves[0]["version"], 0, "the system one wins: {l}");
    })
    .await;
}

/// D1402, D1403: an identity is a link with its reason, between two objects of one type; a
/// group never holds two objects said to be different, and closing the link undoes it.
#[tokio::test]
#[serial]
async fn an_identity_is_a_link_that_never_contradicts_another() {
    with_app(|server, env| async move {
        let (server, t) = (&server, env.alice.as_str());
        let org = personal_org(server, t).await;
        call(server, "POST", "/api/v1/ontology/packs/investigation/install", t, org, None).await;
        let mut ids = Vec::new();
        for name in ["A", "B", "C", "D"] {
            ids.push(object(server, t, org, "person", name, json!({})).await["id"].as_str().unwrap().to_string());
        }
        let company = object(server, t, org, "organization", "Acme", json!({})).await["id"].as_str().unwrap().to_string();
        let judge = |ty: &str, from: &str, to: &str| {
            json!({"link_type": ty, "source_id": from, "target_id": to, "attributes": {"reason": "same passport"}})
        };

        let (st, e) = link(server, t, org, json!({"link_type": "same_as", "source_id": ids[0], "target_id": ids[1]})).await;
        assert_eq!((st, &e["errors"]["fields"]["attributes.reason"]), (400, &json!("required")), "{e}");
        let (st, e) = link(server, t, org, judge("same_as", &ids[0], &company)).await;
        assert_eq!((st, e["error"].as_str()), (400, Some("ontology-link-not-allowed")));

        let (st, ab) = link(server, t, org, judge("same_as", &ids[0], &ids[1])).await;
        assert_eq!(st, 201, "{ab}");
        let (st, _) = link(server, t, org, judge("same_as", &ids[1], &ids[0])).await;
        assert_eq!(st, 409, "one link per pair, whichever end writes it");
        let (st, e) = link(server, t, org, judge("same_as", &ids[2], &ids[1])).await;
        assert_eq!(st, 201, "{e}");

        // A = B = C: A and C cannot be different, though no link joins them.
        let (st, e) = link(server, t, org, judge("different_from", &ids[2], &ids[0])).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-identity-conflict")), "{e}");
        // D differs from A: it cannot join the group through C.
        let (st, e) = link(server, t, org, judge("different_from", &ids[0], &ids[3])).await;
        assert_eq!(st, 201, "{e}");
        let (st, e) = link(server, t, org, judge("same_as", &ids[3], &ids[2])).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-identity-conflict")), "{e}");

        // Being different does not connect two objects.
        let (st, _) = call(server, "GET", &format!("/api/v1/ontology/path?from={}&to={}", ids[0], ids[3]), t, org, None).await;
        assert_eq!(st, 404);
        let (st, p) = call(server, "GET", &format!("/api/v1/ontology/path?from={}&to={}", ids[0], ids[2]), t, org, None).await;
        assert_eq!((st, p["path"].as_array().map(Vec::len)), (200, Some(3)), "{p}");

        // The old route of edges has no reason and no check: it refuses them.
        let (st, _) = call(server, "POST", "/api/v1/resources/edges", t, org, Some(json!({
            "relation": "same_as", "source_kind": "person", "source_id": ids[3], "target_kind": "person", "target_id": ids[0]
        }))).await;
        assert_eq!(st, 400);

        // A judgement found wrong is undone by closing it.
        let (st, e) = call(server, "POST", &format!("/api/v1/ontology/links/{}/close", ab["id"]), t, org, Some(json!({}))).await;
        assert_eq!(st, 200, "{e}");
        let (st, e) = link(server, t, org, judge("same_as", &ids[3], &ids[2])).await;
        assert_eq!(st, 201, "{e}");

        // Erasing C proposes erasing B and D, its other records, whichever end they are.
        let (st, e) = call(server, "POST", &format!("/api/v1/ontology/objects/{}/erase", ids[2]), t, org, None).await;
        assert_eq!(st, 200, "{e}");
        let (_, l) = call(server, "GET", "/api/v1/proposals", t, org, None).await;
        let mut proposed: Vec<&str> = l["results"].as_array().unwrap().iter()
            .filter(|p| p["kind"] == "object_erase")
            .map(|p| p["refs"][0]["id"].as_str().unwrap())
            .collect();
        proposed.sort_unstable();
        let mut expected = vec![ids[1].as_str(), ids[3].as_str()];
        expected.sort_unstable();
        assert_eq!(proposed, expected, "{l}");
    })
    .await;
}

/// D1404: with `resolve_identity`, the records of one entity are read as one, at no hop and at
/// the instant of the query; without it nothing changes.
#[tokio::test]
#[serial]
async fn the_records_of_one_entity_are_read_as_one() {
    with_app(|server, env| async move {
        let (server, t) = (&server, env.alice.as_str());
        let org = personal_org(server, t).await;
        call(server, "POST", "/api/v1/ontology/packs/investigation/install", t, org, None).await;
        let mut ids = Vec::new();
        for name in ["A", "B", "C", "D", "E1", "E2", "E3", "E4"] {
            ids.push(object(server, t, org, "person", name, json!({})).await["id"].as_str().unwrap().to_string());
        }
        let phone = object(server, t, org, "identifier", "phone", json!({"kind": "phone", "value": "+33600000000"})).await["id"].as_str().unwrap().to_string();
        let before = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        let mut ab = 0;
        // A = B = C. B and D use the phone; C knows E1, who knows E2, and so on to E4.
        for (ty, from, to) in [
            ("same_as", &ids[0], &ids[1]), ("same_as", &ids[2], &ids[1]),
            ("uses_identifier", &ids[1], &phone), ("uses_identifier", &ids[3], &phone),
            ("knows", &ids[2], &ids[4]), ("knows", &ids[4], &ids[5]), ("knows", &ids[5], &ids[6]), ("knows", &ids[6], &ids[7]),
        ] {
            let attributes = if ty == "same_as" { json!({"reason": "same passport"}) } else { json!({}) };
            let (st, l) = link(server, t, org, json!({"link_type": ty, "source_id": from, "target_id": to, "attributes": attributes})).await;
            assert_eq!(st, 201, "{l}");
            if ab == 0 {
                ab = l["id"].as_i64().unwrap();
            }
        }
        let ask = |mut q: Value, same: bool| async move {
            if same {
                q["resolve_identity"] = json!(true);
            }
            let (st, r) = call(server, "POST", "/api/v1/ontology/query", t, org, Some(q)).await;
            assert_eq!(st, 200, "{r}");
            let rows = r["rows"].as_array().unwrap();
            assert_eq!(r["count"], rows.len(), "{r}");
            let titles: Vec<String> = rows.iter().map(|o| o["object"]["title"].as_str().unwrap().to_string()).collect();
            let keys: Vec<Value> = rows.iter().map(|o| o["identity"].clone()).collect();
            (titles.join(" "), keys)
        };

        // The start set, then each hop, take the other records.
        let a = json!({"ids": [ids[0]]});
        assert_eq!(ask(a.clone(), false).await.0, "A");
        let (titles, keys) = ask(a.clone(), true).await;
        assert_eq!(titles, "A B C");
        assert!(keys[0].is_string() && keys.iter().all(|k| *k == keys[0]), "{keys:?}");
        // Each filter may be met by another record of the entity; the count says how many there are.
        for (id, title, props) in [(&ids[0], "A", json!({"role_label": "driver"})), (&ids[2], "C", json!({"notes": "tall"}))] {
            let (st, e) = call(server, "PUT", &format!("/api/v1/ontology/objects/{id}"), t, org, Some(json!({"title": title, "properties": props, "expected_version": 1}))).await;
            assert_eq!(st, 200, "{e}");
        }
        let split = json!({"type_key": "person", "filters": [{"key": "role_label", "op": "eq", "value": "driver"}, {"key": "notes", "op": "eq", "value": "tall"}]});
        assert_eq!(ask(split.clone(), false).await.0, "");
        assert_eq!(ask(split, true).await.0, "A B C");
        let many = json!({"resolve_identity": true, "filters": vec![json!({"key": "notes", "op": "exists"}); 9]});
        let (st, r) = call(server, "POST", "/api/v1/ontology/query", t, org, Some(many)).await;
        assert_eq!(st, 400, "{r}");
        for (limit, entities) in [(100, 6), (2, 6)] {
            let q = json!({"type_key": "person", "resolve_identity": true, "limit": limit});
            let (_, r) = call(server, "POST", "/api/v1/ontology/query", t, org, Some(q)).await;
            assert_eq!((&r["count"], &r["entities"]), (&json!(8), &json!(entities)), "{r}");
        }
        let used = json!({"ids": [ids[0]], "traverse": [{"link_type": "uses_identifier"}]});
        assert_eq!(ask(used.clone(), false).await.0, "");
        assert_eq!(ask(used, true).await.0, "phone");
        let users = json!({"ids": [phone], "traverse": [{"link_type": "uses_identifier", "direction": "in"}]});
        assert_eq!(ask(users.clone(), false).await.0, "B D");
        let (titles, keys) = ask(users, true).await;
        assert_eq!(titles, "A B C D");
        assert!(keys[2].is_string() && keys[3].is_null(), "D is alone: {keys:?}");
        // Before the links were recorded, nobody knew.
        assert_eq!(ask(json!({"ids": [ids[0]], "as_of": before}), true).await.0, "A");
        let (st, n) = call(server, "POST", "/api/v1/ontology/aggregate/query", t, org, Some(json!({
            "query": {"ids": [ids[0]], "resolve_identity": true}, "metrics": [{"key": "n", "op": "count"}]
        }))).await;
        assert_eq!((st, &n["groups"][0]["values"]["n"]["value"]), (200, &json!(3.0)), "records, not entities: {n}");

        // A path goes from one record to the other for free, whatever `links` says.
        let walk = |to: &str, rest: &str| {
            let url = format!("/api/v1/ontology/path?from={}&to={to}{rest}", ids[0]);
            async move {
                let (st, p) = call(server, "GET", &url, t, org, None).await;
                let titles: Vec<String> = p["path"].as_array().into_iter().flatten().map(|o| o["title"].as_str().unwrap().to_string()).collect();
                (st, titles.join(" "))
            }
        };
        let same = "&resolve_identity=true";
        assert_eq!(walk(&ids[2], same).await, (200, "A B C".into()));
        assert_eq!(walk(&ids[3], "&links=uses_identifier").await.0, 404);
        assert_eq!(walk(&ids[3], &format!("&links=uses_identifier{same}")).await, (200, "A B phone D".into()));
        assert_eq!(walk(&ids[7], "").await.0, 404, "six links");
        assert_eq!(walk(&ids[7], same).await, (200, "A B C E1 E2 E3 E4".into()));

        // Closing the link parts them at once.
        let (st, e) = call(server, "POST", &format!("/api/v1/ontology/links/{ab}/close"), t, org, Some(json!({}))).await;
        assert_eq!(st, 200, "{e}");
        assert_eq!(ask(a, true).await.0, "A");
    })
    .await;
}

/// Deploys a flow of one `kind` node per configuration, `m0`, `m1`…
async fn deploy_nodes(db: &DatabaseConnection, org: i64, kind: &str, configs: &[Value]) -> i64 {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use sea_orm::{ActiveModelTrait, Set};
    let flow = flows::ActiveModel {
        name: Set("matching".into()),
        status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
        org_id: Set(org),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let nodes: Vec<Value> = configs
        .iter()
        .enumerate()
        .map(|(i, c)| json!({"id": format!("m{i}"), "kind": kind, "config": c}))
        .collect();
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

/// D1399: an unusual series goes to the open cases that hold its object, or opens one; one
/// proposal per episode, and a rejection holds for that episode only.
#[tokio::test]
#[serial]
async fn an_unusual_series_is_proposed_to_the_cases_once_per_episode() {
    with_app(|server, env| async move {
        let (server, t) = (&server, env.alice.as_str());
        let org = personal_org(server, t).await;
        let (st, v) = call(server, "POST", "/api/v1/ontology/packs/investigation/install", t, org, None).await;
        assert_eq!(st, 200, "{v}");
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-detect") };
        let config = |ty: &str| json!({"object_type": ty, "key": "@external:siem", "label": "Failed logins"});
        let flow = deploy_nodes(&env.db, org, "case_detection", &[config("person"), config("vehicle")]).await;
        let new = |ty: &'static str, title: &'static str, props: Value, external: Option<&'static str>| async move {
            let id = object(server, t, org, ty, title, props).await["id"].as_str().unwrap().to_string();
            if let Some(x) = external {
                let (st, e) = call(server, "PUT", &format!("/api/v1/ontology/objects/{id}/external-ids/siem"), t, org, Some(json!({"external_id": x, "direction": "in"}))).await;
                assert!(st < 300, "{e}");
            }
            id
        };
        let ask = |node: &str, entity: &str, since: i64| {
            let body = json!({"node": {"org_id": org, "flow_id": flow, "version": 1, "node_id": node}, "entity": entity, "since_ms": since,
                "measures": {"value": 41.0, "expected": 2.0}});
            async move {
                let res = server.post("/internal/flow/ontology/detection")
                    .add_header("x-pnex-flow-token", "tok-detect").json(&body).await;
                (res.status_code().as_u16(), serde_json::from_str::<Value>(&res.text()).unwrap_or_default())
            }
        };
        let told = |a: &Value| a["proposals"].as_array().unwrap().len();
        let decide = |id: Value, body: Value| async move {
            let (st, e) = call(server, "POST", &format!("/api/v1/proposals/{}/decision", id.as_str().unwrap()), t, org, Some(body)).await;
            assert_eq!(st, 200, "{e}");
            e
        };

        let person = new("person", "Jean Dupont", json!({}), Some("acc-7")).await;
        let mut cases = Vec::new();
        for (title, status) in [("First", "open"), ("Second", "open"), ("Old", "archived")] {
            let case = new("case", title, json!({"status": status, "legal_basis": "contract"}), None).await;
            let (st, l) = link(server, t, org, json!({"link_type": "in_case", "source_id": person, "target_id": case, "attributes": {}})).await;
            assert_eq!(st, 201, "{l}");
            cases.push(case);
        }

        // One proposal in each open case, none in the archived one; nothing is written yet.
        let (t1, t2) = (1_700_000_000_000, 1_700_000_600_000);
        let (st, a) = ask("m0", "acc-7", t1).await;
        assert_eq!((st, told(&a), &a["new_case"], &a["object_id"]), (200, 2, &json!(false), &json!(person)), "{a}");
        let seen = |case: String| async move {
            let (_, l) = call(server, "GET", &format!("/api/v1/cases/{case}/proposals"), t, org, None).await;
            l["results"].as_array().unwrap().clone()
        };
        let first = seen(cases[0].clone()).await;
        assert_eq!((first.len(), &first[0]["kind"]), (1, &json!("series_anomaly")), "{first:?}");
        // The name that found the object stays out: its reference says who, as rights allow.
        assert!(!json!(first).to_string().contains("acc-7"), "{first:?}");
        assert!(seen(cases[2].clone()).await.is_empty());

        // The same episode again, even rejected, says nothing; the next one does.
        decide(first[0]["id"].clone(), json!({"decision": "reject", "reason": "pentest"})).await;
        assert_eq!(told(&ask("m0", "acc-7", t1).await.1), 0);
        assert_eq!(told(&ask("m0", "acc-7", t2).await.1), 2);

        // Accepted: the event is in its case, with the person and the measures.
        let next = seen(cases[0].clone()).await.into_iter().find(|p| p["status"] == "proposed").unwrap();
        decide(next["id"].clone(), json!({"decision": "accept"})).await;
        let (_, w) = call(server, "GET", &format!("/api/v1/cases/{}/workspace", cases[0]), t, org, None).await;
        assert_eq!(w["events"].as_array().unwrap().len(), 1, "{w}");
        assert!(w["events"][0].to_string().contains("value 41"), "{w}");
        assert!(w["events"][0].to_string().contains(&person), "{w}");

        // No open case: accepting opens one. A known object enters it, a person does not (K38),
        // and an unknown name is still told.
        let car = new("vehicle", "Grey van", json!({}), Some("van-1")).await;
        let loose = new("person", "Paul Martin", json!({}), Some("acc-8")).await;
        for (node, entity, inside, outside) in [("m1", "van-1", Some(&car), None), ("m0", "acc-8", None, Some(&loose)), ("m0", "nobody", None, None)] {
            let (st, a) = ask(node, entity, t1).await;
            assert_eq!((st, told(&a), &a["new_case"]), (200, 1, &json!(true)), "{a}");
            let p = decide(a["proposals"][0].clone(), json!({"decision": "accept"})).await;
            assert_eq!(told(&ask(node, entity, t1).await.1), 0);
            let case: String = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, format!(
                "SELECT target_object_id::text AS id FROM resource_edges WHERE relation = 'in_case' AND source_object_id = '{}'", p["applied"].as_str().unwrap()
            ))).await.unwrap().unwrap().try_get("", "id").unwrap();
            let (_, w) = call(server, "GET", &format!("/api/v1/cases/{case}/workspace"), t, org, None).await;
            let text = w.to_string();
            // Only a name that PneX does not know is written in clear.
            assert_eq!(text.contains(entity), entity == "nobody", "{w}");
            assert!(text.contains("Failed logins"), "{w}");
            assert!(inside.is_none_or(|id| text.contains(id)), "{w}");
            // The person is cited by the note, and is no piece of the case.
            assert!(outside.is_none_or(|id| text.contains(&format!("on {id}:")) && !text.contains(&format!("\"{id}\""))), "{w}");
        }

        // Out of reach: a node that is not deployed, an impossible date, an empty name.
        for (node, entity, since) in [("nope", "acc-7", t1), ("m0", "acc-7", i64::MAX), ("m0", "  ", t1)] {
            let (st, e) = ask(node, entity, since).await;
            assert!((400..500).contains(&st), "{st} {e}");
        }
    })
    .await;
}

/// D1405, D1406: the clues a pack declares propose `same_as`; what says the opposite takes the
/// proposal back; a person decides, once, and a machine never joins two people.
#[tokio::test]
#[serial]
async fn clues_propose_that_two_records_are_one_entity() {
    common::use_real_runtime();
    with_app(|server, env| async move {
        let (server, t) = (&server, env.alice.as_str());
        let org = personal_org(server, t).await;
        let (st, v) = call(server, "POST", "/api/v1/ontology/packs/investigation/install", t, org, None).await;
        assert_eq!(st, 200, "{v}");
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-match") };
        let flow = deploy_nodes(&env.db, org, "identity_match", &[
            json!({"object_type": "person"}),
            json!({"object_type": "organization", "automatic": true}),
            json!({"object_type": "person", "automatic": true}),
        ]).await;
        let new = |ty: &'static str, title: &'static str, props: Value| async move {
            object(server, t, org, ty, title, props).await["id"].as_str().unwrap().to_string()
        };
        let join = |ty: &'static str, from: &str, to: &str, attributes: Value| {
            let body = json!({"link_type": ty, "source_id": from, "target_id": to, "attributes": attributes});
            async move {
                let (st, l) = link(server, t, org, body).await;
                assert_eq!(st, 201, "{l}");
                l["id"].as_i64().unwrap()
            }
        };
        // `(status, pairs)` of one run of node `m<node>` about an object.
        let run = |node: usize, id: &str| {
            let body = json!({"node": {"org_id": org, "flow_id": flow, "version": 1, "node_id": format!("m{node}")}, "object_id": id});
            async move {
                let res = server.post("/internal/flow/ontology/match")
                    .add_header("x-pnex-flow-token", "tok-match").json(&body).await;
                assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
                res.json::<Value>()["pairs"].as_array().unwrap().clone()
            }
        };
        let inbox = || async move {
            let (_, l) = call(server, "GET", "/api/v1/proposals?status=proposed", t, org, None).await;
            l["results"].as_array().unwrap().clone()
        };

        let case = new("case", "Ring", json!({"status": "open", "legal_basis": "contract"})).await;
        let a = new("person", "Jean Dupont", json!({})).await;
        let b = new("person", "Paul Martin", json!({})).await;
        let passport = new("identity_document", "FR passport", json!({"kind": "passport", "country": "fr", "number": "12 ab-345"})).await;
        join("holds_document", &a, &passport, json!({})).await;
        join("holds_document", &b, &passport, json!({})).await;
        // The same number from another country is another document.
        new("identity_document", "BE passport", json!({"kind": "passport", "country": "be", "number": "12 ab-345"})).await;

        // Outside a case whose basis is declared, two people are never compared (K38).
        assert!(run(0, &a).await.is_empty());
        join("in_case", &a, &case, json!({})).await;
        assert!(run(0, &a).await.is_empty());
        let bare = new("case", "No basis", json!({"status": "open"})).await;
        assert!(!bare.is_empty());
        join("in_case", &b, &case, json!({})).await;

        // One strong clue is a proposal, the same from either end.
        let pairs = run(0, &a).await;
        assert_eq!(pairs.len(), 1, "{pairs:?}");
        assert_eq!((&pairs[0]["outcome"], &pairs[0]["strong"]), (&json!("proposed"), &json!(["holds_document"])), "{pairs:?}");
        run(0, &b).await;
        let open = inbox().await;
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0]["type_key"], "same_as");
        assert!(open[0]["values"]["reason"].as_str().unwrap().contains("FR passport"), "{open:?}");
        assert_eq!(open[0]["evidence"]["strong_clues"][0]["key"], "holds_document", "{open:?}");
        assert!(!open[0]["evidence"].to_string().contains("FR passport"), "no value in the evidence: {open:?}");

        // Two birth dates say the opposite: it goes; without them, it comes back.
        let set = |id: String, title: &'static str, props: Value| async move {
            let (_, o) = call(server, "GET", &format!("/api/v1/ontology/objects/{id}"), t, org, None).await;
            let version = o.get("version").or_else(|| o["object"].get("version")).unwrap().clone();
            let (st, e) = call(server, "PUT", &format!("/api/v1/ontology/objects/{id}"), t, org,
                Some(json!({"title": title, "properties": props, "expected_version": version}))).await;
            assert_eq!(st, 200, "{e}");
        };
        set(a.clone(), "Jean Dupont", json!({"birth_date": "1980-01-02"})).await;
        set(b.clone(), "Paul Martin", json!({"birth_date": "1991-01-02"})).await;
        let pairs = run(0, &a).await;
        assert_eq!((&pairs[0]["outcome"], &pairs[0]["against"]), (&json!("contradicted"), &json!(["birth_date"])), "{pairs:?}");
        assert!(inbox().await.is_empty());
        set(b.clone(), "Paul Martin", json!({"birth_date": "1980-01-02"})).await;
        assert_eq!(run(0, &a).await[0]["outcome"], "proposed");

        // A refusal is for good.
        let open = inbox().await;
        let (st, e) = call(server, "POST", &format!("/api/v1/proposals/{}/decision", open[0]["id"].as_str().unwrap()), t, org, Some(json!({"decision": "reject", "reason": "stolen"}))).await;
        assert_eq!(st, 200, "{e}");
        assert_eq!(run(0, &b).await[0]["outcome"], "judged");
        assert!(inbox().await.is_empty());

        // One weak clue is not enough, two are: a car, then a name borne.
        let c = new("person", "Ivan Petrov", json!({})).await;
        let d = new("person", "Marc Durand", json!({})).await;
        let car = new("vehicle", "Grey van", json!({})).await;
        for p in [&c, &d] {
            join("in_case", p, &case, json!({})).await;
            join("drives", p, &car, json!({})).await;
        }
        assert!(run(0, &c).await.is_empty());
        let name = new("borne_name", "PETROV Ivan", json!({"name": "PETROV Ivan"})).await;
        join("bears_name", &d, &name, json!({"kind": "alias"})).await;
        let pairs = run(0, &c).await;
        assert_eq!((&pairs[0]["outcome"], &pairs[0]["weak"]), (&json!("proposed"), &json!(["drives", "bears_name"])), "{pairs:?}");

        // Even set to automatic, two people wait for a person, who may accept.
        assert_eq!(run(2, &c).await[0]["outcome"], "proposed");
        let open = inbox().await;
        assert_eq!(open.len(), 1, "{open:?}");
        let (st, e) = call(server, "POST", &format!("/api/v1/proposals/{}/decision", open[0]["id"].as_str().unwrap()), t, org, Some(json!({"decision": "accept"}))).await;
        assert_eq!(st, 200, "{e}");
        assert!(run(0, &c).await.is_empty(), "already one entity");

        // Two distant places at the same time say the opposite of a shared document.
        let (e, f) = (new("person", "E", json!({})).await, new("person", "F", json!({})).await);
        let card = new("identity_document", "Card", json!({"kind": "identity_card", "country": "FR", "number": "777"})).await;
        for (p, city, lat, lon) in [(&e, "Lille", 50.63, 3.06), (&f, "Nice", 43.7, 7.26)] {
            join("in_case", p, &case, json!({})).await;
            join("holds_document", p, &card, json!({})).await;
            let place = new("place", city, json!({"location": {"lat": lat, "lon": lon}})).await;
            let (st, l) = link(server, t, org, json!({"link_type": "located_at", "source_id": p, "target_id": place, "attributes": {"kind": "seen"},
                "valid_from": "2026-03-01T10:00:00Z", "valid_to": "2026-03-01T11:00:00Z"})).await;
            assert_eq!(st, 201, "{l}");
        }
        let pairs = run(0, &e).await;
        assert_eq!((&pairs[0]["outcome"], &pairs[0]["against"]), (&json!("contradicted"), &json!(["located_at"])), "{pairs:?}");

        // Organizations need no case. A number that a crowd shares says nothing.
        let (g, h) = (new("organization", "Acme Trading", json!({})).await, new("organization", "ACME Tradin", json!({})).await);
        let phone = new("identifier", "phone", json!({"kind": "phone", "value": "+33600000001"})).await;
        join("uses_identifier", &g, &phone, json!({})).await;
        join("uses_identifier", &h, &phone, json!({})).await;
        let pairs = run(1, &g).await;
        assert_eq!((&pairs[0]["outcome"], &pairs[0]["weak"]), (&json!("proposed"), &json!(["uses_identifier", "name"])), "{pairs:?}");
        for i in 0..11 {
            let o = object(server, t, org, "organization", &format!("Tenant {i}"), json!({})).await;
            join("uses_identifier", o["id"].as_str().unwrap(), &phone, json!({})).await;
        }
        assert_eq!(run(1, &g).await[0]["outcome"], "withdrawn");
        assert!(inbox().await.is_empty());

        // A judgement written by hand takes the open proposal of the pair back.
        join("uses_identifier", &e, &phone, json!({})).await;
        let car = new("vehicle", "Red car", json!({})).await;
        let x = new("person", "Anna Nowak", json!({})).await;
        let y = new("person", "Nowak Anna", json!({})).await;
        for p in [&x, &y] {
            join("in_case", p, &case, json!({})).await;
            join("drives", p, &car, json!({})).await;
        }
        assert_eq!(run(0, &x).await[0]["outcome"], "proposed");
        join("different_from", &x, &y, json!({"reason": "twins"})).await;
        assert_eq!(run(0, &x).await[0]["outcome"], "judged");
        assert!(inbox().await.is_empty());

        // Nobody but a person joins two people, not even for a period that is over: neither a
        // model through MCP, nor an agent whose service account accepts its own call.
        let body = json!({"link_type": "same_as", "source_id": a, "target_id": c, "attributes": {"reason": "guess"}});
        let mcp = common::mcp_call("ontology_links_create", json!({"body": body}));
        let res = server.post("/api/v1/mcp").add_header("Authorization", format!("Bearer {t}"))
            .add_header("X-Org-Id", org.to_string()).json(&mcp).await;
        assert!(res.text().contains("ontology-identity-person"), "{}", res.text());
        let me = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres,
            format!("SELECT user_id FROM organization_members WHERE org_id = {org} LIMIT 1"))).await.unwrap().unwrap()
            .try_get::<i64>("", "user_id").unwrap();
        use pnex_backend::services::ontology::{links, Actor, OntologyError};
        let mut actor = Actor::manual(me, pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole::Owner);
        actor.source_ref = "proposal:1".into();
        let mut input: pnex_core::ontology::api::LinkInput = serde_json::from_value(body).unwrap();
        env.db.execute_unprepared(&format!("UPDATE users SET is_service = true WHERE id = {me}")).await.unwrap();
        for over in [false, true] {
            if over {
                input.valid_from = Some("2026-01-01T00:00:00Z".into());
                input.valid_to = Some("2026-01-02T00:00:00Z".into());
            }
            let r = links::create(&env.db, org, &actor, &input).await;
            assert!(matches!(r, Err(OntologyError::IdentityPerson)), "{r:?}");
        }
        env.db.execute_unprepared(&format!("UPDATE users SET is_service = false WHERE id = {me}")).await.unwrap();
        links::create(&env.db, org, &actor, &input).await.unwrap();

        // Erasing a person leaves nothing of them in the proposals.
        let (st, e2) = call(server, "POST", &format!("/api/v1/ontology/objects/{x}/erase"), t, org, None).await;
        assert_eq!(st, 200, "{e2}");
        let (_, l) = call(server, "GET", "/api/v1/proposals?status=superseded&limit=100", t, org, None).await;
        assert!(!l.to_string().contains("Nowak Anna ") && !l["results"].as_array().unwrap().iter()
            .any(|p| p["values"]["reason"].as_str().is_some_and(|r| r.contains("Nowak"))), "{l}");

        // A case that is closed compares nobody any more.
        let (_, o) = call(server, "GET", &format!("/api/v1/ontology/objects/{case}"), t, org, None).await;
        let version = o.get("version").or_else(|| o["object"].get("version")).unwrap().clone();
        let (st, o) = call(server, "PUT", &format!("/api/v1/ontology/objects/{case}"), t, org, Some(json!({"title": "Ring",
            "properties": {"status": "archived", "legal_basis": "contract"}, "expected_version": version}))).await;
        assert_eq!(st, 200, "{o}");
        assert!(run(0, &e).await.is_empty());

        // An object of another type, or a node that is not deployed, is refused.
        for (node, id) in [("m1", &a), ("nope", &g)] {
            let res = server.post("/internal/flow/ontology/match").add_header("x-pnex-flow-token", "tok-match")
                .json(&json!({"node": {"org_id": org, "flow_id": flow, "version": 1, "node_id": node}, "object_id": id})).await;
            assert!(res.status_code().is_client_error(), "{}", res.text());
        }
    })
    .await;
}

/// D589: past the cap, the answer says it is partial; it is never a silent cut.
#[tokio::test]
#[serial]
async fn a_walk_past_its_cap_says_so() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        let id = |o: &Value| o["id"].as_str().unwrap().to_string();
        let hub = id(&object(&server, &env.alice, org, "pump", "Hub", json!({"serial": "1"})).await);
        let near = id(&object(&server, &env.alice, org, "pump", "Near", json!({"serial": "2"})).await);
        let end = id(&object(&server, &env.alice, org, "pump", "End", json!({"serial": "3"})).await);
        for (source, target) in [(&hub, &near), (&near, &end)] {
            let (st, r) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": source, "target_id": target})).await;
            assert_eq!(st, 201, "{r}");
        }
        let titles = |v: &Value, key: &str| -> Vec<String> {
            v[key].as_array().unwrap().iter().map(|o| o["title"].as_str().unwrap().to_string()).collect()
        };

        // Below the cap: impact follows the link direction, the path is exact.
        let (_, imp) = call(&server, "GET", &format!("/api/v1/ontology/objects/{near}/impact"), &env.alice, org, None).await;
        assert_eq!(titles(&imp, "objects"), ["End"], "{imp}");
        assert_eq!(imp["truncated"], false);
        let (_, imp) = call(&server, "GET", &format!("/api/v1/ontology/objects/{near}/impact?upstream=true"), &env.alice, org, None).await;
        assert_eq!(titles(&imp, "objects"), ["Hub"], "{imp}");
        let (st, p) = call(&server, "GET", &format!("/api/v1/ontology/path?from={hub}&to={end}"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{p}");
        assert_eq!(titles(&p, "path"), ["Hub", "Near", "End"]);
        assert_eq!(p["truncated"], false);
        // An object is its own path, even with no link at all.
        let lone = id(&object(&server, &env.alice, org, "pump", "Lone", json!({"serial": "4"})).await);
        let (st, p) = call(&server, "GET", &format!("/api/v1/ontology/path?from={lone}&to={lone}"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{p}");
        assert_eq!(titles(&p, "path"), ["Lone"]);

        // 5,100 more targets, inserted directly: faster than the API.
        env.db
            .execute_unprepared(&format!(
                "WITH o AS (INSERT INTO objects (org_id, type_key, title, native_id) \
                   SELECT {org}, 'pump', 'T' || g, gen_random_uuid()::text FROM generate_series(1, 5100) g \
                   RETURNING id) \
                 INSERT INTO resource_edges (org_id, relation, source_kind, source_id, target_kind, target_id, source_object_id, target_object_id) \
                 SELECT {org}, 'feeds', 'pump', '{hub}', 'pump', o.id::text, '{hub}'::uuid, o.id FROM o"
            ))
            .await
            .unwrap();
        let (st, g) = call(&server, "GET", &format!("/api/v1/ontology/objects/{hub}/graph"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{g}");
        assert_eq!(g["truncated"], true);
        assert_eq!(g["links"].as_array().unwrap().len(), 5000);
        let (st, imp) = call(&server, "GET", &format!("/api/v1/ontology/objects/{hub}/impact?depth=1"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{imp}");
        assert_eq!(imp["truncated"], true);
        assert_eq!(imp["objects"].as_array().unwrap().len(), 5000);
        // A path has a larger cap, so the hub does not hide it.
        let (st, p) = call(&server, "GET", &format!("/api/v1/ontology/path?from={hub}&to={end}"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{p}");
        assert_eq!(p["truncated"], false, "{p}");
        assert_eq!(titles(&p, "path"), ["Hub", "Near", "End"]);
        // A search cut before any path is not "no path": 503, never a false 404.
        let lone_end = id(&object(&server, &env.alice, org, "pump", "Unlinked", json!({"serial": "5"})).await);
        env.db
            .execute_unprepared(&format!(
                "WITH o AS (INSERT INTO objects (org_id, type_key, title, native_id) \
                   SELECT {org}, 'pump', 'U' || g, gen_random_uuid()::text FROM generate_series(1, 200000) g \
                   RETURNING id) \
                 INSERT INTO resource_edges (org_id, relation, source_kind, source_id, target_kind, target_id, source_object_id, target_object_id) \
                 SELECT {org}, 'feeds', 'pump', '{hub}', 'pump', o.id::text, '{hub}'::uuid, o.id FROM o"
            ))
            .await
            .unwrap();
        let (st, e) = call(&server, "GET", &format!("/api/v1/ontology/path?from={hub}&to={lone_end}"), &env.alice, org, None).await;
        assert_eq!((st, e["error"].as_str()), (503, Some("ontology-path-incomplete")), "{e}");
        // Another org sees nothing of it.
        let bob = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &format!("/api/v1/ontology/objects/{hub}/graph"), &env.bob, bob, None).await;
        assert_eq!(st, 404);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn sensor_replacement_keeps_the_series_and_system_identities() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        let pump = object(&server, &env.alice, org, "pump", "P12", json!({"serial": "12"})).await;
        let pid = pump["id"].as_str().unwrap();
        let c47 = device(&server, &env, org, "c47").await;
        let c88 = device(&server, &env, org, "c88").await;

        let measures = |dev: &str, prop: &str, from: &str| json!({"link_type": "measures", "source_id": dev, "target_id": pid, "attributes": {"metric": "temperature", "property": prop}, "valid_from": from});
        let (st, e) = link(&server, &env.alice, org, measures(&c47, "rated_flow", "2026-03-01T00:00:00Z")).await;
        assert_eq!((st, e["errors"]["fields"]["attributes.property"].as_str()), (400, Some("invalid")), "not a series");
        let (st, l) = link(&server, &env.alice, org, measures(&c47, "temperature", "2026-03-01T00:00:00Z")).await;
        assert_eq!(st, 201, "{l}");
        let (st, e) = link(&server, &env.alice, org, measures(&c88, "temperature", "2026-06-12T00:00:00Z")).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-link-cardinality")), "one feeder at a time");
        let (st, _) = call(&server, "POST", &format!("/api/v1/ontology/links/{}/close", l["id"]), &env.alice, org, Some(json!({"valid_to": "2026-06-12T00:00:00Z"}))).await;
        assert_eq!(st, 200);
        let (st, _) = link(&server, &env.alice, org, measures(&c88, "temperature", "2026-06-12T00:00:00Z")).await;
        assert_eq!(st, 201);
        // Without O2 the points are empty but the bindings are listed.
        let (st, s) = call(&server, "GET", &format!("/api/v1/ontology/objects/{pid}/series/temperature?window=30d"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{s}");
        assert_eq!(s["unit"], "°C");
        let (st, s) = call(&server, "GET", &format!("/api/v1/ontology/objects/{pid}/series/temperature?window=bogus"), &env.alice, org, None).await;
        assert_eq!(st, 400, "{s}");

        // A system type gains org properties; its objects carry them.
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/device", &env.alice, org, None).await;
        let mut def = t["def"].clone();
        def["properties"] = json!([{"key": "asset_tag", "name": "Asset tag", "kind": "text", "max_len": 32}]);
        let (st, t2) = call(&server, "PUT", "/api/v1/ontology/types/device", &env.alice, org, Some(json!({"def": def, "expected_version": 0}))).await;
        assert_eq!(st, 200, "{t2}");
        assert!(t2["def"]["system"].as_bool().unwrap());
        let (st, d) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{c47}"), &env.alice, org, Some(json!({"title": "ignored", "properties": {"asset_tag": "AT-47"}, "expected_version": 1}))).await;
        assert_eq!(st, 200, "{d}");
        assert_eq!((d["title"].as_str(), d["properties"]["asset_tag"].as_str()), (Some("c47"), Some("AT-47")));
        let (st, _) = call(&server, "DELETE", &format!("/api/v1/ontology/objects/{c47}"), &env.alice, org, None).await;
        assert_eq!(st, 409, "system objects are deleted from their own page");

        // Deleting the native row closes the identity; history survives.
        env.db.execute_unprepared(&format!("DELETE FROM device_registries WHERE device_id = 'c47' AND org_id = {org}")).await.unwrap();
        let (_, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{c47}"), &env.alice, org, None).await;
        assert!(o["valid_to"].is_string(), "{o}");
        let (_, hist) = call(&server, "GET", &format!("/api/v1/ontology/objects/{pid}/links?history=true"), &env.alice, org, None).await;
        assert_eq!(hist["results"].as_array().unwrap().iter().filter(|l| l["link_type"] == "measures").count(), 2);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn isolation_roles_and_yaml_round_trip() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org_a, None).await;
        let p = object(&server, &env.alice, org_a, "pump", "P1", json!({"serial": "1"})).await;
        let pid = p["id"].as_str().unwrap();

        // R1: another org sees nothing.
        let (st, _) = call(&server, "GET", &format!("/api/v1/ontology/objects/{pid}"), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "POST", "/api/v1/ontology/objects", &env.bob, org_b, Some(json!({"type_key": "pump", "title": "x", "properties": {"serial": "1"}}))).await;
        assert_eq!(st, 400, "the type does not exist in org B");
        let (_, r) = call(&server, "POST", "/api/v1/ontology/query", &env.bob, org_b, Some(json!({"ids": [pid]}))).await;
        assert_eq!(r["count"], 0);

        // Export from A, import into B.
        let res = server
            .get("/api/v1/ontology/export")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org_a.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 200);
        let yaml = res.text();
        assert!(yaml.contains("key: pump"), "{yaml}");
        let res = server
            .post("/api/v1/ontology/import")
            .add_header("Authorization", format!("Bearer {}", env.bob))
            .add_header("X-Org-Id", org_b.to_string())
            .bytes(yaml.into_bytes().into())
            .await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        object(&server, &env.bob, org_b, "pump", "B-P1", json!({"serial": "1"})).await;

        // R2: a viewer reads but never writes; a member writes objects but
        // not the schema (D188: org admin for types).
        common::join_org(&server, &env.alice, &env.bob, org_a, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "GET", &format!("/api/v1/ontology/objects/{pid}"), &env.bob, org_a, None).await;
        assert_eq!(st, 200);
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.bob, org_a, Some(json!({"type_key": "pump", "title": "x", "properties": {"serial": "1"}}))).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("access-denied")));
        let (st, _) = call(&server, "POST", "/api/v1/ontology/links", &env.bob, org_a, Some(json!({"link_type": "feeds", "source_id": pid, "target_id": pid}))).await;
        assert_eq!(st, 403);
        let (st, e) = call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.bob, org_a, None).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("access-denied")));
        let (st, e) = call(&server, "PATCH", "/api/v1/ontology/packs/maintenance/settings", &env.bob, org_a, Some(json!({"values": {}}))).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("access-denied")));

        // A type locked to admins refuses a member.
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/site", &env.alice, org_a, None).await;
        let mut def = t["def"].clone();
        def["write_role"] = json!("admin");
        call(&server, "PUT", "/api/v1/ontology/types/site", &env.alice, org_a, Some(json!({"def": def, "expected_version": t["version"]}))).await;
        env.db
            .execute_unprepared(&format!(
                "UPDATE organization_members SET role = 'member' WHERE org_id = {org_a} AND role = 'viewer'"
            ))
            .await
            .unwrap();
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.bob, org_a, Some(json!({"type_key": "site", "title": "S"}))).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("ontology-write-forbidden")), "{e}");
        let (st, _) = call(&server, "POST", "/api/v1/ontology/objects", &env.bob, org_a, Some(json!({"type_key": "pump", "title": "P9", "properties": {"serial": "9"}}))).await;
        assert_eq!(st, 201);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn ranges_search_and_type_dashboards_reach_objects() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        let line = object(&server, &env.alice, org, "line", "Ligne Nord", json!({"code": "N"})).await;
        let lid = line["id"].as_str().unwrap();

        // D182: a shift of a line.
        let (st, r) = call(&server, "POST", "/api/v1/time-ranges", &env.alice, org, Some(json!({
            "scope_kind": "object", "scope_id": lid, "label": "Morning shift",
            "planned_start": "2026-10-01T06:00:00Z", "planned_end": "2026-10-01T14:00:00Z"
        }))).await;
        assert_eq!(st, 201, "{r}");
        let (st, _) = call(&server, "POST", "/api/v1/time-ranges", &env.alice, org, Some(json!({
            "scope_kind": "object", "scope_id": "00000000-0000-0000-0000-000000000000", "label": "x",
            "planned_start": "2026-10-01T06:00:00Z", "planned_end": "2026-10-01T14:00:00Z"
        }))).await;
        assert_eq!(st, 400, "unknown object scope");

        // D69: global search finds org-type objects.
        let (st, s) = call(&server, "GET", "/api/v1/search?q=nord", &env.alice, org, None).await;
        assert_eq!(st, 200);
        let group = s["groups"].as_array().unwrap().iter().find(|g| g["entity_type"] == "object").cloned();
        assert_eq!(group.unwrap()["results"][0]["id"], lid, "{s}");

        // D187: a type dashboard reads an object property; the binding
        // follows the open `measures` link.
        let pump = object(&server, &env.alice, org, "pump", "P1", json!({"serial": "1"})).await;
        let pid = pump["id"].as_str().unwrap();
        let dev = device(&server, &env, org, "c1").await;
        link(&server, &env.alice, org, json!({"link_type": "measures", "source_id": dev, "target_id": pid,
            "attributes": {"metric": "temperature", "property": "temperature"}})).await;
        let (st, b) = call(&server, "GET", &format!("/api/v1/ontology/objects/{pid}/bindings"), &env.alice, org, None).await;
        assert_eq!(st, 200);
        assert_eq!(b["results"], json!([{"property": "temperature", "device_id": "c1", "metric": "temperature"}]));
        let layout = |object_type: Value| json!({
            "canvas": {"width": 800, "height": 600}, "object_type": object_type,
            "widgets": [{"id": "w1", "type": "gauge", "x": 0, "y": 0, "w": 100, "h": 100,
                "source": [{"metric": "", "device_id": "", "window": "1h", "object_property": "temperature"}]}]
        });
        let (st, d) = call(&server, "POST", "/api/v1/dashboards", &env.alice, org, Some(json!({"name": "Pump"}))).await;
        assert!(st == 200 || st == 201, "{st} {d}");
        let path = format!("/api/v1/dashboards/{}", d["id"].as_str().unwrap());
        let (st, e) = call(&server, "PATCH", &path, &env.alice, org, Some(json!({"expected_version_number": 1, "layout": layout(Value::Null)}))).await;
        assert_eq!(st, 400, "object source without object type: {e}");
        let (st, d) = call(&server, "PATCH", &path, &env.alice, org, Some(json!({"expected_version_number": 1, "layout": layout(json!("pump"))}))).await;
        assert_eq!(st, 200, "{d}");
        assert_eq!(d["layout"]["object_type"], "pump");
    })
    .await;
}

/// D191: a device placement (D43) is mirrored as a temporal `placed_at`
/// link; moving the device closes it and opens another.
#[tokio::test]
#[serial]
async fn device_placements_become_placed_at_links() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let dev = device(&server, &env, org, "p1").await;
        env.db
            .execute_unprepared(&format!(
                "INSERT INTO map_pins (id, org_id, mode, label, x, y) VALUES
                   ('00000000-0000-0000-0000-0000000000a1', {org}, 'plan', 'Hall A', 1, 1),
                   ('00000000-0000-0000-0000-0000000000a2', {org}, 'plan', 'Hall B', 2, 2);
                 INSERT INTO device_placements (org_id, device_registry_id, device_id, pin_id)
                   SELECT {org}, id, device_id, '00000000-0000-0000-0000-0000000000a1'
                   FROM device_registries WHERE device_id = 'p1' AND org_id = {org};"
            ))
            .await
            .unwrap();
        let (_, now) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{dev}/links"),
            &env.alice,
            org,
            None,
        )
        .await;
        let placed: Vec<&Value> = now["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["link_type"] == "placed_at")
            .collect();
        assert_eq!(placed.len(), 1, "{now}");
        assert_eq!(placed[0]["target"]["title"], "Hall A");

        env.db
            .execute_unprepared(
                "UPDATE device_placements SET pin_id = '00000000-0000-0000-0000-0000000000a2'",
            )
            .await
            .unwrap();
        let (_, now) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{dev}/links"),
            &env.alice,
            org,
            None,
        )
        .await;
        let titles: Vec<&str> = now["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["link_type"] == "placed_at")
            .map(|l| l["target"]["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles, ["Hall B"]);
        let (_, hist) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{dev}/links?history=true"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(
            hist["results"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|l| l["link_type"] == "placed_at")
                .count(),
            2
        );
        // The D42 POI links still list only open placements.
        env.db
            .execute_unprepared("DELETE FROM device_placements")
            .await
            .unwrap();
        let (_, now) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{dev}/links"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(
            now["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|l| l["link_type"] != "placed_at"),
            "{now}"
        );
    })
    .await;
}

/// Case tracks (cases.md K27): the window is bounded and
/// validated; another org gets 404 (R1); without a readable position
/// history the answer says so instead of failing.
#[tokio::test]
#[serial]
async fn case_tracks_window_isolation_and_unavailable_history() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let case = object(&server, &env.alice, org, "case", "Line 3", json!({"status": "open"})).await;
        let cid = case["id"].as_str().unwrap();
        let d1 = device(&server, &env, org, "t-07").await;
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/events"), &env.alice, org, Some(json!({
            "title": "Truck enters the secure area", "occurred": instant("2026-10-10T14:03:00Z"), "attach": [{"object_id": d1}]
        }))).await;
        assert_eq!(st, 201, "{w}");

        let path = format!("/api/v1/cases/{cid}/tracks");
        let (st, e) = call(&server, "GET", &qs(&path, &json!({"from": "2026-10-10T14:00:00Z", "to": "2026-10-10T13:00:00Z"})), &env.alice, org, None).await;
        assert_eq!((st, e["errors"]["fields"]["to"].as_str()), (400, Some("invalid")), "{e}");
        let (st, e) = call(&server, "GET", &qs(&path, &json!({"from": "2026-01-01T00:00:00Z", "to": "2026-03-01T00:00:00Z"})), &env.alice, org, None).await;
        assert_eq!((st, e["errors"]["fields"]["to"].as_str()), (400, Some("invalid")), "{e}");
        let window = json!({"from": "2026-10-10T13:30:00Z", "to": "2026-10-10T16:00:00Z", "resolution_ms": 10000});
        let (st, t) = call(&server, "GET", &qs(&path, &window.clone()), &env.alice, org, None).await;
        assert_eq!(st, 200, "{t}");
        assert_eq!(t["available"], false);
        assert_eq!(t["tracks"], json!([]));

        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &qs(&path, &window), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
    })
    .await;
}

/// Case detections (cases.md K30): without a readable position
/// history nothing is proposed; a proposal is retained once (same event on a
/// second retain, members attached as actors, provenance of the proposal,
/// listed in the shared inbox),
/// a reviewed proposal is never reviewed the other way, a viewer only reads
/// (R2) and another org sees nothing (R1).
#[tokio::test]
#[serial]
async fn case_detections_are_proposed_and_reviewed_by_a_human() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let case = object(&server, &env.alice, org, "case", "Dock 2", json!({"status": "open"})).await;
        let cid = case["id"].as_str().unwrap();
        let (d1, d2) = (device(&server, &env, org, "t-07").await, device(&server, &env, org, "b-14").await);
        for d in [&d1, &d2] {
            let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(json!({"object_id": d}))).await;
            assert_eq!(st, 200, "{w}");
        }
        let window = json!({"from": "2026-10-10T13:00:00Z", "to": "2026-10-10T16:00:00Z"});
        let (st, d) = call(&server, "POST", &format!("/api/v1/cases/{cid}/detect"), &env.alice, org, Some(window.clone())).await;
        assert_eq!(st, 200, "{d}");
        assert_eq!((d["available"].as_bool(), d["inserted"].as_u64()), (Some(false), Some(0)), "{d}");

        // Two proposals as the detectors would write them (proposals.md P3).
        let mut pids = Vec::new();
        let ms = |t: &str| chrono::DateTime::parse_from_rfc3339(t).unwrap().timestamp_millis();
        for (kind, members) in [("co_presence", vec![d1.clone(), d2.clone()]), ("stop", vec![d1.clone()])] {
            let pid = uuid::Uuid::new_v4();
            let vals = json!({"key": format!("{kind}-fp"), "detector": format!("{kind}@1"), "params": {"min_s": 120},
                              "members": members, "from_ms": ms("2026-10-10T14:32:00Z"), "to_ms": ms("2026-10-10T14:40:00Z"),
                              "payload": {"at": [2.35, 48.85]}});
            let refs = members.iter().map(|m| format!("'{m}'")).collect::<Vec<_>>().join(", ");
            env.db
                .execute_unprepared(&format!(
                    "INSERT INTO proposals (id, org_id, kind, type_key, target_id, vals, refs, origin, slot, fingerprint) \
                     VALUES ('{pid}', {org}, 'case_event', 'event', '{cid}', '{vals}', ARRAY['{cid}', {refs}]::uuid[], \
                             'detector:{kind}@1', 'case_event|{cid}|{kind}-fp', '{kind}-{pid}')"
                ))
                .await
                .unwrap();
            pids.push(pid.to_string());
        }
        let (st, list) = call(&server, "GET", &format!("/api/v1/cases/{cid}/proposals"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{list}");
        let row = |list: &Value, pid: &str| list["results"].as_array().unwrap().iter().find(|p| p["id"] == pid).cloned().unwrap();
        assert_eq!(list["results"].as_array().unwrap().len(), 2);
        assert_eq!(row(&list, &pids[0])["refs"].as_array().unwrap().len(), 2, "{list}");

        let retain = format!("/api/v1/cases/{cid}/proposals/{}/retain", pids[0]);
        let (st, w) = call(&server, "POST", &retain, &env.alice, org, Some(json!({"title": "Truck and badge together"}))).await;
        assert_eq!(st, 200, "{w}");
        assert_eq!(w["events"].as_array().unwrap().len(), 1, "{w}");
        let ev = &w["events"][0];
        assert_eq!(ev["event"]["properties"]["origin"], "detection");
        assert_eq!(ev["event"]["properties"]["location"], json!({"lon": 2.35, "lat": 48.85}));
        assert_eq!(ev["event"]["properties"]["occurred"]["precision"], "range");
        assert_eq!(ev["event"]["source_ref"], format!("proposal:{}", pids[0]));
        // One inbox: the retained detection is an accepted proposal of the case.
        let (st, inbox) = call(&server, "GET", &format!("/api/v1/proposals?status=accepted&object_id={cid}"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{inbox}");
        assert_eq!((inbox["results"][0]["id"].as_str(), inbox["results"][0]["kind"].as_str()), (Some(pids[0].as_str()), Some("case_event")), "{inbox}");
        assert_eq!(inbox["results"][0]["origin"], "detector:co_presence@1");
        assert_eq!(
            attached(&w, "Truck and badge together"),
            vec![("t-07".to_string(), "actor".to_string()), ("b-14".to_string(), "actor".to_string())]
        );
        let (st, again) = call(&server, "POST", &retain, &env.alice, org, Some(json!({"title": "Other title"}))).await;
        assert_eq!(st, 200);
        assert_eq!(again["events"].as_array().unwrap().len(), 1, "retaining twice gives the same event");
        let (st, e) = call(&server, "POST", &format!("/api/v1/cases/{cid}/proposals/{}/reject", pids[0]), &env.alice, org, Some(json!({}))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("case-proposal-stale")), "{e}");

        let reject = format!("/api/v1/cases/{cid}/proposals/{}/reject", pids[1]);
        let (st, p) = call(&server, "POST", &reject, &env.alice, org, Some(json!({"reason": "  parked at the depot  "}))).await;
        assert_eq!(st, 200, "{p}");
        assert_eq!((p["id"].as_str(), p["status"].as_str()), (Some(pids[1].as_str()), Some("rejected")));
        assert_eq!(p["reject_reason"], "parked at the depot");
        let (st, e) = call(&server, "POST", &format!("/api/v1/cases/{cid}/proposals/{}/retain", pids[1]), &env.alice, org, Some(json!({"title": "x"}))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("case-proposal-stale")), "{e}");

        // R1: another org sees nothing; R2: a viewer reads, never reviews.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &format!("/api/v1/cases/{cid}/proposals"), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "GET", &format!("/api/v1/cases/{cid}/proposals"), &env.bob, org, None).await;
        assert_eq!(st, 200);
        for path in [format!("/api/v1/cases/{cid}/detect"), reject] {
            let (st, _) = call(&server, "POST", &path, &env.bob, org, Some(json!({}))).await;
            assert_eq!(st, 403, "{path}");
        }
    })
    .await;
}

/// Imported tracks (cases.md K26, K29, K30): a GPX previewed then
/// imported onto a member serves its track with no telemetry store, the same
/// file twice is one import, a CSV without offset needs a time zone, the
/// detectors see the import (a zone visit and a stop, nothing new on a
/// second run), a viewer cannot import (R2), another org sees nothing (R1).
#[tokio::test]
#[serial]
async fn imported_tracks_feed_the_tracks_and_the_detectors() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, _) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, Some(json!({}))).await;
        assert!(st < 300);
        let case = object(&server, &env.alice, org, "case", "Depot", json!({"status": "open"})).await;
        let cid = case["id"].as_str().unwrap();
        let d1 = device(&server, &env, org, "t-07").await;
        let gate = object(&server, &env.alice, org, "place", "Gate", json!({"zone": {"center": {"lon": 2.0, "lat": 48.003}, "radius_m": 30.0}})).await;
        for o in [d1.as_str(), gate["id"].as_str().unwrap()] {
            let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(json!({"object_id": o}))).await;
            assert_eq!(st, 200, "{w}");
        }
        let (_, w) = call(&server, "GET", &format!("/api/v1/cases/{cid}/workspace"), &env.alice, org, None).await;
        assert_eq!(w["zones"][0]["object"]["title"], "Gate", "{w}");
        // Located members: the zone's centre stands for the place.
        assert_eq!(w["places"][0]["object"]["title"], "Gate", "{w}");
        assert!((w["places"][0]["lat"].as_f64().unwrap() - 48.003).abs() < 1e-9, "{w}");

        // Walks north for 5 min (through the gate), then waits 20 min there.
        let mut pts = String::new();
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-03-01T10:00:00Z").unwrap();
        for s in 0..=1_500i64 {
            let lat = 48.0 + (s.min(300) as f64) * 0.00001;
            let t = (t0 + chrono::Duration::seconds(s)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            pts.push_str(&format!("<trkpt lat=\"{lat}\" lon=\"2.0\"><time>{t}</time></trkpt>"));
        }
        let gpx = format!("<?xml version=\"1.0\"?><gpx version=\"1.1\"><trk><trkseg>{pts}</trkseg></trk></gpx>");
        let path = format!("/api/v1/cases/{cid}/tracks/import");
        let body = |dry: bool| json!({"object_id": d1, "file_name": "t07.gpx", "format": "gpx", "content": gpx, "dry_run": dry});
        let (st, pv) = call(&server, "POST", &path, &env.alice, org, Some(body(true))).await;
        assert_eq!(st, 200, "{pv}");
        assert_eq!((pv["points"].as_u64(), pv["needs_time_zone"].as_bool()), (Some(1_501), Some(false)));
        assert!(pv["import"].is_null());
        let (st, done) = call(&server, "POST", &path, &env.alice, org, Some(body(false))).await;
        assert_eq!(st, 200, "{done}");
        let import_id = done["import"]["id"].as_str().unwrap().to_string();
        let (_, again) = call(&server, "POST", &path, &env.alice, org, Some(body(false))).await;
        assert_eq!(again["import"]["id"], import_id.as_str(), "same file, same import");

        // Local times: previewed as needing a zone, refused without one.
        let csv = |dry: bool| json!({"object_id": d1, "file_name": "t07.csv", "format": "csv", "content": "time,lat,lon\n2026-03-01 11:00:00,48.0,2.0\n", "dry_run": dry});
        let (st, pv) = call(&server, "POST", &path, &env.alice, org, Some(csv(true))).await;
        assert_eq!((st, pv["needs_time_zone"].as_bool()), (200, Some(true)), "{pv}");
        let (st, e) = call(&server, "POST", &path, &env.alice, org, Some(csv(false))).await;
        assert_eq!((st, e["error"].as_str()), (422, Some("track-import-timezone-required")), "{e}");

        let window = json!({"from": "2026-03-01T09:00:00Z", "to": "2026-03-01T12:00:00Z"});
        let (st, t) = call(&server, "GET", &qs(&format!("/api/v1/cases/{cid}/tracks"), &window), &env.alice, org, None).await;
        assert_eq!(st, 200, "{t}");
        assert_eq!(t["available"], true);
        assert_eq!(t["tracks"][0]["raw_points"], 1_501, "{t}");
        // Thresholds of the case: bounded, then used by the detectors.
        let put_case = |min_s: i64| json!({"title": "Depot", "properties": {"status": "open", "stop_min_s": min_s}, "expected_version": case["version"]});
        let (st, e) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{cid}"), &env.alice, org, Some(put_case(5))).await;
        assert_eq!((st, e["errors"]["fields"]["stop_min_s"].as_str()), (400, Some("invalid")), "{e}");
        let (st, e) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{cid}"), &env.alice, org, Some(put_case(600))).await;
        assert_eq!(st, 200, "{e}");
        let (st, d) = call(&server, "POST", &format!("/api/v1/cases/{cid}/detect"), &env.alice, org, Some(window.clone())).await;
        assert_eq!(st, 200, "{d}");
        let (_, list) = call(&server, "GET", &format!("/api/v1/cases/{cid}/proposals"), &env.alice, org, None).await;
        let kinds: Vec<&str> = list["results"].as_array().unwrap().iter().map(|p| p["kind"].as_str().unwrap()).collect();
        assert!(kinds.contains(&"zone") && kinds.contains(&"stop"), "{list}");
        let stop = list["results"].as_array().unwrap().iter().find(|p| p["kind"] == "stop").unwrap();
        assert_eq!(stop["params"]["min_s"], 600, "{stop}");
        let (_, d2) = call(&server, "POST", &format!("/api/v1/cases/{cid}/detect"), &env.alice, org, Some(window.clone())).await;
        assert_eq!(d2["inserted"], 0, "a second run proposes nothing new");

        // K38 log: unavailable without O2 (never invented, O78: a coded 503),
        // private to the org.
        let (st, r) = call(&server, "GET", &format!("/api/v1/cases/{cid}/reads"), &env.alice, org, None).await;
        assert_eq!((st, r["error"].as_str()), (503, Some("case-reads-unavailable")), "{r}");

        // R1 / R2, then the import goes and its track with it.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &format!("/api/v1/cases/{cid}/reads"), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "GET", &format!("/api/v1/cases/{cid}/tracks/imports"), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "POST", &path, &env.bob, org, Some(body(true))).await;
        assert_eq!(st, 403);
        let (st, list) = call(&server, "GET", &format!("/api/v1/cases/{cid}/tracks/imports"), &env.bob, org, None).await;
        assert_eq!((st, list["results"].as_array().map(Vec::len)), (200, Some(1)));
        let (st, _) = call(&server, "DELETE", &format!("/api/v1/cases/{cid}/tracks/imports/{import_id}"), &env.alice, org, None).await;
        assert_eq!(st, 204);
        let (_, t) = call(&server, "GET", &qs(&format!("/api/v1/cases/{cid}/tracks"), &window), &env.alice, org, None).await;
        assert_eq!(t["tracks"], json!([]));
    })
    .await;
}

/// `path?k=v&…` of a flat JSON object: the query of a GET read.
/// Appendix I (D904–D909): a maintenance window on a device followed by
/// its going offline is proposed as a causal chain once the org turns the
/// chains on, once per recomputation; retaining it writes the event with a
/// note citing the hop. Device transitions are journaled by a trigger.
#[tokio::test]
#[serial]
async fn causal_chains_are_proposed_from_typed_signals() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, r) = call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        assert_eq!(st, 200, "{r}");
        let case = object(&server, &env.alice, org, "case", "Cold room 3", json!({"status": "open"})).await;
        let cid = case["id"].as_str().unwrap();
        let dev = device(&server, &env, org, "cr-3").await;
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(json!({"object_id": dev}))).await;
        assert_eq!(st, 200, "{w}");
        let registry: i64 = env
            .db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT id FROM device_registries WHERE device_id = 'cr-3' AND org_id = {org}"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "id")
            .unwrap();

        // The trigger journals the reaper's flips and firmware changes.
        for sql in [
            format!("UPDATE device_registries SET active = true WHERE id = {registry}"),
            format!("UPDATE device_registries SET active = false WHERE id = {registry}"),
            format!("UPDATE device_registries SET fw_version = '1.0' WHERE id = {registry}"),
            format!("UPDATE device_registries SET fw_version = '1.1' WHERE id = {registry}"),
        ] {
            env.db.execute_unprepared(&sql).await.unwrap();
        }
        let kinds: Vec<String> = env
            .db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT kind FROM device_events WHERE device_registry_id = {registry} ORDER BY id"),
            ))
            .await
            .unwrap()
            .iter()
            .map(|r| r.try_get("", "kind").unwrap())
            .collect();
        assert_eq!(kinds, vec!["online", "offline", "firmware"]);

        // A maintenance window at 14:00, the device offline at 14:30.
        let (st, r) = call(&server, "POST", "/api/v1/time-ranges", &env.alice, org, Some(json!({
            "scope_kind": "object", "scope_id": dev, "label": "Defrost service", "category": "maintenance",
            "planned_start": "2026-10-10T14:00:00Z", "planned_end": "2026-10-10T15:00:00Z"
        }))).await;
        assert_eq!(st, 201, "{r}");
        env.db
            .execute_unprepared(&format!(
                "INSERT INTO device_events (org_id, device_registry_id, at, kind) \
                 VALUES ({org}, {registry}, '2026-10-10T14:30:00Z', 'offline')"
            ))
            .await
            .unwrap();
        let window = json!({"from": "2026-10-10T13:00:00Z", "to": "2026-10-10T16:00:00Z"});
        let detect_path = format!("/api/v1/cases/{cid}/detect");
        let detect = || call(&server, "POST", &detect_path, &env.alice, org, Some(window.clone()));
        let chains = || async {
            let (st, list) = call(&server, "GET", &format!("/api/v1/cases/{cid}/proposals"), &env.alice, org, None).await;
            assert_eq!(st, 200, "{list}");
            list["results"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["detector"] == "causal_chain@1")
                .cloned()
                .collect::<Vec<_>>()
        };

        // Off by default (D909): nothing proposed.
        let (st, d) = detect().await;
        assert_eq!(st, 200, "{d}");
        assert!(chains().await.is_empty());

        let (st, r) = call(&server, "PATCH", "/api/v1/ontology/packs/maintenance/settings", &env.alice, org,
            Some(json!({"values": {"causal_chains_enabled": true}}))).await;
        assert_eq!(st, 200, "{r}");
        let (st, d) = detect().await;
        assert_eq!(st, 200, "{d}");
        let found = chains().await;
        assert_eq!(found.len(), 1, "{found:?}");
        let p = &found[0];
        assert_eq!(p["kind"], "causal_chain");
        let hop = &p["payload"]["hops"][0];
        assert_eq!(hop["cause"]["kind"], "range.maintenance");
        assert_eq!(hop["effect"]["kind"], "device.offline");
        assert_eq!(hop["gap_s"], 30 * 60);
        assert!(p["payload"]["lift"].as_f64().unwrap() >= 2.0, "{p}");
        // A recomputation proposes nothing new.
        let (_, d) = detect().await;
        assert_eq!(d["inserted"], 0, "{d}");

        // Retain: an event with the device and a note citing the hop.
        let pid = p["id"].as_str().unwrap();
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/proposals/{pid}/retain"), &env.alice, org,
            Some(json!({"title": "Chain: defrost service → offline"}))).await;
        assert_eq!(st, 200, "{w}");
        let ev = w["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["event"]["title"] == "Chain: defrost service → offline")
            .cloned()
            .unwrap();
        let note = ev["event"]["properties"]["note"].as_str().unwrap();
        assert!(note.contains("range.maintenance → device.offline: 30 min before"), "{note}");
        assert!(note.contains("A lead, not a fact."), "{note}");
        assert_eq!(attached(&w, "Chain: defrost service → offline"), vec![("cr-3".to_string(), "context".to_string())]);

    })
    .await;
}

fn qs(path: &str, body: &Value) -> String {
    let pairs: Vec<String> = body
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            let v = v
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string());
            format!("{k}={}", v.replace('+', "%2B"))
        })
        .collect();
    format!("{path}?{}", pairs.join("&"))
}

/// `fuzzy_time` value of an exact instant.
fn instant(t: &str) -> Value {
    json!({"from": t, "to": t, "precision": "instant"})
}

/// Titles of the attachments of the workspace event titled `event`.
fn attached(w: &Value, event: &str) -> Vec<(String, String)> {
    w["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"]["title"] == event)
        .flat_map(|e| e["attachments"].as_array().unwrap().iter())
        .map(|a| {
            (
                a["object"]["title"].as_str().unwrap().to_string(),
                a["role"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn undated(w: &Value) -> Vec<String> {
    let mut t: Vec<String> = w["undated"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["title"].as_str().unwrap().to_string())
        .collect();
    t.sort();
    t
}

/// Case workspace (cases.md K20–K22): events created with their
/// first attachments in one gesture, roles defaulting by type and closed,
/// undated pieces, detaching keeps a piece in the case, removing an event
/// keeps its pieces; signals leave the workspace's own operations out;
/// another org never sees it (R1); a viewer reads but never writes (R2).
#[tokio::test]
#[serial]
async fn case_workspace_events_attachments_and_signals() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({"type_key": "case", "title": "P-12", "properties": {}}))).await;
        assert_eq!((st, e["errors"]["fields"]["status"].as_str()), (400, Some("required")), "{e}");
        let case = object(&server, &env.alice, org, "case", "Low pressure P-12", json!({"status": "open", "question": "Why?"})).await;
        let cid = case["id"].as_str().unwrap().to_string();
        let d1 = device(&server, &env, org, "c47").await;
        let d2 = device(&server, &env, org, "c88").await;
        let note = object(&server, &env.alice, org, "note", "Valve left closed?", json!({"body": "To check"})).await;
        let url = |p: &str| format!("/api/v1/cases/{cid}/{p}");

        let (st, w) = call(&server, "POST", &url("events"), &env.alice, org, Some(json!({
            "title": "High pressure alarm", "occurred": instant("2026-10-10T14:32:00Z"),
            "attach": [{"object_id": d1}, {"object_id": note["id"]}]
        }))).await;
        assert_eq!(st, 201, "{w}");
        assert_eq!(attached(&w, "High pressure alarm"), vec![("c47".into(), "evidence".into()), ("Valve left closed?".into(), "hypothesis".into())], "{w}");
        let ev = w["events"][0]["event"]["id"].as_str().unwrap().to_string();
        assert_eq!(w["events"][0]["event"]["properties"]["origin"], "manual");
        // An attachment role is a closed list; an event of another case is refused.
        let (st, _) = call(&server, "POST", &url("attach"), &env.alice, org, Some(json!({"event_id": ev, "object_id": d2, "role": "suspect"}))).await;
        assert_eq!(st, 400);
        let (st, _) = call(&server, "POST", &url("attach"), &env.alice, org, Some(json!({"event_id": d1, "object_id": d2}))).await;
        assert_eq!(st, 400);

        // Undated, then dated: it leaves the undated pieces; attaching twice is a no-op.
        let (st, w) = call(&server, "POST", &url("attach"), &env.alice, org, Some(json!({"object_id": d2}))).await;
        assert_eq!((st, undated(&w)), (200, vec!["c88".to_string()]), "{w}");
        for _ in 0..2 {
            let (st, w) = call(&server, "POST", &url("attach"), &env.alice, org, Some(json!({"event_id": ev, "object_id": d2, "role": "context", "detail": "downstream sensor"}))).await;
            assert_eq!(st, 200, "{w}");
            assert!(undated(&w).is_empty(), "{w}");
            assert_eq!(attached(&w, "High pressure alarm").len(), 3, "{w}");
        }
        // Another role: the attachment changes, still one.
        let (st, w) = call(&server, "POST", &url("attach"), &env.alice, org, Some(json!({"event_id": ev, "object_id": d2, "role": "evidence"}))).await;
        assert_eq!(st, 200, "{w}");
        let a = w["events"][0]["attachments"].as_array().unwrap().iter().find(|a| a["object"]["title"] == "c88").unwrap().clone();
        assert_eq!((a["role"].as_str(), a["detail"].as_str()), (Some("evidence"), Some("downstream sensor")), "{w}");
        assert_eq!(attached(&w, "High pressure alarm").len(), 3, "{w}");
        // Detached from the event, it stays in the case, undated.
        let (st, w) = call(&server, "POST", &url("detach"), &env.alice, org, Some(json!({"event_id": ev, "object_id": d2}))).await;
        assert_eq!((st, undated(&w)), (200, vec!["c88".to_string()]), "{w}");
        // Undated then attached, removed from the case: gone, not back to undated.
        let (st, _) = call(&server, "POST", &url("attach"), &env.alice, org, Some(json!({"event_id": ev, "object_id": d2}))).await;
        assert_eq!(st, 200);
        let (st, w) = call(&server, "POST", &url("detach"), &env.alice, org, Some(json!({"object_id": d2}))).await;
        assert_eq!((st, undated(&w)), (200, Vec::<String>::new()), "{w}");
        assert_eq!(attached(&w, "High pressure alarm").len(), 2, "{w}");
        let (st, w) = call(&server, "POST", &url("attach"), &env.alice, org, Some(json!({"object_id": d2}))).await;
        assert_eq!((st, undated(&w)), (200, vec!["c88".to_string()]), "{w}");

        // Signals: a link among members is one, the workspace's own links are not.
        let (st, lt) = call(&server, "POST", "/api/v1/ontology/link-types", &env.alice, org, Some(json!({"key": "feeds", "name": "feeds", "from_types": ["device"], "to_types": ["device"]}))).await;
        assert_eq!(st, 201, "{lt}");
        let (st, l) = link(&server, &env.alice, org, json!({"link_type": "feeds", "source_id": d1, "target_id": d2})).await;
        assert_eq!(st, 201, "{l}");
        let around_now = json!({"from": (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339(), "to": (chrono::Utc::now() + chrono::Duration::minutes(1)).to_rfc3339()});
        let (st, sig) = call(&server, "GET", &qs(&url("signals"), &around_now), &env.alice, org, None).await;
        assert_eq!(st, 200, "{sig}");
        let kinds: Vec<&str> = sig["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "link_open").map(|i| i["link"]["link_type"].as_str().unwrap()).collect();
        assert_eq!(kinds, vec!["feeds"], "{sig}");
        // Default window: around the events.
        let (st, sig) = call(&server, "GET", &url("signals"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{sig}");
        assert!(sig["from"].as_str().unwrap().starts_with("2026-10-10T13:32:00"), "{sig}");

        // Removing the event: its pieces stay in the case, undated.
        let (st, w) = call(&server, "POST", &url("detach"), &env.alice, org, Some(json!({"object_id": ev}))).await;
        assert_eq!(st, 200, "{w}");
        assert!(w["events"].as_array().unwrap().is_empty(), "{w}");
        assert_eq!(undated(&w), vec!["Valve left closed?".to_string(), "c47".into(), "c88".into()], "{w}");

        // Bad window, not a case, another org.
        let (st, _) = call(&server, "GET", &qs(&url("signals"), &json!({"from": "2026-10-02T00:00:00Z", "to": "2026-10-01T00:00:00Z"})), &env.alice, org, None).await;
        assert_eq!(st, 400);
        let (st, _) = call(&server, "GET", &format!("/api/v1/cases/{d1}/workspace"), &env.alice, org, None).await;
        assert_eq!(st, 404);
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &url("workspace"), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "POST", &url("attach"), &env.bob, org_b, Some(json!({"object_id": d1}))).await;
        assert_eq!(st, 404);

        // Viewer: reads the workspace, cannot attach nor create an event.
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "GET", &url("workspace"), &env.bob, org, None).await;
        assert_eq!(st, 200);
        let (st, _) = call(&server, "POST", &url("attach"), &env.bob, org, Some(json!({"object_id": d1}))).await;
        assert_eq!(st, 403);
        let (st, _) = call(&server, "POST", &url("events"), &env.bob, org, Some(json!({"title": "x", "occurred": instant("2026-10-10T14:00:00Z")}))).await;
        assert_eq!(st, 403);
        let (st, _) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{cid}"), &env.bob, org, Some(json!({"title": "x", "properties": {"status": "concluded"}, "expected_version": 1}))).await;
        assert_eq!(st, 403);
    })
    .await;
}

/// Opening a case from an alert (cases.md K20): its first event is
/// the alert at its instant, the flow that raised it attached as source,
/// its neighbours then as context; a range scoped on a member is a signal;
/// another org's flow adds nothing (R1); a viewer cannot open a case (R2).
#[tokio::test]
#[serial]
async fn case_opened_from_an_alert() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let flow = |org: i64, name: &str| format!("INSERT INTO flows (name, status, org_id) VALUES ('{name}', 'draft', {org}) RETURNING id");
        let row = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, flow(org, "pressure watch"))).await.unwrap().unwrap();
        let flow_id: i64 = row.try_get("", "id").unwrap();
        let (st, f) = call(&server, "GET", &format!("/api/v1/ontology/resolve/flow/{flow_id}"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{f}");
        let d1 = device(&server, &env, org, "p12-sensor").await;
        let (st, e) = call(&server, "POST", "/api/v1/ontology/link-types", &env.alice, org, Some(json!({"key": "drives", "name": "drives", "from_types": ["flow"], "to_types": ["device"]}))).await;
        assert_eq!(st, 201, "{e}");
        let (st, e) = link(&server, &env.alice, org, json!({"link_type": "drives", "source_id": f["id"], "target_id": d1, "valid_from": "2026-10-01T00:00:00Z"})).await;
        assert_eq!(st, 201, "{e}");

        for bad in [
            json!({"title": "x", "from": {"kind": "rumour", "at": "2026-10-03T10:02:00Z"}}),
            json!({"title": "x", "from": {"kind": "notification", "at": "yesterday"}}),
            json!({"title": "", "from": {"kind": "notification", "at": "2026-10-03T10:02:00Z"}}),
        ] {
            let (st, e) = call(&server, "POST", "/api/v1/cases", &env.alice, org, Some(bad)).await;
            assert_eq!(st, 400, "{e}");
        }

        let (st, c) = call(&server, "POST", "/api/v1/cases", &env.alice, org, Some(json!({
            "title": "Low pressure P-12",
            "from": {"kind": "notification", "at": "2026-10-03T12:02:00+02:00", "flow_id": flow_id}
        }))).await;
        assert_eq!(st, 201, "{c}");
        let cid = c["id"].as_str().unwrap().to_string();
        let (_, w) = call(&server, "GET", &format!("/api/v1/cases/{cid}/workspace"), &env.alice, org, None).await;
        let ev = &w["events"][0]["event"];
        assert_eq!(ev["properties"]["occurred"], instant("2026-10-03T10:02:00Z"), "{w}");
        assert_eq!(ev["properties"]["origin"], "signal");
        assert_eq!(attached(&w, "Low pressure P-12"), vec![("pressure watch".into(), "source".into()), ("p12-sensor".into(), "context".into())], "{w}");

        // A shift on the sensor around the alert: a signal of the case.
        let (st, r) = call(&server, "POST", "/api/v1/time-ranges", &env.alice, org, Some(json!({
            "scope_kind": "object", "scope_id": d1, "label": "Night shift",
            "planned_start": "2026-10-03T06:00:00Z", "planned_end": "2026-10-03T14:00:00Z"
        }))).await;
        assert_eq!(st, 201, "{r}");
        let (st, sig) = call(&server, "GET", &format!("/api/v1/cases/{cid}/signals"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{sig}");
        let range = sig["items"].as_array().unwrap().iter().find(|i| i["kind"] == "range").expect("range item");
        assert_eq!(range["range"]["label"], "Night shift");
        assert_eq!(range["lane"].as_str(), Some(d1.as_str()));

        // Another org's flow adds nothing; a viewer cannot open a case.
        let org_b = personal_org(&server, &env.bob).await;
        let row = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, flow(org_b, "foreign"))).await.unwrap().unwrap();
        let foreign: i64 = row.try_get("", "id").unwrap();
        let (st, c) = call(&server, "POST", "/api/v1/cases", &env.alice, org, Some(json!({
            "title": "Foreign", "from": {"kind": "event", "at": "2026-10-03T10:02:00Z", "flow_id": foreign}
        }))).await;
        assert_eq!(st, 201, "{c}");
        let (_, w) = call(&server, "GET", &format!("/api/v1/cases/{}/workspace", c["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert!(attached(&w, "Foreign").is_empty(), "{w}");
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "POST", "/api/v1/cases", &env.bob, org, Some(json!({"title": "nope"}))).await;
        assert_eq!(st, 403);
    })
    .await;
}

/// Sub-cases (cases.md GS16, GS17): opened under a case of the
/// org, they take its legal basis; the parent lists them with the members
/// they share, the sub-case lists its parents; a parent from another org
/// or that is not a case is refused (R1); a viewer cannot open one (R2).
#[tokio::test]
#[serial]
async fn sub_cases_nest_under_their_parent() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let root = object(
            &server,
            &env.alice,
            org,
            "case",
            "Media",
            json!({"status": "open", "legal_basis": "public interest"}),
        )
        .await;
        let rid = root["id"].as_str().unwrap().to_string();
        let (st, mid) = call(
            &server,
            "POST",
            "/api/v1/cases",
            &env.alice,
            org,
            Some(json!({"title": "Ownership", "parent_id": rid})),
        )
        .await;
        assert_eq!(st, 201, "{mid}");
        assert_eq!(mid["properties"]["legal_basis"], "public interest", "{mid}");
        let mid_id = mid["id"].as_str().unwrap().to_string();
        let (st, leaf) = call(
            &server,
            "POST",
            "/api/v1/cases",
            &env.alice,
            org,
            Some(json!({"title": "Group B", "parent_id": mid_id})),
        )
        .await;
        assert_eq!(st, 201, "{leaf}");
        let leaf_id = leaf["id"].as_str().unwrap().to_string();

        let shared = device(&server, &env, org, "shared-one").await;
        let own = device(&server, &env, org, "own-one").await;
        for (cid, o) in [(&mid_id, &shared), (&leaf_id, &shared), (&leaf_id, &own)] {
            let (st, w) = call(
                &server,
                "POST",
                &format!("/api/v1/cases/{cid}/attach"),
                &env.alice,
                org,
                Some(json!({"object_id": o})),
            )
            .await;
            assert_eq!(st, 200, "{w}");
        }
        let (st, w) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{mid_id}/workspace"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{w}");
        assert_eq!(w["parents"][0]["id"], rid.as_str(), "{w}");
        assert_eq!(w["children"].as_array().unwrap().len(), 1, "{w}");
        assert_eq!(w["children"][0]["case"]["id"], leaf_id.as_str());
        assert_eq!(w["children"][0]["members"], 2);
        assert_eq!(w["children"][0]["shared"], json!([shared]));
        let (_, w) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{leaf_id}/workspace"),
            &env.alice,
            org,
            None,
        )
        .await;
        let parents: Vec<&str> = w["parents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["title"].as_str().unwrap())
            .collect();
        assert_eq!(parents, vec!["Ownership", "Media"], "{w}");

        // Not a case, not a uuid, another org's case: refused on `parent_id`.
        let org_b = personal_org(&server, &env.bob).await;
        let foreign = object(
            &server,
            &env.bob,
            org_b,
            "case",
            "Elsewhere",
            json!({"status": "open"}),
        )
        .await;
        for bad in [json!(shared), json!("nope"), foreign["id"].clone()] {
            let (st, e) = call(
                &server,
                "POST",
                "/api/v1/cases",
                &env.alice,
                org,
                Some(json!({"title": "x", "parent_id": bad})),
            )
            .await;
            assert_eq!(st, 400, "{e}");
            assert!(e.to_string().contains("parent_id"), "{e}");
        }
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "viewer",
        )
        .await;
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/cases",
            &env.bob,
            org,
            Some(json!({"title": "nope", "parent_id": rid})),
        )
        .await;
        assert_eq!(st, 403);
    })
    .await;
}

/// Investigation pack (cases.md K5, K7, K38): approximate
/// dates are validated; a person joins a case only once its processing
/// basis is declared; a claim becomes corroborated only with two pieces of
/// distinct origins.
/// cases.md K54–K56: an event with an amount and payer/payee
/// attachments is a payment; money and shares are validated server-side.
#[tokio::test]
#[serial]
async fn case_payments_and_ownership_shares() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let case = object(&server, &env.alice, org, "case", "Grants", json!({"status": "open", "legal_basis": "public interest"})).await;
        let cid = case["id"].as_str().unwrap();
        let day = json!({"from": "2025-03-01T00:00:00Z", "to": "2025-03-01T23:59:59Z", "precision": "day"});
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/events"), &env.alice, org, Some(json!({"title": "Grant paid", "occurred": day}))).await;
        assert_eq!(st, 201, "{w}");
        let ev = w["events"][0]["event"].clone();
        let eid = ev["id"].as_str().unwrap();
        let put = |amount: serde_json::Value, v: &serde_json::Value| json!({
            "title": "Grant paid", "properties": {"occurred": day, "amount": amount}, "expected_version": v
        });
        let (st, e) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{eid}"), &env.alice, org, Some(put(json!({"amount": 1000, "currency": "euro"}), &ev["version"]))).await;
        assert_eq!((st, e["errors"]["fields"]["amount"].as_str()), (400, Some("invalid")), "{e}");
        let (st, e) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{eid}"), &env.alice, org, Some(put(json!({"amount": 1000, "currency": "EUR"}), &ev["version"]))).await;
        assert_eq!(st, 200, "{e}");
        let state = object(&server, &env.alice, org, "organization", "Ministry", json!({"kind": "public_body"})).await;
        let assoc = object(&server, &env.alice, org, "organization", "Association", json!({"kind": "association"})).await;
        for (o, role) in [(&state, "payer"), (&assoc, "payee")] {
            let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(json!({"event_id": eid, "object_id": o["id"], "role": role}))).await;
            assert_eq!(st, 200, "{w}");
        }
        let (st, w) = call(&server, "GET", &format!("/api/v1/cases/{cid}/workspace"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{w}");
        let e = &w["events"][0];
        assert_eq!(e["event"]["properties"]["amount"]["currency"], "EUR", "{w}");
        let mut roles: Vec<&str> = e["attachments"].as_array().unwrap().iter().filter_map(|a| a["role"].as_str()).collect();
        roles.sort();
        assert_eq!(roles, ["payee", "payer"]);

        // K56: `owns` carries a share in percent, 0..=100.
        let person = object(&server, &env.alice, org, "person", "Owner", json!({})).await;
        let link = |share: f64| json!({"link_type": "owns", "source_id": person["id"], "target_id": assoc["id"], "attributes": {"share": share}});
        let (st, e) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(150.0))).await;
        assert_eq!(st, 400, "{e}");
        let (st, l) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(60.0))).await;
        assert!(st < 300, "{l}");
        // Viewer cannot write (R2).
        let (st, _) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.bob, org, Some(json!({"event_id": eid, "object_id": person["id"], "role": "payer"}))).await;
        assert!(st == 403 || st == 404, "{st}");
    })
    .await;
}

/// Media coverage pack (D190, 2026-10-18): installing it installs the
/// Investigation pack it builds on; outlets, staff and sourced funding.
#[tokio::test]
#[serial]
async fn media_coverage_pack_requires_investigation() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/media_coverage/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let (_, packs) = call(&server, "GET", "/api/v1/ontology/packs?limit=100", &env.alice, org, None).await;
        let installed: Vec<&str> = packs["results"].as_array().unwrap().iter()
            .filter(|p| !p["installed_version"].is_null())
            .filter_map(|p| p["key"].as_str())
            .collect();
        assert!(installed.contains(&"investigation") && installed.contains(&"media_coverage"), "{packs}");
        let outlet = object(&server, &env.alice, org, "media", "Radio One", json!({"medium": "radio"})).await;
        let host = object(&server, &env.alice, org, "person", "Host", json!({"wikidata": "Q42"})).await;
        let state = object(&server, &env.alice, org, "organization", "Treasury", json!({"kind": "public_body"})).await;
        let (st, l) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(json!({
            "link_type": "staffs", "source_id": outlet["id"], "target_id": host["id"],
            "attributes": {"position": "morning host", "source": "https://example.org", "retrieved_on": "2026-10-18"}
        }))).await;
        assert!(st < 300, "{l}");
        let (st, l) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(json!({
            "link_type": "finances", "source_id": state["id"], "target_id": outlet["id"],
            "attributes": {"amount": 1000000, "currency": "GBP", "year": 2025, "source": "https://example.org"}
        }))).await;
        assert!(st < 300, "{l}");
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({
            "type_key": "media", "title": "Bad", "properties": {"medium": "carrier pigeon"}
        }))).await;
        assert_eq!(st, 400, "{e}");
    })
    .await;
}

/// A link may be written closed (`valid_to`, 2026-10-18): a past term sits
/// beside the open link of the same pair, which stays unique.
#[tokio::test]
#[serial]
async fn closed_link_is_history_beside_the_open_one() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/investigation/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(st < 300, "{p}");
        let employer = object(&server, &env.alice, org, "organization", "Radio", json!({})).await;
        let host = object(&server, &env.alice, org, "person", "Host", json!({})).await;
        let link = |from: &str, to: Option<&str>| {
            json!({"link_type": "employs", "source_id": employer["id"], "target_id": host["id"],
                   "valid_from": from, "valid_to": to})
        };
        let (st, l) = call(
            &server,
            "POST",
            "/api/v1/ontology/links",
            &env.alice,
            org,
            Some(link("2024-09-01T00:00:00Z", None)),
        )
        .await;
        assert!(st < 300, "{l}");
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/ontology/links",
            &env.alice,
            org,
            Some(link("2020-09-01T00:00:00Z", None)),
        )
        .await;
        assert_eq!(st, 409, "a second open link of the pair: {e}");
        let (st, h) = call(
            &server,
            "POST",
            "/api/v1/ontology/links",
            &env.alice,
            org,
            Some(link("2014-09-01T00:00:00Z", Some("2019-06-30T00:00:00Z"))),
        )
        .await;
        assert!(st < 300, "{h}");
        assert_eq!(h["valid_to"], "2019-06-30T00:00:00+00:00", "{h}");
        for bad in [
            link("2019-01-01T00:00:00Z", Some("2018-01-01T00:00:00Z")),
            link("2019-01-01T00:00:00Z", Some("2999-01-01T00:00:00Z")),
        ] {
            let (st, e) = call(
                &server,
                "POST",
                "/api/v1/ontology/links",
                &env.alice,
                org,
                Some(bad),
            )
            .await;
            assert_eq!(
                (st, e["errors"]["fields"]["valid_to"].as_str()),
                (400, Some("invalid")),
                "{e}"
            );
        }
        let hid = host["id"].as_str().unwrap();
        let (st, all) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{hid}/links?history=true"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{all}");
        let mut terms: Vec<bool> = all["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["valid_to"].is_null())
            .collect();
        terms.sort();
        assert_eq!(terms, [false, true], "one past term, one open: {all}");
        // Viewer cannot write (R2).
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/links",
            &env.bob,
            org,
            Some(link("2010-01-01T00:00:00Z", Some("2011-01-01T00:00:00Z"))),
        )
        .await;
        assert!(st == 403 || st == 404, "{st}");
    })
    .await;
}

/// A link's attributes can be corrected after the fact, history included
/// (2026-10-18): a second source added; ends and validity stay.
#[tokio::test]
#[serial]
async fn link_attributes_update_in_place() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/investigation/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(st < 300, "{p}");
        let employer = object(&server, &env.alice, org, "organization", "Radio", json!({})).await;
        let host = object(&server, &env.alice, org, "person", "Host", json!({})).await;
        let (st, l) = call(
            &server,
            "POST",
            "/api/v1/ontology/links",
            &env.alice,
            org,
            Some(
                json!({"link_type": "employs", "source_id": employer["id"], "target_id": host["id"],
                        "attributes": {"position": "host"},
                        "valid_from": "2014-09-01T00:00:00Z", "valid_to": "2019-06-30T00:00:00Z"}),
            ),
        )
        .await;
        assert!(st < 300, "{l}");
        let url = |l: &Value| {
            let revision = l["revision"].as_str().unwrap();
            format!(
                "/api/v1/ontology/links/{}?expected_revision={revision}",
                l["id"]
            )
        };
        let attrs = json!({"position": "host", "note": "also https://example.org/2"});
        let (st, u) = call(
            &server,
            "PUT",
            &url(&l),
            &env.alice,
            org,
            Some(json!({"attributes": attrs})),
        )
        .await;
        assert_eq!(st, 200, "{u}");
        assert_eq!(u["attributes"], attrs, "{u}");
        assert_eq!(u["valid_to"], l["valid_to"], "validity stays: {u}");
        let (st, e) = call(
            &server,
            "PUT",
            &url(&u),
            &env.alice,
            org,
            Some(json!({"attributes": {"nope": 1}})),
        )
        .await;
        assert_eq!(st, 400, "unknown attribute: {e}");
        let (st, _) = call(
            &server,
            "PUT",
            &url(&u),
            &env.bob,
            org,
            Some(json!({"attributes": {}})),
        )
        .await;
        assert!(st == 403 || st == 404, "{st}");
    })
    .await;
}

/// A pack upgrade keeps what the org added to its types (2026-10-18): a
/// property, a link attribute and a source type added locally survive a
/// newer version of the pack, which still wins on what it declares.
#[tokio::test]
#[serial]
async fn pack_upgrade_keeps_org_additions() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/investigation/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(st < 300, "{p}");
        let (st, t) = call(
            &server,
            "GET",
            "/api/v1/ontology/types/person",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{t}");
        let mut def = t["def"].clone();
        def["properties"]
            .as_array_mut()
            .unwrap()
            .push(json!({"key": "local_id", "name": "Local id", "kind": "text", "max_len": 32}));
        let (st, e) = call(
            &server,
            "PUT",
            "/api/v1/ontology/types/person",
            &env.alice,
            org,
            Some(json!({"def": def, "expected_version": t["version"]})),
        )
        .await;
        assert_eq!(st, 200, "{e}");
        let (st, l) = call(
            &server,
            "GET",
            "/api/v1/ontology/link-types?limit=100",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{l}");
        let employs = l["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["def"]["key"] == "employs")
            .unwrap()
            .clone();
        let mut def = employs["def"].clone();
        def["attributes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"key": "local_ref", "name": "Local ref", "kind": "text", "max_len": 255}));
        def["from_types"]
            .as_array_mut()
            .unwrap()
            .push(json!("place"));
        let (st, e) = call(
            &server,
            "PUT",
            "/api/v1/ontology/link-types/employs",
            &env.alice,
            org,
            Some(json!({"def": def, "expected_version": employs["version"]})),
        )
        .await;
        assert_eq!(st, 200, "{e}");

        let yaml: String = include_str!("../packs/investigation.yaml")
            .lines()
            .map(|l| {
                if l.starts_with("version: ") {
                    "version: \"99.0.0\""
                } else {
                    l
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let res = server
            .post("/api/v1/ontology/import")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .bytes(yaml.into_bytes().into())
            .await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());

        let (_, t) = call(
            &server,
            "GET",
            "/api/v1/ontology/types/person",
            &env.alice,
            org,
            None,
        )
        .await;
        let props: Vec<&str> = t["def"]["properties"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["key"].as_str())
            .collect();
        assert!(
            props.contains(&"birth_date") && props.contains(&"local_id"),
            "{t}"
        );
        let (_, l) = call(
            &server,
            "GET",
            "/api/v1/ontology/link-types?limit=100",
            &env.alice,
            org,
            None,
        )
        .await;
        let employs = &l["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["def"]["key"] == "employs")
            .unwrap()["def"];
        let attrs: Vec<&str> = employs["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["key"].as_str())
            .collect();
        assert!(
            attrs.contains(&"position") && attrs.contains(&"local_ref"),
            "{employs}"
        );
        assert_eq!(
            employs["from_types"],
            json!(["organization", "place"]),
            "{employs}"
        );
        object(
            &server,
            &env.alice,
            org,
            "person",
            "Sourced",
            json!({"local_id": "Q1"}),
        )
        .await;
    })
    .await;
}

#[tokio::test]
#[serial]
async fn pack_upgrade_retires_a_dropped_property_unless_it_holds_values() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/investigation/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(st < 300, "{p}");
        // `role_label` holds a value, `wikidata` none: the next version drops both.
        object(
            &server,
            &env.alice,
            org,
            "person",
            "Held",
            json!({"role_label": "Chair"}),
        )
        .await;
        let yaml: String = include_str!("../packs/investigation.yaml")
            .lines()
            .filter(|l| {
                !(l.contains("{ key: role_label,")
                    || (l.contains("{ key: wikidata,") && !l.contains("unique: true"))
                    || l.contains("on: link, key: drives, weight: weak"))
            })
            .map(|l| {
                if l.starts_with("version: ") {
                    "version: \"99.0.0\""
                } else {
                    l
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let res = server
            .post("/api/v1/ontology/import")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .bytes(yaml.into_bytes().into())
            .await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let view: Value = res.json();
        assert_eq!(view["retired"], json!(["person.role_label"]), "{view}");
        let (_, t) = call(
            &server,
            "GET",
            "/api/v1/ontology/types/person",
            &env.alice,
            org,
            None,
        )
        .await;
        let props: Vec<&str> = t["def"]["properties"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["key"].as_str())
            .collect();
        assert!(
            props.contains(&"role_label")
                && !props.contains(&"wikidata")
                && props.contains(&"birth_date"),
            "{t}"
        );
        // A clue it no longer ships goes too: it would still weigh.
        let clues = t["def"]["clues"].to_string();
        assert!(
            clues.contains("holds_document") && !clues.contains("drives"),
            "{clues}"
        );
    })
    .await;
}

/// The same rule for a property a pack extension (D306) no longer ships: kept
/// (still the pack's) when it holds values, else dropped.
#[tokio::test]
#[serial]
async fn pack_upgrade_retires_a_dropped_extension_property_unless_it_holds_values() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/companies/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(st < 300, "{p}");
        object(
            &server,
            &env.alice,
            org,
            "organization",
            "Held",
            json!({"lei": "529900T8BM49AURSDO55"}),
        )
        .await;
        let yaml: String = include_str!("../packs/companies.yaml")
            .lines()
            .filter(|l| !(l.contains("{ key: lei,") || l.contains("{ key: activity_code,")))
            .map(|l| {
                if l.starts_with("version: ") {
                    "version: \"99.0.0\""
                } else {
                    l
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let res = server
            .post("/api/v1/ontology/import")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .bytes(yaml.into_bytes().into())
            .await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let view: Value = res.json();
        assert_eq!(view["retired"], json!(["organization.lei"]), "{view}");
        let (_, t) = call(
            &server,
            "GET",
            "/api/v1/ontology/types/organization",
            &env.alice,
            org,
            None,
        )
        .await;
        let props = t["def"]["properties"].as_array().unwrap();
        let lei = props.iter().find(|p| p["key"] == "lei").expect("lei kept");
        assert_eq!(lei["pack"], "companies", "{lei}");
        assert!(!props.iter().any(|p| p["key"] == "activity_code"), "{t}");
        assert!(props.iter().any(|p| p["key"] == "country"), "{t}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn gallery_depicts_a_model_and_its_poses() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        // D231: a GLB is a 3D model; its content is checked, not its name.
        let upload = |name: &'static str, body: &'static [u8]| {
            server
                .post(&format!("/api/v1/media?filename={name}"))
                .add_header("Authorization", format!("Bearer {}", env.alice))
                .add_header("X-Org-Id", org.to_string())
                .add_header("Content-Type", "application/octet-stream")
                .bytes(body.into())
        };
        let res = upload("robot.glb", b"glTF\x01\0\0\0\x0c\0\0\0").await;
        assert_eq!(res.status_code().as_u16(), 400);
        let res = upload("robot.glb", b"glTF\x02\0\0\0\x0c\0\0\0").await;
        assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
        let media: Value = res.json();
        assert_eq!(media["kind"], "mesh");
        let (st, m) = call(&server, "GET", &format!("/api/v1/ontology/resolve/media_asset/{}", media["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!(st, 200, "{m}");
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let hero = object(&server, &env.alice, org, "person", "Hero", json!({})).await;
        let link = |attrs: Value| json!({"link_type": "depicts", "source_id": m["id"], "target_id": hero["id"], "attributes": attrs});
        let (st, l) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(json!({"role": "model"})))).await;
        assert!(st < 300, "{l}");
        // A pose is quaternions by bone; anything else is refused.
        let bad = json!({"role": "pose", "name": "sitting", "pose": "{\"hip\": [0, 0, 1]}", "model": m["id"]});
        let (st, e) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(bad))).await;
        assert_eq!(st, 400, "{e}");
        let (st, e) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(json!({"role": "cover"})))).await;
        assert_eq!(st, 400, "{e}");
        // Viewer cannot write (R2).
        let (st, _) = call(&server, "POST", "/api/v1/ontology/links", &env.bob, org, Some(link(json!({"role": "model"})))).await;
        assert!(st == 403 || st == 404, "{st}");
        let (st, links) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/links", hero["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!(st, 200, "{links}");
        let depicts: Vec<&Value> = links["results"].as_array().unwrap().iter().filter(|l| l["link_type"] == "depicts").collect();
        assert_eq!(depicts.len(), 1, "{links}");
        assert_eq!(depicts[0]["attributes"]["role"], "model");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn gallery_main_image_is_one_per_object_and_masked() {
    with_app(|server, env| async move {
        use base64::Engine;
        let org = personal_org(&server, &env.alice).await;
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
            .unwrap();
        let mut medias = Vec::new();
        for name in ["front", "side"] {
            let res = server
                .post(&format!("/api/v1/media?name={name}&filename={name}.png&content_type=image%2Fpng"))
                .add_header("Authorization", format!("Bearer {}", env.alice))
                .add_header("X-Org-Id", org.to_string())
                .add_header("Content-Type", "application/octet-stream")
                .bytes(png.clone().into())
                .await;
            assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
            let id = res.json::<Value>()["id"].as_str().unwrap().to_string();
            let (st, m) = call(&server, "GET", &format!("/api/v1/ontology/resolve/media_asset/{id}"), &env.alice, org, None).await;
            assert_eq!(st, 200, "{m}");
            medias.push((id, m));
        }
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let hero = object(&server, &env.alice, org, "person", "Hero", json!({})).await;
        let hid = hero["id"].as_str().unwrap().to_string();
        let link = |m: &Value, attrs: Value| json!({"link_type": "depicts", "source_id": m["id"], "target_id": hero["id"], "attributes": attrs});
        let (st, front) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(&medias[0].1, json!({"role": "reference", "main": true})))).await;
        assert_eq!(st, 201, "{front}");
        // A 3D model or a voice is never a main image.
        let (st, e) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(&medias[1].1, json!({"role": "model", "main": true})))).await;
        assert_eq!((st, e["errors"]["fields"]["attributes.main"].as_str()), (400, Some("invalid")), "{e}");
        // A closed picture is history, never a main image.
        let mut closed = link(&medias[1].1, json!({"role": "reference", "main": true}));
        closed["valid_from"] = json!("2020-01-01T00:00:00Z");
        closed["valid_to"] = json!("2021-01-01T00:00:00Z");
        let (st, e) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(closed)).await;
        assert_eq!(st, 400, "{e}");
        let (st, side) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link(&medias[1].1, json!({"role": "reference", "main": true})))).await;
        assert_eq!(st, 201, "{side}");
        let pictures = |who: &str| {
            let who = who.to_string();
            let hid = hid.clone();
            let server = &server;
            async move {
                let (st, r) = call(server, "POST", "/api/v1/ontology/pictures/query", &who, org, Some(json!({"ids": [hid]}))).await;
                assert_eq!(st, 200, "{r}");
                r["results"].as_array().unwrap().iter().map(|p| p["media_id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
            }
        };
        // The latest main image takes it from the other one.
        assert_eq!(pictures(&env.alice).await, vec![medias[1].0.clone()]);
        let main_of = |l: &Value| l["attributes"].get("main").cloned();
        let (_, links) = call(&server, "GET", &format!("/api/v1/ontology/objects/{hid}/links"), &env.alice, org, None).await;
        let by_id = |id: &Value| links["results"].as_array().unwrap().iter().find(|l| l["id"] == *id).cloned().unwrap();
        assert_eq!(main_of(&by_id(&front["id"])), None, "{links}");
        assert_eq!(main_of(&by_id(&side["id"])), Some(json!(true)), "{links}");
        // Only `main` changes in place on a picture.
        let fid = front["id"].as_i64().unwrap();
        let read = by_id(&front["id"])["revision"].as_str().unwrap().to_string();
        let (st, e) = call(&server, "PUT", &format!("/api/v1/ontology/links/{fid}?expected_revision={read}"), &env.alice, org, Some(json!({"attributes": {"role": "render"}}))).await;
        assert_eq!(st, 400, "{e}");
        let (st, l) = call(&server, "PUT", &format!("/api/v1/ontology/links/{fid}?expected_revision={read}"), &env.alice, org, Some(json!({"attributes": {"role": "reference", "main": true}}))).await;
        assert_eq!((st, main_of(&l)), (200, Some(json!(true))), "{l}");
        assert_eq!(pictures(&env.alice).await, vec![medias[0].0.clone()]);
        // A marked picture is not shown to a reader without the clearance (D801).
        call(&server, "POST", "/api/v1/governance/markings", &env.alice, org, Some(json!({"key": "hr", "name": "HR"}))).await;
        let mobj = medias[0].1["id"].as_str().unwrap();
        let (st, m) = call(&server, "POST", &format!("/api/v1/ontology/objects/{mobj}/markings"), &env.alice, org, Some(json!({"markings": ["hr"]}))).await;
        assert_eq!(st, 200, "{m}");
        assert!(pictures(&env.alice).await.is_empty());
        let many: Vec<String> = (0..2001).map(|_| hid.clone()).collect();
        let (st, e) = call(&server, "POST", "/api/v1/ontology/pictures/query", &env.alice, org, Some(json!({"ids": many}))).await;
        assert_eq!(st, 400, "{e}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn investigation_pack_legal_basis_and_claims() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({
            "type_key": "event", "title": "Meeting", "properties": {"occurred": {"from": "2019-03-31T00:00:00Z", "to": "2019-03-01T00:00:00Z", "precision": "range"}}
        }))).await;
        assert_eq!((st, e["errors"]["fields"]["occurred"].as_str()), (400, Some("invalid")), "{e}");

        let case = object(&server, &env.alice, org, "case", "Port affair", json!({"status": "open"})).await;
        let cid = case["id"].as_str().unwrap();
        let month = json!({"from": "2019-03-01T00:00:00Z", "to": "2019-03-31T23:59:59Z", "precision": "month"});
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/events"), &env.alice, org, Some(json!({"title": "Meeting at the port", "occurred": month}))).await;
        assert_eq!(st, 201, "{w}");
        let ev = w["events"][0]["event"]["id"].clone();
        let person = object(&server, &env.alice, org, "person", "X", json!({})).await;
        let attach = json!({"event_id": ev, "object_id": person["id"], "detail": "witness"});
        let (st, e) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(attach.clone())).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("case-legal-basis-required")), "{e}");
        let upd = json!({"title": "Port affair", "properties": {"status": "open", "legal_basis": "journalism (art. 85 GDPR)"}, "expected_version": case["version"]});
        let (st, v) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{cid}"), &env.alice, org, Some(upd)).await;
        assert_eq!(st, 200, "{v}");
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(attach)).await;
        assert_eq!(st, 200, "{w}");
        assert_eq!(w["events"][0]["attachments"][0]["role"], "actor");
        assert_eq!(w["events"][0]["attachments"][0]["detail"], "witness");

        // K7: corroborated needs two pieces of distinct origins.
        let claim = object(&server, &env.alice, org, "claim", "C1", json!({"statement": "X was at the port", "status": "unverified"})).await;
        let corroborate = |v: i64| json!({"title": "C1", "properties": {"statement": "X was at the port", "status": "corroborated"}, "expected_version": v});
        let (st, e) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{}", claim["id"].as_str().unwrap()), &env.alice, org, Some(corroborate(1))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-claim-unsourced")), "{e}");
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({"type_key": "claim", "title": "C2", "properties": {"statement": "s", "status": "corroborated"}}))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-claim-unsourced")), "{e}");
        let mut pieces = Vec::new();
        for (t, url) in [("article", "https://a.example/1"), ("copy", "https://a.example/1"), ("court record", "https://b.example/2")] {
            let p = object(&server, &env.alice, org, "piece", t, json!({"source_url": url})).await;
            pieces.push(p["id"].as_str().unwrap().to_string());
        }
        // Two pieces, one origin: still refused.
        for p in &pieces[..2] {
            let (st, l) = link(&server, &env.alice, org, json!({"link_type": "sourced_by", "source_id": claim["id"], "target_id": p, "attributes": {"locator": "p. 3"}})).await;
            assert_eq!(st, 201, "{l}");
        }
        let (st, _) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{}", claim["id"].as_str().unwrap()), &env.alice, org, Some(corroborate(1))).await;
        assert_eq!(st, 409);
        let (st, _) = link(&server, &env.alice, org, json!({"link_type": "sourced_by", "source_id": claim["id"], "target_id": pieces[2]})).await;
        assert_eq!(st, 201);
        let (st, c) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{}", claim["id"].as_str().unwrap()), &env.alice, org, Some(corroborate(1))).await;
        assert_eq!(st, 200, "{c}");
        assert_eq!(c["properties"]["status"], "corroborated");
        // A written justification overrides the rule, an empty one does not.
        let justified = |note: &str| json!({"type_key": "claim", "title": "C3", "properties": {"statement": "s", "status": "corroborated", "corroboration_note": note}});
        let (st, _) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(justified("  "))).await;
        assert_eq!(st, 409);
        let (st, c3) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(justified("Official statement, single source by nature"))).await;
        assert_eq!(st, 201, "{c3}");
    })
    .await;
}

/// An identifier is one per kind and stored form (D302 with `unique_with`):
/// the same text under two kinds is two objects, an e-mail typed in
/// another case is the same one, a phone without its country is refused.
#[tokio::test]
#[serial]
async fn identifier_key_is_its_kind_and_stored_form() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let ident = |kind: &str, value: &str| json!({"type_key": "identifier", "title": value, "properties": {"kind": kind, "value": value}});
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(ident("email", " Ann.Smith@Example.FR"))).await;
        assert_eq!(st, 201, "{e}");
        assert_eq!(e["properties"]["value"], "ann.smith@example.fr");
        let (st, d) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(ident("email", "ann.smith@example.fr"))).await;
        assert_eq!((st, d["errors"]["fields"]["value"].as_str()), (400, Some("duplicate")), "{d}");
        // Same text, another kind: another identifier.
        let (st, a) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(ident("other", "ann.smith@example.fr"))).await;
        assert_eq!(st, 201, "{a}");
        let (st, p) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(ident("phone", "+33 (0)6 12 34 56 78"))).await;
        assert_eq!((st, p["properties"]["value"].as_str()), (201, Some("+33612345678")), "{p}");
        let (st, l) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(ident("phone", "06 12 34 56 78"))).await;
        assert_eq!((st, l["errors"]["fields"]["value"].as_str()), (400, Some("invalid")), "{l}");
        // An account takes the canonical address of its network: an export
        // and a capture of the same profile meet.
        let (st, a) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(ident("account", "http://fr.linkedin.com/in/Ann-Lee/?trk=x"))).await;
        assert_eq!((st, a["properties"]["value"].as_str()), (201, Some("https://www.linkedin.com/in/ann-lee")), "{a}");
        let (st, d) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(ident("account", "https://www.linkedin.com/in/ann-lee"))).await;
        assert_eq!((st, d["errors"]["fields"]["value"].as_str()), (400, Some("duplicate")), "{d}");
    })
    .await;
}

/// Board and export (cases.md K8, K33): the board puts
/// claims for and against each hypothesis and flags unsourced and
/// contradicted claims; the export (`pnex.case/1`) holds the workspace,
/// counts persons and lists pieces; another org reads nothing (R1).
#[tokio::test]
#[serial]
async fn case_board_and_export() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/investigation/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(st < 300, "{p}");
        let case = object(
            &server,
            &env.alice,
            org,
            "case",
            "Leak",
            json!({"status": "open", "legal_basis": "legitimate interest"}),
        )
        .await;
        let cid = case["id"].as_str().unwrap().to_string();
        let h = object(
            &server,
            &env.alice,
            org,
            "hypothesis",
            "Seal worn",
            json!({"statement": "The seal wore out", "status": "open"}),
        )
        .await;
        let c1 = object(
            &server,
            &env.alice,
            org,
            "claim",
            "Seal changed late",
            json!({"statement": "s1", "status": "unverified"}),
        )
        .await;
        let c2 = object(
            &server,
            &env.alice,
            org,
            "claim",
            "Seal changed on time",
            json!({"statement": "s2", "status": "unverified"}),
        )
        .await;
        let piece = object(
            &server,
            &env.alice,
            org,
            "piece",
            "Work order",
            json!({"sha256": "ab".repeat(32)}),
        )
        .await;
        let person = object(&server, &env.alice, org, "person", "Technician", json!({})).await;
        for o in [&h, &c1, &c2, &piece, &person] {
            let (st, w) = call(
                &server,
                "POST",
                &format!("/api/v1/cases/{cid}/attach"),
                &env.alice,
                org,
                Some(json!({"object_id": o["id"]})),
            )
            .await;
            assert_eq!(st, 200, "{w}");
        }
        for (t, s, d) in [
            ("supports", &c1, &h),
            ("contradicts", &c2, &c1),
            ("sourced_by", &c2, &piece),
        ] {
            let (st, l) = link(
                &server,
                &env.alice,
                org,
                json!({"link_type": t, "source_id": s["id"], "target_id": d["id"]}),
            )
            .await;
            assert_eq!(st, 201, "{l}");
        }

        let (st, b) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{cid}/board"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{b}");
        assert_eq!(
            b["hypotheses"][0]["supports"][0]["claim"]["title"], "Seal changed late",
            "{b}"
        );
        assert_eq!(b["hypotheses"][0]["status"], "open");
        let titles = |k: &str| {
            b[k].as_array()
                .unwrap()
                .iter()
                .map(|c| c["claim"]["title"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(titles("unsourced"), vec!["Seal changed late"]);
        assert_eq!(titles("contradicted"), vec!["Seal changed late"]);

        let (st, x) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{cid}/export"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{x}");
        assert_eq!(x["schema"], "pnex.case/1");
        assert_eq!(
            (
                x["persons"].as_u64(),
                x["workspace"]["undated"].as_array().unwrap().len()
            ),
            (Some(1), 5),
            "{x}"
        );
        assert_eq!(x["pieces"][0]["sha256"], "ab".repeat(32));
        assert_eq!(
            x["workspace"]["case"]["properties"]["legal_basis"],
            "legitimate interest"
        );
        let (st, _) = call(
            &server,
            "POST",
            &format!("/api/v1/cases/{cid}/detach"),
            &env.alice,
            org,
            Some(json!({"object_id": person["id"]})),
        )
        .await;
        assert_eq!(st, 200);
        let (_, x) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{cid}/export"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(x["persons"].as_u64(), Some(0), "{x}");

        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{cid}/board"),
            &env.bob,
            org_b,
            None,
        )
        .await;
        assert_eq!(st, 404);
        let (st, _) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{cid}/export"),
            &env.bob,
            org_b,
            None,
        )
        .await;
        assert_eq!(st, 404);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn an_imported_pack_keeps_its_page_templates() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let other = personal_org(&server, &env.bob).await;
        let import = |yaml: String| {
            server
                .post("/api/v1/ontology/import")
                .add_header("Authorization", format!("Bearer {}", env.alice))
                .add_header("X-Org-Id", org.to_string())
                .bytes(yaml.into_bytes().into())
        };
        let pack = |key: &str, version: &str, template: &str, body: &str| {
            format!(
                "key: {key}\nname: Field notes\nversion: \"{version}\"\npage_templates:\n  - key: {template}\n    name: Visit\n    body: \"{body}\"\n"
            )
        };
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let list = |token: String, org: i64| {
            let server = &server;
            async move {
                let (_, t) = call(server, "GET", "/api/v1/cases/templates?limit=100", &token, org, None).await;
                t["results"].as_array().unwrap().clone()
            }
        };
        let shipped = list(env.alice.clone(), org).await;
        assert_eq!(shipped.len(), 5);

        let res = import(pack("field_notes", "1.0.0", "visit_note", "# First")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let rows = list(env.alice.clone(), org).await;
        assert_eq!(rows[..5], shipped[..]);
        assert_eq!(rows.len(), 6, "{rows:?}");
        assert_eq!((&rows[5]["key"], &rows[5]["body"]), (&json!("visit_note"), &json!("# First")));

        // Both ways to start a page take it.
        let page = Some(json!({"title": "Visit", "template": "visit_note"}));
        let case = object(&server, &env.alice, org, "case", "Pump trip", json!({"status": "open"})).await;
        let url = format!("/api/v1/cases/{}/pages", case["id"].as_str().unwrap());
        for url in [url.as_str(), "/api/v1/docs"] {
            let (st, d) = call(&server, "POST", url, &env.alice, org, page.clone()).await;
            assert_eq!(st, 201, "{url}: {d}");
            let text = format!("/api/v1/docs/{}/text", d["id"].as_str().unwrap());
            let (st, d) = call(&server, "GET", &text, &env.alice, org, None).await;
            assert_eq!(st, 200, "{d}");
            assert!(d.to_string().contains("First"), "{url}: {d}");
        }

        // Another org neither lists it nor uses it.
        assert!(list(env.bob.clone(), other).await.is_empty());
        let (st, d) = call(&server, "POST", "/api/v1/docs", &env.bob, other, page).await;
        assert_eq!(st, 400, "{d}");

        // A newer version replaces the templates of the older one.
        let res = import(pack("field_notes", "1.1.0", "visit_report", "# Second")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let rows = list(env.alice.clone(), org).await;
        assert_eq!(rows.len(), 6, "{rows:?}");
        assert_eq!((&rows[5]["key"], &rows[5]["body"]), (&json!("visit_report"), &json!("# Second")));

        // A key another pack holds would never be reached; a key is a key.
        for (key, token) in [("five_whys", "duplicate"), ("Not a key", "invalid")] {
            let res = import(pack("other_notes", "1.0.0", key, "# X")).await;
            assert_eq!(res.status_code().as_u16(), 400, "{}", res.text());
            assert_eq!(res.json::<Value>()["errors"]["fields"]["page_templates.0.key"], token, "{}", res.text());
        }

        // A pack imported before its definition was kept: the same version brings it back.
        env.db.execute_unprepared(&format!("UPDATE packs SET definition = NULL WHERE org_id = {org} AND key = 'field_notes'")).await.unwrap();
        assert_eq!(list(env.alice.clone(), org).await.len(), 5);
        let res = import(pack("field_notes", "1.1.0", "visit_report", "# Second")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        assert_eq!(list(env.alice.clone(), org).await.len(), 6);

        // An import under a shipped key brings its own templates, the shipped pack its own back.
        let res = import(pack("investigation", "0.0.1", "five_whys", "# Mine")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let rows = list(env.alice.clone(), org).await;
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().any(|t| t["body"] == "# Mine"), "{rows:?}");
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        assert_eq!(list(env.alice.clone(), org).await[..5], shipped[..]);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn an_imported_pack_is_in_force_whole() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let other = personal_org(&server, &env.bob).await;
        let import = |yaml: String| {
            server
                .post("/api/v1/ontology/import")
                .add_header("Authorization", format!("Bearer {}", env.alice))
                .add_header("X-Org-Id", org.to_string())
                .bytes(yaml.into_bytes().into())
        };
        let yaml = |version: &str, text: &str| {
            format!(
                r#"
key: field_notes
name: Field notes
version: "{version}"
types:
  - key: visit
    name: Visit
    description: {text}
    properties: []
link_types:
  - {{ key: follows_visit, name: Follows, from_types: [visit], to_types: [visit] }}
hierarchies:
  - {{ key: visits, name: Visits, steps: [{{ link: follows_visit }}] }}
settings:
  - {{ key: threshold, name: Threshold, kind: number, default: 3, min: 0, max: 10 }}
causal_pairs:
  - {{ cause: change.config, effect: alert, max_gap_min: 30, prior: 0.4 }}
queries:
  - {{ key: all_visits, name: All visits, sql: "SELECT 1" }}
"#
            )
        };
        let res = import(yaml("1.0.0", "One visit.")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());

        let packs = |token: String, org: i64| {
            let server = &server;
            async move {
                let (_, p) = call(
                    server,
                    "GET",
                    "/api/v1/ontology/packs?limit=100",
                    &token,
                    org,
                    None,
                )
                .await;
                p["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["key"] == "field_notes")
                    .cloned()
            }
        };
        let row = packs(env.alice.clone(), org).await.expect("listed");
        assert_eq!(
            (&row["installed_version"], &row["version"]),
            (&json!("1.0.0"), &json!("1.0.0"))
        );
        let keys: Vec<&str> = row["settings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["key"].as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            [
                "threshold",
                "causal_change_config_alert_prior",
                "causal_change_config_alert_max_gap_min"
            ]
        );
        assert!(packs(env.bob.clone(), other).await.is_none());

        // Its settings are the org's to set, and the pack's functions read them.
        let url = "/api/v1/ontology/packs/field_notes/settings";
        let values = |v: Value| Some(json!({ "values": v }));
        let (st, p) = call(
            &server,
            "PATCH",
            url,
            &env.alice,
            org,
            values(json!({"threshold": 7, "causal_change_config_alert_prior": 0.9})),
        )
        .await;
        assert_eq!(st, 200, "{p}");
        let (st, _) = call(
            &server,
            "PATCH",
            url,
            &env.alice,
            org,
            values(json!({"threshold": 11})),
        )
        .await;
        assert_eq!(st, 400);
        let (st, _) = call(
            &server,
            "PATCH",
            url,
            &env.bob,
            other,
            values(json!({"threshold": 1})),
        )
        .await;
        assert_eq!(st, 404);
        use pnex_backend::services::ontology::packs as service;
        assert_eq!(
            service::org_settings(&env.db, org).await.unwrap()["field_notes.threshold"],
            7
        );
        assert_eq!(
            service::setting_value(&env.db, org, "field_notes.threshold")
                .await
                .unwrap(),
            Some(json!(7))
        );
        assert_eq!(
            service::setting_value(&env.db, other, "field_notes.threshold")
                .await
                .unwrap(),
            None
        );
        let pairs = service::causal_pairs(&env.db, org).await.unwrap();
        assert_eq!(
            (pairs.len(), pairs[0].prior, pairs[0].max_gap),
            (1, 0.9, 1800)
        );

        let visit = object(&server, &env.alice, org, "visit", "Monday", json!({})).await;
        let url = format!(
            "/api/v1/ontology/objects/{}/hierarchy",
            visit["id"].as_str().unwrap()
        );
        let (st, h) = call(&server, "GET", &url, &env.alice, org, None).await;
        assert_eq!((st, h["key"].as_str()), (200, Some("visits")), "{h}");

        for (url, id) in [
            ("/api/v1/analysis/named", "key"),
            ("/api/v1/named-requests?limit=100", "key"),
        ] {
            let (st, q) = call(&server, "GET", url, &env.alice, org, None).await;
            assert_eq!(st, 200, "{url}: {q}");
            assert!(
                q["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|q| q[id] == "all_visits"),
                "{url}: {q}"
            );
            let (_, q) = call(&server, "GET", url, &env.bob, other, None).await;
            assert!(!q.to_string().contains("all_visits"), "{url}: {q}");
        }

        // An upgrade keeps the org's values and brings the pack's new text: it is no edit
        // of the org.
        let res = import(yaml("1.1.0", "A visit on site.")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        assert_eq!(
            service::org_settings(&env.db, org).await.unwrap()["field_notes.threshold"],
            7
        );
        let res = import(yaml("1.2.0", "A visit, on site or not.")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let (_, t) = call(
            &server,
            "GET",
            "/api/v1/ontology/types/visit",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(t["def"]["description"], "A visit, on site or not.");

        // Writing a query takes its own right, not the schema's alone.
        let (st, role) = call(
            &server,
            "POST",
            "/api/v1/iam/roles",
            &env.alice,
            org,
            Some(json!({
                "key": "schema-editor", "name": "Schema editor",
                "statements": [{ "effect": "allow", "permissions": ["ontology.schema:write"] }]
            })),
        )
        .await;
        assert_eq!(st, 201, "{role}");
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        let (_, me) = call(&server, "GET", "/api/v1/user-info", &env.bob, org, None).await;
        let (st, a) = call(
            &server,
            "POST",
            "/api/v1/iam/assignments",
            &env.alice,
            org,
            Some(json!({
                "user_id": me["id"], "role_id": role["id"]
            })),
        )
        .await;
        assert_eq!(st, 201, "{a} {me}");
        let as_bob = |yaml: String| {
            server
                .post("/api/v1/ontology/import")
                .add_header("Authorization", format!("Bearer {}", env.bob))
                .add_header("X-Org-Id", org.to_string())
                .bytes(yaml.into_bytes().into())
        };
        let whole = yaml("1.3.0", "x");
        let res = as_bob(whole.clone()).await;
        assert_eq!(res.status_code().as_u16(), 403, "{}", res.text());
        assert_eq!(res.json::<Value>()["error"], "access-denied");
        let res = as_bob(
            whole[..whole.find("queries:").unwrap()]
                .replace("field_notes", "bob_notes")
                .replace("visits", "bob_visits")
                .replace("follows_visit", "follows_bob")
                .replace("key: visit\n", "key: bob_visit\n")
                .replace("[visit]", "[bob_visit]"),
        )
        .await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());

        // What was left out in silence is now read, so it is checked.
        let good = yaml("2.0.0", "x");
        for (from, to, field) in [
            ("default: 3", "default: 30", "settings.0.default"),
            ("prior: 0.4", "prior: 4.0", "settings.1.default"),
            ("SELECT 1", "DELETE FROM t", "queries.0.sql"),
            (
                "link: follows_visit",
                "link: nowhere",
                "hierarchies.0.steps",
            ),
        ] {
            let res = import(good.replace(from, to)).await;
            assert_eq!(res.status_code().as_u16(), 400, "{to}: {}", res.text());
            assert!(
                res.json::<Value>()["errors"]["fields"][field].is_string(),
                "{to}: {}",
                res.text()
            );
        }
        assert_eq!(
            packs(env.alice.clone(), org).await.unwrap()["version"],
            "1.2.0"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn case_pages_from_templates_and_conclusion() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        // Templates come with the pack.
        let (_, t) = call(&server, "GET", "/api/v1/cases/templates", &env.alice, org, None).await;
        assert_eq!(t["results"].as_array().unwrap().len(), 0, "{t}");
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let (_, t) = call(&server, "GET", "/api/v1/cases/templates?limit=100", &env.alice, org, None).await;
        assert!(t["results"].as_array().unwrap().iter().any(|t| t["key"] == "five_whys"), "{t}");

        let case = object(&server, &env.alice, org, "case", "Pump trip", json!({"status": "open"})).await;
        let cid = case["id"].as_str().unwrap().to_string();
        let url = format!("/api/v1/cases/{cid}/pages");
        let (st, page) = call(&server, "POST", &url, &env.alice, org, Some(json!({"title": "Why it tripped", "template": "five_whys"}))).await;
        assert_eq!(st, 201, "{page}");
        let doc = page["id"].as_str().unwrap().to_string();
        let row = env.db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT length(snapshot) AS n FROM docs WHERE id = '{doc}'"),
            ))
            .await
            .unwrap()
            .unwrap();
        assert!(row.try_get::<i32>("", "n").unwrap() > 100);
        let (st, blank) = call(&server, "POST", &url, &env.alice, org, Some(json!({"title": "Notes"}))).await;
        assert_eq!(st, 201, "{blank}");
        let (st, e) = call(&server, "POST", &url, &env.alice, org, Some(json!({"title": "x", "template": "nope"}))).await;
        assert_eq!((st, e["errors"]["fields"]["template"].as_str()), (400, Some("invalid")), "{e}");
        let (st, e) = call(&server, "POST", &url, &env.alice, org, Some(json!({"title": "  "}))).await;
        assert_eq!((st, e["errors"]["fields"]["title"].as_str()), (400, Some("required")));

        // Both pages joined the case as undated pieces.
        let (_, w) = call(&server, "GET", &format!("/api/v1/cases/{cid}/workspace"), &env.alice, org, None).await;
        assert_eq!(undated(&w), vec!["Notes".to_string(), "Why it tripped".into()], "{w}");
        let page_obj = w["undated"].as_array().unwrap().iter().find(|o| o["native_id"] == doc.as_str()).unwrap()["id"].clone();

        // Concluding versions the designated conclusion page.
        let upd = json!({"title": "Pump trip", "properties": {"status": "concluded", "conclusion_page": page_obj}, "expected_version": case["version"]});
        let (st, v) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{cid}"), &env.alice, org, Some(upd)).await;
        assert_eq!(st, 200, "{v}");
        let (_, versions) = call(&server, "GET", &format!("/api/v1/docs/{doc}/versions"), &env.alice, org, None).await;
        assert!(versions.to_string().contains("\"Conclusion\""), "{versions}");

        // R1 / R2: another org sees nothing; a viewer cannot add a page.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "POST", &url, &env.bob, org_b, Some(json!({"title": "x"}))).await;
        assert_eq!(st, 404);
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "POST", &url, &env.bob, org, Some(json!({"title": "x"}))).await;
        assert_eq!(st, 403);
    })
    .await;
}

/// A pack whose type or link type keys the org already holds as its own
/// is refused with those keys, and the pack list shows them before any
/// install (ontology.md D1159).
#[tokio::test]
#[serial]
async fn pack_blocked_by_org_keys_names_them() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let post = |path: &'static str, body: Value| {
            let (server, alice) = (&server, &env.alice);
            async move { call(server, "POST", path, alice, org, Some(body)).await }
        };
        // The org made `site` and `maintains` by hand before the pack shipped them.
        let (st, e) = post("/api/v1/ontology/types", json!({"def": {"key": "site", "name": "Site", "properties": []}})).await;
        assert_eq!(st, 201, "{e}");
        let (st, e) = post("/api/v1/ontology/link-types", json!({"key": "maintains", "name": "maintains", "from_types": ["device"], "to_types": ["device"]})).await;
        assert_eq!(st, 201, "{e}");

        let (st, list) = call(&server, "GET", "/api/v1/ontology/packs?limit=100", &env.alice, org, None).await;
        assert_eq!(st, 200, "{list}");
        let pack = list["results"].as_array().unwrap().iter().find(|p| p["key"] == "maintenance").unwrap();
        assert_eq!(pack["blocked_by"], json!(["maintains", "site"]), "{pack}");

        let (st, e) = call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-pack-key-taken")), "{e}");
        assert_eq!(e["errors"]["args"]["keys"], "maintains, site", "{e}");
    })
    .await;
}

/// Every shipped pack installs in one org, twice, and none is blocked: two
/// packs never ship the same key unless one builds on the other (D1159).
#[tokio::test]
#[serial]
async fn every_pack_installs_together() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let keys: Vec<String> = pnex_backend::services::ontology::packs::shipped()
            .into_iter()
            .map(|p| p.key)
            .collect();
        for round in 0..2 {
            for key in &keys {
                let (st, e) = call(
                    &server,
                    "POST",
                    &format!("/api/v1/ontology/packs/{key}/install"),
                    &env.alice,
                    org,
                    None,
                )
                .await;
                assert!(st < 300, "round {round}, pack {key}: {e}");
            }
        }
        let (st, list) = call(
            &server,
            "GET",
            "/api/v1/ontology/packs?limit=100",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{list}");
        for p in list["results"].as_array().unwrap() {
            assert_eq!(p["installed_version"], p["version"], "{p}");
            assert!(p.get("blocked_by").is_none(), "{p}");
        }
    })
    .await;
}

/// Two installs of the same pack at once both succeed: the second waits,
/// then finds the pack installed (they used to race into a 409).
#[tokio::test]
#[serial]
async fn concurrent_pack_installs_both_succeed() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let url = "/api/v1/ontology/packs/investigation/install";
        let (a, b) = tokio::join!(
            call(&server, "POST", url, &env.alice, org, None),
            call(&server, "POST", url, &env.alice, org, None),
        );
        assert!(a.0 < 300 && b.0 < 300, "{a:?} {b:?}");
    })
    .await;
}

/// The Story view gathers members under their parent in the containment
/// tree (cases.md D1131), only when the parent is a member too.
#[tokio::test]
#[serial]
async fn case_workspace_containment_among_members() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/maintenance/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(st < 300, "{p}");
        let site = object(&server, &env.alice, org, "site", "Plant A", json!({})).await;
        let line = object(
            &server,
            &env.alice,
            org,
            "line",
            "L2",
            json!({"code": "L2"}),
        )
        .await;
        let pump = object(
            &server,
            &env.alice,
            org,
            "pump",
            "P1",
            json!({"serial": "1"}),
        )
        .await;
        let id = |o: &Value| o["id"].as_str().unwrap().to_string();
        for (kind, child, pk, parent) in [
            ("line", &line, "site", &site),
            ("pump", &pump, "line", &line),
        ] {
            let url = format!("/api/v1/resources/{kind}/{}/containment", id(child));
            let (st, e) = call(
                &server,
                "PUT",
                &url,
                &env.alice,
                org,
                Some(json!({"parent": {"kind": pk, "id": id(parent)}})),
            )
            .await;
            assert!(st < 300, "{st} {e}");
        }
        let case = object(
            &server,
            &env.alice,
            org,
            "case",
            "Leak",
            json!({"status": "open", "legal_basis": "contract"}),
        )
        .await;
        let cid = case["id"].as_str().unwrap().to_string();
        let attach = |o: &Value| json!({"object_id": o["id"]});
        for o in [&site, &pump] {
            let (st, w) = call(
                &server,
                "POST",
                &format!("/api/v1/cases/{cid}/attach"),
                &env.alice,
                org,
                Some(attach(o)),
            )
            .await;
            assert_eq!(st, 200, "{w}");
        }
        // The pump's parent (the line) is not a member: nothing gathers it yet.
        let (_, w) = call(
            &server,
            "GET",
            &format!("/api/v1/cases/{cid}/workspace"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(w.get("contained"), None, "{w}");
        let (st, w) = call(
            &server,
            "POST",
            &format!("/api/v1/cases/{cid}/attach"),
            &env.alice,
            org,
            Some(attach(&line)),
        )
        .await;
        assert_eq!(st, 200, "{w}");
        assert_eq!(
            w["contained"],
            json!({id(&line): id(&site), id(&pump): id(&line)}),
            "{w}"
        );
    })
    .await;
}

/// The case graph (K31): relations among members with their history, and a
/// node expanded in two steps (counted facets, then the picked neighbours).
#[tokio::test]
#[serial]
async fn case_graph_relations_and_expansion() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let case = object(&server, &env.alice, org, "case", "Ring", json!({"status": "open", "legal_basis": "contract"})).await;
        let cid = case["id"].as_str().unwrap().to_string();
        let ann = object(&server, &env.alice, org, "person", "Ann", json!({})).await;
        let bob = object(&server, &env.alice, org, "person", "Bob", json!({})).await;
        let carl = object(&server, &env.alice, org, "person", "Carl", json!({})).await;
        let phone = object(&server, &env.alice, org, "identifier", "Ann phone", json!({"kind": "phone", "value": "+33600000001"})).await;
        for o in [&ann, &bob] {
            let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(json!({"object_id": o["id"]}))).await;
            assert_eq!(st, 200, "{w}");
        }
        for body in [
            json!({"link_type": "knows", "source_id": ann["id"], "target_id": bob["id"]}),
            json!({"link_type": "knows", "source_id": ann["id"], "target_id": carl["id"]}),
            json!({"link_type": "uses_identifier", "source_id": ann["id"], "target_id": phone["id"]}),
        ] {
            let (st, l) = link(&server, &env.alice, org, body).await;
            assert_eq!(st, 201, "{l}");
        }
        let (st, rel) = call(&server, "GET", &format!("/api/v1/cases/{cid}/relations"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{rel}");
        let rel = rel["results"].as_array().unwrap();
        assert_eq!(rel.len(), 1, "only Ann–Bob joins two members: {rel:?}");
        assert_eq!(rel[0]["link_type"], "knows");

        let url = format!("/api/v1/cases/{cid}/graph/query");
        let shown = json!([ann["id"], bob["id"]]);
        let (st, f) = call(&server, "POST", &url, &env.alice, org, Some(json!({"object_id": ann["id"], "exclude": shown}))).await;
        assert_eq!(st, 200, "{f}");
        let facets: Vec<(String, String, u64)> = f["facets"].as_array().unwrap().iter()
            .map(|x| (x["link_type"].as_str().unwrap().into(), x["type_key"].as_str().unwrap().into(), x["count"].as_u64().unwrap()))
            .collect();
        assert_eq!(facets, [("knows".into(), "person".into(), 1), ("uses_identifier".into(), "identifier".into(), 1)]);
        assert_eq!(f["nodes"], json!([]));
        let pick = json!({"object_id": ann["id"], "exclude": shown, "pick": [{"link_type": "knows", "type_key": "person"}]});
        let (st, r) = call(&server, "POST", &url, &env.alice, org, Some(pick.clone())).await;
        assert_eq!(st, 200, "{r}");
        assert_eq!(r["nodes"][0]["title"], "Carl", "{r}");
        assert_eq!(r["nodes"].as_array().map(Vec::len), Some(1));

        // Positions arranged by hand are kept; none = the automatic layout.
        let lay = format!("/api/v1/cases/{cid}/layout");
        let (st, l) = call(&server, "GET", &lay, &env.alice, org, None).await;
        assert_eq!((st, &l["positions"]), (200, &json!({})));
        let story = json!({"flat": false, "closed": [ann["id"]], "pins": {}, "hidden": ["identifier"]});
        let mine = json!({"positions": {ann["id"].as_str().unwrap(): [120.5, 80.0]}, "story": story});
        let (st, _) = call(&server, "PUT", &lay, &env.alice, org, Some(mine.clone())).await;
        assert_eq!(st, 200);
        let (_, l) = call(&server, "GET", &lay, &env.alice, org, None).await;
        assert_eq!((&l["positions"], &l["story"]), (&mine["positions"], &mine["story"]));
        let (st, e) = call(&server, "PUT", &lay, &env.alice, org, Some(json!({"positions": {"x": [1e9, 0.0]}}))).await;
        assert_eq!((st, e["errors"]["fields"]["positions"].as_str()), (400, Some("invalid")), "{e}");
        let bad = json!({"positions": {}, "story": {"hidden": ["Not A Key"]}});
        let (st, e) = call(&server, "PUT", &lay, &env.alice, org, Some(bad)).await;
        assert_eq!((st, e["errors"]["fields"]["story.hidden"].as_str()), (400, Some("invalid")), "{e}");

        // R1: another org sees neither.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &format!("/api/v1/cases/{cid}/relations"), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "POST", &url, &env.bob, org_b, Some(pick)).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "GET", &lay, &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        // R2: a viewer reads the arrangement, never saves one.
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "PUT", &lay, &env.bob, org, Some(json!({"positions": {}}))).await;
        assert_eq!(st, 403);
        let (st, l) = call(&server, "GET", &lay, &env.bob, org, None).await;
        assert_eq!((st, &l["positions"], &l["story"]), (200, &mine["positions"], &mine["story"]));
        // Re-layout: empty positions clear the arrangement, the Story
        // choices sent back with them stay (D1134).
        let (st, _) = call(&server, "PUT", &lay, &env.alice, org, Some(json!({"positions": {}, "story": story}))).await;
        assert_eq!(st, 200);
        let (_, l) = call(&server, "GET", &lay, &env.alice, org, None).await;
        assert_eq!((&l["positions"], &l["story"]), (&json!({}), &story));
        let (st, _) = call(&server, "PUT", &lay, &env.alice, org, Some(json!({"positions": {}}))).await;
        assert_eq!(st, 200);
        let (_, l) = call(&server, "GET", &lay, &env.alice, org, None).await;
        assert_eq!(l["story"]["closed"], json!([]));

        // The pack says which end of a link gathers the other (D1130).
        let (_, lt) = call(&server, "GET", "/api/v1/ontology/link-types?limit=100", &env.alice, org, None).await;
        let def = |k: &str| lt["results"].as_array().unwrap().iter().find(|t| t["def"]["key"] == k).map(|t| t["def"].clone()).unwrap();
        assert_eq!((def("employs")["bundle"].as_str(), def("knows").get("bundle")), (Some("source"), None));
    })
    .await;
}

/// Frozen states (K33) read back byte for byte with their fingerprint, are
/// numbered, and an export imports back into an identical new case.
#[tokio::test]
#[serial]
async fn case_snapshots_and_export_round_trip() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let case = object(&server, &env.alice, org, "case", "Leak", json!({"status": "concluded", "question": "Why?", "legal_basis": "contract", "stop_min_s": 600})).await;
        let cid = case["id"].as_str().unwrap().to_string();
        let ann = object(&server, &env.alice, org, "person", "Ann", json!({})).await;
        let pump = object(&server, &env.alice, org, "place", "Pump room", json!({})).await;
        let gone = object(&server, &env.alice, org, "place", "Old shed", json!({})).await;
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/events"), &env.alice, org, Some(json!({
            "title": "Leak seen", "occurred": instant("2025-05-02T09:00:00Z"),
            "attach": [{"object_id": ann["id"], "detail": "witness"}, {"object_id": pump["id"]}, {"object_id": gone["id"]}]
        }))).await;
        assert_eq!(st, 201, "{w}");
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/events"), &env.alice, org, Some(json!({
            "title": "Valve closed", "occurred": instant("2025-05-02T09:30:00Z"), "origin": "signal"
        }))).await;
        assert_eq!(st, 201, "{w}");
        let note = object(&server, &env.alice, org, "note", "Pressure log", json!({"body": "to check"})).await;
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(json!({"object_id": note["id"]}))).await;
        assert_eq!(st, 200, "{w}");

        // Freeze twice: numbered, fingerprinted, read back as fingerprinted.
        let url = format!("/api/v1/cases/{cid}/snapshots");
        let (st, s1) = call(&server, "POST", &url, &env.alice, org, Some(json!({"label": "Before the report"}))).await;
        assert_eq!((st, s1["seq"].as_i64()), (201, Some(1)), "{s1}");
        let (_, s2) = call(&server, "POST", &url, &env.alice, org, Some(json!({}))).await;
        assert_eq!(s2["seq"], 2);
        let (st, list) = call(&server, "GET", &url, &env.alice, org, None).await;
        assert_eq!(st, 200);
        let seqs: Vec<i64> = list["results"].as_array().unwrap().iter().map(|s| s["seq"].as_i64().unwrap()).collect();
        assert_eq!(seqs, [2, 1]);
        assert_eq!(list["results"][1]["label"], "Before the report");
        let (st, full) = call(&server, "GET", &format!("{url}/1"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{full}");
        let content = full["content"].as_str().unwrap();
        use sha2::Digest;
        assert_eq!(hex::encode(sha2::Sha256::digest(content.as_bytes())), full["snapshot"]["sha256"].as_str().unwrap());
        let frozen: Value = serde_json::from_str(content).unwrap();
        assert_eq!(frozen["export"]["workspace"]["events"].as_array().map(Vec::len), Some(2));
        // Never modified: no route writes a frozen state again.
        let (st, _) = call(&server, "PUT", &format!("{url}/1"), &env.alice, org, Some(json!({"label": "x"}))).await;
        assert_eq!(st, 405);
        let (st, _) = call(&server, "GET", &format!("{url}/9"), &env.alice, org, None).await;
        assert_eq!(st, 404);

        // Round trip: the export, one object gone, imports into a new open case.
        let (st, before) = call(&server, "GET", &format!("/api/v1/cases/{cid}/export"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{before}");
        let (st, _) = call(&server, "DELETE", &format!("/api/v1/ontology/objects/{}", gone["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert!(st < 300, "{st}");
        let (st, imp) = call(&server, "POST", "/api/v1/cases/import", &env.alice, org, Some(before.clone())).await;
        assert_eq!(st, 201, "{imp}");
        assert_eq!(imp["events"], 2);
        assert_eq!(imp["missing"][0]["title"], "Old shed", "{imp}");
        let nid = imp["case"]["id"].as_str().unwrap();
        assert_ne!(nid, cid);
        let (_, after) = call(&server, "GET", &format!("/api/v1/cases/{nid}/export"), &env.alice, org, None).await;
        let (wb, wa) = (&before["workspace"], &after["workspace"]);
        assert_eq!(wa["case"]["properties"]["status"], "open");
        for k in ["question", "legal_basis", "stop_min_s"] {
            assert_eq!(wa["case"]["properties"][k], wb["case"]["properties"][k], "{k}");
        }
        let shape = |w: &Value| -> Vec<(Value, Value, Vec<(Value, Value, Value)>)> {
            w["events"].as_array().unwrap().iter().map(|e| {
                let p = e["event"]["properties"].clone();
                let atts = e["attachments"].as_array().unwrap().iter()
                    .filter(|a| a["object"]["title"] != "Old shed")
                    .map(|a| (a["object"]["id"].clone(), a["role"].clone(), a["detail"].clone())).collect();
                (e["event"]["title"].clone(), p, atts)
            }).collect()
        };
        assert_eq!(shape(wa), shape(wb));
        assert_eq!(wa["undated"], wb["undated"]);
        let mut other = before.clone();
        other["schema"] = json!("other/1");
        let (st, e) = call(&server, "POST", "/api/v1/cases/import", &env.alice, org, Some(other)).await;
        assert_eq!((st, e["errors"]["fields"]["schema"].as_str()), (400, Some("invalid")), "{e}");

        // R1 / R2.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &url, &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "GET", &format!("{url}/1"), &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "POST", &url, &env.bob, org, Some(json!({}))).await;
        assert_eq!(st, 403);
        let (st, _) = call(&server, "POST", "/api/v1/cases/import", &env.bob, org, Some(before)).await;
        assert_eq!(st, 403);
        let (st, l) = call(&server, "GET", &url, &env.bob, org, None).await;
        assert_eq!((st, l["results"].as_array().map(Vec::len)), (200, Some(2)));
    })
    .await;
}

/// Retention (cases.md K16): an archived case purges the persons and
/// identifiers only it holds, whether attached to one of its events or
/// undated; another case or an open link outside keeps them.
#[tokio::test]
#[serial]
async fn archived_case_purges_its_own_persons_only() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &env.alice, org, None).await;
        assert!(st < 300, "{p}");
        let props = json!({"status": "open", "legal_basis": "legitimate interest"});
        let case = object(&server, &env.alice, org, "case", "Fraud", props.clone()).await;
        let cid = case["id"].as_str().unwrap().to_string();
        let other = object(&server, &env.alice, org, "case", "Other", props).await;
        let ann = object(&server, &env.alice, org, "person", "Ann", json!({})).await;
        let phone = object(&server, &env.alice, org, "identifier", "Ann phone", json!({"kind": "phone", "value": "+33600000000"})).await;
        let bob = object(&server, &env.alice, org, "person", "Bob", json!({})).await;
        let carl = object(&server, &env.alice, org, "person", "Carl", json!({})).await;
        let dan = object(&server, &env.alice, org, "person", "Dan", json!({})).await;
        // Ann on an event of the case, the others undated.
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/events"), &env.alice, org, Some(json!({
            "title": "Transfer", "occurred": instant("2025-05-02T09:00:00Z"), "attach": [{"object_id": ann["id"]}]
        }))).await;
        assert_eq!(st, 201, "{w}");
        let paper = object(&server, &env.alice, org, "identity_document", "Ann paper", json!({"kind": "passport", "country": "FR", "number": "1"})).await;
        for o in [&phone, &paper, &bob, &dan] {
            let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{cid}/attach"), &env.alice, org, Some(json!({"object_id": o["id"]}))).await;
            assert_eq!(st, 200, "{w}");
        }
        // Links among held objects do not hold; a link outside or another case does.
        for body in [
            json!({"link_type": "uses_identifier", "source_id": ann["id"], "target_id": phone["id"]}),
            json!({"link_type": "holds_document", "source_id": ann["id"], "target_id": paper["id"]}),
            json!({"link_type": "knows", "source_id": bob["id"], "target_id": carl["id"]}),
        ] {
            let (st, l) = link(&server, &env.alice, org, body).await;
            assert_eq!(st, 201, "{l}");
        }
        let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{}/attach", other["id"].as_str().unwrap()), &env.alice, org, Some(json!({"object_id": dan["id"]}))).await;
        assert_eq!(st, 200, "{w}");
        let url = format!("/api/v1/cases/{cid}/purge");
        let (st, cands) = call(&server, "GET", &url, &env.alice, org, None).await;
        assert_eq!(st, 200, "{cands}");
        let mut titles: Vec<&str> = cands["results"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect();
        titles.sort();
        assert_eq!(titles, ["Ann", "Ann paper", "Ann phone"], "{cands}");
        let ids: Vec<Value> = cands["results"].as_array().unwrap().iter().map(|c| c["id"].clone()).chain([bob["id"].clone()]).collect();

        // Frozen states: the one that names Ann goes with her, the other stays.
        let oid = other["id"].as_str().unwrap();
        for c in [cid.as_str(), oid] {
            let (st, s) = call(&server, "POST", &format!("/api/v1/cases/{c}/snapshots"), &env.alice, org, Some(json!({}))).await;
            assert_eq!(st, 201, "{s}");
        }

        // Only an archived case purges.
        let (st, e) = call(&server, "POST", &url, &env.alice, org, Some(json!({"ids": ids}))).await;
        assert_eq!((st, e["errors"]["fields"]["status"].as_str()), (400, Some("invalid")), "{e}");
        let upd = json!({"title": "Fraud", "properties": {"status": "archived", "legal_basis": "legitimate interest"}, "expected_version": case["version"]});
        let (st, v) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{cid}"), &env.alice, org, Some(upd)).await;
        assert_eq!(st, 200, "{v}");
        // Bob is not a candidate: asking for him purges nothing of his.
        let (st, r) = call(&server, "POST", &url, &env.alice, org, Some(json!({"ids": ids}))).await;
        assert_eq!((st, r["purged"].as_u64()), (200, Some(3)), "{r}");
        let (st, _) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}", ann["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}", bob["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!(st, 200);
        let (_, l) = call(&server, "GET", &format!("/api/v1/cases/{cid}/snapshots"), &env.alice, org, None).await;
        assert_eq!(l["results"], json!([]), "the frozen state naming Ann is gone");
        let (_, l) = call(&server, "GET", &format!("/api/v1/cases/{oid}/snapshots"), &env.alice, org, None).await;
        assert_eq!(l["results"].as_array().map(Vec::len), Some(1), "{l}");

        // R1: another org neither lists nor purges.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, _) = call(&server, "GET", &url, &env.bob, org_b, None).await;
        assert_eq!(st, 404);
        let (st, _) = call(&server, "POST", &url, &env.bob, org_b, Some(json!({"ids": []}))).await;
        assert_eq!(st, 404);
    })
    .await;
}

/// D183: an action declared by the Maintenance pack is checked (parameters,
/// role) and refused while no deployed flow handles it; the deploy refuses
/// a trigger naming an unknown action; once a flow holds the trigger the
/// invocation is dispatched to it (or refused cleanly without Valkey).
#[tokio::test]
#[serial]
async fn actions_are_checked_and_need_a_deployed_flow() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, _) = call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        assert_eq!(st, 200);
        let pump = object(&server, &env.alice, org, "pump", "P12", json!({"serial": "S-12"})).await;
        let url = format!("/api/v1/ontology/objects/{}/actions/start_maintenance", pump["id"].as_str().unwrap());

        let (st, e) = call(&server, "POST", &url, &env.alice, org, Some(json!({"params": {}}))).await;
        assert_eq!((st, e["errors"]["fields"]["params.reason"].as_str()), (400, Some("required")), "{e}");
        let bad = url.replace("start_maintenance", "explode");
        let (st, _) = call(&server, "POST", &bad, &env.alice, org, Some(json!({}))).await;
        assert_eq!(st, 404);
        let ok = json!({"params": {"reason": "bearing noise", "planned_end": "2026-10-20"}});
        let (st, e) = call(&server, "POST", &url, &env.alice, org, Some(ok.clone())).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-action-no-flow")), "{e}");

        // Deploy gate: unknown action refused.
        let graph = |action: &str| json!({"nodes": [
            {"id": "at", "kind": "action_trigger", "config": {"object_type": "pump", "action": action},
             "outputs": [{"port": 0, "targets": ["dbg"]}]},
            {"id": "dbg", "kind": "debug"}
        ]});
        let (st, f) = call(&server, "POST", "/api/v1/flows", &env.alice, org, Some(json!({"name": "Maint", "graph": graph("explode")}))).await;
        assert_eq!(st, 201, "{f}");
        let flow_id = f["id"].as_i64().unwrap();
        let (st, d) = call(&server, "POST", &format!("/api/v1/flows/{flow_id}/deploy"), &env.alice, org, Some(json!({}))).await;
        assert_eq!(st, 400, "{d}");
        assert_eq!(d["errors"]["violations"][0]["code"], "ontology-action-unknown", "{d}");

        // A deployed flow holding the trigger (engine off in tests: marked
        // deployed in the database).
        let (st, f) = call(&server, "POST", "/api/v1/flows", &env.alice, org, Some(json!({"name": "Maint ok", "graph": graph("start_maintenance")}))).await;
        assert_eq!(st, 201, "{f}");
        let ok_id = f["id"].as_i64().unwrap();
        env.db
            .execute_unprepared(&format!(
                "UPDATE flows SET status = 'deployed', deployed_version_id = \
                 (SELECT max(id) FROM flow_versions WHERE flow_id = {ok_id}) WHERE id = {ok_id}"
            ))
            .await
            .unwrap();
        let (st, r) = call(&server, "POST", &url, &env.alice, org, Some(ok.clone())).await;
        match st {
            202 => assert_eq!(r["flows"][0]["flow_id"], ok_id, "{r}"),
            503 => assert_eq!(r["error"], "ontology-action-unavailable", "{r}"),
            _ => panic!("{st} {r}"),
        }

        // D1443: the interface declares the action, so a compressor has it, and a trigger
        // on the interface passes the deploy gate and hears it.
        let on_iface = json!({"nodes": [
            {"id": "at", "kind": "action_trigger",
             "config": {"object_type": "installed_equipment", "action": "start_maintenance"},
             "outputs": [{"port": 0, "targets": ["dbg"]}]},
            {"id": "dbg", "kind": "debug"}
        ]});
        let (st, f) = call(&server, "POST", "/api/v1/flows", &env.alice, org, Some(json!({"name": "Any", "graph": on_iface}))).await;
        assert_eq!(st, 201, "{f}");
        let any_id = f["id"].as_i64().unwrap();
        let (_, d) = call(&server, "POST", &format!("/api/v1/flows/{any_id}/deploy"), &env.alice, org, Some(json!({}))).await;
        assert!(!d.to_string().contains("ontology-action-unknown"), "{d}");
        env.db
            .execute_unprepared(&format!(
                "UPDATE flows SET status = 'deployed', deployed_version_id = \
                 (SELECT max(id) FROM flow_versions WHERE flow_id = {any_id}) WHERE id = {any_id}"
            ))
            .await
            .unwrap();
        let comp = object(&server, &env.alice, org, "compressor", "C1", json!({"serial": "S-1"})).await;
        let curl = format!("/api/v1/ontology/objects/{}/actions/start_maintenance", comp["id"].as_str().unwrap());
        let (st, r) = call(&server, "POST", &curl, &env.alice, org, Some(ok.clone())).await;
        match st {
            202 => assert_eq!(r["flows"].as_array().map(|f| f.len()), Some(1), "only the interface flow: {r}"),
            503 => assert_eq!(r["error"], "ontology-action-unavailable", "{r}"),
            _ => panic!("{st} {r}"),
        }

        // R2: a viewer never invokes.
        personal_org(&server, &env.bob).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "POST", &url, &env.bob, org, Some(ok)).await;
        assert_eq!(st, 403);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn recurrence_occurrences_are_materialized_and_kept_by_history() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, _) = call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        assert_eq!(st, 200);
        let today = chrono::Utc::now().date_naive();
        let day = |n: i64| (today + chrono::Duration::days(n)).to_string();
        let ranges = |id: String| {
            let server = &server;
            let token = env.alice.clone();
            async move {
                let (st, l) = call(server, "GET", &format!("/api/v1/time-ranges?scope_kind=object&scope_id={id}&limit=100"), &token, org, None).await;
                assert_eq!(st, 200, "{l}");
                l["results"].as_array().unwrap().clone()
            }
        };

        // Fixed, every 30 days from yesterday: today + 29, + 59, + 89.
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({
            "type_key": "maintenance_plan", "title": "Bad",
            "properties": {"schedule": {"start": day(0), "every": 0, "unit": "day"}}}))).await;
        assert_eq!((st, e["errors"]["fields"]["schedule"].as_str()), (400, Some("invalid")), "{e}");
        let fixed = object(&server, &env.alice, org, "maintenance_plan", "Greasing",
            json!({"schedule": {"start": day(-1), "every": 30, "unit": "day"}})).await;
        let fixed_id = fixed["id"].as_str().unwrap().to_string();
        let occ = ranges(fixed_id.clone()).await;
        let starts: Vec<&str> = occ.iter().map(|r| &r["planned_start"].as_str().unwrap()[..10]).collect();
        assert_eq!(starts, [day(29), day(59), day(89)], "{occ:?}");
        assert_eq!(occ[0]["origin"], "grid");
        assert_eq!(occ[0]["label"], "Greasing");
        assert_eq!(occ[0]["category"], "schedule");

        // A moved occurrence survives a rule change; untouched ones follow.
        let moved = occ[1]["id"].as_str().unwrap();
        let (st, _) = call(&server, "PATCH", &format!("/api/v1/time-ranges/{moved}"), &env.alice, org,
            Some(json!({"planned_start": format!("{}T00:00:00Z", day(62)), "planned_end": format!("{}T00:00:00Z", day(63))}))).await;
        assert_eq!(st, 200);
        let upd = json!({"title": "Greasing pumps", "expected_version": fixed["version"],
            "properties": {"schedule": {"start": day(-1), "every": 45, "unit": "day", "lead_days": 7}}});
        let (st, v) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{fixed_id}"), &env.alice, org, Some(upd)).await;
        assert_eq!(st, 200, "{v}");
        let starts: Vec<String> = ranges(fixed_id.clone()).await.iter().map(|r| r["planned_start"].as_str().unwrap()[..10].to_string()).collect();
        assert_eq!(starts, [day(44), day(62), day(89)]);
        // Untouched occurrences follow the title and the lead time; the
        // moved one keeps what it had.
        let occ = ranges(fixed_id.clone()).await;
        assert_eq!((occ[0]["label"].as_str(), occ[0]["attrs"]["lead_days"].as_i64()), (Some("Greasing pumps"), Some(7)), "{occ:?}");
        assert_eq!(occ[1]["label"], "Greasing");

        // Floating, never done: the overdue first date stays; done late,
        // the series restarts one period after the completion.
        let floating = object(&server, &env.alice, org, "maintenance_plan", "Oil",
            json!({"schedule": {"start": day(-10), "every": 60, "unit": "day", "floating": true}})).await;
        let fl_id = floating["id"].as_str().unwrap().to_string();
        let occ = ranges(fl_id.clone()).await;
        assert_eq!(&occ[0]["planned_start"].as_str().unwrap()[..10], day(-10));
        let first = occ[0]["id"].as_str().unwrap();
        let (st, _) = call(&server, "PATCH", &format!("/api/v1/time-ranges/{first}"), &env.alice, org,
            Some(json!({"actual_start": format!("{}T08:00:00Z", day(-1)), "actual_end": format!("{}T12:00:00Z", day(-1)), "attrs": {"status": "done"}}))).await;
        assert_eq!(st, 200);
        let starts: Vec<String> = ranges(fl_id.clone()).await.iter().map(|r| r["planned_start"].as_str().unwrap()[..10].to_string()).collect();
        assert_eq!(starts, [day(-10), day(59)]);

        // D188: an occurrence is written with the type's write role.
        personal_org(&server, &env.bob).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        env.db
            .execute_unprepared(&format!(
                "UPDATE object_type_versions v SET definition = jsonb_set(definition, '{{write_role}}', '\"admin\"') \
                 FROM object_types t WHERE v.object_type_id = t.id AND t.org_id = {org} AND t.key = 'maintenance_plan'"
            ))
            .await
            .unwrap();
        let occ = ranges(fl_id.clone()).await;
        let last = occ.last().unwrap()["id"].as_str().unwrap().to_string();
        let (st, e) = call(&server, "PATCH", &format!("/api/v1/time-ranges/{last}"), &env.bob, org, Some(json!({"attrs": {"status": "cancelled"}}))).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("ontology-write-forbidden")), "{e}");

        // Assistant: reads the calendar, proposes without writing, same rules.
        {
            use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
            use pnex_backend::services::ai::tools::{execute, ToolDeps};
            use pnex_backend::services::ontology::Actor;
            let deps = |role: OrgMemberRole| ToolDeps {
                db: &env.db,
                org_id: org,
                grants: pnex_backend::services::iam::Grants::managed(&role),
                prov: Default::default(),
                o2: None,
                config: None,
                app: None,
                actor: Some(Actor::manual(1, role)),
                frozen_at: None,
                caller: None,
                scope: None,
                headers: None,
            };
            let cal = execute(&deps(OrgMemberRole::Admin), "list_calendar", &json!({})).await.unwrap().value;
            let states: Vec<&str> = cal["occurrences"].as_array().unwrap().iter().filter_map(|o| o["state"].as_str()).collect();
            assert!(states.contains(&"done") && states.contains(&"planned"), "{cal}");
            let p = execute(&deps(OrgMemberRole::Admin), "propose_occurrence_change", &json!({"range_id": last, "change": "move", "date": day(70)})).await.unwrap().value;
            assert_eq!((p["executed"].as_bool(), p["change"].as_str()), (Some(false), Some("move")), "{p}");
            let (_, still) = call(&server, "GET", &format!("/api/v1/time-ranges/{last}"), &env.alice, org, None).await;
            assert_ne!(&still["planned_start"].as_str().unwrap()[..10], day(70), "a proposal writes nothing");
            let e = execute(&deps(OrgMemberRole::Member), "propose_occurrence_change", &json!({"range_id": last, "change": "cancel"})).await.unwrap_err();
            assert_eq!(e.code, Some("ontology-write-forbidden"));
            assert!(execute(&deps(OrgMemberRole::Admin), "propose_occurrence_change", &json!({"range_id": last, "change": "move"})).await.is_err());
        }

        // Archived: untouched future occurrences go, history stays.
        let (st, _) = call(&server, "DELETE", &format!("/api/v1/ontology/objects/{fl_id}"), &env.alice, org, None).await;
        assert!(st < 300, "{st}");
        // An archived scope is no longer listable by scope: read the org list.
        let (_, all) = call(&server, "GET", "/api/v1/time-ranges?limit=100", &env.alice, org, None).await;
        let left: Vec<&Value> = all["results"].as_array().unwrap().iter().filter(|r| r["scope_id"] == fl_id.as_str()).collect();
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(left[0]["attrs"]["status"], "done");
    })
    .await;
}

/// markets-research.md D915: an org type outside the markets packs names
/// its knowledge-time property; a read at an earlier instant leaves its
/// objects out, a type declaring a property that is no date-time is refused.
#[tokio::test]
#[serial]
async fn declared_knowledge_time_hides_later_facts() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let def = |known: &str, kind: &str| {
            json!({"def": {
                "key": "sighting", "name": "Sighting",
                "properties": [{"key": "seen_at", "name": "Seen at", "kind": kind}],
                "times": {"known_property": known}
            }})
        };
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/ontology/types",
            &env.alice,
            org,
            Some(def("seen_at", "text")),
        )
        .await;
        assert_eq!(
            (st, e["errors"]["fields"]["times.known_property"].as_str()),
            (400, Some("invalid")),
            "{e}"
        );
        let (st, e) = call(
            &server,
            "POST",
            "/api/v1/ontology/types",
            &env.alice,
            org,
            Some(def("nope", "date_time")),
        )
        .await;
        assert_eq!(st, 400, "an unknown property is refused: {e}");
        let (st, t) = call(
            &server,
            "POST",
            "/api/v1/ontology/types",
            &env.alice,
            org,
            Some(def("seen_at", "date_time")),
        )
        .await;
        assert_eq!(st, 201, "{t}");
        assert_eq!(t["def"]["times"]["known_property"], "seen_at", "{t}");
        let o = object(
            &server,
            &env.alice,
            org,
            "sighting",
            "Late report",
            json!({"seen_at": "2026-03-01T00:00:00Z"}),
        )
        .await;
        let oid = o["id"].as_str().unwrap();
        let query = |at: &'static str| {
            let server = &server;
            let token = env.alice.clone();
            async move {
                let (_, r) = call(
                    server,
                    "POST",
                    "/api/v1/ontology/query",
                    &token,
                    org,
                    Some(json!({"type_key": "sighting", "as_of": at})),
                )
                .await;
                r["count"].as_i64().unwrap()
            }
        };
        assert_eq!(
            query("2026-02-01T00:00:00Z").await,
            0,
            "known on 2026-03-01"
        );
        let (st, _) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{oid}?as_of=2026-02-01T00:00:00Z"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 404);
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let (_, r) = call(
            &server,
            "POST",
            "/api/v1/ontology/query",
            &env.alice,
            org,
            Some(json!({"type_key": "sighting", "as_of": now})),
        )
        .await;
        assert_eq!(r["count"], 1, "{r}");
    })
    .await;
}

/// external-apps.md D441: a type or link type declares the role of a shared
/// concept; an unknown role is refused, and a role names one type of the org.
#[tokio::test]
#[serial]
async fn a_role_names_one_type_of_the_org() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let post = |path: &'static str, body: Value| {
            let (server, token) = (&server, env.alice.clone());
            async move { call(server, "POST", path, &token, org, Some(body)).await }
        };
        let ty = |key: &str, role: &str| json!({"def": {"key": key, "name": key, "role": role}});
        let (st, t) = post("/api/v1/ontology/types", ty("contact", "person")).await;
        assert_eq!(st, 201, "{t}");
        assert_eq!(t["def"]["role"], "person");
        let (st, e) = post("/api/v1/ontology/types", ty("human", "person")).await;
        assert_eq!((st, e["errors"]["fields"]["role"].as_str()), (400, Some("unique")), "{e}");
        let (st, e) = post("/api/v1/ontology/types", ty("thing", "nope")).await;
        assert_eq!((st, e["errors"]["fields"]["role"].as_str()), (400, Some("invalid")), "{e}");
        let link = |key: &str, role: &str| {
            json!({"key": key, "name": key, "role": role, "from_types": ["contact"], "to_types": ["contact"]})
        };
        let (st, l) = post("/api/v1/ontology/link-types", link("acquainted", "knows")).await;
        assert_eq!(st, 201, "{l}");
        let (st, e) = post("/api/v1/ontology/link-types", link("met", "knows")).await;
        assert_eq!((st, e["errors"]["fields"]["role"].as_str()), (400, Some("unique")), "{e}");
        let (st, e) = post("/api/v1/ontology/link-types", link("likes", "person")).await;
        assert_eq!((st, e["errors"]["fields"]["role"].as_str()), (400, Some("invalid")), "{e}");
    })
    .await;
}

/// D369: an object or a link carries its id in an outside system; one
/// identity per target and system, one live target per org and system id.
#[tokio::test]
#[serial]
async fn external_ids_name_objects_and_links_in_outside_systems() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", &env.alice, org, None).await;
        let p1 = object(&server, &env.alice, org, "pump", "P1", json!({"serial": "1"})).await;
        let p2 = object(&server, &env.alice, org, "pump", "P2", json!({"serial": "2"})).await;
        let ids = |o: &Value| format!("/api/v1/ontology/objects/{}/external-ids", o["id"].as_str().unwrap());

        let (st, x) = call(&server, "PUT", &format!("{}/erp", ids(&p1)), &env.alice, org,
            Some(json!({"external_id": " 42 ", "version": "v1", "direction": "in"}))).await;
        assert_eq!(st, 200, "{x}");
        assert_eq!((x["external_id"].clone(), x["object_id"].clone()), (json!("42"), p1["id"].clone()));
        let (st, l) = call(&server, "GET", &ids(&p1), &env.alice, org, None).await;
        assert_eq!((st, l["count"].clone(), l["results"][0]["system"].clone()), (200, json!(1), json!("erp")), "{l}");
        let resolve = "/api/v1/ontology/external-ids?system=erp&external_id=42";
        let (st, r) = call(&server, "GET", resolve, &env.alice, org, None).await;
        assert_eq!((st, r["object_id"].clone()), (200, p1["id"].clone()), "{r}");

        // One live object per system id; the version guards a sync.
        let (st, e) = call(&server, "PUT", &format!("{}/erp", ids(&p2)), &env.alice, org,
            Some(json!({"external_id": "42", "direction": "in"}))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-external-id-taken")), "{e}");
        let (st, e) = call(&server, "PUT", &format!("{}/erp", ids(&p1)), &env.alice, org,
            Some(json!({"external_id": "42", "version": "v2", "direction": "in", "expected_version": "v0"}))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-external-version-conflict")), "{e}");
        let (st, x) = call(&server, "PUT", &format!("{}/erp", ids(&p1)), &env.alice, org,
            Some(json!({"external_id": "42", "version": "v2", "direction": "both", "expected_version": "v1"}))).await;
        assert_eq!((st, x["version"].clone(), x["direction"].clone()), (200, json!("v2"), json!("both")), "{x}");
        for (system, body) in [("Erp", json!({"external_id": "1", "direction": "in"})),
                               ("erp", json!({"external_id": " ", "direction": "in"})),
                               ("erp", json!({"external_id": "1", "direction": "sideways"}))] {
            let (st, _) = call(&server, "PUT", &format!("{}/{system}", ids(&p1)), &env.alice, org, Some(body)).await;
            assert!(st == 400 || st == 422, "{st}");
        }

        // A link has its own identities: the same system id is no conflict.
        let (st, lk) = link(&server, &env.alice, org,
            json!({"link_type": "feeds", "source_id": p1["id"], "target_id": p2["id"]})).await;
        assert!(st < 300, "{lk}");
        let (st, x) = call(&server, "PUT", &format!("/api/v1/ontology/links/{}/external-ids/erp", lk["id"]), &env.alice, org,
            Some(json!({"external_id": "42", "direction": "out"}))).await;
        assert_eq!((st, x["link_id"].clone()), (200, lk["id"].clone()), "{x}");
        let (st, r) = call(&server, "GET", &format!("{resolve}&kind=link"), &env.alice, org, None).await;
        assert_eq!((st, r["link_id"].clone()), (200, lk["id"].clone()), "{r}");

        // R1: another org sees and writes nothing.
        for method in ["GET", "PUT", "DELETE"] {
            let path = if method == "GET" { ids(&p1) } else { format!("{}/erp", ids(&p1)) };
            let body = (method == "PUT").then(|| json!({"external_id": "9", "direction": "in"}));
            let (st, _) = call(&server, method, &path, &env.bob, org_b, body).await;
            assert_eq!(st, 404, "{method}");
        }
        let (st, _) = call(&server, "GET", resolve, &env.bob, org_b, None).await;
        assert_eq!(st, 404);

        // R2: a viewer reads, never writes.
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "GET", &ids(&p1), &env.bob, org, None).await;
        assert_eq!(st, 200);
        let (st, e) = call(&server, "PUT", &format!("{}/erp", ids(&p1)), &env.bob, org,
            Some(json!({"external_id": "9", "direction": "in"}))).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("access-denied")));
        let (st, e) = call(&server, "DELETE", &format!("{}/erp", ids(&p1)), &env.bob, org, None).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("access-denied")));

        // An archived holder gives its id up; an erased object keeps none.
        let (st, _) = call(&server, "DELETE", &format!("/api/v1/ontology/objects/{}", p1["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!(st, 204);
        let (st, x) = call(&server, "PUT", &format!("{}/erp", ids(&p2)), &env.alice, org,
            Some(json!({"external_id": "42", "direction": "in"}))).await;
        assert_eq!((st, x["object_id"].clone()), (200, p2["id"].clone()), "{x}");
        let (st, _) = call(&server, "POST", &format!("/api/v1/ontology/objects/{}/erase", p2["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert!(st < 300, "{st}");
        let (_, l) = call(&server, "GET", &ids(&p2), &env.alice, org, None).await;
        assert_eq!(l["count"], 0, "{l}");
        let (st, _) = call(&server, "DELETE", &format!("{}/erp", ids(&p2)), &env.alice, org, None).await;
        assert_eq!(st, 409, "an erased shell is never written");
    })
    .await;
}

/// D369: a query filters on an external id and returns the ids of its
/// rows; an identity of another org never matches.
#[tokio::test]
#[serial]
async fn queries_filter_and_return_external_ids() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        for (token, o) in [(&env.alice, org), (&env.bob, org_b)] {
            call(&server, "POST", "/api/v1/ontology/packs/maintenance/install", token, o, None).await;
        }
        let p1 = object(&server, &env.alice, org, "pump", "P1", json!({"serial": "1", "rated_flow": 3})).await;
        let p2 = object(&server, &env.alice, org, "pump", "P2", json!({"serial": "2"})).await;
        let p3 = object(&server, &env.alice, org, "pump", "P3", json!({"serial": "3"})).await;
        let pb = object(&server, &env.bob, org_b, "pump", "PB", json!({"serial": "1"})).await;
        let put = |token: &str, o: i64, obj: &Value, id: &str| {
            let (server, token, path) = (&server, token.to_string(), format!(
                "/api/v1/ontology/objects/{}/external-ids/erp", obj["id"].as_str().unwrap()));
            let body = json!({"external_id": id, "direction": "in"});
            async move { call(server, "PUT", &path, &token, o, Some(body)).await.0 }
        };
        assert_eq!(put(&env.alice, org, &p1, "42").await, 200);
        assert_eq!(put(&env.alice, org, &p2, "43").await, 200);
        assert_eq!(put(&env.bob, org_b, &pb, "42").await, 200);

        let q = |token: &str, o: i64, body: Value| {
            let (server, token) = (&server, token.to_string());
            async move { call(server, "POST", "/api/v1/ontology/query", &token, o, Some(body)).await }
        };
        let ids = |r: &Value| -> Vec<Value> {
            r["rows"].as_array().unwrap().iter().map(|row| row["object"]["id"].clone()).collect()
        };
        let pump = |f: Value| json!({"type_key": "pump", "filters": [f]});
        let (st, r) = q(&env.alice, org, pump(json!({"key": "@external:erp", "op": "eq", "value": "42"}))).await;
        assert_eq!((st, ids(&r)), (200, vec![p1["id"].clone()]), "{r}");
        assert!(r["rows"][0].get("external_ids").is_none(), "only on request: {r}");
        // A form sends text: it finds the number, and text that looks like one stays text.
        for (key, op, n) in [("rated_flow", "eq", 1), ("rated_flow", "ne", 2), ("serial", "eq", 1)] {
            let (_, r) = q(&env.alice, org, pump(json!({"key": key, "op": op, "value": "3"}))).await;
            assert_eq!(r["count"], n, "{key} {op}: {r}");
        }
        let (_, r) = q(&env.alice, org, pump(json!({"key": "@external:erp", "op": "eq", "value": 42}))).await;
        assert_eq!(ids(&r), vec![p1["id"].clone()], "a number is its text");
        let (_, r) = q(&env.alice, org, pump(json!({"key": "@external:erp", "op": "in", "value": ["42", "43", "99"]}))).await;
        assert_eq!(r["count"], 2, "{r}");
        let (_, r) = q(&env.alice, org, pump(json!({"key": "@external:erp", "op": "missing"}))).await;
        assert_eq!(ids(&r), vec![p3["id"].clone()], "{r}");
        let (_, r) = q(&env.alice, org, pump(json!({"key": "@external:crm", "op": "exists"}))).await;
        assert_eq!(r["count"], 0, "another system");
        let mut body = pump(json!({"key": "@external:erp", "op": "exists"}));
        body["with_external_ids"] = json!(true);
        let (_, r) = q(&env.alice, org, body).await;
        assert_eq!(r["count"], 2, "{r}");
        assert_eq!(r["rows"][0]["external_ids"], json!({"erp": "42"}), "{r}");
        // On the objects a traversal reaches.
        let (st, _) = link(&server, &env.alice, org,
            json!({"link_type": "feeds", "source_id": p3["id"], "target_id": p1["id"]})).await;
        assert!(st < 300);
        let (_, r) = q(&env.alice, org, json!({"ids": [p3["id"]], "traverse": [{"link_type": "feeds"}],
            "reached": [{"key": "@external:erp", "op": "eq", "value": "42"}]})).await;
        assert_eq!(ids(&r), vec![p1["id"].clone()], "{r}");
        // A metric counts apart.
        let (st, r) = call(&server, "POST", "/api/v1/ontology/aggregate/query", &env.alice, org, Some(json!({
            "query": {"type_key": "pump"},
            "metrics": [{"key": "n", "op": "count", "where": {"key": "@external:erp", "op": "exists"}}]}))).await;
        assert_eq!((st, r["groups"][0]["values"]["n"]["value"].clone()), (200, json!(2.0)), "{r}");
        // Other operators and malformed systems are refused.
        for f in [json!({"key": "@external:erp", "op": "contains", "value": "4"}),
                  json!({"key": "@external:Erp", "op": "eq", "value": "42"}),
                  json!({"key": "@external:erp", "op": "eq", "value": " "})] {
            let (st, _) = q(&env.alice, org, pump(f.clone())).await;
            assert_eq!(st, 400, "{f}");
        }
        // R1: org B's identity 42 names its own pump, never org A's.
        let (_, r) = q(&env.bob, org_b, pump(json!({"key": "@external:erp", "op": "eq", "value": "42"}))).await;
        assert_eq!(ids(&r), vec![pb["id"].clone()], "{r}");
        let (_, r) = q(&env.bob, org_b, pump(json!({"key": "@external:erp", "op": "eq", "value": "43"}))).await;
        assert_eq!(r["count"], 0, "{r}");
    })
    .await;
}

/// D369: an import keyed `@external:<system>` finds its objects by their
/// identity and writes it on the ones it creates.
#[tokio::test]
#[serial]
async fn an_import_keys_objects_by_their_external_id() {
    with_app(|server, env| async move {
        use pnex_backend::services::ontology::imports::{write_rows, RowsWriter};
        let org = personal_org(&server, &env.alice).await;
        call(
            &server,
            "POST",
            "/api/v1/ontology/packs/maintenance/install",
            &env.alice,
            org,
            None,
        )
        .await;
        let m = pnex_core::ontology::import::from_value(json!({
            "key": "erp_pumps", "name": "Pumps",
            "objects": [{"as": "pump", "type": "pump", "key": "@external:erp", "title": "name",
                         "properties": {"@external:erp": "ref", "serial": "serial"}}]
        }))
        .unwrap();
        let w = RowsWriter {
            org_id: org,
            pipeline: "test/erp",
            step: "pumps",
            source_ref: "pipeline:test",
            author: None,
            reads: &[],
            snapshot: false,
            dry: false,
        };
        let rows = |serial: &str| {
            vec![
                json!({"ref": 10, "name": "A", "serial": serial}),
                json!({"ref": "11", "name": "B", "serial": "b"}),
            ]
        };
        let first = write_rows(&env.db, &w, &m, &rows("a")).await.unwrap();
        assert_eq!(first.counts.created, 2, "{:?}", first.counts);
        let (st, r) = call(
            &server,
            "GET",
            "/api/v1/ontology/external-ids?system=erp&external_id=10",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!((st, r["direction"].clone()), (200, json!("in")), "{r}");
        let (_, o) = call(
            &server,
            "GET",
            &format!(
                "/api/v1/ontology/objects/{}",
                r["object_id"].as_str().unwrap()
            ),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(
            (o["title"].clone(), o["properties"]["serial"].clone()),
            (json!("A"), json!("a")),
            "{o}"
        );
        let again = write_rows(&env.db, &w, &m, &rows("a2")).await.unwrap();
        assert_eq!(
            (again.counts.created, again.counts.updated),
            (0, 1),
            "{:?}",
            again.counts
        );
    })
    .await;
}

/// SEC-97: an org type named like a label-only kind (`rule`) labels its
/// objects under `object:rule`; the bare kind stays the rules table, and a
/// label query on the type finds the object.
#[tokio::test]
#[serial]
async fn an_org_type_named_rule_keeps_its_own_labels() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let (st, t) = call(
            &server,
            "POST",
            "/api/v1/ontology/types",
            &env.alice,
            org,
            Some(json!({"def": {"key": "rule", "name": "Rule", "properties": []}})),
        )
        .await;
        assert_eq!(st, 201, "{t}");
        let o = object(&server, &env.alice, org, "rule", "R1", json!({})).await;
        let id = o["native_id"].as_str().unwrap();
        let labels = json!({"labels": {"zone": "north"}});
        let (st, e) = call(
            &server,
            "PUT",
            &format!("/api/v1/resources/rule/{id}/labels"),
            &env.alice,
            org,
            Some(labels.clone()),
        )
        .await;
        assert_eq!(st, 404, "the bare kind is the rules table: {e}");
        let (st, e) = call(
            &server,
            "PUT",
            &format!("/api/v1/resources/object:rule/{id}/labels"),
            &env.alice,
            org,
            Some(labels),
        )
        .await;
        assert_eq!(st, 200, "{e}");
        let (st, e) = call(
            &server,
            "PUT",
            &format!("/api/v1/resources/object:device/{id}/labels"),
            &env.alice,
            org,
            Some(json!({"labels": {}})),
        )
        .await;
        assert_eq!(st, 400, "a native type keeps its bare kind: {e}");
        let (_, r) = call(
            &server,
            "POST",
            "/api/v1/ontology/query",
            &env.alice,
            org,
            Some(json!({"type_key": "rule", "label": "zone:north"})),
        )
        .await;
        assert_eq!(r["count"], 1, "{r}");
    })
    .await;
}
