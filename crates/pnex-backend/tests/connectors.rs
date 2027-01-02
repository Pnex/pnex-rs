//! Connectors (pipelines.md D352): an org's pipeline reads an outside database
//! into a table with a `connector` step, read-only, with the password in the
//! vault and rights checked on each run.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL, which also plays the outside database) and the
//! compose `rustfs` service.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
use pnex_backend::services::ai::tools::{execute, ToolDeps};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement, TransactionTrait,
};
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
            pnex_backend::services::markets::init(&ctx);
            let worker = common::spawn_pipeline_worker();
            f(server, env, ctx).await;
            worker.abort();
        },
    )
    .await;
}

struct Api<'a> {
    server: &'a axum_test::TestServer,
    token: &'a str,
    org: i64,
}

impl Api<'_> {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let req = match method {
            "GET" => self.server.get(path),
            "POST" => self.server.post(path),
            "PUT" => self.server.put(path),
            "DELETE" => self.server.delete(path),
            _ => unreachable!(),
        }
        .add_header("Authorization", format!("Bearer {}", self.token))
        .add_header("X-Org-Id", self.org.to_string());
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

    /// Saves an org pipeline; its id.
    async fn save(&self, name: &str, document: &str) -> String {
        let (s, p) = self
            .call(
                "POST",
                "/api/v1/pipelines",
                Some(json!({ "name": name, "document": document })),
            )
            .await;
        assert_eq!(s, 201, "{p}");
        p["id"].as_str().unwrap().to_string()
    }

    /// Saves the next version of an org pipeline.
    async fn update(&self, id: &str, document: &str) {
        let path = format!("/api/v1/pipelines/{id}");
        let (_, p) = self.call("GET", &path, None).await;
        let (s, e) = self
            .call(
                "PUT",
                &path,
                Some(json!({ "document": document, "expected_version": p["version"] })),
            )
            .await;
        assert_eq!(s, 200, "{e}");
    }

    /// Runs an org pipeline from the server's queue; the run.
    async fn run(&self, ctx: &loco_rs::app::AppContext, id: &str) -> Value {
        let runs = format!("/api/v1/pipelines/{id}/runs");
        let (s, r) = self.call("POST", &runs, None).await;
        assert_eq!(s, 202, "{r}");
        assert!(pnex_backend::services::pipelines::run_next(ctx)
            .await
            .unwrap());
        let run = format!("{runs}/{}", r["id"].as_str().unwrap());
        self.call("GET", &run, None).await.1
    }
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

async fn sql(db: &DatabaseConnection, text: &str) -> Vec<QueryResult> {
    db.query_all_raw(Statement::from_string(DatabaseBackend::Postgres, text))
        .await
        .unwrap()
}

/// The test database, seen as an outside one.
fn outside() -> (String, i32, String, String, String) {
    let url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://pnex:pnex@localhost:5432/pnex_test".to_string());
    let u = reqwest::Url::parse(&url).unwrap();
    (
        u.host_str().unwrap().to_string(),
        u.port().unwrap_or(5432) as i32,
        u.path().trim_start_matches('/').to_string(),
        u.username().to_string(),
        u.password().unwrap_or_default().to_string(),
    )
}

fn connector_body(name: &str) -> Value {
    let (host, port, database, username, password) = outside();
    json!({ "name": name, "kind": "postgres", "host": host, "port": port, "database": database,
            "username": username, "tls": false, "password": { "value": password } })
}

/// A pipeline that reads the connector `c` into the table `table`.
fn doc(c: Value, table: &str, replace: bool) -> String {
    json!({ "key": "p", "steps": [
        { "connector": c },
        { "read": { "as": "rows", "from": "raw", "format": "csv" } },
        { "write": { "from": "rows", "table": { "name": table, "replace": replace } } }
    ] })
    .to_string()
}

fn sql_doc(query: &str) -> String {
    doc(
        json!({ "as": "raw", "name": "erp", "query": query }),
        "suppliers_table",
        true,
    )
}

#[tokio::test]
#[serial]
async fn a_pipeline_reads_an_outside_database_into_a_table() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let db = &ctx.db;
        sql(db, "DROP TABLE IF EXISTS outside_suppliers").await;
        sql(
            db,
            "CREATE TABLE outside_suppliers (code text, name text, note text)",
        )
        .await;
        sql(
            db,
            "INSERT INTO outside_suppliers VALUES ('A1', 'Acme, Inc', 'say \"hi\"'), ('B2', 'Beta', NULL)",
        )
        .await;
        // Created, password held in the vault: its reference is shown, never its value.
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(connector_body("erp")))
            .await;
        assert_eq!(s, 201, "{c}");
        assert_eq!(c["password"]["name"], "connector/erp/auth", "{c}");
        assert_eq!(c["password"].as_object().unwrap().len(), 2, "{c}");
        assert_eq!(c["has_password"], true);
        let id = c["id"].as_str().unwrap().to_string();
        let (s, t) = api
            .call("POST", &format!("/api/v1/connectors/{id}/test"), None)
            .await;
        assert_eq!((s, t["ok"].as_bool()), (200, Some(true)), "{t}");

        let p = api
            .save(
                "suppliers",
                &sql_doc("SELECT code, name, note FROM outside_suppliers ORDER BY code"),
            )
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        // No host or user in the run.
        assert!(!r.to_string().contains(&outside().0), "{r}");

        // The table holds the rows, quoting intact, and a pipeline could read it.
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        let table = list["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == "suppliers_table")
            .expect("the table")
            .clone();
        assert_eq!(table["rows"], 2, "{table}");
        let (s, sample) = api
            .call(
                "GET",
                &format!("/api/v1/datasets/{}/sample", table["id"].as_str().unwrap()),
                None,
            )
            .await;
        assert_eq!(s, 200, "{sample}");
        assert_eq!(sample["rows"][0][1], "Acme, Inc", "{sample}");
        assert_eq!(sample["rows"][0][2], "say \"hi\"", "{sample}");

        // Read-only, one statement, and nothing can get out of the parenthesis.
        for hostile in [
            "DELETE FROM outside_suppliers RETURNING *",
            "UPDATE outside_suppliers SET name = 'x' RETURNING *",
            "SELECT 1; DELETE FROM outside_suppliers",
            "SELECT 1) TO STDOUT; DELETE FROM outside_suppliers; COPY (SELECT 1",
            "SELECT 1) TO STDOUT; COMMIT; DELETE FROM outside_suppliers; COPY (SELECT 1",
            "DROP TABLE outside_suppliers",
            "COPY outside_suppliers TO PROGRAM 'true'",
            "SELECT pg_read_file('/etc/passwd') /*",
        ] {
            api.update(&p, &sql_doc(hostile)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "failed", "{hostile}: {r}");
            assert_eq!(r["code"], "connector-query-invalid", "{hostile}: {r}");
        }
        let left: i64 = sql(db, "SELECT count(*) AS n FROM outside_suppliers").await[0]
            .try_get("", "n")
            .unwrap();
        assert_eq!(left, 2, "nothing was written");

        // A connector of nobody, a wrong password: a code, never the server's text.
        let (s, c2) = api
            .call(
                "POST",
                "/api/v1/connectors",
                Some({
                    let mut b = connector_body("broken");
                    b["password"] = json!({ "value": "wrong" });
                    b["port"] = json!(1);
                    b
                }),
            )
            .await;
        assert_eq!(s, 201, "{c2}");
        let (_, t) = api
            .call(
                "POST",
                &format!("/api/v1/connectors/{}/test", c2["id"].as_str().unwrap()),
                None,
            )
            .await;
        assert_eq!(t["ok"], false, "{t}");
        assert_eq!(t["code"], "connector-unreachable", "{t}");

        // Moved elsewhere, the stored password does not follow.
        let mut moved = connector_body("erp");
        moved["host"] = json!("other.example.org");
        moved["expected_version"] = json!(1);
        moved.as_object_mut().unwrap().remove("password");
        let (s, e) = api
            .call("PUT", &format!("/api/v1/connectors/{id}"), Some(moved))
            .await;
        assert_eq!(s, 400, "{e}");
        assert_eq!(e["errors"]["fields"]["password"], "required", "{e}");

        // Nor when a person without the right to write secrets names it again (R9).
        let bob = Api { server: &server, token: &env.bob, org };
        let (_, me) = bob.call("GET", "/api/v1/user-info", None).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let role = json!({
            "key": "connectors", "name": "Connectors",
            "statements": [{"effect": "allow", "permissions": ["connectors:read", "connectors:write"]}]
        });
        let (s, role) = api.call("POST", "/api/v1/iam/roles", Some(role)).await;
        assert_eq!(s, 201, "{role}");
        let grant = json!({ "user_id": me["id"], "role_id": role["id"] });
        let (s, g) = api.call("POST", "/api/v1/iam/assignments", Some(grant)).await;
        assert_eq!(s, 201, "{g}");
        let (_, held) = bob.call("GET", &format!("/api/v1/connectors/{id}"), None).await;
        let mut moved = connector_body("erp");
        moved["host"] = json!("other.example.org");
        moved["expected_version"] = held["version"].clone();
        moved["password"] = json!({ "secret_id": held["password"]["secret_id"] });
        let (s, e) = bob
            .call("PUT", &format!("/api/v1/connectors/{id}"), Some(moved))
            .await;
        assert_eq!((s, e["error"].as_str()), (403, Some("secret-destination-locked")), "{e}");

        let (s, _) = api
            .call("DELETE", &format!("/api/v1/connectors/{id}"), None)
            .await;
        assert_eq!(s, 204);
        let (_, secrets) = api.call("GET", "/api/v1/secrets", None).await;
        assert!(
            !secrets.to_string().contains("connector/erp/"),
            "its secret went with it: {secrets}"
        );
        sql(db, "DROP TABLE outside_suppliers").await;
    })
    .await;
}

#[tokio::test]
#[serial]
async fn connectors_are_for_admins_of_the_org() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let bob_org = personal_org(&server, &env.bob).await;
        let alice = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let bob_outside = Api {
            server: &server,
            token: &env.bob,
            org: bob_org,
        };
        let bob = Api {
            server: &server,
            token: &env.bob,
            org,
        };
        let (s, c) = alice
            .call("POST", "/api/v1/connectors", Some(connector_body("erp")))
            .await;
        assert_eq!(s, 201, "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let path = format!("/api/v1/connectors/{id}");

        // Another org: it does not exist, and its name is free there.
        for (m, p) in [
            ("GET", path.clone()),
            ("POST", format!("{path}/test")),
            ("DELETE", path.clone()),
        ] {
            let (s, e) = bob_outside.call(m, &p, None).await;
            assert_eq!(
                (s, e["error"].as_str()),
                (404, Some("connector-not-found")),
                "{m} {p}"
            );
        }
        let (s, e) = bob_outside
            .call("POST", "/api/v1/connectors", Some(connector_body("erp")))
            .await;
        assert_eq!(s, 201, "{e}");

        // A member: no connector, and no import reading one.
        common::join_org(
            &server,
            alice.token,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        for (method, p, body) in [
            ("GET", "/api/v1/connectors".to_string(), None),
            ("GET", path.clone(), None),
            ("POST", format!("{path}/test"), None),
            (
                "POST",
                "/api/v1/connectors".to_string(),
                Some(connector_body("x")),
            ),
            ("PUT", path.clone(), Some(connector_body("x"))),
            ("DELETE", path.clone(), None),
        ] {
            let (s, e) = bob.call(method, &p, body).await;
            assert_eq!(
                (s, e["error"].as_str()),
                (403, Some("access-denied")),
                "{method} {p}"
            );
        }
        // A member saves a pipeline but may not run what reads a connector.
        let reads = sql_doc("SELECT 'a' AS code, 'b' AS name");
        let p = bob.save("suppliers", &reads).await;
        let (s, e) = bob
            .call("POST", &format!("/api/v1/pipelines/{p}/runs"), None)
            .await;
        assert_eq!(
            (s, e["error"].as_str()),
            (403, Some("access-denied")),
            "{e}"
        );

        // An admin starts it, then loses the right before it runs: it reads nothing.
        let r = alice.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (s, r) = alice
            .call("POST", &format!("/api/v1/pipelines/{p}/runs"), None)
            .await;
        assert_eq!(s, 202, "{r}");
        sql(
            &ctx.db,
            &format!(
                "UPDATE organization_members SET role = 'member' WHERE org_id = {org} \
                 AND user_id = (SELECT id FROM users WHERE email = 'alice@example.com')"
            ),
        )
        .await;
        assert!(pnex_backend::services::pipelines::run_next(&ctx)
            .await
            .unwrap());
        let (_, r) = alice
            .call(
                "GET",
                &format!("/api/v1/pipelines/{p}/runs/{}", r["id"].as_str().unwrap()),
                None,
            )
            .await;
        assert_eq!(r["state"], "failed", "{r}");
        assert_eq!(r["code"], "access-denied", "{r}");
        sql(
            &ctx.db,
            &format!(
                "UPDATE organization_members SET role = 'owner' WHERE org_id = {org} \
                 AND user_id = (SELECT id FROM users WHERE email = 'alice@example.com')"
            ),
        )
        .await;

        // The private hosts belong to the platform admin only.
        let hosts = format!("/api/v1/system/orgs/{org}/connector-hosts");
        let (s, _) = bob_outside.call("GET", &hosts, None).await;
        assert_eq!(s, 403);
        let (s, _) = bob_outside
            .call("PUT", &hosts, Some(json!({ "hosts": ["db.lan"] })))
            .await;
        assert_eq!(s, 403);
    })
    .await;
}

/// A paged JSON API: bearer `tok`, three records over two pages, a third page empty,
/// and a route whose next link leaves for another host.
async fn spawn_api() -> u16 {
    use axum::extract::Query;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::get;
    use std::collections::HashMap;

    fn authorized(h: &HeaderMap) -> bool {
        h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer tok")
    }
    let app = axum::Router::new()
        .route(
            "/api",
            get(|h: HeaderMap| async move {
                if authorized(&h) {
                    StatusCode::OK
                } else {
                    StatusCode::UNAUTHORIZED
                }
            }),
        )
        .route(
            "/api/items",
            get(
                |h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                    if !authorized(&h) {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    let data = match q.get("page").map(String::as_str) {
                        Some("1") => json!([{ "code": "A1", "name": "Acme, Inc" },
                                            { "code": "B2", "name": "Beta" }]),
                        Some("2") => json!([{ "code": "C3", "name": "Gamma" }]),
                        _ => json!([]),
                    };
                    axum::Json(json!({ "data": data })).into_response()
                },
            ),
        )
        .route(
            "/api/away",
            get(|| async {
                (
                    [(
                        "link",
                        "<http://elsewhere.example.org/api/away?p=2>; rel=\"next\"",
                    )],
                    axum::Json(json!({ "data": [{ "code": "Z9", "name": "Zeta" }] })),
                )
            }),
        )
        .route("/api/html", get(|| async { "<html></html>" }))
        .route(
            "/api/feed",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let since: i64 = q.get("since").and_then(|v| v.parse().ok()).unwrap_or(0);
                let all = [("A1", "Acme", 1), ("B2", "Beta", 2), ("C3", "Gamma", 3)];
                let data: Vec<Value> = all
                    .iter()
                    .filter(|(_, _, v)| *v > since)
                    .map(|(c, n, v)| json!({ "code": c, "name": n, "v": v }))
                    .collect();
                axum::Json(json!({ "data": data }))
            }),
        )
        .route(
            "/api/shuffled",
            get(|| async {
                axum::Json(json!({ "data": [{ "code": "B2", "v": 2 }, { "code": "A1", "v": 1 }] }))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

/// A pipeline that reads the REST connector `api` into `api_table`.
fn rest_doc(rest: Value, cursor: Option<Value>) -> String {
    let mut c = json!({ "as": "raw", "name": "api", "rest": rest });
    if let Some(cur) = cursor {
        c["cursor"] = cur;
    }
    doc(c, "api_table", false)
}

#[tokio::test]
#[serial]
async fn a_pipeline_reads_a_paged_rest_api_into_a_table() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let port = spawn_api().await;
        let body = |secret: &str| {
            json!({ "name": "api", "kind": "rest", "host": "127.0.0.1", "port": port,
                    "tls": false, "rest": { "base_path": "/api", "auth": "bearer" },
                    "password": { "value": secret } })
        };

        // Settings come back, the token never.
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(body("tok")))
            .await;
        assert_eq!(s, 201, "{c}");
        assert_eq!(c["kind"], "rest", "{c}");
        assert_eq!(c["rest"]["base_path"], "/api", "{c}");
        assert!(!c.to_string().contains("tok\""), "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let (_, t) = api
            .call("POST", &format!("/api/v1/connectors/{id}/test"), None)
            .await;
        assert_eq!(t["ok"], true, "{t}");

        let rest = |path: &str, paging: Value| {
            let mut r = json!({ "path": path, "records": "/data" });
            for (k, v) in paging.as_object().unwrap() {
                r[k] = v.clone();
            }
            rest_doc(r, None)
        };
        let p = api
            .save(
                "api",
                &rest("/items", json!({ "paging": "page", "page_param": "page" })),
            )
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        assert!(!r.to_string().contains("127.0.0.1"), "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "api_table"), 3, "two pages read: {list}");

        // The same read, cited from a saved request at its version (D1170).
        let (s, saved) = api
            .call(
                "POST",
                "/api/v1/named-requests",
                Some(json!({
                    "name": "Items", "connector": "api", "kind": "http", "records": "/data",
                    "params": [{ "name": "pages", "type": "integer", "default": 1 }],
                    "request": { "method": "get", "path": "/items" },
                    "paging": { "paging": "page", "page_param": "page", "max_pages": "{{pages}}" },
                })),
            )
            .await;
        assert_eq!(s, 201, "{saved}");
        let request = saved["id"].as_str().unwrap().to_string();
        let cite = |params: Value| {
            let request = json!({ "id": request, "version": 1, "params": params });
            doc(
                json!({ "as": "raw", "name": "api", "request": request }),
                "cited_table",
                false,
            )
        };
        let cited = api.save("cited", &cite(json!({ "pages": 5 }))).await;
        let r = api.run(&ctx, &cited).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "cited_table"), 3, "{list}");
        // Its default says one page: the pipeline says so instead of cutting.
        api.update(&cited, &cite(json!({}))).await;
        let r = api.run(&ctx, &cited).await;
        assert_eq!(r["code"], "connector-rest-page-limit", "{r}");
        // A request a pipeline reads is not deleted under it.
        let at = format!("/api/v1/named-requests/{request}");
        let (s, e) = api.call("DELETE", &at, None).await;
        assert_eq!(
            (s, &e["error"]),
            (409, &json!("named-request-in-use")),
            "{e}"
        );

        // `every` spaces the calls of the connector: three pages, two waits (D1379).
        let mut slow: Value = serde_json::from_str(&rest(
            "/items",
            json!({ "paging": "page", "page_param": "page" }),
        ))
        .unwrap();
        slow["steps"][0]["connector"]["every"] = json!("400ms");
        api.update(&p, &slow.to_string()).await;
        let start = std::time::Instant::now();
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        assert!(start.elapsed().as_millis() >= 800, "{:?}", start.elapsed());

        // Each failure is a code: another host, not JSON, no records, a page limit.
        for (path, paging, code) in [
            (
                "/away",
                json!({ "paging": "link" }),
                "connector-rest-host-changed",
            ),
            ("/html", json!({}), "connector-rest-not-json"),
            ("/", json!({}), "connector-rest-not-found"),
            (
                "/items",
                json!({ "paging": "page", "page_param": "page", "max_pages": 1 }),
                "connector-rest-page-limit",
            ),
        ] {
            api.update(&p, &rest(path, paging)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "failed", "{path}: {r}");
            assert_eq!(r["code"], code, "{path}: {r}");
        }

        // A wrong token: refused, and the test says so without the server's text.
        let mut wrong = body("nope");
        wrong["expected_version"] = json!(1);
        let (s, e) = api
            .call("PUT", &format!("/api/v1/connectors/{id}"), Some(wrong))
            .await;
        assert_eq!(s, 200, "{e}");
        let (_, t) = api
            .call("POST", &format!("/api/v1/connectors/{id}/test"), None)
            .await;
        assert_eq!(t["code"], "connector-rest-denied", "{t}");

        // A base path that smuggles a host is refused before anything is stored.
        let mut bad = body("tok");
        bad["name"] = json!("bad");
        bad["rest"]["base_path"] = json!("//evil.example.org/x");
        let (s, e) = api.call("POST", "/api/v1/connectors", Some(bad)).await;
        assert_eq!(s, 400, "{e}");
    })
    .await;
}

