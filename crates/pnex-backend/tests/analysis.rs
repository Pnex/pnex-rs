//! Read-only SQL (analysis.md D825–D828): what a query may read is fixed when it is
//! sent, under its author's rights and markings; the worker part is tested in
//! `pnex-pipeline-worker/tests/run.rs`.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL) and the compose `rustfs` service.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement};
use serde_json::{json, Value};
use serial_test::serial;

struct Env {
    alice: String,
    bob: String,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env, loco_rs::app::AppContext) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let env = Env {
        alice: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000a",
            "alice",
            "alice@example.com",
        ),
        bob: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000b",
            "bob",
            "bob@example.com",
        ),
    };
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, env, ctx).await;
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
    let text = res.text();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn sql(db: &DatabaseConnection, text: &str) -> Vec<QueryResult> {
    db.query_all_raw(Statement::from_string(DatabaseBackend::Postgres, text))
        .await
        .unwrap()
}

async fn table(server: &axum_test::TestServer, token: &str, org: i64, name: &str) -> String {
    let (s, d) = call(
        server,
        token,
        org,
        "POST",
        "/api/v1/datasets",
        Some(json!({ "name": name })),
    )
    .await;
    assert_eq!(s, 201, "{d}");
    let id = d["id"].as_str().unwrap().to_string();
    let res = server
        .post(&format!("/api/v1/datasets/{id}/transactions/csv"))
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .text("name,salary\nAda,5000\nBob,4000\n".to_string())
        .await;
    assert!(res.status_code().is_success(), "{}", res.text());
    id
}

#[tokio::test]
#[serial]
async fn a_query_fixes_what_its_author_may_read() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let a = env.alice.as_str();
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
        let staff = table(&server, a, org, "staff").await;
        let secret = table(&server, a, org, "secret").await;
        call(&server, a, org, "POST", "/api/v1/governance/markings", Some(json!({ "key": "hr", "name": "HR" }))).await;
        call(&server, a, org, "POST", &format!("/api/v1/datasets/{secret}/markings"),
            Some(json!({ "markings": ["hr"] }))).await;
        let (s, t) = call(&server, a, org, "POST", "/api/v1/ontology/types", Some(json!({
            "def": { "key": "employee", "name": "Employee",
                     "properties": [{ "key": "salary", "name": "Salary", "kind": "text", "max_len": 16 }] } }))).await;
        assert_eq!(s, 201, "{t}");
        for (title, salary) in [("Ada", "5000"), ("Bob", "4000")] {
            call(&server, a, org, "POST", "/api/v1/ontology/objects",
                Some(json!({ "type_key": "employee", "title": title, "properties": { "salary": salary } }))).await;
        }
        let (_, hidden) = call(&server, a, org, "POST", "/api/v1/ontology/objects",
            Some(json!({ "type_key": "employee", "title": "Cy", "properties": { "salary": "9000" } }))).await;
        call(&server, a, org, "POST", &format!("/api/v1/ontology/objects/{}/markings", hidden["id"].as_str().unwrap()),
            Some(json!({ "markings": ["hr"] }))).await;

        // A viewer may not run queries.
        let body = json!({ "sql": "SELECT * FROM staff JOIN objects.employee e ON true" });
        let (s, _) = call(&server, &env.bob, org, "POST", "/api/v1/analysis/queries", Some(body.clone())).await;
        assert_eq!(s, 403);

        let (s, q) = call(&server, a, org, "POST", "/api/v1/analysis/queries", Some(body.clone())).await;
        assert_eq!((s, q["state"].as_str()), (202, Some("queued")), "{q}");
        let id = q["id"].as_str().unwrap().to_string();
        let row = &sql(&ctx.db, &format!("SELECT tables, refused, objects FROM analysis_queries WHERE id = '{id}'")).await[0];
        let tables: Value = row.try_get("", "tables").unwrap();
        let refused: Value = row.try_get("", "refused").unwrap();
        let objects: Value = row.try_get("", "objects").unwrap();
        assert_eq!(tables["staff"], json!(staff), "{tables}");
        assert!(tables.get("secret").is_none() && refused == json!(["secret"]), "{tables} {refused}");
        // The objects as alice sees them: the marked one is absent.
        let key = objects["employee"].as_str().unwrap();
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let bytes = store.get_bytes(key).await.unwrap().unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("Ada") && text.contains("Bob") && !text.contains("Cy"), "frozen view");

        // One at a time; a query of someone else does not exist for them.
        let (s, e) = call(&server, a, org, "POST", "/api/v1/analysis/queries", Some(body.clone())).await;
        assert_eq!((s, e["error"].as_str()), (409, Some("analysis-busy")), "{e}");
        // A live block asks for reuse: the same text answers the running query.
        let mut reuse = body.clone();
        reuse["max_age_secs"] = json!(300);
        let (s, again) = call(&server, a, org, "POST", "/api/v1/analysis/queries", Some(reuse.clone())).await;
        assert_eq!((s, again["id"].as_str()), (202, Some(id.as_str())), "{again}");
        // Done ten minutes ago: too old, a new run.
        sql(&ctx.db, &format!("UPDATE analysis_queries SET state = 'done', finished_at = now() - interval '10 minutes' WHERE id = '{id}'")).await;
        let (s, fresh) = call(&server, a, org, "POST", "/api/v1/analysis/queries", Some(reuse)).await;
        assert_eq!(s, 202, "{fresh}");
        assert_ne!(fresh["id"].as_str(), Some(id.as_str()), "not reused past 5 minutes");
        let (s, _) = call(&server, a, org, "GET", &format!("/api/v1/analysis/queries/{id}"), None).await;
        assert_eq!(s, 200);
        let (s, _) = call(&server, &env.bob, org, "GET", &format!("/api/v1/analysis/queries/{id}"), None).await;
        assert_eq!(s, 403, "a viewer has no analysis:run");
        let (s, e) = call(&server, a, org, "POST", "/api/v1/analysis/queries", Some(json!({ "sql": " " }))).await;
        assert_eq!(s, 400, "{e}");
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
    })
    .await;
}