fn table_rows(list: &Value, name: &str) -> i64 {
    list["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == name)
        .map(|d| d["rows"].as_i64().unwrap_or(0))
        .unwrap_or(-1)
}

/// D1379: two pipelines fill one Table at the same time. `key` leaves out what the
/// other one, or an earlier run, already wrote.
#[tokio::test]
#[serial]
async fn two_pipelines_fill_one_table_without_a_double() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let port = spawn_api().await;
        let (s, c) = api
            .call(
                "POST",
                "/api/v1/connectors",
                Some(
                    json!({ "name": "api", "kind": "rest", "host": "127.0.0.1", "port": port,
                    "tls": false, "rest": { "base_path": "/api", "auth": "bearer" },
                    "password": { "value": "tok" } }),
                ),
            )
            .await;
        assert_eq!(s, 201, "{c}");
        let doc = |key: &str, own: &str| {
            let sql = format!("SELECT code FROM raw_rows UNION ALL SELECT '{own}' AS code");
            json!({ "key": key, "steps": [
                { "connector": { "as": "raw", "name": "api",
                    "rest": { "path": "/feed", "records": "/data" } } },
                { "read": { "as": "raw_rows", "from": "raw", "format": "csv" } },
                { "sql": { "as": "rows", "sql": sql } },
                { "write": { "from": "rows", "table": { "name": "shared", "key": ["code"] } } }
            ] })
            .to_string()
        };
        let one = api.save("one", &doc("one", "D4")).await;
        let two = api.save("two", &doc("two", "E5")).await;
        for _ in 0..2 {
            for id in [&one, &two] {
                let runs = format!("/api/v1/pipelines/{id}/runs");
                let (s, r) = api.call("POST", &runs, None).await;
                assert_eq!(s, 202, "{r}");
            }
            let next = || pnex_backend::services::pipelines::run_next(&ctx);
            let (a, b) = tokio::join!(next(), next());
            // The org may play one run at once: the other waited in the queue.
            let left = next().await.unwrap();
            assert!(a.unwrap() as u8 + b.unwrap() as u8 + left as u8 >= 2);
            for id in [&one, &two] {
                let runs = format!("/api/v1/pipelines/{id}/runs");
                let (_, r) = api.call("GET", &runs, None).await;
                // "empty": it brought no row the Table did not hold.
                let ended = r["results"][0]["reason"].as_str();
                assert!(matches!(ended, Some("done" | "empty")), "{r}");
            }
            let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
            assert_eq!(table_rows(&list, "shared"), 5, "{list}");
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_rest_cursor_sends_the_last_value() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let port = spawn_api().await;
        let (s, c) = api
            .call(
                "POST",
                "/api/v1/connectors",
                Some(
                    json!({ "name": "api", "kind": "rest", "host": "127.0.0.1", "port": port,
                             "tls": false, "rest": { "base_path": "/api" } }),
                ),
            )
            .await;
        assert_eq!(s, 201, "{c}");
        let p = api
            .save(
                "feed",
                &rest_doc(
                    json!({ "path": "/feed", "records": "/data" }),
                    Some(json!({ "column": "/v", "param": "since" })),
                ),
            )
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        // Without `since=3` the API would send the three records again.
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "api_table"), 3, "{list}");
    })
    .await;
}

/// D1090: a REST read past its cap goes on in slices, and a source that
/// does not give its records in cursor order fails instead of losing rows.
#[tokio::test]
#[serial]
async fn a_rest_cursor_read_goes_on_in_slices_in_cursor_order() {
    use pnex_backend::services::pipeline_engine::connector::READ_CAP;
    use std::sync::atomic::Ordering;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let port = spawn_api().await;
        let (s, c) = api
            .call(
                "POST",
                "/api/v1/connectors",
                Some(
                    json!({ "name": "api", "kind": "rest", "host": "127.0.0.1", "port": port,
                             "tls": false, "rest": { "base_path": "/api" } }),
                ),
            )
            .await;
        assert_eq!(s, 201, "{c}");
        let cursor = Some(json!({ "column": "/v", "param": "since" }));
        let feed = api
            .save(
                "feed",
                &rest_doc(json!({ "path": "/feed", "records": "/data" }), cursor.clone()),
            )
            .await;
        // A 13-byte header and 11-byte records: one value per slice.
        READ_CAP.store(30, Ordering::Relaxed);
        let mut capped = Vec::new();
        for _ in 0..3 {
            let r = api.run(&ctx, &feed).await;
            assert_eq!(r["state"], "done", "{r}");
            let kept = sql(
                &ctx.db,
                &format!("SELECT value, capped FROM pipeline_cursors WHERE org_id = {org} AND pipeline = '{feed}'"),
            )
            .await;
            capped.push((
                kept[0].try_get::<String>("", "value").unwrap(),
                kept[0].try_get::<bool>("", "capped").unwrap(),
            ));
        }
        let shuffled = api
            .save(
                "shuffled",
                &rest_doc(json!({ "path": "/shuffled", "records": "/data" }), cursor),
            )
            .await;
        let r = api.run(&ctx, &shuffled).await;
        READ_CAP.store(u64::MAX, Ordering::Relaxed);
        assert_eq!(
            capped,
            [("1".into(), true), ("2".into(), true), ("3".into(), false)]
        );
        assert_eq!(r["state"], "failed", "{r}");
        assert_eq!(r["code"], "connector-cursor-unordered", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "api_table"), 3, "{list}");
    })
    .await;
}

/// `git` in `dir`, whatever the machine's own configuration says.
fn git(dir: &std::path::Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.org"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .expect("git runs");
    assert!(done.success(), "{args:?}");
}

/// The repositories under `root` over HTTP, as `git http-backend` gives them,
/// for the password `tok`. The second value counts the histories taken.
async fn spawn_git(
    root: std::path::PathBuf,
) -> (u16, std::sync::Arc<std::sync::atomic::AtomicU32>) {
    use axum::body::Bytes;
    use axum::http::{HeaderMap, StatusCode, Uri};
    use axum::response::{IntoResponse, Response};
    use std::sync::atomic::{AtomicU32, Ordering};

    let taken = std::sync::Arc::new(AtomicU32::new(0));
    let count = taken.clone();
    let answer = move |uri: Uri, h: HeaderMap, body: Bytes| {
        let (root, count) = (root.clone(), count.clone());
        async move {
            // `git:tok`
            if h.get("authorization").and_then(|v| v.to_str().ok()) != Some("Basic Z2l0OnRvaw==") {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let path = uri.path();
            let advert = path.strip_suffix("/info/refs");
            let Some(repo) = advert.or_else(|| path.strip_suffix("/git-upload-pack")) else {
                return StatusCode::OK.into_response();
            };
            let dir = root.join(repo.trim_start_matches('/'));
            if !dir.exists() {
                return StatusCode::NOT_FOUND.into_response();
            }
            if body.windows(13).any(|w| w == b"command=fetch") {
                count.fetch_add(1, Ordering::SeqCst);
            }
            let out: std::io::Result<Vec<u8>> = tokio::task::spawn_blocking(move || {
                use std::io::Write;
                use std::process::{Command, Stdio};
                let mut c = Command::new("git");
                c.args(["-c", "uploadpack.allowFilter=true"])
                    .args(["upload-pack", "--stateless-rpc"])
                    .env("GIT_PROTOCOL", "version=2")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped());
                if body.is_empty() {
                    c.arg("--http-backend-info-refs");
                }
                let mut child = c.arg(dir).spawn()?;
                child.stdin.take().unwrap().write_all(&body)?;
                Ok(child.wait_with_output()?.stdout)
            })
            .await
            .unwrap();
            let mut all = match advert {
                Some(_) => b"001e# service=git-upload-pack\n0000".to_vec(),
                None => Vec::new(),
            };
            all.extend(out.unwrap());
            Response::new(axum::body::Body::from(all)).into_response()
        }
    };
    let app = axum::Router::new().fallback(answer);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, taken)
}

/// SEC-121: a stored password never starts to travel in clear.
#[tokio::test]
#[serial]
async fn turning_tls_off_asks_for_the_password_again() {
    with_app(|server, env, _ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let mut body = json!({ "name": "forge", "kind": "git", "host": "127.0.0.1",
            "port": 443, "tls": true, "password": { "value": "tok" } });
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(body.clone()))
            .await;
        assert_eq!(s, 201, "{c}");
        let at = format!("/api/v1/connectors/{}", c["id"].as_str().unwrap());
        body.as_object_mut().unwrap().remove("password");
        body["expected_version"] = c["version"].clone();
        body["tls"] = json!(false);
        let (s, e) = api.call("PUT", &at, Some(body.clone())).await;
        assert_eq!(e["errors"]["fields"]["password"], "required", "{s} {e}");
        body["tls"] = json!(true);
        let (s, e) = api.call("PUT", &at, Some(body)).await;
        assert_eq!(s, 200, "{e}");
    })
    .await;
}

/// The history of two repositories into Tables (code-map.md CM1).
fn git_doc(repositories: &[&str], refs: &[&str]) -> String {
    json!({ "key": "shop_code", "steps": [
        { "connector": { "as": "raw", "name": "forge",
            "git": { "repositories": repositories, "refs": refs } } },
        { "read": { "as": "all_commits", "from": "raw", "format": "git", "records": "commits" } },
        { "sql": { "as": "commits", "sql": "SELECT repo, sha, author, \
            pseudonym(author_email) AS author_id, authored_at, subject, co_authors, tickets, \
            branches FROM all_commits" } },
        { "read": { "as": "changes", "from": "raw", "format": "git", "records": "changes" } },
        { "read": { "as": "files", "from": "raw", "format": "git", "records": "files" } },
        { "write": { "from": "commits", "table": { "name": "shop_commits", "replace": true } } },
        { "write": { "from": "changes", "table": { "name": "shop_changes", "replace": true } } },
        { "write": { "from": "files", "table": { "name": "shop_files", "replace": true } } }
    ] })
    .to_string()
}

#[tokio::test]
#[serial]
async fn a_pipeline_reads_the_history_of_git_repositories() {
    use std::sync::atomic::Ordering;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let root = tempfile::tempdir().unwrap();
        for (name, message) in [("api", "feat: orders (#12)"), ("front", "feat: cart")] {
            let dir = root.path().join(format!("shop/{name}.git"));
            std::fs::create_dir_all(dir.join("src")).unwrap();
            git(&dir, &["init", "-q", "-b", "main"]);
            std::fs::write(dir.join("src/a.rs"), format!("// {name}\n")).unwrap();
            git(&dir, &["add", "."]);
            git(&dir, &["commit", "-qm", message]);
        }
        let (port, taken) = spawn_git(root.path().to_path_buf()).await;
        let body = |secret: &str| {
            json!({ "name": "forge", "kind": "git", "host": "127.0.0.1", "port": port,
                    "tls": false, "password": { "value": secret } })
        };
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(body("tok")))
            .await;
        assert_eq!((s, &c["kind"]), (201, &json!("git")), "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let test = format!("/api/v1/connectors/{id}/test");
        let (_, t) = api.call("POST", &test, None).await;
        assert_eq!(t["ok"], true, "{t}");

        let both = ["shop/api.git", "shop/front.git"];
        let p = api.save("shop", &git_doc(&both, &[])).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        for table in ["shop_commits", "shop_changes", "shop_files"] {
            assert_eq!(table_rows(&list, table), 2, "{table}: {list}");
        }
        let id_of = |list: &Value, name: &str| {
            let all = list["results"].as_array().unwrap().clone();
            let d = all.into_iter().find(|d| d["name"] == name).unwrap();
            d["id"].as_str().unwrap().to_string()
        };
        let commits = id_of(&list, "shop_commits");
        let sample = format!("/api/v1/datasets/{commits}/sample");
        let (_, rows) = api.call("GET", &sample, None).await;
        let shown = rows.to_string();
        assert!(
            shown.contains("shop/api") && shown.contains("#12") && shown.contains("main"),
            "{rows}"
        );
        assert!(!shown.contains("ada@example.org"), "{rows}");
        assert_eq!(taken.load(Ordering::SeqCst), 2);

        // Nothing moved: no history asked, no version written, the rows stay.
        let versions = format!("/api/v1/datasets/{commits}");
        let (_, before) = api.call("GET", &versions, None).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(taken.load(Ordering::SeqCst), 2);
        let (_, after) = api.call("GET", &versions, None).await;
        assert_eq!(before, after);

        // One repository moves: the Table is whole again, the other one in it.
        let dir = root.path().join("shop/front.git");
        git(&dir, &["mv", "src/a.rs", "src/b.rs"]);
        git(&dir, &["commit", "-qm", "refactor: cart"]);
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "shop_commits"), 3, "{list}");
        assert_eq!(table_rows(&list, "shop_files"), 2, "{list}");

        // `by`: only the repository that moved is taken, and the Tables end as a whole
        // read leaves them, after a history written again too (D1379).
        let doc =
            git_doc(&both, &[]).replace("\"replace\":true", "\"by\":\"repo\",\"replace\":true");
        let doc = doc.replace("pseudonym(author_email) AS author_id", "author_email");
        // A Table keeps its columns: these are new ones.
        let doc = doc.replace("\"shop_", "\"by_");
        api.update(&p, &doc).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let whole = taken.load(Ordering::SeqCst);
        git(&dir, &["commit", "-q", "--amend", "-m", "refactor: basket"]);
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(taken.load(Ordering::SeqCst), whole + 1);
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        for (table, rows) in [("by_commits", 3), ("by_changes", 3), ("by_files", 2)] {
            assert_eq!(table_rows(&list, table), rows, "{table}: {list}");
        }
        let (_, rows) = api
            .call(
                "GET",
                &format!("/api/v1/datasets/{}/sample", id_of(&list, "by_commits")),
                None,
            )
            .await;
        let shown = rows.to_string();
        assert!(
            shown.contains("#12") && shown.contains("refactor: basket"),
            "{rows}"
        );
        assert!(!shown.contains("refactor: cart"), "{rows}");
        assert!(shown.contains("ada@example.org"), "{rows}");
        // Nothing moved: no history. A repository taken off the list takes its rows along.
        api.run(&ctx, &p).await;
        assert_eq!(taken.load(Ordering::SeqCst), whole + 1);
        api.update(&p, &doc.replace("\"shop/api.git\",", "")).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "by_commits"), 2, "{list}");

        // Each failure is a code that names the repository.
        for (repositories, refs, code) in [
            (&["shop/none.git"][..], &[][..], "connector-git-repository"),
            (&both[..], &["gone"][..], "connector-git-branch"),
        ] {
            api.update(&p, &git_doc(repositories, refs)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(
                (&r["state"], &r["code"]),
                (&json!("failed"), &json!(code)),
                "{r}"
            );
        }
        let mut wrong = body("nope");
        wrong["expected_version"] = json!(1);
        let (s, e) = api
            .call("PUT", &format!("/api/v1/connectors/{id}"), Some(wrong))
            .await;
        assert_eq!(s, 200, "{e}");
        let (_, t) = api.call("POST", &test, None).await;
        assert_eq!(t["code"], "connector-rest-denied", "{t}");
    })
    .await;
}

/// What a project publishes: its last tag, not what its branch became since.
#[tokio::test]
#[serial]
async fn a_pipeline_reads_the_files_of_the_last_tag() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("rules.git");
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        // `v1.10` holds a message: its own object points to the commit.
        for (text, tag) in [
            ("nine", &["tag", "v1.9"][..]),
            ("ten", &["tag", "-a", "v1.10", "-m", "Ten"]),
            ("later", &["tag", "nightly"]),
        ] {
            std::fs::write(dir.join("a.yml"), format!("title: {text}\n")).unwrap();
            git(&dir, &["add", "."]);
            git(&dir, &["commit", "-qm", text]);
            git(&dir, tag);
        }
        let (port, _) = spawn_git(root.path().to_path_buf()).await;
        let connector = json!({ "name": "forge", "kind": "git", "host": "127.0.0.1",
            "port": port, "tls": false, "password": { "value": "tok" } });
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(connector))
            .await;
        assert_eq!(s, 201, "{c}");
        let doc = |tag: &str| {
            json!({ "key": "published", "steps": [
                { "connector": { "as": "raw", "name": "forge", "git": {
                    "repositories": ["rules.git"], "latest_tag": tag, "contents": true } } },
                { "read": { "as": "files", "from": "raw", "format": "code",
                    "records": "contents" } },
                { "write": { "from": "files",
                    "table": { "name": "published", "replace": true } } }
            ] })
            .to_string()
        };
        let p = api.save("published", &doc("v*")).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        let table = list["results"].as_array().unwrap().iter();
        let table = table.clone().find(|d| d["name"] == "published").unwrap();
        let sample = format!("/api/v1/datasets/{}/sample", table["id"].as_str().unwrap());
        let (_, rows) = api.call("GET", &sample, None).await;
        let shown = rows.to_string();
        assert!(shown.contains("title: ten"), "{rows}");
        assert!(shown.contains("\"v1.10\""), "{rows}");

        api.update(&p, &doc("r*")).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(
            (&r["state"], &r["code"]),
            (&json!("failed"), &json!("connector-git-tag")),
            "{r}"
        );
    })
    .await;
}

fn signature(secret: &str, body: &[u8]) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256={hex}")
}

async fn call_hook(
    server: &axum_test::TestServer,
    id: &str,
    signature: Option<String>,
    body: &str,
) -> (u16, Value) {
    let mut req = server
        .post(&format!("/api/v1/hooks/{id}"))
        .content_type("application/json");
    if let Some(s) = signature {
        req = req.add_header("X-Signature", s);
    }
    let res = req.bytes(body.to_string().into()).await;
    let status = res.status_code().as_u16();
    let text = res.text();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

#[tokio::test]
#[serial]
async fn a_webhook_keeps_signed_calls_for_a_pipeline() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let (s, c) = api
            .call(
                "POST",
                "/api/v1/connectors",
                Some(json!({ "name": "hook", "kind": "webhook" })),
            )
            .await;
        assert_eq!(s, 201, "{c}");
        assert_eq!(c["webhook"]["signature_header"], "X-Signature", "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let (_, t) = api
            .call("POST", &format!("/api/v1/connectors/{id}/test"), None)
            .await;
        assert_eq!(t["code"], "hook-secret-missing", "{t}");

        // No secret yet: nothing is kept.
        let one = r#"{"code":"A1","name":"Acme"}"#;
        let (s, e) = call_hook(&server, &id, Some(signature("x", one.as_bytes())), one).await;
        assert_eq!(
            (s, e["error"].as_str()),
            (401, Some("hook-signature-invalid")),
            "{e}"
        );

        let (s, sec) = api
            .call("POST", &format!("/api/v1/connectors/{id}/secret"), None)
            .await;
        assert_eq!(s, 200, "{sec}");
        let secret = sec["secret"].as_str().unwrap().to_string();
        assert_eq!(secret.len(), 64);
        let (_, c) = api
            .call("GET", &format!("/api/v1/connectors/{id}"), None)
            .await;
        assert!(!c.to_string().contains(&secret), "never read back: {c}");
        let (_, t) = api
            .call("POST", &format!("/api/v1/connectors/{id}/test"), None)
            .await;
        assert_eq!(t["ok"], true, "{t}");

        // Unsigned, wrongly signed, unknown: one answer.
        let unknown = uuid::Uuid::new_v4().to_string();
        for (target, sig) in [
            (id.as_str(), None),
            (id.as_str(), Some(signature("wrong", one.as_bytes()))),
            (id.as_str(), Some("sha256=zz".to_string())),
            (unknown.as_str(), Some(signature(&secret, one.as_bytes()))),
            ("not-a-uuid", Some(signature(&secret, one.as_bytes()))),
        ] {
            let (s, e) = call_hook(&server, target, sig, one).await;
            assert_eq!(
                (s, e["error"].as_str()),
                (401, Some("hook-signature-invalid")),
                "{e}"
            );
        }
        let (s, e) = call_hook(&server, &id, Some(signature(&secret, b"nope")), "nope").await;
        assert_eq!(
            (s, e["error"].as_str()),
            (400, Some("hook-body-invalid")),
            "{e}"
        );

        let two = r#"[{"code":"B2","name":"Beta"},{"code":"C3","name":"Gamma"}]"#;
        for body in [one, two] {
            let (s, e) = call_hook(
                &server,
                &id,
                Some(signature(&secret, body.as_bytes())),
                body,
            )
            .await;
            assert_eq!(s, 202, "{e}");
        }
        let kept = sql(
            &ctx.db,
            &format!("SELECT count(*) AS n FROM connector_inbox WHERE org_id = {org}"),
        )
        .await[0]
            .try_get::<i64>("", "n")
            .unwrap();
        assert_eq!(kept, 2, "kept in the connector's org");

        let p = api
            .save(
                "hook",
                &doc(json!({ "as": "raw", "name": "hook" }), "hook_table", false),
            )
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "hook_table"), 3, "{list}");

        // A later call is read alone, added to the table.
        let again = r#"{"code":"A1","name":"Acme two"}"#;
        let (s, _) = call_hook(
            &server,
            &id,
            Some(signature(&secret, again.as_bytes())),
            again,
        )
        .await;
        assert_eq!(s, 202);
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "hook_table"), 4, "{list}");

        // A new secret: the old one stops at once.
        let (_, _) = api
            .call("POST", &format!("/api/v1/connectors/{id}/secret"), None)
            .await;
        let (s, _) = call_hook(&server, &id, Some(signature(&secret, one.as_bytes())), one).await;
        assert_eq!(s, 401);
    })
    .await;
}

/// These tests close the steps themselves: the sweep of the server would do it in the middle.
async fn hold_webhook_closing(ctx: &loco_rs::app::AppContext) {
    use pnex_backend::services::flow_cluster::store::try_lease;
    // The sweep may take its turn back between the two.
    for _ in 0..20 {
        pnex_backend::services::singleton::release_all(&ctx.db).await;
        let mine = try_lease(&ctx.db, "task:webhook-series", "test", 600_000).await;
        if mine.unwrap() {
            return;
        }
    }
    panic!("the sweep kept its turn");
}

#[tokio::test]
#[serial]
async fn a_webhook_adds_its_events_up_and_keeps_none_of_them() {
    with_app(|server, env, ctx| async move {
        hold_webhook_closing(&ctx).await;
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let (s, t) = api
            .call(
                "POST",
                "/api/v1/datasets",
                Some(json!({ "name": "logins" })),
            )
            .await;
        assert_eq!(s, 201, "{t}");
        let hook = |table: &str, most: u32| {
            json!({ "name": "siem", "kind": "webhook", "webhook": { "series": {
                "name": "auth", "environment": "prod", "table": table,
                "spec": { "time": "at", "time_unit": "seconds", "step_secs": 10,
                    "max_entities": most, "by": [{ "name": "account", "field": "user.name" }],
                    "measures": [
                        { "name": "events", "function": "count" },
                        { "name": "slowest", "function": "max", "field": "ms" }
                    ] }
            } } })
        };
        for (body, field) in [
            (hook("absent", 2), "webhook.series.table"),
            (hook("logins", 9_000), "webhook.series.spec"),
        ] {
            let (s, e) = api.call("POST", "/api/v1/connectors", Some(body)).await;
            assert_eq!(s, 400, "{e}");
            assert!(e["errors"]["fields"][field].is_string(), "{e}");
        }
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(hook("logins", 2)))
            .await;
        assert_eq!(s, 201, "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let (_, sec) = api
            .call("POST", &format!("/api/v1/connectors/{id}/secret"), None)
            .await;
        let secret = sec["secret"].as_str().unwrap().to_string();
        let send = async |body: String| {
            let sig = signature(&secret, body.as_bytes());
            call_hook(&server, &id, Some(sig), &body).await
        };

        // As if it had been followed for a while.
        let step = chrono::Utc::now().timestamp().div_euclid(10) * 10 - 100;
        sql(
            &ctx.db,
            &format!("UPDATE series_subscriptions SET closed_until = {step} RETURNING 1 AS x"),
        )
        .await;
        let event = |s: i64, who: &str, ms: i64| {
            json!({ "at": step + s, "user": { "name": who }, "ms": ms }).to_string()
        };
        // A list, lines, the same call again, a third entity past the maximum, a late event.
        let list = format!("[{},{}]", event(0, "ada", 5), event(3, "bob", 1));
        let lines = format!("{}\n{}", event(9, "ada", 8), event(12, "ada", 2));
        let more = format!("[{},{}]", event(5, "eve", 1), event(-1, "ada", 99));
        for body in [&list, &lines, &list, &more] {
            let (s, e) = send(body.clone()).await;
            assert_eq!(s, 202, "{e}");
        }
        let (s, e) = send(r#"{"user":"ada"}"#.into()).await;
        assert_eq!(
            (s, e["error"].as_str()),
            (400, Some("hook-events-unreadable")),
            "{e}"
        );
        let inbox = sql(&ctx.db, "SELECT count(*) AS n FROM connector_inbox").await;
        assert_eq!(inbox[0].try_get::<i64>("", "n").unwrap(), 0);
        let sums = sql(
            &ctx.db,
            "SELECT entity->>0 AS who, at, counts[1] AS n, maxs[2] AS slow FROM webhook_sums \
             ORDER BY at, who",
        )
        .await;
        let sums: Vec<(String, i64, f64, f64)> = sums
            .iter()
            .map(|r| {
                (
                    r.try_get("", "who").unwrap(),
                    r.try_get::<i64>("", "at").unwrap() - step,
                    r.try_get("", "n").unwrap(),
                    r.try_get("", "slow").unwrap(),
                )
            })
            .collect();
        assert_eq!(
            sums,
            [
                ("ada".into(), 0, 2.0, 8.0),
                ("bob".into(), 0, 1.0, 1.0),
                ("ada".into(), 10, 1.0, 2.0)
            ]
        );

        // The first step is over: two rows, once.
        use pnex_backend::services::webhook_series::close_due;
        for _ in 0..2 {
            close_due(&ctx, step + 15).await.unwrap();
        }
        let (_, tables) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&tables, "logins"), 2, "{tables}");
        let (_, c) = api
            .call("GET", &format!("/api/v1/connectors/{id}"), None)
            .await;
        assert!(c["series_state"]["kept_until"].is_string(), "{c}");
        assert_eq!(c["series_state"]["error"], Value::Null, "{c}");
        // An event of the step kept comes too late.
        let (s, _) = send(event(1, "ada", 1)).await;
        assert_eq!(s, 202);
        close_due(&ctx, step + 20).await.unwrap();
        let (_, tables) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&tables, "logins"), 3, "{tables}");

        // The webhook of another org is stuck: this one is kept all the same.
        let other = personal_org(&server, &env.bob).await;
        let bob = Api {
            server: &server,
            token: &env.bob,
            org: other,
        };
        let table = Some(json!({ "name": "logins" }));
        assert_eq!(bob.call("POST", "/api/v1/datasets", table).await.0, 201);
        let (s, c) = bob
            .call("POST", "/api/v1/connectors", Some(hook("logins", 2)))
            .await;
        assert_eq!(s, 201, "{c}");
        assert_eq!(send(event(21, "ada", 1)).await.0, 202);
        let row = format!("WHERE connector_id = '{}'", c["id"].as_str().unwrap());
        let due = format!("UPDATE series_subscriptions SET closed_until = {step} {row}");
        ctx.db.execute_unprepared(&due).await.unwrap();
        let stuck = ctx.db.begin().await.unwrap();
        let hold = format!("SELECT 1 FROM series_subscriptions {row} FOR UPDATE");
        stuck.execute_unprepared(&hold).await.unwrap();
        let pass = close_due(&ctx, step + 40);
        let pass = tokio::time::timeout(std::time::Duration::from_secs(5), pass).await;
        assert!(pass.is_err(), "the other org holds the pass");
        stuck.rollback().await.unwrap();
        let (_, tables) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&tables, "logins"), 4, "{tables}");

        // Without its Table, the sender keeps its events.
        sql(
            &ctx.db,
            "UPDATE series_subscriptions SET dataset_id = NULL RETURNING 1 AS x",
        )
        .await;
        let (s, e) = send(event(30, "ada", 1)).await;
        assert_eq!(
            (s, e["error"].as_str()),
            (503, Some("hook-inbox-full")),
            "{e}"
        );
    })
    .await;
}