/// SEC-119: a kept result is refused once its author lost a clearance it was read with.
#[tokio::test]
#[serial]
async fn a_kept_result_is_not_read_past_a_clearance() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let a = env.alice.as_str();
        let me = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {a}"))
            .await
            .json::<Value>()["id"]
            .as_i64()
            .unwrap();
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
        table(&server, a, org, "staff").await;
        let secret = table(&server, a, org, "secret").await;
        let post = |path: String, body: Value| {
            let server = &server;
            async move { call(server, a, org, "POST", &path, Some(body)).await }
        };
        post("/api/v1/governance/markings".into(), json!({ "key": "hr", "name": "HR" })).await;
        post(format!("/api/v1/datasets/{secret}/markings"), json!({ "markings": ["hr"] })).await;
        let (s, t) = post("/api/v1/ontology/types".into(),
            json!({ "def": { "key": "employee", "name": "Employee", "properties": [] } })).await;
        assert_eq!(s, 201, "{t}");
        let (_, cy) = post("/api/v1/ontology/objects".into(),
            json!({ "type_key": "employee", "title": "Cy", "properties": {} })).await;
        post(format!("/api/v1/ontology/objects/{}/markings", cy["id"].as_str().unwrap()),
            json!({ "markings": ["hr"] })).await;
        let grant = |id: &str| format!(
            "INSERT INTO clearances (id, org_id, user_id, marking_id, purpose, expires_at) \
             SELECT '{id}', {org}, {me}, id, 'audit', now() + interval '1 day' FROM markings WHERE org_id = {org}");
        let first = "00000000-0000-0000-0000-0000000000c1";
        sql(&ctx.db, &grant(first)).await;

        let mut ids = Vec::new();
        for text in ["SELECT * FROM secret", "SELECT * FROM objects.employee", "SELECT * FROM staff"] {
            let (s, q) = post("/api/v1/analysis/queries".into(), json!({ "sql": text })).await;
            assert_eq!(s, 202, "{q}");
            let id = q["id"].as_str().unwrap().to_string();
            sql(&ctx.db, &format!("UPDATE analysis_queries SET state = 'done', finished_at = now(), \
                result = '{{\"columns\":[\"a\"],\"rows\":[[\"1\"]]}}' WHERE id = '{id}'")).await;
            ids.push(id);
        }
        let read = |id: String, tail: &'static str| {
            let server = &server;
            async move {
                let (s, v) = call(server, a, org, "GET", &format!("/api/v1/analysis/queries/{id}{tail}"), None).await;
                (s, v["errors"]["table"].as_str().map(str::to_string), v)
            }
        };
        for id in &ids {
            let (s, _, v) = read(id.clone(), "").await;
            assert_eq!(s, 200, "cleared: {v}");
        }
        sql(&ctx.db, "UPDATE clearances SET revoked_at = now()").await;
        for (id, table) in ids.iter().zip(["secret", "objects.employee"]) {
            for tail in ["", "/export"] {
                let (s, t, v) = read(id.clone(), tail).await;
                assert_eq!((s, v["error"].as_str()), (403, Some("marking-required")), "{table}{tail}: {v}");
                assert!(v.to_string().contains(table), "{t:?} {v}");
            }
        }
        assert_eq!(read(ids[2].clone(), "").await.0, 200, "no marked table read");
        // Cleared again: readable again.
        sql(&ctx.db, &grant("00000000-0000-0000-0000-0000000000c2")).await;
        assert_eq!(read(ids[1].clone(), "").await.0, 200);
        // Objects hidden during the run are not in the result: nothing to refuse.
        sql(&ctx.db, "DELETE FROM clearances").await;
        assert_eq!(read(ids[1].clone(), "").await.0, 200);
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
    })
    .await;
}