/// A chain of a webhook goes on from one call to the next, and a call sent again counts once
/// (detection-rules.md D1463).
#[tokio::test]
#[serial]
async fn a_webhook_chain_goes_on_from_one_call_to_the_next() {
    with_app(|server, env, ctx| async move {
        hold_webhook_closing(&ctx).await;
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        for name in ["logins", "found"] {
            let table = Some(json!({ "name": name }));
            assert_eq!(api.call("POST", "/api/v1/datasets", table).await.0, 201);
        }
        let hook = json!({ "name": "siem", "kind": "webhook", "webhook": { "series": {
            "name": "auth", "environment": "prod", "table": "logins",
            "spec": { "time": "at", "time_unit": "seconds", "step_secs": 10,
                "max_entities": 5, "by": [{ "name": "account", "field": "user" }],
                "measures": [{ "name": "events", "function": "count" }] },
            "detection": { "table": "found", "source": { "product": "x" } }
        } } });
        let (s, c) = api.call("POST", "/api/v1/connectors", Some(hook)).await;
        assert_eq!(s, 201, "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let path = format!("/api/v1/connectors/{id}/secret");
        let (_, sec) = api.call("POST", &path, None).await;
        let secret = sec["secret"].as_str().unwrap().to_string();
        let send = async |body: String| {
            let sig = signature(&secret, body.as_bytes());
            call_hook(&server, &id, Some(sig), &body).await
        };
        let rule =
            async |key: &str, sigma: &str| {
                let doc =
                    format!(
                "apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: {{ name: {key} }}\n\
                 spec:\n  enabled: true\n  rule: |\n{}",
                sigma.lines().map(|l| format!("    {l}\n")).collect::<String>()
            );
                api.call(
                    "POST",
                    "/api/v1/detection-rules",
                    Some(json!({ "document": doc })),
                )
                .await
            };
        let chain = |rules: &str| {
            format!(
                "title: three failures\nlevel: high\ncorrelation:\n  type: event_count\n  \
                 rules: [{rules}]\n  group-by: [user]\n  timespan: 1h\n  condition: {{ gte: 3 }}"
            )
        };
        // A chain that is on reads rules that are on.
        let (s, e) = rule("three", &chain("failed")).await;
        assert_eq!(s, 400, "{e}");
        assert!(e.to_string().contains("chain_rules:failed"), "{e}");
        let failed = "title: failed\nlogsource: { product: x }\n\
            detection: { s: { outcome: fail }, condition: s }";
        assert_eq!(rule("failed", failed).await.0, 201);
        let (s, three) = rule("three", &chain("failed")).await;
        assert_eq!(s, 201, "{three}");
        let three = three["id"].as_str().unwrap().to_string();

        let step = chrono::Utc::now().timestamp().div_euclid(10) * 10 - 100;
        let sql_ =
            format!("UPDATE series_subscriptions SET closed_until = {step} RETURNING 1 AS x");
        sql(&ctx.db, &sql_).await;
        let fail = |s: i64| json!({ "at": step + s, "user": "ada", "outcome": "fail" }).to_string();
        let chained = async || {
            let q = format!(
                "SELECT coalesce(sum(count), 0)::bigint AS n FROM webhook_findings \
                 WHERE rule LIKE '{three}@%'"
            );
            sql(&ctx.db, &q).await[0].try_get::<i64>("", "n").unwrap()
        };
        let two = format!("{}\n{}", fail(1), fail(2));
        for body in [&two, &two] {
            assert_eq!(send(body.clone()).await.0, 202);
        }
        assert_eq!(chained().await, 0, "the call sent again counted once");
        assert_eq!(send(fail(3)).await.0, 202);
        assert_eq!(chained().await, 1);
        let kept = sql(&ctx.db, "SELECT count(*) AS n FROM detection_chain_states").await;
        assert_eq!(kept[0].try_get::<i64>("", "n").unwrap(), 1);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_webhook_runs_the_rules_on_its_events_and_keeps_what_they_find() {
    with_app(|server, env, ctx| async move {
        hold_webhook_closing(&ctx).await;
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        for name in ["logins", "found"] {
            let table = Some(json!({ "name": name }));
            assert_eq!(api.call("POST", "/api/v1/datasets", table).await.0, 201);
        }
        let hook = |table: &str, naming: &str| {
            json!({ "name": "siem", "kind": "webhook", "webhook": { "series": {
                "name": "auth", "environment": "prod", "table": "logins",
                "spec": { "time": "at", "time_unit": "seconds", "step_secs": 10,
                    "max_entities": 5, "by": [{ "name": "account", "field": "user.name" }],
                    "measures": [{ "name": "events", "function": "count" }] },
                "detection": { "table": table, "source": { "product": "windows",
                    "naming": naming, "fields": { "EventID": "event.code" } } }
            } } })
        };
        let mut no_part = hook("found", "sysmon");
        no_part["webhook"]["series"]["detection"]["cases"] = json!({ "by": "host" });
        for (body, field) in [
            (hook("absent", "sysmon"), "webhook.series.detection.table"),
            (hook("found", "nope"), "webhook.series.detection.source"),
            (no_part, "webhook.series.detection.cases"),
        ] {
            let (s, e) = api.call("POST", "/api/v1/connectors", Some(body)).await;
            assert_eq!(s, 400, "{e}");
            assert!(e["errors"]["fields"][field].is_string(), "{e}");
        }
        let body = Some(hook("found", "sysmon"));
        let (s, c) = api.call("POST", "/api/v1/connectors", body).await;
        assert_eq!(s, 201, "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let path = format!("/api/v1/connectors/{id}/secret");
        let (_, sec) = api.call("POST", &path, None).await;
        let secret = sec["secret"].as_str().unwrap().to_string();
        let send = async |body: String| {
            let sig = signature(&secret, body.as_bytes());
            call_hook(&server, &id, Some(sig), &body).await
        };
        let step = chrono::Utc::now().timestamp().div_euclid(10) * 10 - 100;
        let sql_ = format!("UPDATE series_subscriptions SET closed_until = {step} RETURNING 1 AS x");
        sql(&ctx.db, &sql_).await;
        let event = |s: i64, who: &str, code: i64| {
            json!({ "at": step + s, "user": { "name": who }, "event": { "code": code } }).to_string()
        };
        assert_eq!(send(event(0, "ada", 1102)).await.0, 202, "no rule is on yet");
        let sigma = "title: Log cleared\nlevel: high\nlogsource: { product: windows }\n\
            detection:\n  s: { EventID: 1102 }\n  other: { Image: x }\n  condition: s and not other\n";
        let doc = pnex_core::detection::with_enabled(
            &pnex_core::detection::wrap(sigma).unwrap(),
            true,
        );
        let body = Some(json!({ "document": doc.unwrap() }));
        let (s, rule) = api.call("POST", "/api/v1/detection-rules", body).await;
        assert_eq!(s, 201, "{rule}");
        // Turned on: the next call runs it. A call sent again counts once; an event without
        // an account is found all the same.
        let two = format!("{}\n{}", event(1, "ada", 1102), event(2, "ada", 4));
        let nobody = json!({ "at": step + 3, "event": { "code": 1102 } }).to_string();
        for body in [&two, &two, &event(4, "ada", 1102), &nobody] {
            let (s, e) = send(body.clone()).await;
            assert_eq!(s, 202, "{e}");
        }
        let kept = sql(
            &ctx.db,
            "SELECT string_agg((entity->>0) || ' ' || count, ',' ORDER BY entity->>0) AS f, \
               (SELECT unseen::text FROM series_subscriptions) AS u FROM webhook_findings",
        )
        .await;
        assert_eq!(kept[0].try_get::<String>("", "f").unwrap(), " 1,ada 2");
        assert_eq!(kept[0].try_get::<String>("", "u").unwrap(), r#"["Image"]"#);

        use pnex_backend::services::webhook_series::close_due;
        for _ in 0..2 {
            close_due(&ctx, step + 15).await.unwrap();
        }
        let (_, tables) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&tables, "logins"), 1, "{tables}");
        assert_eq!(table_rows(&tables, "found"), 2, "{tables}");
        let left = sql(&ctx.db, "SELECT count(*) AS n FROM webhook_findings").await;
        assert_eq!(left[0].try_get::<i64>("", "n").unwrap(), 0);

        // A high rule asks a person: one question per entity, and one for the events without.
        let asked = async || {
            let (s, p) = api.call("GET", "/api/v1/proposals?limit=100", None).await;
            assert_eq!(s, 200, "{p}");
            let mut all = p["results"].as_array().unwrap().clone();
            all.retain(|p| p["kind"] == "case_event");
            all.sort_by_key(|p| p["title"].to_string());
            all
        };
        let first = asked().await;
        let titles: Vec<_> = first.iter().map(|p| p["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Log cleared", "Log cleared: account ada"], "{first:?}");
        assert_eq!(first[1]["values"]["payload"]["rules"][0]["count"], 2);
        assert_eq!(first[1]["values"]["new_case"], true);
        // Another rule on the same entity joins the open question. A low one asks nothing.
        for (title, level, code) in [("Account added", "critical", 4720), ("Logon", "low", 4624)] {
            let sigma = sigma.replace("Log cleared", title).replace("high", level);
            let sigma = sigma.replace("1102", &code.to_string());
            let doc = pnex_core::detection::wrap(&sigma).unwrap();
            let doc = pnex_core::detection::with_enabled(&doc, true).unwrap();
            let body = Some(json!({ "document": doc }));
            let (s, e) = api.call("POST", "/api/v1/detection-rules", body).await;
            assert_eq!(s, 201, "{e}");
        }
        let later = [event(11, "ada", 4720), event(12, "ada", 4624), event(13, "ada", 1102)];
        assert_eq!(send(later.join("\n")).await.0, 202);
        close_due(&ctx, step + 25).await.unwrap();
        let now = asked().await;
        assert_eq!(now.len(), 2, "{now:?}");
        let rules = now[1]["values"]["payload"]["rules"].as_array().unwrap();
        let rules: Vec<_> = rules.iter().map(|r| r["title"].as_str().unwrap()).collect();
        assert_eq!(rules, ["Log cleared", "Account added"]);
        // Accepted, it opens a case. A rule it did not name asks again, in that same case.
        let path = format!("/api/v1/proposals/{}/decision", now[1]["id"].as_str().unwrap());
        let body = Some(json!({ "decision": "accept" }));
        let (s, e) = api.call("POST", &path, body).await;
        assert_eq!(s, 200, "{e}");
        let sigma = sigma.replace("Log cleared", "Log stopped").replace("1102", "1100");
        let doc = pnex_core::detection::wrap(&sigma).unwrap();
        let doc = pnex_core::detection::with_enabled(&doc, true).unwrap();
        let body = Some(json!({ "document": doc }));
        assert_eq!(api.call("POST", "/api/v1/detection-rules", body).await.0, 201);
        let last = [event(21, "ada", 1100), event(22, "ada", 1102)];
        assert_eq!(send(last.join("\n")).await.0, 202);
        close_due(&ctx, step + 35).await.unwrap();
        let after = asked().await;
        let new: Vec<_> = after
            .iter()
            .filter(|p| p["title"] == "Log stopped: account ada")
            .collect();
        assert_eq!(new.len(), 1, "{after:?}");
        assert_eq!(new[0]["values"]["new_case"], false);
        let cases = sql(&ctx.db, "SELECT o.id::text AS id FROM objects o WHERE type_key = 'case'").await;
        assert_eq!(cases.len(), 1);
        let case: String = cases[0].try_get("", "id").unwrap();
        assert_eq!(new[0]["refs"][0]["id"], json!(case));

        // A flood of names leaves the step small enough to be kept: past its room, a match
        // counts without its entity.
        let many = "INSERT INTO webhook_findings (subscription_id, at, rule, key, entity, count) \
             SELECT s.id, s.closed_until, 'r@1', n::text, to_jsonb(ARRAY[n::text]), 1 \
             FROM series_subscriptions s, generate_series(1, 9999) n RETURNING 1 AS x";
        sql(&ctx.db, many).await;
        let flood: Vec<String> = ["a", "b", "c"].iter().map(|w| event(31, w, 1102)).collect();
        let (s, e) = send(flood.join("\n")).await;
        assert_eq!(s, 202, "{e}");
        let kept = sql(
            &ctx.db,
            "SELECT count(*) AS n, sum(count)::bigint AS c FROM webhook_findings \
             WHERE at = (SELECT closed_until FROM series_subscriptions)",
        )
        .await;
        let of = |c: &str| kept[0].try_get::<i64>("", c).unwrap();
        assert_eq!((of("n"), of("c")), (10_001, 10_002));

        // Taking the rules off a webhook asks for the right on them, as putting them on.
        let bob = Api { server: &server, token: &env.bob, org };
        let (_, me) = bob.call("GET", "/api/v1/user-info", None).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let role = json!({ "key": "hooks", "name": "Hooks", "statements": [{ "effect": "allow",
            "permissions": ["connectors:read", "connectors:write", "datasets:write"] }] });
        let (s, role) = api.call("POST", "/api/v1/iam/roles", Some(role)).await;
        assert_eq!(s, 201, "{role}");
        let grant = json!({ "user_id": me["id"], "role_id": role["id"] });
        let (s, g) = api.call("POST", "/api/v1/iam/assignments", Some(grant)).await;
        assert_eq!(s, 201, "{g}");
        let path = format!("/api/v1/connectors/{id}");
        let (_, now) = api.call("GET", &path, None).await;
        for (off, expected) in [(false, 200), (true, 403)] {
            let mut body = hook("found", "sysmon");
            body["expected_version"] = now["version"].clone();
            if off {
                let series = &mut body["webhook"]["series"];
                series.as_object_mut().unwrap().remove("detection");
            }
            let (s, e) = bob.call("PUT", &path, Some(body)).await;
            assert_eq!(s, expected, "{e}");
        }

        // Without the Table of the findings, the sender keeps its events.
        let gone = "UPDATE series_subscriptions SET findings_dataset_id = NULL RETURNING 1 AS x";
        sql(&ctx.db, gone).await;
        assert_eq!(send(event(32, "ada", 1)).await.0, 503);
    })
    .await;
}

/// Needs a MySQL server with TLS (any MySQL 8 generates its certificates):
/// `docker run -d -p 127.0.0.1:33306:3306 -e MYSQL_ROOT_PASSWORD=pnex
/// -e MYSQL_DATABASE=outside -e MYSQL_USER=reader -e MYSQL_PASSWORD=reader mysql:8.4`,
/// then `TEST_MYSQL_URL=mysql://root:pnex@127.0.0.1:33306/outside`.
#[tokio::test]
#[serial]
#[ignore = "needs a MySQL server: TEST_MYSQL_URL"]
async fn a_pipeline_reads_a_mysql_database_under_tls() {
    use sqlx::Connection;
    let url = std::env::var("TEST_MYSQL_URL").expect("TEST_MYSQL_URL");
    let mut root = sqlx::MySqlConnection::connect(&url).await.unwrap();
    for q in [
        "DROP TABLE IF EXISTS suppliers",
        "CREATE TABLE suppliers (code varchar(10), name varchar(50), updated int, price decimal(6,2))",
        "INSERT INTO suppliers VALUES ('A1', 'Acme, Inc', 1, 9.50), ('B2', NULL, 2, 3.00)",
        "GRANT SELECT, INSERT, UPDATE, DELETE, DROP ON outside.* TO 'reader'@'%'",
    ] {
        sqlx::raw_sql(q).execute(&mut root).await.unwrap();
    }
    let u = reqwest::Url::parse(&url).unwrap();
    let port = u.port().unwrap();
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let body = json!({ "name": "erp", "kind": "mysql", "host": "127.0.0.1", "port": port,
                           "database": "outside", "username": "reader", "tls": true,
                           "password": { "value": "reader" } });
        let mut clear = body.clone();
        clear["tls"] = json!(false);
        let (s, e) = api.call("POST", "/api/v1/connectors", Some(clear)).await;
        assert_eq!(s, 400, "TLS is required: {e}");
        let (s, c) = api.call("POST", "/api/v1/connectors", Some(body)).await;
        assert_eq!(s, 201, "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let (_, t) = api
            .call("POST", &format!("/api/v1/connectors/{id}/test"), None)
            .await;
        assert_eq!(t["ok"], true, "{t}");

        let p = api
            .save(
                "suppliers",
                &sql_doc("SELECT code, COALESCE(name, code) AS name, price FROM suppliers ORDER BY code"),
            )
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        let table = list["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == "suppliers_table")
            .unwrap()
            .clone();
        let (_, sample) = api
            .call(
                "GET",
                &format!("/api/v1/datasets/{}/sample", table["id"].as_str().unwrap()),
                None,
            )
            .await;
        assert_eq!(sample["rows"][0][1], "Acme, Inc", "{sample}");
        assert_eq!(sample["rows"][0][2], "9.50", "{sample}");

        // Rows only, one statement, read only.
        for hostile in [
            "DELETE FROM suppliers",
            "SELECT 1; DELETE FROM suppliers",
            "SET SESSION TRANSACTION READ WRITE",
            "DROP TABLE suppliers",
        ] {
            api.update(&p, &sql_doc(hostile)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "failed", "{hostile}: {r}");
            assert_eq!(r["code"], "connector-query-invalid", "{hostile}: {r}");
        }

        // A cursor reads past the highest value, quoted by MySQL itself.
        let q = "SELECT code, COALESCE(name, code) AS name, updated FROM suppliers WHERE updated > {{cursor}}";
        let cursor = doc(
            json!({ "as": "raw", "name": "erp", "query": q,
                    "cursor": { "column": "updated", "start": "0" } }),
            "updates_table",
            false,
        );
        api.update(&p, &cursor).await;
        let kept = || async {
            sql(
                &ctx.db,
                &format!("SELECT value, runs FROM pipeline_cursors WHERE pipeline = '{p}'"),
            )
            .await
            .first()
            .map(|r| {
                (
                    r.try_get::<String>("", "value").unwrap(),
                    r.try_get::<i32>("", "runs").unwrap(),
                )
            })
        };
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(kept().await, Some(("2".into(), 0)));
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(kept().await, Some(("2".into(), 1)));
    })
    .await;
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM suppliers")
        .fetch_one(&mut root)
        .await
        .unwrap();
    assert_eq!(left, 2, "nothing was written");
    sqlx::raw_sql("DROP TABLE suppliers")
        .execute(&mut root)
        .await
        .unwrap();
}

/// A database that speaks the PostgreSQL protocol, read by a `postgres` connector (the
/// list of `connectors.md` §7): `TEST_COMPATIBLE_URL=postgres://root:root@127.0.0.1:26257/defaultdb`.
#[tokio::test]
#[serial]
#[ignore = "needs a server that speaks the PostgreSQL protocol: TEST_COMPATIBLE_URL"]
async fn a_compatible_database_is_read_as_postgresql() {
    use sqlx::Connection;
    let url = std::env::var("TEST_COMPATIBLE_URL").expect("TEST_COMPATIBLE_URL");
    let mut root = sqlx::PgConnection::connect(&url).await.unwrap();
    for q in [
        "DROP TABLE IF EXISTS suppliers",
        "CREATE TABLE suppliers (code varchar, name varchar, updated int, price decimal)",
        "INSERT INTO suppliers VALUES ('A1', 'Acme, Inc', 1, 9.50), ('B2', NULL, 2, 3.00)",
    ] {
        sqlx::raw_sql(q).execute(&mut root).await.unwrap();
    }
    let u = reqwest::Url::parse(&url).unwrap();
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let body = json!({ "name": "erp", "kind": "postgres", "host": "127.0.0.1", "port": u.port(),
                           "database": &u.path()[1..], "username": u.username(), "tls": false,
                           "password": { "value": u.password().unwrap() } });
        let (s, c) = api.call("POST", "/api/v1/connectors", Some(body)).await;
        assert_eq!(s, 201, "{c}");
        let path = format!("/api/v1/connectors/{}/test", c["id"].as_str().unwrap());
        let (_, t) = api.call("POST", &path, None).await;
        // Every step is tried, to know all that a server lacks at once.
        let mut lacks = Vec::new();
        if t["ok"] != true {
            lacks.push(format!("connection: {t}"));
        }
        let p = api
            .save("suppliers", &sql_doc("SELECT code, name, price FROM suppliers ORDER BY code"))
            .await;
        let r = api.run(&ctx, &p).await;
        if r["state"] != "done" {
            lacks.push(format!("read: {r}"));
        }
        for hostile in [
            "DELETE FROM suppliers",
            "DELETE FROM suppliers RETURNING code",
            "WITH d AS (DELETE FROM suppliers RETURNING code) SELECT * FROM d",
            "SELECT 1; DELETE FROM suppliers",
        ] {
            api.update(&p, &sql_doc(hostile)).await;
            if api.run(&ctx, &p).await["state"] != "failed" {
                lacks.push(format!("refusal: {hostile}"));
            }
        }
        let cursor = json!({ "as": "raw", "name": "erp", "cursor": { "column": "updated", "start": "0" },
                             "query": "SELECT code, updated FROM suppliers WHERE updated > {{cursor}}" });
        api.update(&p, &doc(cursor, "updates_table", false)).await;
        for _ in 0..2 {
            let r = api.run(&ctx, &p).await;
            if r["state"] != "done" {
                lacks.push(format!("cursor: {r}"));
            }
        }
        for (name, query, mode) in [
            ("One", "SELECT code, price FROM suppliers WHERE code = {{code}}", "read"),
            ("Write", "DELETE FROM suppliers WHERE code = {{code}}", "write"),
            ("Hidden", "WITH d AS (DELETE FROM suppliers WHERE code = {{code}} RETURNING 1) SELECT * FROM d", "read"),
        ] {
            let q = json!({ "name": name, "connector": "erp", "kind": "sql", "sql": query, "mode": mode,
                            "params": [{ "name": "code", "type": "text" }] });
            let (s, r) = api.call("POST", "/api/v1/named-requests", Some(q)).await;
            assert_eq!(s, 201, "{r}");
            let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
            let (s, r) = api.call("POST", &path, Some(json!({ "params": { "code": "A1" } }))).await;
            if (s == 200) == (name == "Hidden") {
                lacks.push(format!("request {name}: {r}"));
            }
        }
        assert!(lacks.is_empty(), "{}", lacks.join("\n"));
    })
    .await;
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM suppliers")
        .fetch_one(&mut root)
        .await
        .unwrap();
    assert_eq!(left, 2, "nothing was written");
}

/// Needs a SQL Server (D1631): `docker run -d -p 127.0.0.1:14333:1433 -e ACCEPT_EULA=Y
/// -e MSSQL_PID=Developer -e MSSQL_SA_PASSWORD=<password>
/// mcr.microsoft.com/mssql/server:2022-latest`, then `TEST_MSSQL_PASSWORD=<password>`.
/// The connector is `sa`: only PNeX stops what it must not do.
#[tokio::test]
#[serial]
#[ignore = "needs a SQL Server: TEST_MSSQL_PASSWORD"]
async fn a_sql_server_is_read_under_tls_and_never_written_by_a_read() {
    use tokio_util::compat::TokioAsyncWriteCompatExt;
    let password = std::env::var("TEST_MSSQL_PASSWORD").expect("TEST_MSSQL_PASSWORD");
    let mut config = tiberius::Config::new();
    config.host("127.0.0.1");
    config.port(14333);
    config.trust_cert();
    config.authentication(tiberius::AuthMethod::sql_server("sa", &password));
    let tcp = tokio::net::TcpStream::connect(config.get_addr())
        .await
        .unwrap();
    let mut root = tiberius::Client::connect(config, tcp.compat_write())
        .await
        .unwrap();
    for q in [
        "IF DB_ID('outside') IS NULL CREATE DATABASE outside",
        "USE outside; DROP TABLE IF EXISTS suppliers, copied",
        "CREATE TABLE suppliers (code varchar(10), name nvarchar(50), updated datetime, price decimal(6,2))",
        "INSERT suppliers VALUES ('A1', N'Acmé, Inc', '2026-01-01T10:00:00.007', 9.50), \
         ('B2', NULL, '2026-01-02T10:00:00.003', -0.25)",
    ] {
        root.simple_query(q)
            .await
            .unwrap()
            .into_results()
            .await
            .unwrap();
    }
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let body = json!({ "name": "erp", "kind": "sqlserver", "host": "127.0.0.1", "port": 14333,
                           "database": "outside", "username": "sa", "tls": true,
                           "password": { "value": password } });
        let mut clear = body.clone();
        clear["tls"] = json!(false);
        let (s, e) = api.call("POST", "/api/v1/connectors", Some(clear)).await;
        assert_eq!(s, 400, "TLS is required: {e}");
        let (s, c) = api.call("POST", "/api/v1/connectors", Some(body)).await;
        assert_eq!(s, 201, "{c}");
        let id = c["id"].as_str().unwrap().to_string();
        let (_, t) = api
            .call("POST", &format!("/api/v1/connectors/{id}/test"), None)
            .await;
        assert_eq!(t["ok"], true, "{t}");

        let sample = || async {
            let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
            let table = list["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["name"] == "suppliers_table")
                .unwrap()["id"]
                .clone();
            let path = format!("/api/v1/datasets/{}/sample", table.as_str().unwrap());
            api.call("GET", &path, None).await.1["rows"].clone()
        };
        let all = "SELECT code, COALESCE(name, code) AS name, updated, price FROM suppliers";
        let p = api
            .save("suppliers", &sql_doc(&format!("{all} ORDER BY code")))
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let rows = sample().await;
        assert_eq!(rows[0][1], "Acmé, Inc", "{rows}");
        assert_eq!(rows[0][3], "9.50", "{rows}");
        assert_eq!(rows[1][3], "-0.25", "{rows}");

        for hostile in [
            "DELETE FROM suppliers",
            "SELECT 1 AS a; DELETE FROM suppliers",
            "SELECT 1 AS a COMMIT DELETE FROM suppliers",
            "SELECT * INTO copied FROM suppliers",
            "SELECT 1 AS a -- x\rDELETE FROM suppliers",
            "SELECT 1",
            "SELECT 1 AS a, 2 AS a",
        ] {
            api.update(&p, &sql_doc(hostile)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "failed", "{hostile}: {r}");
            assert_eq!(r["code"], "connector-query-invalid", "{hostile}: {r}");
        }

        let cursor = doc(
            json!({ "as": "raw", "name": "erp", "query": format!("{all} WHERE updated > {{{{cursor}}}};"),
                    "cursor": { "column": "updated", "start": "2000-01-01" } }),
            "suppliers_table",
            false,
        );
        api.update(&p, &cursor).await;
        for runs in [0, 1] {
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "done", "{r}");
            let kept = sql(
                &ctx.db,
                &format!("SELECT value, runs FROM pipeline_cursors WHERE pipeline = '{p}'"),
            )
            .await;
            let value: String = kept[0].try_get("", "value").unwrap();
            assert_eq!(value, "2026-01-02T10:00:00.003");
            assert_eq!(kept[0].try_get::<i32>("", "runs").unwrap(), runs);
        }
        assert_eq!(sample().await.as_array().unwrap().len(), 4, "the second run added no row");

        let ask = |q: Value, params: Value| {
            let api = &api;
            async move {
                let (s, r) = api.call("POST", "/api/v1/named-requests", Some(q)).await;
                assert_eq!(s, 201, "{r}");
                let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
                api.call("POST", &path, Some(json!({ "params": params }))).await
            }
        };
        let (s, r) = ask(
            json!({ "name": "One", "connector": "erp",
                    "params": [{ "name": "code", "type": "text" }],
                    "sql": "SELECT code, name, updated, price FROM suppliers WHERE code = {{code}} OR {{code}} = 'x'" }),
            json!({ "code": "B2" }),
        )
        .await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(
            r["rows"],
            json!([{ "code": "B2", "name": null, "updated": "2026-01-02T10:00:00.003", "price": -0.25 }])
        );
        let (_, r) = ask(
            json!({ "name": "Many", "connector": "erp",
                    "sql": "SELECT a.object_id FROM sys.all_columns a CROSS JOIN sys.all_columns b" }),
            json!({}),
        )
        .await;
        assert_eq!(r["rows"].as_array().unwrap().len(), 500);
        assert_eq!(r["truncated"], true);
        let (s, r) = ask(
            json!({ "name": "Write", "connector": "erp", "mode": "write",
                    "params": [{ "name": "p", "type": "number" }],
                    "sql": "UPDATE suppliers SET price = {{p}}" }),
            json!({ "p": 1.5 }),
        )
        .await;
        assert_eq!((s, &r["affected"], &r["rolled_back"]), (200, &json!(2), &json!(true)), "{r}");
        let (s, e) = ask(
            json!({ "name": "Kept", "connector": "erp", "mode": "write",
                    "sql": "DELETE FROM suppliers COMMIT" }),
            json!({}),
        )
        .await;
        assert_eq!((s, &e["error"]), (422, &json!("connector-query-invalid")), "{e}");
    })
    .await;
    let left = root
        .simple_query("SELECT COUNT(*), SUM(price), COUNT(OBJECT_ID('copied')) FROM suppliers")
        .await
        .unwrap()
        .into_row()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(left.get::<i32, _>(0), Some(2), "nothing was deleted");
    assert_eq!(left.get::<i32, _>(2), Some(0), "nothing was created");
    let sum = left.get::<tiberius::numeric::Numeric, _>(1).unwrap();
    assert_eq!(sum.value(), 925, "nothing was changed");
}

/// Needs a ClickHouse (D1632): `docker run -d -p 127.0.0.1:18123:8123
/// -e CLICKHOUSE_USER=pnex -e CLICKHOUSE_PASSWORD=pnexpw clickhouse/clickhouse-server`,
/// then `TEST_CLICKHOUSE_URL=http://127.0.0.1:18123`. Its account may write.
#[tokio::test]
#[serial]
#[ignore = "needs a ClickHouse: TEST_CLICKHOUSE_URL"]
async fn a_clickhouse_is_read_and_never_written_by_a_read() {
    let url = std::env::var("TEST_CLICKHOUSE_URL").expect("TEST_CLICKHOUSE_URL");
    let port = reqwest::Url::parse(&url).unwrap().port().unwrap();
    let root = |q: &'static str| {
        let call = reqwest::Client::new().post(&url).body(q);
        async move {
            let r = call
                .basic_auth("pnex", Some("pnexpw"))
                .send()
                .await
                .unwrap();
            let (status, text) = (r.status(), r.text().await.unwrap());
            assert!(status.is_success(), "{q}: {text}");
            text.trim().to_string()
        }
    };
    root("DROP TABLE IF EXISTS suppliers").await;
    root(
        "CREATE TABLE suppliers (id UInt64, name Nullable(String), updated DateTime64(3, 'Europe/Paris'), \
         price Decimal(6, 2)) ENGINE = MergeTree ORDER BY id",
    )
    .await;
    root(
        "INSERT INTO suppliers VALUES (18446744073709551615, 'Acmé, \"Inc\"', '2026-01-01 10:00:00.007', 9.5), \
         (2, NULL, '2026-01-02 10:00:00.003', -0.25)",
    )
    .await;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let connector = |name: &str, password: &str| {
            json!({ "name": name, "kind": "clickhouse", "host": "127.0.0.1", "port": port,
                    "database": "default", "username": "pnex", "tls": false,
                    "password": { "value": password } })
        };
        for (name, password, ok) in [("erp", "pnexpw", true), ("bad", "wrong", false)] {
            let body = Some(connector(name, password));
            let (s, c) = api.call("POST", "/api/v1/connectors", body).await;
            assert_eq!(s, 201, "{c}");
            let path = format!("/api/v1/connectors/{}/test", c["id"].as_str().unwrap());
            assert_eq!(api.call("POST", &path, None).await.1["ok"], ok, "{name}");
        }
        let sample = || async {
            let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
            let tables = list["results"].as_array().unwrap();
            let table = tables.iter().find(|d| d["name"] == "suppliers_table");
            let id = table.unwrap()["id"].as_str().unwrap().to_string();
            api.call("GET", &format!("/api/v1/datasets/{id}/sample"), None)
                .await
                .1["rows"]
                .clone()
        };
        let all = "SELECT id, ifNull(name, 'none') AS name, updated, price FROM suppliers";
        let p = api
            .save("suppliers", &sql_doc(&format!("{all} ORDER BY id DESC;")))
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let rows = sample().await;
        assert_eq!(rows[0][0], "18446744073709551615", "{rows}");
        assert_eq!(rows[0][1], "Acmé, \"Inc\"", "{rows}");
        assert_eq!(rows[1][3], "-0.25", "{rows}");

        for hostile in [
            "DROP TABLE suppliers",
            "SELECT 1 AS a; DROP TABLE suppliers",
            "SELECT 1 AS a) q; DROP TABLE suppliers --",
            "INSERT INTO suppliers SELECT * FROM suppliers",
            // The server takes this setting in a sub-query and keeps its own.
            "SELECT * FROM url('http://127.0.0.1:8123/ping', 'TSV', 'x String') SETTINGS readonly = 0",
            "SELECT 1 AS a FORMAT CSV",
            "SELECT * FROM url('http://127.0.0.1:8123/ping', 'TSV', 'x String')",
            // It fails once rows are out: no half Table.
            "SELECT number, throwIf(number = 3000000) AS t FROM numbers(4000000)",
        ] {
            api.update(&p, &sql_doc(hostile)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "failed", "{hostile}: {r}");
            assert_eq!(r["code"], "connector-query-invalid", "{hostile}: {r}");
        }

        let cursor = doc(
            json!({ "as": "raw", "name": "erp", "query": format!("{all} WHERE updated > {{{{cursor}}}}"),
                    "cursor": { "column": "updated", "start": "2000-01-01" } }),
            "suppliers_table",
            false,
        );
        api.update(&p, &cursor).await;
        for runs in [0, 1] {
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "done", "{r}");
            let kept = sql(
                &ctx.db,
                &format!("SELECT value, runs FROM pipeline_cursors WHERE pipeline = '{p}'"),
            )
            .await;
            let value: String = kept[0].try_get("", "value").unwrap();
            assert_eq!(value, "2026-01-02T09:00:00.003Z");
            assert_eq!(kept[0].try_get::<i32>("", "runs").unwrap(), runs);
        }
        assert_eq!(sample().await.as_array().unwrap().len(), 4, "the second run added no row");

        let ask = |q: Value, params: Value| {
            let api = &api;
            async move {
                let (s, r) = api.call("POST", "/api/v1/named-requests", Some(q)).await;
                assert_eq!(s, 201, "{r}");
                let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
                api.call("POST", &path, Some(json!({ "params": params }))).await
            }
        };
        let (s, r) = ask(
            json!({ "name": "One", "connector": "erp",
                    "params": [{ "name": "name", "type": "text" }, { "name": "since", "type": "timestamp" },
                               { "name": "day", "type": "date", "optional": true }, { "name": "n", "type": "integer" }],
                    "sql": "SELECT id, price FROM suppliers WHERE name = {{name}} AND updated >= {{since}} \
                            AND ({{day}} IS NULL OR updated >= {{day}}) LIMIT {{n}}" }),
            json!({ "name": "Acmé, \"Inc\"", "since": "2026-01-01T09:00:00Z", "n": 1 }),
        )
        .await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(r["rows"].to_string(), r#"[{"id":18446744073709551615,"price":9.5}]"#);
        let (_, r) = ask(
            json!({ "name": "Many", "connector": "erp", "sql": "SELECT number FROM numbers(100000000)" }),
            json!({}),
        )
        .await;
        assert_eq!((r["rows"].as_array().unwrap().len(), &r["truncated"]), (500, &json!(true)));
        let (s, e) = ask(
            json!({ "name": "Write", "connector": "erp", "mode": "write",
                    "sql": "INSERT INTO suppliers SELECT * FROM suppliers" }),
            json!({}),
        )
        .await;
        assert_eq!((s, &e["error"]), (422, &json!("named-request-no-undo")), "{e}");
    })
    .await;
    assert_eq!(root("SELECT count() FROM suppliers").await, "2");
}

/// Needs a Trino with a catalog `pg` on a PostgreSQL and one `memory` (D1634), and no
/// TLS: `TEST_TRINO_URL=http://127.0.0.1:18080`. Its account may write.
#[tokio::test]
#[serial]
#[ignore = "needs a Trino: TEST_TRINO_URL"]
async fn a_trino_is_read_and_never_written_by_a_read() {
    let url = std::env::var("TEST_TRINO_URL").expect("TEST_TRINO_URL");
    let port = reqwest::Url::parse(&url).unwrap().port().unwrap();
    let root = |q: &'static str| {
        let call = reqwest::Client::new().post(format!("{url}/v1/statement"));
        async move {
            let http = reqwest::Client::new();
            let mut call = call.body(q);
            let mut rows = Vec::new();
            loop {
                let r = call.header("X-Trino-User", "pnex").send().await.unwrap();
                let page: Value = r.json().await.unwrap();
                assert!(page["error"].is_null(), "{q}: {page}");
                rows.extend(page["data"].as_array().cloned().unwrap_or_default());
                match page["nextUri"].as_str() {
                    Some(next) => call = http.get(next),
                    None => return json!(rows).to_string(),
                }
            }
        }
    };
    root("DROP TABLE IF EXISTS pg.public.suppliers").await;
    root(
        "CREATE TABLE pg.public.suppliers (id decimal(20, 0), name varchar, updated timestamp(6) with time zone, \
         at timestamp(6), price decimal(6, 2))",
    )
    .await;
    root(
        "INSERT INTO pg.public.suppliers VALUES \
         (DECIMAL '18446744073709551615', 'Acmé, \"Inc\"', TIMESTAMP '2026-01-01 10:00:00.000007 Europe/Paris', \
          TIMESTAMP '2026-01-01 10:00:00.000007', 9.5), \
         (2, NULL, TIMESTAMP '2026-01-02 10:00:00.000003 Europe/Paris', TIMESTAMP '2026-01-02 10:00:00.000003', -0.25)",
    )
    .await;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        // Without TLS the server takes no password at all.
        for (name, password, ok) in [("erp", None, true), ("bad", Some("wrong"), false)] {
            let mut body = json!({ "name": name, "kind": "trino", "host": "127.0.0.1", "port": port,
                                   "database": "pg.public", "username": "pnex", "tls": false });
            if let Some(p) = password {
                body["password"] = json!({ "value": p });
            }
            let (s, c) = api.call("POST", "/api/v1/connectors", Some(body)).await;
            assert_eq!(s, 201, "{c}");
            let path = format!("/api/v1/connectors/{}/test", c["id"].as_str().unwrap());
            assert_eq!(api.call("POST", &path, None).await.1["ok"], ok, "{name}");
        }
        let sample = || async {
            let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
            let tables = list["results"].as_array().unwrap();
            let table = tables.iter().find(|d| d["name"] == "suppliers_table");
            let id = table.unwrap()["id"].as_str().unwrap().to_string();
            api.call("GET", &format!("/api/v1/datasets/{id}/sample"), None)
                .await
                .1["rows"]
                .clone()
        };
        let all = "SELECT id, coalesce(name, 'none') AS name, updated, at, price FROM suppliers";
        let p = api
            .save("suppliers", &sql_doc(&format!("{all} ORDER BY id DESC;")))
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let rows = sample().await;
        assert_eq!(rows[0][0], "18446744073709551615", "{rows}");
        assert_eq!(rows[0][1], "Acmé, \"Inc\"", "{rows}");
        assert_eq!(rows[1][4], "-0.25", "{rows}");

        for hostile in [
            "DROP TABLE suppliers",
            "DROP CATALOG memory",
            "CREATE CATALOG other USING memory",
            "COMMIT",
            "SELECT 1 AS a; DROP TABLE suppliers",
            "SELECT 1 AS a) q; DROP TABLE suppliers --",
            "INSERT INTO suppliers SELECT * FROM suppliers",
            "CALL pg.system.execute('DELETE FROM public.suppliers')",
            "EXECUTE IMMEDIATE 'DELETE FROM suppliers'",
            "EXPLAIN ANALYZE DELETE FROM suppliers",
            // Its own text, run by the PostgreSQL behind.
            "SELECT * FROM TABLE(pg.system.query(query => 'SELECT setval(''public.seen'', 42) AS v'))",
            "SELECT 1 AS a, 2 AS a",
            // It fails once rows are out: no half Table.
            "SELECT n, 1 / (n - 9999) AS t FROM UNNEST(sequence(1, 10000)) AS u(n)",
        ] {
            api.update(&p, &sql_doc(hostile)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "failed", "{hostile}: {r}");
            assert_eq!(r["code"], "connector-query-invalid", "{hostile}: {r}");
        }

        // A time with its zone, one without, and a number: each in its own type.
        for (column, start, end, rows) in [
            ("updated", "2000-01-01", "2026-01-02 09:00:00.000003+00:00", 4),
            ("at", "2000-01-01", "2026-01-02 10:00:00.000003", 6),
            ("id", "1", "18446744073709551615", 8),
        ] {
            let p = api.save(&format!("by_{column}"), &doc(
                json!({ "as": "raw", "name": "erp", "query": format!("{all} WHERE {column} > {{{{cursor}}}}"),
                        "cursor": { "column": column, "start": start } }),
                "suppliers_table",
                false,
            )).await;
            for runs in [0, 1] {
                let r = api.run(&ctx, &p).await;
                assert_eq!(r["state"], "done", "{column}: {r}");
                let kept = sql(
                    &ctx.db,
                    &format!("SELECT value, runs FROM pipeline_cursors WHERE pipeline = '{p}'"),
                )
                .await;
                assert_eq!(kept[0].try_get::<String>("", "value").unwrap(), end);
                assert_eq!(kept[0].try_get::<i32>("", "runs").unwrap(), runs);
            }
            assert_eq!(sample().await.as_array().unwrap().len(), rows, "{column}: the second run added no row");
        }

        let ask = |q: Value, params: Value| {
            let api = &api;
            async move {
                let (s, r) = api.call("POST", "/api/v1/named-requests", Some(q)).await;
                assert_eq!(s, 201, "{r}");
                let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
                api.call("POST", &path, Some(json!({ "params": params }))).await
            }
        };
        let (s, r) = ask(
            json!({ "name": "One", "connector": "erp",
                    "params": [{ "name": "name", "type": "text" }, { "name": "since", "type": "timestamp" },
                               { "name": "day", "type": "date", "optional": true }, { "name": "n", "type": "integer" }],
                    "sql": "SELECT id, price FROM suppliers WHERE name = {{name}} AND updated >= {{since}} \
                            AND ({{day}} IS NULL OR updated >= {{day}}) LIMIT {{n}}" }),
            json!({ "name": "Acmé, \"Inc\"", "since": "2026-01-01T09:00:00Z", "n": 1 }),
        )
        .await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(
            r["rows"].to_string(),
            r#"[{"id":"18446744073709551615","price":"9.50"}]"#
        );
        let (_, r) = ask(
            json!({ "name": "Sorted", "connector": "erp", "sql": "SELECT at FROM suppliers ORDER BY at DESC" }),
            json!({}),
        )
        .await;
        assert_eq!(r["rows"][0]["at"], "2026-01-02 10:00:00.000003", "{r}");
        let (_, r) = ask(
            json!({ "name": "Many", "connector": "erp",
                    "sql": "SELECT a.n FROM UNNEST(sequence(1, 10000)) AS a(n) CROSS JOIN UNNEST(sequence(1, 10000)) AS b(m)" }),
            json!({}),
        )
        .await;
        assert_eq!((r["rows"].as_array().unwrap().len(), &r["truncated"]), (500, &json!(true)));
        let (s, e) = ask(
            json!({ "name": "Write", "connector": "erp", "mode": "write",
                    "sql": "INSERT INTO suppliers SELECT * FROM suppliers" }),
            json!({}),
        )
        .await;
        assert_eq!((s, &e["error"]), (422, &json!("named-request-no-undo")), "{e}");
    })
    .await;
    assert_eq!(
        root("SELECT count(*) FROM pg.public.suppliers").await,
        "[[2]]"
    );
    // The read that stopped early left nothing running.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let left = "SELECT count(*) FROM system.runtime.queries WHERE state = 'RUNNING' AND source = 'pnex-connector'";
    assert_eq!(root(left).await, "[[0]]");
}