/// D948: a named query of an installed pack runs as the caller's analysis
/// query, each value a literal of its type.
#[tokio::test]
#[serial]
async fn a_named_query_runs_with_typed_values() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "viewer",
        )
        .await;
        let a = env.alice.as_str();
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
        let (s, list) = call(&server, a, org, "GET", "/api/v1/analysis/named", None).await;
        assert_eq!(
            (s, list["count"].as_i64()),
            (200, Some(0)),
            "no pack, no query: {list}"
        );
        let (s, r) = call(
            &server,
            a,
            org,
            "POST",
            "/api/v1/ontology/packs/markets/install",
            None,
        )
        .await;
        assert_eq!(s, 200, "{r}");
        let (_, list) = call(&server, a, org, "GET", "/api/v1/analysis/named", None).await;
        assert!(
            list["results"]
                .as_array()
                .unwrap()
                .iter()
                .any(|q| q["pack"] == "markets" && q["key"] == "market_moves"),
            "{list}"
        );
        let url = "/api/v1/analysis/named/markets/market_moves";
        let good = json!({ "params": { "from": "2026-01-01", "to": "2026-01-31" } });
        let (s, _) = call(&server, &env.bob, org, "POST", url, Some(good.clone())).await;
        assert_eq!(s, 403, "a viewer has no analysis:run");
        let (s, e) = call(
            &server,
            a,
            org,
            "POST",
            url,
            Some(json!({ "params": { "from": "2026-01-01", "to": "x' OR 1=1" } })),
        )
        .await;
        assert_eq!(
            (s, e["errors"]["fields"]["params.to"].as_str()),
            (400, Some("invalid")),
            "{e}"
        );
        let (s, e) = call(
            &server,
            a,
            org,
            "POST",
            url,
            Some(json!({ "params": { "from": "2026-01-01" } })),
        )
        .await;
        assert_eq!(
            (s, e["errors"]["fields"]["params.to"].as_str()),
            (400, Some("required")),
            "{e}"
        );
        let (s, e) = call(
            &server,
            a,
            org,
            "POST",
            "/api/v1/analysis/named/markets/nope",
            Some(good.clone()),
        )
        .await;
        assert_eq!(
            (s, e["error"].as_str()),
            (404, Some("named-query-not-found")),
            "{e}"
        );
        let (s, q) = call(&server, a, org, "POST", url, Some(good)).await;
        assert_eq!((s, q["state"].as_str()), (202, Some("queued")), "{q}");
        let id = q["id"].as_str().unwrap();
        let row = &sql(
            &ctx.db,
            &format!("SELECT sql FROM analysis_queries WHERE id = '{id}'"),
        )
        .await[0];
        let text: String = row.try_get("", "sql").unwrap();
        assert!(
            text.contains("BETWEEN DATE '2026-01-01' AND DATE '2026-01-31'"),
            "{text}"
        );
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
    })
    .await;
}

/// D1395: the question the docs of the `anomaly` node give runs on a Table, one row per
/// series with its instants and values as lists of numbers.
#[tokio::test]
#[serial]
async fn a_question_gives_the_history_of_each_series() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let a = env.alice.as_str();
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
        let csv = b"account,minute,failures\nada,2026-12-19T10:01:00Z,4\nada,2026-12-19T10:00:00Z,3\nbob,2026-12-19T10:00:00Z,0\n";
        common::load_table(&server, a, org, "login_failures", csv).await;
        let worker = common::spawn_pipeline_worker();
        let text = "SELECT account AS topic, \
            string_agg(CAST(date_part('epoch', CAST(minute AS timestamp)) AS text), ',' ORDER BY minute) AS at, \
            string_agg(CAST(failures AS text), ',' ORDER BY minute) AS value \
            FROM login_failures GROUP BY account ORDER BY topic";
        let (s, q) = call(&server, a, org, "POST", "/api/v1/analysis/queries", Some(json!({ "sql": text }))).await;
        assert_eq!(s, 202, "{q}");
        let path = format!("/api/v1/analysis/queries/{}", q["id"].as_str().unwrap());
        let mut done = Value::Null;
        for _ in 0..150 {
            done = call(&server, a, org, "GET", &path, None).await.1;
            if done["state"] == "done" || done["state"] == "failed" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        worker.abort();
        assert_eq!(done["state"], "done", "{done}");
        let rows = done["rows"].as_array().unwrap_or_else(|| panic!("{done}"));
        assert_eq!(rows.len(), 2, "{done}");
        let numbers = |v: &Value| -> Vec<f64> {
            v.as_str().unwrap().split(',').map(|x| x.parse().unwrap()).collect()
        };
        assert_eq!(rows[0][0], "ada", "{done}");
        assert_eq!(numbers(&rows[0][1]), [1797674400.0, 1797674460.0], "{done}");
        assert_eq!(numbers(&rows[0][2]), [3.0, 4.0], "{done}");
    })
    .await;
}