/// Needs an Elasticsearch or an OpenSearch without security (D1635), each in its turn:
/// `TEST_SEARCH_URL=http://127.0.0.1:19200`.
#[tokio::test]
#[serial]
#[ignore = "needs an Elasticsearch or an OpenSearch: TEST_SEARCH_URL"]
async fn a_search_reads_every_document_once() {
    let url = std::env::var("TEST_SEARCH_URL").expect("TEST_SEARCH_URL");
    let port = reqwest::Url::parse(&url).unwrap().port().unwrap();
    let http = reqwest::Client::new();
    let root = |method: reqwest::Method, path: &str, body: String| {
        let call = http
            .request(method, format!("{url}{path}"))
            .header("content-type", "application/json")
            .body(body);
        async move {
            let r = call.send().await.unwrap();
            let (status, v) = (r.status(), r.json::<Value>().await.unwrap());
            assert!(status.is_success() && v["errors"] != true, "{v}");
            v
        }
    };
    use reqwest::Method;
    for i in ["pnex-a", "pnex-b", "pnex-c"] {
        let _ = http.delete(format!("{url}/{i}")).send().await;
        // The same times in every index, and a date of another precision in the last one.
        let date = if i == "pnex-c" { "date" } else { "date_nanos" };
        let body = json!({ "settings": { "number_of_shards": 2, "number_of_replicas": 0 },
            "mappings": { "properties": {
                "n": { "type": "unsigned_long" }, "updated": { "type": date }, "status": { "type": "keyword" },
                "customer": { "properties": { "name": { "type": "text" } } },
                "lines": { "type": "nested", "properties": { "sku": { "type": "keyword" } } } } } });
        root(Method::PUT, &format!("/{i}"), body.to_string()).await;
        let mut bulk = String::new();
        for n in 0..1_500u64 {
            let mut d = json!({ "n": u64::MAX - n, "status": format!("s{}", n % 3),
                                "updated": "2026-01-01T10:00:00.007Z", "customer": { "name": "Acmé, \"Inc\"" } });
            if n == 1 {
                d["status"] = json!(["a", "b"]);
                d["lines"] = json!([{ "sku": "x" }]);
            }
            if n == 2 {
                d.as_object_mut().unwrap().remove("updated");
            }
            bulk += &format!("{{\"index\":{{\"_id\":\"{i}-{n}\"}}}}\n{d}\n");
        }
        root(Method::POST, &format!("/{i}/_bulk?refresh=true"), bulk).await;
    }
    let late = json!({ "n": 1, "status": "late", "updated": "2026-01-02T10:00:00.000000003Z" });
    root(
        Method::PUT,
        "/pnex-a/_doc/late?refresh=true",
        late.to_string(),
    )
    .await;

    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let body = json!({ "name": "erp", "kind": "elasticsearch", "host": "127.0.0.1", "port": port,
                           "database": "", "username": "", "tls": false });
        let (s, c) = api.call("POST", "/api/v1/connectors", Some(body)).await;
        assert_eq!(s, 201, "{c}");
        let path = format!("/api/v1/connectors/{}/test", c["id"].as_str().unwrap());
        assert_eq!(api.call("POST", &path, None).await.1["ok"], true);

        let step = |index: &str, search: Value, columns: Value, cursor: Value| {
            let mut step = json!({ "as": "raw", "name": "erp",
                "elasticsearch": { "index": index, "search": search.to_string(), "columns": columns } });
            if !cursor.is_null() {
                step["cursor"] = cursor;
            }
            doc(step, "found", false)
        };
        // The rows of the Table, and how many documents they are.
        let count = || async {
            let text = "SELECT count(*) AS n, count(DISTINCT \"_id\") AS d FROM found";
            let q = json!({ "name": format!("Count {}", uuid::Uuid::new_v4()), "sql": text });
            let (s, r) = api.call("POST", "/api/v1/named-requests", Some(q)).await;
            assert_eq!(s, 201, "{r}");
            let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
            let (s, r) = api.call("POST", &path, Some(json!({ "params": {} }))).await;
            assert_eq!(s, 200, "{r}");
            r["rows"][0].clone()
        };
        let columns = json!(["_id", "n", "updated", "status", "customer.name", "lines"]);
        let p = api.save("found", &step("pnex-*", json!({}), columns.clone(), Value::Null)).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(count().await, json!({ "n": 4501, "d": 4501 }));

        // Only the documents with the date of the cursor, each once.
        let after = json!({ "query": { "range": { "updated": { "gt": "{{cursor}}" } } } });
        let cursor = json!({ "column": "updated", "start": "2000-01-01" });
        let by = api.save("by", &step("pnex-*", after, columns.clone(), cursor)).await;
        for runs in [0, 1] {
            let r = api.run(&ctx, &by).await;
            assert_eq!(r["state"], "done", "{r}");
            let kept = sql(
                &ctx.db,
                &format!("SELECT value, runs FROM pipeline_cursors WHERE pipeline = '{by}'"),
            )
            .await;
            assert_eq!(kept[0].try_get::<String>("", "value").unwrap(), "2026-01-02T10:00:00.000000003Z");
            assert_eq!(kept[0].try_get::<i32>("", "runs").unwrap(), runs);
            assert_eq!(count().await, json!({ "n": 8999, "d": 4501 }));
        }

        for (index, search, columns) in [
            ("pnex-*", json!({ "query": { "nope": {} } }), json!(["n"])),
            ("pnex-none", json!({}), json!(["n"])),
            ("pnex-*", json!({}), json!(["missing"])),
            ("pnex-*", json!({}), json!(["lines.sku"])),
        ] {
            api.update(&p, &step(index, search, columns, Value::Null)).await;
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "failed", "{r}");
            assert_eq!(r["code"], "connector-query-invalid", "{r}");
        }

        let ask = |name: &str, params: Value, request: Value, given: Value| {
            let q = json!({ "name": name, "connector": "erp", "kind": "elasticsearch", "params": params,
                            "elasticsearch": request });
            let api = &api;
            async move {
                let (s, r) = api.call("POST", "/api/v1/named-requests", Some(q)).await;
                assert_eq!(s, 201, "{r}");
                let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
                api.call("POST", &path, Some(json!({ "params": given }))).await
            }
        };
        let params = json!([{ "name": "ids", "type": "json" }, { "name": "state", "type": "text", "optional": true },
                            { "name": "n", "type": "integer" }]);
        let search = json!({ "sort": [{ "n": "asc" }], "size": "{{n}}", "query": { "bool": { "filter": [
            { "ids": { "values": "{{ids}}" } }, { "term": { "status": "{{state}}" } }] } } });
        let request = json!({ "index": "pnex-a", "search": search.to_string(),
                              "columns": ["_id", "n", "updated", "status", "customer.name", "customer", "lines"] });
        let (s, r) = ask("Some", params.clone(), request.clone(), json!({ "ids": ["pnex-a-1", "pnex-a-2", "late"], "n": 2 })).await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(
            r["rows"],
            json!([
                { "_id": "late", "n": 1, "updated": "2026-01-02T10:00:00.000000003Z", "status": "late",
                  "customer.name": null, "customer": null, "lines": null },
                { "_id": "pnex-a-2", "n": u64::MAX - 2, "updated": null, "status": "s2",
                  "customer.name": "Acmé, \"Inc\"", "customer": { "name": "Acmé, \"Inc\"" }, "lines": null },
            ])
        );
        let (_, r) = ask("One", params, request, json!({ "ids": ["pnex-a-1", "late"], "state": "a", "n": 9 })).await;
        assert_eq!(r["rows"].as_array().unwrap().len(), 1, "{r}");
        assert_eq!(r["rows"][0]["status"], json!(["a", "b"]), "{r}");
        assert_eq!(r["rows"][0]["lines"], json!([{ "sku": "x" }]), "{r}");
        let (_, r) = ask("All", json!([]), json!({ "index": "pnex-*", "search": "{}" }), json!({})).await;
        assert_eq!((r["rows"].as_array().unwrap().len(), &r["truncated"]), (500, &json!(true)));
        assert!(r["rows"][0]["_id"].is_string() && r["rows"][0]["customer"].is_object(), "{r}");

        let wrong = json!({ "name": "Script", "connector": "erp", "kind": "elasticsearch",
            "elasticsearch": { "index": "pnex-a", "search": "{\"query\": {\"script\": {\"script\": \"1\"}}}" } });
        let (s, e) = api.call("POST", "/api/v1/named-requests", Some(wrong)).await;
        assert_eq!(s, 400, "{e}");
        assert!(e.to_string().contains("key:script"), "{e}");
    })
    .await;
    // Each view is closed with its read.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let stats = root(Method::GET, "/_nodes/stats/indices/search", String::new()).await;
    for (_, node) in stats["nodes"].as_object().unwrap() {
        assert_eq!(node["indices"]["search"]["open_contexts"], 0, "{node}");
    }
}

/// Needs an Elasticsearch with accounts (D1635):
/// `TEST_SEARCH_SECURED_URL=http://elastic:pnexpw@127.0.0.1:19202`.
#[tokio::test]
#[serial]
#[ignore = "needs an Elasticsearch with accounts: TEST_SEARCH_SECURED_URL"]
async fn a_search_takes_a_password_or_an_api_key() {
    let url = std::env::var("TEST_SEARCH_SECURED_URL").expect("TEST_SEARCH_SECURED_URL");
    let parsed = reqwest::Url::parse(&url).unwrap();
    let http = reqwest::Client::new();
    let put = http.put(format!("{url}/pnex-sec/_doc/1?refresh=true"));
    let made = put.json(&json!({ "n": 1 })).send().await.unwrap();
    assert!(made.status().is_success());
    // A key that reads one index, and not even the version of the server.
    let key = json!({ "name": "reader", "role_descriptors": { "r": { "cluster": [],
        "indices": [{ "names": ["pnex-sec"], "privileges": ["read"] }] } } });
    let key = http.post(format!("{url}/_security/api_key")).json(&key);
    let key: Value = key.send().await.unwrap().json().await.unwrap();
    with_app(|server, env, _ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        for (name, user, secret, ok) in [
            ("password", "elastic", parsed.password().unwrap(), true),
            ("key", "", key["encoded"].as_str().unwrap(), true),
            ("wrong", "elastic", "no", false),
            ("no_key", "", "bm8=", false),
        ] {
            let body = json!({ "name": name, "kind": "elasticsearch", "host": "127.0.0.1",
                "port": parsed.port(), "database": "", "username": user, "tls": false,
                "password": { "value": secret } });
            let (s, c) = api.call("POST", "/api/v1/connectors", Some(body)).await;
            assert_eq!(s, 201, "{c}");
            let path = format!("/api/v1/connectors/{}/test", c["id"].as_str().unwrap());
            assert_eq!(api.call("POST", &path, None).await.1["ok"], ok, "{name}");
            let q = json!({ "name": name, "connector": name, "kind": "elasticsearch",
                "elasticsearch": { "index": "pnex-sec", "search": "{}", "columns": ["n"] } });
            let (s, r) = api.call("POST", "/api/v1/named-requests", Some(q)).await;
            assert_eq!(s, 201, "{r}");
            let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
            let (_, r) = api.call("POST", &path, Some(json!({ "params": {} }))).await;
            assert_eq!(r["rows"] == json!([{ "n": 1 }]), ok, "{name}: {r}");
        }
    })
    .await;
}

/// Needs a MongoDB (D1633): `docker run -d -p 127.0.0.1:27018:27017
/// -e MONGO_INITDB_ROOT_USERNAME=pnex -e MONGO_INITDB_ROOT_PASSWORD=pnexpw mongo:8`,
/// then `TEST_MONGODB_PORT=27018`. Its account may write.
#[tokio::test]
#[serial]
#[ignore = "needs a MongoDB: TEST_MONGODB_PORT"]
async fn a_mongodb_is_read_and_never_written_by_a_read() {
    use bson::{doc as bdoc, oid::ObjectId, DateTime, Document};
    let port: u16 = std::env::var("TEST_MONGODB_PORT")
        .expect("TEST_MONGODB_PORT")
        .parse()
        .unwrap();
    let root = mongodb::Client::with_uri_str(format!("mongodb://pnex:pnexpw@127.0.0.1:{port}"))
        .await
        .unwrap();
    let db = root.database("shop");
    db.drop().await.unwrap();
    // An account of the database itself, not of `admin`.
    let _ = db.run_command(bdoc! { "dropUser": "local" }).await;
    db.run_command(bdoc! { "createUser": "local", "pwd": "pnexpw", "roles": ["readWrite"] })
        .await
        .unwrap();
    let orders = db.collection::<Document>("orders");
    let day = |ms: i64| DateTime::from_millis(1_767_225_600_000 + ms);
    let (first, second) = (ObjectId::new(), ObjectId::new());
    orders
        .insert_many([
            bdoc! { "_id": first, "n": i64::MAX, "status": "paid", "updated": day(7), "secret": "x",
                   "customer": { "name": "Acmé, \"Inc\"", "city": { "zip": "75001" } },
                   "total": "9.50".parse::<bson::Decimal128>().unwrap(),
                   "lines": [{ "sku": "a", "at": day(0) }, { "sku": "b" }] },
            bdoc! { "_id": second, "n": 2, "status": "$secret", "updated": day(3), "customer": bson::Bson::Null,
                   "only_here": true },
        ])
        .await
        .unwrap();
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        for (name, user, password, ok) in [
            ("erp", "pnex", "pnexpw", true),
            ("local", "local", "pnexpw", true),
            ("bad", "pnex", "wrong", false),
        ] {
            let body = json!({ "name": name, "kind": "mongodb", "host": "127.0.0.1", "port": port,
                               "database": "shop", "username": user, "tls": false,
                               "password": { "value": password } });
            let (s, c) = api.call("POST", "/api/v1/connectors", Some(body)).await;
            assert_eq!(s, 201, "{c}");
            let path = format!("/api/v1/connectors/{}/test", c["id"].as_str().unwrap());
            assert_eq!(api.call("POST", &path, None).await.1["ok"], ok, "{name}");
        }
        let sample = || async {
            let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
            let tables = list["results"].as_array().unwrap();
            let table = tables.iter().find(|d| d["name"] == "orders_table");
            let id = table.unwrap()["id"].as_str().unwrap().to_string();
            api.call("GET", &format!("/api/v1/datasets/{id}/sample"), None)
                .await
                .1
        };
        let step = |pipeline: &str| {
            json!({ "as": "raw", "name": "erp", "mongodb": { "collection": "orders", "pipeline": pipeline,
                    "columns": ["_id", "n", "updated", "customer.name", "total", "lines"] } })
        };
        let p = api
            .save("orders", &doc(step(r#"[{"$sort": {"n": -1}}]"#), "orders_table", false))
            .await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let rows = sample().await["rows"].clone();
        assert_eq!(rows[0][0], first.to_hex(), "{rows}");
        assert_eq!(rows[0][1], "9223372036854775807", "{rows}");
        assert_eq!(rows[0][3], "Acmé, \"Inc\"", "{rows}");
        assert_eq!(rows[0][4], "9.50", "{rows}");
        assert_eq!(
            rows[0][5], r#"[{"at":"2026-01-01T00:00:00.000Z","sku":"a"},{"sku":"b"}]"#,
            "{rows}"
        );
        assert_eq!(rows[1][3], Value::Null, "{rows}");

        // A stage the server refuses once it runs; a list is not a number.
        let wrong = step(r#"[{"$project": {"n": {"$add": ["$lines", 1]}}}]"#);
        api.update(&p, &doc(wrong, "orders_table", false)).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!((&r["state"], &r["code"]), (&json!("failed"), &json!("connector-query-invalid")), "{r}");

        let mut cursor = step(r#"[{"$match": {"updated": {"$gt": {"$date": "{{cursor}}"}}}}]"#);
        cursor["cursor"] = json!({ "column": "updated", "start": "2000-01-01T00:00:00Z" });
        api.update(&p, &doc(cursor.clone(), "orders_table", false)).await;
        for runs in [0, 1] {
            let r = api.run(&ctx, &p).await;
            assert_eq!(r["state"], "done", "{r}");
            let kept = sql(
                &ctx.db,
                &format!("SELECT value, runs FROM pipeline_cursors WHERE pipeline = '{p}'"),
            )
            .await;
            let value: String = kept[0].try_get("", "value").unwrap();
            assert_eq!(value, "2026-01-01T00:00:00.007Z");
            assert_eq!(kept[0].try_get::<i32>("", "runs").unwrap(), runs);
        }
        let rows = sample().await["rows"].clone();
        assert_eq!(rows.as_array().unwrap().len(), 4, "the second run added no row");

        let save = |q: Value| api.call("POST", "/api/v1/named-requests", Some(q));
        let ask = |mut q: Value, pipeline: &str, params: Value| {
            q["connector"] = json!("erp");
            q["kind"] = json!("mongodb");
            q["mongodb"]["collection"] = json!("orders");
            q["mongodb"]["pipeline"] = json!(pipeline);
            let (api, save) = (&api, &save);
            async move {
                let (s, r) = save(q).await;
                assert_eq!(s, 201, "{r}");
                let path = format!("/api/v1/named-requests/{}/test", r["id"].as_str().unwrap());
                api.call("POST", &path, Some(json!({ "params": params }))).await
            }
        };
        let (s, r) = ask(
            json!({ "name": "One", "params": [{ "name": "status", "type": "text", "optional": true },
                                              { "name": "since", "type": "timestamp" }] }),
            r#"[{"$match": {"status": "{{status}}", "updated": {"$gte": "{{since}}"}}}, {"$sort": {"n": 1}}]"#,
            json!({ "status": "paid", "since": "2026-01-01T00:00:00.007Z" }),
        )
        .await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(r["rows"][0]["customer.city.zip"], "75001", "{r}");
        assert_eq!(r["rows"].as_array().unwrap().len(), 1, "{r}");
        // A value that looks like a field or an operator stays a value.
        let (_, r) = ask(
            json!({ "name": "Field", "mongodb": { "columns": ["n", "a"] }, "params": [{ "name": "v", "type": "text" }] }),
            r#"[{"$match": {"status": "{{v}}"}}, {"$set": {"a": "{{v}}"}}]"#,
            json!({ "v": "$secret" }),
        )
        .await;
        assert_eq!(r["rows"], json!([{ "n": 2, "a": "$secret" }]), "{r}");
        let (s, e) = ask(
            json!({ "name": "Operator", "params": [{ "name": "v", "type": "json" }] }),
            r#"[{"$match": {"status": "{{v}}"}}]"#,
            json!({ "v": { "$ne": null } }),
        )
        .await;
        assert_eq!((s, &e["errors"]["fields"]["params.v"]), (400, &json!("invalid")), "{e}");
        let (_, r) = ask(
            json!({ "name": "Many" }),
            r#"[{"$limit": 1}, {"$project": {"a": {"$range": [0, 5000]}}}, {"$unwind": "$a"}]"#,
            json!({}),
        )
        .await;
        assert_eq!((r["rows"].as_array().unwrap().len(), &r["truncated"]), (500, &json!(true)));
        for write in [
            r#"[{"$out": "copy"}]"#,
            r#"[{"$match": {}}, {"$merge": {"into": "orders"}}]"#,
            r#"[{"$match": {"$where": "sleep(1000)"}}]"#,
        ] {
            let q = json!({ "name": "Write", "connector": "erp", "kind": "mongodb",
                            "mongodb": { "collection": "orders", "pipeline": write } });
            assert_eq!(save(q).await.0, 400, "{write}");
        }

        // A saved request in a pipeline, with its own value and the cursor.
        let (s, saved) = save(json!({ "name": "Paid", "connector": "erp", "kind": "mongodb",
            "params": [{ "name": "status", "type": "text" }, { "name": "cursor", "type": "text" }],
            "mongodb": { "collection": "orders", "columns": ["_id", "n", "updated", "customer.name", "total", "lines"],
                "pipeline": r#"[{"$match": {"status": "{{status}}", "updated": {"$gt": {"$date": "{{cursor}}"}}}}]"# } }))
        .await;
        assert_eq!(s, 201, "{saved}");
        cursor.as_object_mut().unwrap().remove("mongodb");
        cursor["request"] = json!({ "id": saved["id"], "version": saved["version"],
                                    "params": { "status": "paid", "cursor": "-" } });
        let p = api.save("cited", &doc(cursor, "cited_table", false)).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
    })
    .await;
    assert_eq!(orders.count_documents(bdoc! {}).await.unwrap(), 2);
    assert_eq!(db.list_collection_names().await.unwrap(), ["orders"]);
}

/// D1090: a cursor read past its cap keeps the rows before the value it
/// reached, ends capped, and the next run reads on from there.
#[tokio::test]
#[serial]
async fn a_cursor_read_past_its_cap_goes_on_in_slices() {
    use pnex_backend::services::pipeline_engine::connector::READ_CAP;
    use std::sync::atomic::Ordering;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let db = &ctx.db;
        sql(db, "DROP TABLE IF EXISTS outside_slices").await;
        sql(db, "CREATE TABLE outside_slices (code text, updated int)").await;
        // Two rows share the first value: a slice never splits them.
        sql(db, "INSERT INTO outside_slices VALUES ('A1', 1), ('B1', 1), ('C2', 2), ('D3', 3), ('E4', 4), ('F5', 5), ('G6', 6), ('H7', 7), ('I8', 8)").await;
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(connector_body("erp")))
            .await;
        assert_eq!(s, 201, "{c}");
        let document = "key: slices\nsteps:\n  - connector: {as: raw, name: erp, query: \"SELECT code, updated FROM outside_slices WHERE updated > {{cursor}}\", cursor: {column: updated, start: '0'}}\n  - read: {as: rows, from: raw, format: csv}\n  - write: {from: rows, table: {name: Slices}}\ntests:\n  - given: {\"connector:raw\": \"code,updated\\nA1,1\\n\"}\n    expect: {rows: {rows: 1}}\n";
        let id = api.save("slices", document).await;
        let kept = || async {
            sql(
                db,
                &format!("SELECT value, capped FROM pipeline_cursors WHERE org_id = {org} AND pipeline = '{id}'"),
            )
            .await
            .first()
            .map(|r| {
                (
                    r.try_get::<String>("", "value").unwrap(),
                    r.try_get::<bool>("", "capped").unwrap(),
                )
            })
        };
        // 58 bytes of CSV: past a 40-byte cap.
        READ_CAP.store(40, Ordering::Relaxed);
        let r = api.run(&ctx, &id).await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(kept().await, Some(("4".into(), true)));
        let (_, p) = api
            .call("GET", &format!("/api/v1/pipelines/{id}/progress"), None)
            .await;
        assert_eq!(p["state"], "catching_up", "{p}");
        let r = api.run(&ctx, &id).await;
        READ_CAP.store(u64::MAX, Ordering::Relaxed);
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(kept().await, Some(("8".into(), false)));
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "Slices"), 9, "{list}");
        sql(db, "DROP TABLE outside_slices").await;
    })
    .await;
}

/// The `connector` step: an org's pipeline reads its database into a table,
/// then only what is past the cursor its last successful run kept.
#[tokio::test]
#[serial]
async fn an_org_pipeline_reads_a_connector_past_its_cursor() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let db = &ctx.db;
        sql(db, "DROP TABLE IF EXISTS outside_events").await;
        sql(db, "CREATE TABLE outside_events (code text, updated int)").await;
        sql(db, "INSERT INTO outside_events VALUES ('A1', 1), ('B2', 2)").await;
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(connector_body("erp")))
            .await;
        assert_eq!(s, 201, "{c}");
        let document = "key: events\nsteps:\n  - connector: {as: raw, name: erp, query: \"SELECT code, updated FROM outside_events WHERE updated > {{cursor}}\", cursor: {column: updated, start: '0'}}\n  - read: {as: rows, from: raw, format: csv}\n  - write: {from: rows, table: {name: Events}}\ntests:\n  - given: {\"connector:raw\": \"code,updated\\nA1,1\\n\"}\n    expect: {rows: {rows: 1}}\n";
        let (s, p) = api
            .call(
                "POST",
                "/api/v1/pipelines",
                Some(json!({ "name": "events", "document": document })),
            )
            .await;
        assert_eq!(s, 201, "{p}");
        let id = p["id"].as_str().unwrap().to_string();
        let run = || async {
            let (s, r) = api
                .call("POST", &format!("/api/v1/pipelines/{id}/runs"), None)
                .await;
            assert_eq!(s, 202, "{r}");
            assert!(pnex_backend::services::pipelines::run_next(&ctx)
                .await
                .unwrap());
            let (_, r) = api
                .call(
                    "GET",
                    &format!("/api/v1/pipelines/{id}/runs/{}", r["id"].as_str().unwrap()),
                    None,
                )
                .await;
            assert_eq!(r["state"], "done", "{r}");
        };
        let kept = || async {
            sql(
                db,
                &format!("SELECT value, runs FROM pipeline_cursors WHERE org_id = {org} AND pipeline = '{id}'"),
            )
            .await
            .first()
            .map(|r| {
                (
                    r.try_get::<String>("", "value").unwrap(),
                    r.try_get::<i32>("", "runs").unwrap(),
                )
            })
        };

        run().await;
        assert_eq!(kept().await, Some(("2".into(), 0)));
        sql(db, "INSERT INTO outside_events VALUES ('C3', 3)").await;
        run().await;
        assert_eq!(kept().await, Some(("3".into(), 1)));
        // D1077: the journal lists both runs; a line opens its job's steps.
        let (_, j) = api
            .call("GET", &format!("/api/v1/pipelines/{id}/runs?reason=done"), None)
            .await;
        assert_eq!(j["count"], 2, "{j}");
        assert_eq!(j["results"][0]["rows"], 1, "{j}");
        let line = j["results"][0]["id"].as_str().unwrap();
        let (s, r) = api
            .call("GET", &format!("/api/v1/pipelines/{id}/runs/{line}"), None)
            .await;
        assert_eq!((s, &r["state"]), (200, &json!("done")), "{r}");
        assert!(!r["steps"].as_array().unwrap().is_empty(), "{r}");
        let (s, _) = api
            .call("GET", &format!("/api/v1/pipelines/{id}/runs?reason=nope"), None)
            .await;
        assert_eq!(s, 400);
        // D1085: each version of the Table names the org pipeline and its version.
        let writers = ctx
            .db
            .query_all_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT pipeline_version FROM dataset_transactions \
                 WHERE pipeline_ref = $1 AND state = 'committed'",
                vec![id.clone().into()],
            ))
            .await
            .unwrap();
        assert_eq!(writers.len(), 2);
        // D1229: a version's `run_id` gives its own line of the journal.
        let (_, list) = api.call("GET", "/api/v1/datasets?limit=200", None).await;
        let table = list["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "Events")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let (_, v) = api
            .call("GET", &format!("/api/v1/datasets/{table}/transactions"), None)
            .await;
        let wrote = v["results"][0]["pipeline"]["run_id"].as_str().unwrap();
        let (_, j) = api
            .call("GET", &format!("/api/v1/pipelines/{id}/runs?run_id={wrote}"), None)
            .await;
        assert_eq!((&j["count"], &j["results"][0]["id"]), (&json!(1), &json!(wrote)), "{j}");
        let (s, e) = api
            .call("GET", &format!("/api/v1/pipelines/{id}/runs?run_id=nope"), None)
            .await;
        assert_eq!((s, &e["errors"]["fields"]["run_id"]), (400, &json!("invalid")), "{e}");
        assert_eq!(writers[0].try_get::<String>("", "pipeline_version").unwrap(), "1");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        assert_eq!(table_rows(&list, "Events"), 3, "{list}");

        // §6.3: the list gives the cursor's value to a reader cleared for the
        // Table it writes, and only then: a marking hides it, the owner too.
        let cursor_on_board = || async {
            let (s, b) = api.call("GET", "/api/v1/pipelines/board?origin=org", None).await;
            assert_eq!(s, 200, "{b}");
            let row = b["results"].as_array().unwrap().iter().find(|r| r["ref"] == id.as_str()).cloned().expect("listed");
            assert_eq!(row["position"]["kind"], "cursor", "{row}");
            row["position"]["value"].clone()
        };
        assert_eq!(cursor_on_board().await, json!("3"));
        let (s, m) = api
            .call("POST", "/api/v1/governance/markings", Some(json!({ "key": "erp", "name": "ERP" })))
            .await;
        assert_eq!(s, 201, "{m}");
        let events = list["results"].as_array().unwrap().iter().find(|d| d["name"] == "Events").unwrap()["id"].as_str().unwrap().to_string();
        let (s, d) = api
            .call("POST", &format!("/api/v1/datasets/{events}/markings"), Some(json!({ "markings": ["erp"] })))
            .await;
        assert_eq!(s, 200, "{d}");
        assert_eq!(cursor_on_board().await, Value::Null);

        // A viewer may not run what reads a connector.
        sql(
            db,
            &format!("UPDATE organization_members SET role = 'viewer' WHERE org_id = {org}"),
        )
        .await;
        let (s, _) = api
            .call("POST", &format!("/api/v1/pipelines/{id}/runs"), None)
            .await;
        assert_eq!(s, 403);
        sql(db, "DROP TABLE outside_events").await;
    })
    .await;
}

/// A pack ships the connector of its service without a secret: created once, for a
/// person who may write connectors, never overwritten (connectors.md D1232).
#[tokio::test]
#[serial]
async fn a_pack_brings_its_connector_and_never_overwrites_it() {
    use pnex_backend::services::ontology::packs;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let pack = |version: &str, host: &str| -> pnex_core::ontology::api::Pack {
            serde_json::from_value(json!({
                "key": "forge", "name": "Forge", "version": version,
                "connectors": [{
                    "name": "forge", "kind": "rest", "host": host, "port": 443,
                    "rest": {"base_path": "/api", "auth": "bearer",
                             "paging": {"paging": "link", "size_param": "per_page", "page_size": 50}}
                }]
            }))
            .unwrap()
        };
        let connectors = || api.call("GET", "/api/v1/connectors", None);
        let alice = sql(
            &ctx.db,
            "SELECT id FROM users WHERE email = 'alice@example.com'",
        )
        .await[0]
            .try_get::<i64>("", "id")
            .unwrap();

        // Nobody to check the rights of, or a member without them: none is created.
        packs::install(&ctx.db, org, None, &pack("1.0.0", "forge.example"))
            .await
            .unwrap();
        assert_eq!(connectors().await.1["count"], 0);
        let role = |role: &'static str| {
            let db = &ctx.db;
            async move {
                let text = format!(
                    "UPDATE organization_members SET role = '{role}' WHERE org_id = {org} AND user_id = {alice}"
                );
                sql(db, &text).await;
            }
        };
        role("member").await;
        packs::install(&ctx.db, org, Some(alice), &pack("1.0.1", "forge.example"))
            .await
            .unwrap();
        role("owner").await;
        assert_eq!(connectors().await.1["count"], 0);

        packs::install(&ctx.db, org, Some(alice), &pack("1.1.0", "forge.example"))
            .await
            .unwrap();
        let (_, list) = connectors().await;
        let c = list["results"][0].clone();
        assert_eq!(
            (&c["name"], &c["host"], &c["has_password"]),
            (&json!("forge"), &json!("forge.example"), &json!(false)),
            "{list}"
        );
        assert_eq!(c["rest"]["paging"]["page_size"], 50, "{c}");

        // The org points it at its own server: an upgrade leaves it alone.
        let (s, e) = api
            .call(
                "PUT",
                &format!("/api/v1/connectors/{}", c["id"].as_str().unwrap()),
                Some(json!({"name": "forge", "kind": "rest", "host": "git.internal.example",
                    "port": 443, "rest": c["rest"], "expected_version": c["version"]})),
            )
            .await;
        assert_eq!(s, 200, "{e}");
        packs::install(&ctx.db, org, Some(alice), &pack("2.0.0", "other.example"))
            .await
            .unwrap();
        let (_, list) = connectors().await;
        assert_eq!(
            (&list["count"], &list["results"][0]["host"]),
            (&json!(1), &json!("git.internal.example")),
            "{list}"
        );
    })
    .await;
}

/// The code of a repository into Tables, its links in SQL (code-map.md CM2).
fn code_doc(repositories: &[&str]) -> String {
    let read = |records: &str| {
        json!({ "read": { "as": records, "from": "raw", "format": "code",
            "records": records } })
    };
    let write = |from: &str| {
        json!({ "write": { "from": from, "table":
            { "name": format!("shop_{from}"), "replace": true } } })
    };
    json!({ "key": "shop_source", "steps": [
        { "connector": { "as": "raw", "name": "forge",
            "git": { "repositories": repositories, "contents": true } } },
        read("files"), read("symbols"), read("links"), read("names"), read("passages"),
        write("files"), write("symbols"), write("links"), write("names"), write("passages")
    ] })
    .to_string()
}

#[tokio::test]
#[serial]
async fn a_pipeline_reads_the_code_of_a_git_repository_and_links_it() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("shop/api.git");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        // Two commits: only the last one is taken.
        std::fs::write(dir.join("src/old.rs"), "fn gone() {}\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        std::fs::remove_file(dir.join("src/old.rs")).unwrap();
        for (name, code) in [
            (
                "pay.rs",
                "use crate::cart::total;\nfn pay() {\n    total();\n    log();\n    here();\n}\nfn here() {}\n",
            ),
            ("cart.rs", "fn total() {}\nfn log() {}\nfn here() {}\n"),
            (
                "out.rs",
                "fn log() {}\nconst TOKEN: &str = \"q8w7e6r5t4\";\n",
            ),
        ] {
            std::fs::write(dir.join("src").join(name), code).unwrap();
        }
        std::fs::write(dir.join("big.csv"), "a,b\n".repeat(300_000)).unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "two"]);
        let (port, _) = spawn_git(root.path().to_path_buf()).await;
        let connector = json!({ "name": "forge", "kind": "git", "host": "127.0.0.1",
            "port": port, "tls": false, "password": { "value": "tok" } });
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(connector))
            .await;
        assert_eq!(s, 201, "{c}");

        let p = api.save("source", &code_doc(&["shop/api.git"])).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, list) = api.call("GET", "/api/v1/datasets", None).await;
        let mut shown = std::collections::BTreeMap::new();
        for d in list["results"].as_array().unwrap() {
            let sample = format!("/api/v1/datasets/{}/sample", d["id"].as_str().unwrap());
            let (_, rows) = api.call("GET", &sample, None).await;
            shown.insert(d["name"].as_str().unwrap().to_string(), rows.to_string());
        }
        assert_eq!(table_rows(&list, "shop_files"), 4, "{list}");
        assert!(shown["shop_files"].contains("too_large"), "{shown:?}");
        assert!(!shown["shop_symbols"].contains("gone"), "{shown:?}");
        // `total` has one owner, `here` one in its file, `log` two elsewhere.
        assert_eq!(table_rows(&list, "shop_links"), 2, "{shown:?}");
        let links = &shown["shop_links"];
        assert!(links.contains("scoped") && links.contains("src/cart.rs"));
        assert!(!shown["shop_passages"].contains("q8w7e6r5t4"), "{shown:?}");
    })
    .await;
}

/// A whole code map: the Tables of [`code_doc`] and the history of the same repository.
fn map_doc(repositories: &[&str]) -> String {
    let mut doc: Value = serde_json::from_str(&code_doc(repositories)).unwrap();
    let history: Value = serde_json::from_str(&git_doc(repositories, &[])).unwrap();
    let steps = doc["steps"].as_array_mut().unwrap();
    for mut s in history["steps"].as_array().unwrap().clone() {
        // `files` is the list of the code reader here.
        if s["read"]["as"] == "files" || s["write"]["from"] == "files" {
            continue;
        }
        if s["connector"].is_object() {
            s["connector"]["as"] = json!("past");
        }
        if s["read"].is_object() {
            s["read"]["from"] = json!("past");
        }
        if s["sql"].is_object() {
            s["sql"]["sql"] = json!(
                "SELECT repo, sha, author, pseudonym(author_email) AS author_id, committed_at, \
                 subject, message, co_authors, tickets FROM all_commits"
            );
        }
        steps.push(s);
    }
    doc.to_string()
}

async fn alice_id(db: &DatabaseConnection) -> i64 {
    let rows = sql(db, "SELECT id FROM users WHERE email = 'alice@example.com'").await;
    rows[0].try_get("", "id").unwrap()
}

/// `user` asking through the assistant, with a role.
fn code_reader(
    ctx: &loco_rs::app::AppContext,
    org_id: i64,
    user: i64,
    role: OrgMemberRole,
) -> ToolDeps<'_> {
    ToolDeps {
        db: &ctx.db,
        org_id,
        grants: pnex_backend::services::iam::Grants::managed(&role),
        prov: pnex_core::provenance::Provenance {
            source_ref: "assistant:1".into(),
            ..Default::default()
        },
        o2: None,
        config: Some(&ctx.config),
        app: Some(ctx),
        actor: Some(pnex_backend::services::ontology::Actor {
            user_id: Some(user),
            role,
            source_ref: "assistant:1".into(),
            ai: Default::default(),
            transitions: Default::default(),
            source_dates: false,
            performer: None,
        }),
        frozen_at: None,
        caller: None,
        scope: None,
        headers: None,
    }
}

/// The questions of the pack `code_map` on a real map, asked as an agent asks them
/// (code-map.md §6.3, D1373, D1374).
#[tokio::test]
#[serial]
async fn the_questions_on_the_code_answer_from_a_git_map() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("shop/api.git");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        let write = |name: &str, code: &str| std::fs::write(dir.join("src").join(name), code);
        write("cart.rs", "fn total() -> i64 { 0 }\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "Add the cart"]);
        // The dates of git count in seconds.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write("cart.rs", "fn total() -> i64 {\n    // sum of the basket\n    1\n}\n").unwrap();
        write("pay.rs", "use crate::cart::total;\nfn pay() {\n    total();\n}\n").unwrap();
        write("api.rs", "use crate::pay::pay;\nfn checkout() {\n    pay();\n}\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "Fix the basket total SHOP-7"]);
        // Another repository calls the first one, and runs its image.
        let web = root.path().join("shop/web.git");
        std::fs::create_dir_all(&web).unwrap();
        git(&web, &["init", "-q", "-b", "main"]);
        let put = |at: &std::path::Path, name: &str, text: &str| std::fs::write(at.join(name), text).unwrap();
        put(&web, "cart.js", "function load(id) {\n  return fetch(`${BASE}/orders/${id}`);\n}\n");
        put(&web, "compose.yaml", "services:\n  api:\n    image: shop/api:1.2\n");
        git(&web, &["add", "."]);
        git(&web, &["commit", "-qm", "Call the orders"]);
        put(&dir, "orders.py", "@app.get('/orders/{order_id}')\ndef one(order_id):\n    pass\n");
        put(&dir, "build.sh", "docker build -t shop/api:dev .\n");
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "Serve the orders"]);
        let (port, _) = spawn_git(root.path().to_path_buf()).await;
        let connector = json!({ "name": "forge", "kind": "git", "host": "127.0.0.1",
            "port": port, "tls": false, "password": { "value": "tok" } });
        let (s, c) = api.call("POST", "/api/v1/connectors", Some(connector)).await;
        assert_eq!(s, 201, "{c}");
        let p = api.save("map", &map_doc(&["shop/api.git", "shop/web.git"])).await;
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");

        let alice = alice_id(&ctx.db).await;
        let deps = |role| code_reader(&ctx, org, alice, role);
        let owner = deps(OrgMemberRole::Owner);
        let e = execute(&owner, "query_code", &json!({})).await.unwrap_err();
        assert!(e.message.contains("not installed"), "{}", e.message);
        let (s, r) = api
            .call("POST", "/api/v1/ontology/packs/code_map/install", None)
            .await;
        assert_eq!(s, 200, "{r}");
        let e = execute(&deps(OrgMemberRole::Viewer), "query_code", &json!({}))
            .await
            .unwrap_err();
        assert_eq!(e.code, Some("access-denied"), "a viewer has no analysis:run");

        // Without a question: what can be asked, and on which Tables.
        let listed = execute(&owner, "query_code", &json!({})).await.unwrap().value;
        assert_eq!(listed["questions"].as_array().unwrap().len(), 11, "{listed}");
        assert_eq!(
            listed["tables"],
            json!({ "passages": ["shop_passages"], "symbols": ["shop_symbols"],
                "links": ["shop_links"], "names": ["shop_names"], "sources": ["shop_files"],
                "commits": ["shop_commits"], "changes": ["shop_changes"] })
        );

        let ask = |question: &'static str, params: Value| {
            let owner = &owner;
            async move {
                let args = json!({ "question": question, "params": params });
                execute(owner, "query_code", &args)
                    .await
                    .unwrap_or_else(|e| panic!("{question}: {}", e.message))
                    .value["rows"]
                    .clone()
            }
        };
        let found = ask("code_search", json!({ "passages": "shop_passages", "words": "BASKET sum" })).await;
        assert_eq!(found[0]["path"], "src/cart.rs", "{found}");
        assert_eq!(found[0]["words_found"], 2, "{found}");
        let found = ask("code_symbol", json!({ "symbols": "shop_symbols", "name": "total" })).await;
        assert_eq!((&found[0]["path"], &found[0]["line"]), (&json!("src/cart.rs"), &json!(1)), "{found}");
        let found = ask("code_callers", json!({ "links": "shop_links", "symbol": "total" })).await;
        assert_eq!((&found[0]["in_symbol"], &found[0]["line"]), (&json!("pay"), &json!(3)), "{found}");
        // `checkout` reaches `total` through `pay`.
        let found = ask("code_impact", json!({ "links": "shop_links", "symbol": "total" })).await;
        let steps: Vec<_> = found.as_array().unwrap().iter().map(|r| (&r["step"], &r["symbol"])).collect();
        assert_eq!(steps, [(&json!(1), &json!("pay")), (&json!(2), &json!("checkout"))], "{found}");
        // A route and an image go from one repository to the other (D1371).
        let found = ask("code_shared", json!({ "names": "shop_names", "name": "/orders/:id" })).await;
        let sides: Vec<_> = found.as_array().unwrap().iter()
            .map(|r| (&r["role"], &r["repo"], &r["in_symbol"], &r["line"])).collect();
        assert_eq!(
            sides,
            [(&json!("provides"), &json!("shop/api"), &json!("one"), &json!(1)),
             (&json!("uses"), &json!("shop/web"), &json!("load"), &json!(2))],
            "{found}"
        );
        let found = ask("code_between", json!({ "names": "shop_names" })).await;
        let links: Vec<_> = found.as_array().unwrap().iter()
            .map(|r| (&r["kind"], &r["provided_by"], &r["provided_at"], &r["used_by"], &r["used_at"])).collect();
        let (api_repo, web_repo) = (json!("shop/api"), json!("shop/web"));
        assert_eq!(
            links,
            [(&json!("image"), &api_repo, &json!("build.sh:1"), &web_repo, &json!("compose.yaml:3")),
             (&json!("route"), &api_repo, &json!("orders.py:1"), &web_repo, &json!("cart.js:2"))],
            "{found}"
        );
        let none = ask("code_between", json!({ "names": "shop_names", "repo": "shop/other" })).await;
        assert_eq!(none, json!([]));
        // The path of a stack trace is longer than the one of the repository.
        let found = ask("code_at", json!({ "passages": "shop_passages", "path": "/app/src/pay.rs", "line": 3 })).await;
        assert!(found[0]["text"].as_str().unwrap().contains("total()"), "{found}");
        let of = json!({ "commits": "shop_commits", "changes": "shop_changes", "path": "src/cart.rs" });
        let found = ask("code_history", of.clone()).await;
        assert_eq!(found[0]["subject"], "Fix the basket total SHOP-7", "{found}");
        assert_eq!(found[0]["total"], 2, "{found}");
        let found = ask("code_owners", of).await;
        assert_eq!(found[0]["commits"], 2, "{found}");
        // The files an error names, whatever the way its language writes them.
        let suspects = |error: &str, until: Option<&str>| {
            let mut p = json!({ "commits": "shop_commits", "changes": "shop_changes", "error": error });
            if let Some(until) = until {
                p["until"] = json!(until);
            }
            ask("code_suspects", p)
        };
        for error in [
            "it's broken\n  at total (/app/src/cart.rs:3:5)\n  at main (src/cart.rs:9)",
            "File \"C:\\build\\src\\cart.rs\", line 3",
        ] {
            let found = suspects(error, None).await;
            assert_eq!(found.as_array().unwrap().len(), 2, "{error}: {found}");
            assert_eq!(found[0]["subject"], "Fix the basket total SHOP-7", "{found}");
            assert_eq!(found[0]["named_files"], "src/cart.rs", "{found}");
            assert_eq!(found[0]["changed_files"], 3, "{found}");
        }
        let first = suspects("src/cart.rs:1", None).await[1]["committed_at"].as_str().unwrap().to_string();
        let first = format!("{}Z", first.replace(' ', "T").trim_end_matches('Z'));
        let found = suspects("src/cart.rs:1", Some(&first)).await;
        assert_eq!(found.as_array().unwrap().len(), 1, "{first}: {found}");
        assert_eq!(found[0]["subject"], "Add the cart", "{found}");
        for other in ["src/cart.rsx:1", "mysrc/cart.rs:1", "cart.rs:1"] {
            assert_eq!(suspects(other, None).await, json!([]), "{other}");
        }
        let found = ask("code_status", json!({ "sources": "shop_files" })).await;
        assert_eq!((&found[0]["state"], &found[0]["files"]), (&json!("read"), &json!(4)), "{found}");

        // The name of a Table is a name, never SQL.
        for bad in ["shop_links\" WHERE 1=1 --", "nope"] {
            let args = json!({ "question": "code_callers", "params": { "links": bad, "symbol": "total" } });
            let e = execute(&owner, "query_code", &args).await.unwrap_err();
            assert_eq!(e.code, Some("analysis-table-unknown"), "{bad}: {}", e.message);
        }
        // A marked Table is neither listed nor read without the clearance (D801).
        sql(
            &ctx.db,
            &format!(
                "INSERT INTO markings (id, org_id, key, name) \
                 VALUES ('00000000-0000-0000-0000-0000000000c1', {org}, 'secret', 'Secret')"
            ),
        )
        .await;
        sql(
            &ctx.db,
            "INSERT INTO dataset_markings SELECT id, '00000000-0000-0000-0000-0000000000c1' \
             FROM datasets WHERE name = 'shop_links' ON CONFLICT DO NOTHING",
        )
        .await;
        let listed = execute(&owner, "query_code", &json!({})).await.unwrap();
        assert_eq!(listed.value["tables"]["links"], Value::Null);
        let args = json!({ "question": "code_callers", "params": { "links": "shop_links", "symbol": "total" } });
        let e = execute(&owner, "query_code", &args).await.unwrap_err();
        assert!(e.code.is_some(), "{}", e.message);
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
    })
    .await;
}

/// `PNEX_TEST_REPO=<path> cargo test … -- --ignored --nocapture a_real_map`: how long the
/// questions take on the map of a real repository, and what they answer.
#[tokio::test]
#[serial]
#[ignore]
async fn a_real_map_answers_in_time() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("shop");
        std::fs::create_dir_all(&dir).unwrap();
        let from = format!("file://{}", std::env::var("PNEX_TEST_REPO").unwrap());
        let clone = ["clone", "-q", "--bare", "--branch=main", "--single-branch"];
        git(&dir, &[&clone[..], &[&from, "api.git"]].concat());
        let (port, _) = spawn_git(root.path().to_path_buf()).await;
        let connector = json!({ "name": "forge", "kind": "git", "host": "127.0.0.1",
            "port": port, "tls": false, "password": { "value": "tok" } });
        let (s, c) = api
            .call("POST", "/api/v1/connectors", Some(connector))
            .await;
        assert_eq!(s, 201, "{c}");
        let p = api.save("map", &map_doc(&["shop/api.git"])).await;
        let start = std::time::Instant::now();
        let r = api.run(&ctx, &p).await;
        assert_eq!(r["state"], "done", "{r}");
        println!("map built in {:?}", start.elapsed());
        let install = "/api/v1/ontology/packs/code_map/install";
        assert_eq!(api.call("POST", install, None).await.0, 200);
        let alice = alice_id(&ctx.db).await;
        let owner = code_reader(&ctx, org, alice, OrgMemberRole::Owner);
        let file = "crates/pnex-backend/src/services/analysis.rs";
        let past = json!({ "commits": "shop_commits", "changes": "shop_changes", "path": file });
        let mut failed = 0;
        for (question, params) in [
            ("code_status", json!({ "sources": "shop_files" })),
            (
                "code_search",
                json!({ "passages": "shop_passages", "words": "pseudonym email author" }),
            ),
            (
                "code_symbol",
                json!({ "symbols": "shop_symbols", "name": "readable_tables" }),
            ),
            (
                "code_callers",
                json!({ "links": "shop_links", "symbol": "readable_tables" }),
            ),
            (
                "code_callers",
                json!({ "links": "shop_links", "symbol": "record_columns" }),
            ),
            (
                "code_impact",
                json!({ "links": "shop_links", "symbol": "readable_tables" }),
            ),
            (
                "code_at",
                json!({ "passages": "shop_passages", "path": format!("/app/{file}"), "line": 270 }),
            ),
            ("code_history", past.clone()),
            ("code_owners", past),
            (
                "code_suspects",
                json!({ "commits": "shop_commits", "changes": "shop_changes",
                    "error": format!("panicked at /app/{file}:270:9:\n   at crates/pnex-core/src/analysis.rs:40") }),
            ),
        ] {
            let start = std::time::Instant::now();
            let args = json!({ "question": question, "params": params });
            match execute(&owner, "query_code", &args).await {
                Ok(out) => {
                    let (count, bytes) = (&out.value["count"], out.value.to_string().len());
                    println!(
                        "{question}: {count} rows, {bytes} bytes, {:?}",
                        start.elapsed()
                    );
                    for row in out.value["rows"].as_array().unwrap().iter().take(6) {
                        println!(
                            "    {}",
                            row.to_string().chars().take(330).collect::<String>()
                        );
                    }
                }
                Err(e) => {
                    failed += 1;
                    println!("{question}: {}", e.message);
                }
            }
        }
        // Links taken here and there, for a person to check against the code.
        let body = json!({ "sql": "SELECT path, line, in_symbol, target, target_path, target_line, \
            level FROM shop_links WHERE abs(line * 7919 + target_line) % 1009 = 5 LIMIT 60" });
        let (_, q) = api
            .call("POST", "/api/v1/analysis/queries", Some(body))
            .await;
        let at = format!("/api/v1/analysis/queries/{}", q["id"].as_str().unwrap());
        for _ in 0..60 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let (_, r) = api.call("GET", &at, None).await;
            if r["state"] == "done" || r["state"] == "failed" {
                for row in r["rows"].as_array().unwrap() {
                    println!("LINK {row}");
                }
                break;
            }
        }
        assert_eq!(failed, 0);
    })
    .await;
}

/// governance.md D1580-D1582: the audit trail leaves for a SIEM over HTTP, over
/// syslog and into a bucket, through connectors a person chose.
#[tokio::test]
#[serial]
async fn the_audit_trail_leaves_for_a_siem_and_a_bucket() {
    use std::sync::{Arc, Mutex};
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        let api = Api {
            server: &server,
            token: &env.alice,
            org,
        };
        let bob = Api {
            server: &server,
            token: &env.bob,
            org,
        };

        // A SIEM over HTTP that keeps what it gets.
        let got: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = got.clone();
        let app = axum::Router::new().route(
            "/audit/_bulk",
            axum::routing::post(move |body: String| {
                let kept = kept.clone();
                async move {
                    kept.lock().unwrap().push(body);
                    axum::Json(json!({"errors": false}))
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        // A syslog server: each connection read to its end.
        let lines: Arc<Mutex<Vec<u8>>> = Arc::default();
        let heard = lines.clone();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let syslog_port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = Vec::new();
                let _ = s.read_to_end(&mut buf).await;
                heard.lock().unwrap().extend(buf);
            }
        });

        let make = |body: Value| async { api.call("POST", "/api/v1/connectors", Some(body)).await };
        let (s, siem) = make(json!({ "name": "siem", "kind": "rest", "host": "127.0.0.1",
            "port": http_port, "tls": false, "rest": { "base_path": "/", "auth": "none" } }))
        .await;
        assert_eq!(s, 201, "{siem}");
        let (s, sys) = make(
            json!({ "name": "sys", "kind": "syslog", "host": "127.0.0.1",
            "port": syslog_port, "tls": false }),
        )
        .await;
        assert_eq!(s, 201, "{sys}");
        let (s, e) = make(
            json!({ "name": "b", "kind": "s3", "host": "localhost", "port": 9000,
            "tls": false, "database": "Bad_Bucket", "username": "rustfsadmin",
            "s3": { "region": "us-east-1" }, "password": { "value": "rustfsadmin" } }),
        )
        .await;
        assert_eq!(
            (s, &e["errors"]["fields"]["database"]),
            (400, &json!("invalid")),
            "{e}"
        );
        let (s, bucket) = make(json!({ "name": "bucket", "kind": "s3", "host": "localhost",
            "port": 9000, "tls": false, "database": "pnex-test", "username": "rustfsadmin",
            "s3": { "region": "us-east-1" }, "password": { "value": "rustfsadmin" } }))
        .await;
        assert_eq!(s, 201, "{bucket}");
        for c in [&sys, &bucket] {
            let (_, t) = api
                .call(
                    "POST",
                    &format!("/api/v1/connectors/{}/test", c["id"].as_str().unwrap()),
                    None,
                )
                .await;
            assert_eq!(t["ok"], true, "{c} {t}");
        }

        let dest = "/api/v1/audit/destinations";
        let body =
            json!({ "connector_id": siem["id"], "format": "elastic_bulk", "path": "/audit/_bulk" });
        let (s, _) = bob.call("POST", dest, Some(body.clone())).await;
        assert_eq!(s, 403, "a member sends nothing out");
        let (s, e) = api
            .call(
                "POST",
                dest,
                Some(json!({ "connector_id": siem["id"], "path": "/audit/_bulk" })),
            )
            .await;
        assert_eq!(
            (s, &e["errors"]["fields"]["format"]),
            (400, &json!("invalid")),
            "{e}"
        );
        let (s, e) = api
            .call(
                "POST",
                dest,
                Some(json!({ "connector_id": sys["id"], "format": "jsonl" })),
            )
            .await;
        assert_eq!(
            (s, &e["errors"]["fields"]["format"]),
            (400, &json!("invalid")),
            "{e}"
        );
        let (s, http) = api.call("POST", dest, Some(body.clone())).await;
        assert_eq!(s, 201, "{http}");
        let (s, e) = api.call("POST", dest, Some(body)).await;
        assert_eq!(
            (s, &e["error"]),
            (409, &json!("audit-destination-taken")),
            "{e}"
        );
        let (_, syslog) = api
            .call("POST", dest, Some(json!({ "connector_id": sys["id"] })))
            .await;
        let (_, s3) = api
            .call("POST", dest, Some(json!({ "connector_id": bucket["id"] })))
            .await;

        // No telemetry store here: the events come from the test, the sending is real.
        let ring = pnex_backend::services::markets::keyring().unwrap();
        let now = chrono::Utc::now().timestamp_micros();
        let events: Vec<(i64, String)> = (0..3)
            .map(|i| {
                (
                    now + i,
                    format!(
                        r#"{{"stream":"iam_decisions","event_id":"e{i}","action":"role_granted"}}"#
                    ),
                )
            })
            .collect();
        let id = |d: &Value| uuid::Uuid::parse_str(d["id"].as_str().unwrap()).unwrap();
        use pnex_backend::services::audit_export::deliver;
        deliver(&ctx, ring, org, id(&http), events.clone(), now + 10)
            .await
            .unwrap();
        deliver(&ctx, ring, org, id(&syslog), events.clone(), now + 10)
            .await
            .unwrap();
        let day = now - now.rem_euclid(86_400_000_000);
        deliver(
            &ctx,
            ring,
            org,
            id(&s3),
            events.clone(),
            day + 86_400_000_000,
        )
        .await
        .unwrap();

        let bulk = got.lock().unwrap().join("");
        assert_eq!(bulk.lines().count(), 6, "{bulk}");
        assert!(bulk.contains(r#"{"index":{"_id":"e2"}}"#), "{bulk}");
        let heard = String::from_utf8(lines.lock().unwrap().clone()).unwrap();
        assert_eq!(heard.matches("<110>1 ").count(), 3, "{heard}");
        assert!(heard.contains(" pnex pnex - iam_decisions - {"), "{heard}");
        // The file of the day, read back from the bucket.
        let op = opendal::Operator::new(
            opendal::services::S3::default()
                .bucket("pnex-test")
                .endpoint("http://localhost:9000")
                .region("us-east-1")
                .access_key_id("rustfsadmin")
                .secret_access_key("rustfsadmin"),
        )
        .unwrap();
        let date = chrono::DateTime::from_timestamp_micros(day)
            .unwrap()
            .format("%Y-%m-%d");
        let gz = op
            .read(&format!("audit/{org}/{date}.jsonl.gz"))
            .await
            .unwrap()
            .to_vec();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&gz[..]), &mut text)
            .unwrap();
        assert_eq!(text.lines().count(), 3, "{text}");

        let (_, list) = api.call("GET", dest, None).await;
        let rows = list["results"].as_array().unwrap();
        assert_eq!(rows.len(), 3, "{list}");
        for r in rows {
            assert_eq!(
                (r["sent"].as_i64(), &r["last_error"]),
                (Some(3), &Value::Null),
                "{r}"
            );
        }
        let one = format!("{dest}/{}", http["id"].as_str().unwrap());
        let (s, _) = bob.call("DELETE", &one, None).await;
        assert_eq!(s, 403);
        let (s, _) = api.call("DELETE", &one, None).await;
        assert_eq!(s, 204);
        let (s, _) = api.call("DELETE", &one, None).await;
        assert_eq!(s, 404);
    })
    .await;
}
