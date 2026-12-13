//! Named requests on a connector (pipelines.md D1160–D1170, D1232–D1236): saved in
//! versions by those who may use connectors, run within limits by members.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL, which also plays the outside database).

mod common;

use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use loco_rs::testing::request::RequestConfigBuilder;
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::collections::HashMap;

struct Api<'a> {
    server: &'a axum_test::TestServer,
    token: &'a str,
    org: i64,
}

impl Api<'_> {
    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let path = format!("/api/v1{path}");
        let req = match method {
            "GET" => self.server.get(&path),
            "POST" => self.server.post(&path),
            "PUT" => self.server.put(&path),
            "PATCH" => self.server.patch(&path),
            "DELETE" => self.server.delete(&path),
            _ => unreachable!(),
        }
        .add_header("Authorization", format!("Bearer {}", self.token))
        .add_header("X-Org-Id", self.org.to_string());
        let res = if body.is_null() {
            req.await
        } else {
            req.json(&body).await
        };
        let text = res.text();
        (
            res.status_code().as_u16(),
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// Saves a query; its id.
    async fn save(&self, query: Value) -> String {
        let (s, q) = self.call("POST", "/named-requests", query).await;
        assert_eq!(s, 201, "{q}");
        q["id"].as_str().unwrap().to_string()
    }

    async fn test(&self, id: &str, body: Value) -> (u16, Value) {
        self.call("POST", &format!("/named-requests/{id}/test"), body)
            .await
    }

    async fn connector(&self, body: Value) {
        let (s, e) = self.call("POST", "/connectors", body).await;
        assert_eq!(s, 201, "{e}");
    }
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, [String; 2], loco_rs::app::AppContext) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let token = |n: &str, name: &str| {
        common::valid_token(
            &base,
            &format!("00000000-0000-0000-0000-00000000000{n}"),
            name,
            &format!("{name}@example.com"),
        )
    };
    let people = [token("a", "alice"), token("b", "bob")];
    loco_rs::testing::request::request_with_config::<App, _, _>(
        RequestConfigBuilder::new().build(),
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, people, ctx).await;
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

async fn sql(db: &DatabaseConnection, text: &str) {
    db.execute_raw(Statement::from_string(DatabaseBackend::Postgres, text))
        .await
        .unwrap();
}

/// A forge: 7 pipelines, at most 3 a page whatever is asked, next pages by `Link` or
/// `offset`; a GraphQL address; tickets that count their calls.
async fn spawn_forge() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static TICKETS: AtomicU32 = AtomicU32::new(0);
    fn part(q: &HashMap<String, String>, size_key: &str, from: usize) -> (Vec<Value>, usize) {
        let size = q
            .get(size_key)
            .and_then(|v| v.parse().ok())
            .unwrap_or(3usize)
            .min(3);
        let end = (from + size).min(7);
        let rows = (from.min(end)..end)
            .map(|i| json!({"id": i, "status": q.get("status")}))
            .collect();
        (rows, end)
    }
    let app =
        axum::Router::new()
            .route(
                "/api/v4/projects/{id}/pipelines",
                get(
                    |h: HeaderMap,
                     uri: axum::http::Uri,
                     Query(q): Query<HashMap<String, String>>| async move {
                        if h.get("private-token").and_then(|v| v.to_str().ok()) != Some("tok") {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        let page: usize = q.get("page").and_then(|v| v.parse().ok()).unwrap_or(1);
                        let (rows, end) = part(&q, "per_page", (page - 1) * 3);
                        let mut res = axum::Json(rows).into_response();
                        if end < 7 {
                            let link = format!(
                                "<{}?page={}&per_page=3>; rel=\"next\"",
                                uri.path(),
                                page + 1
                            );
                            res.headers_mut().insert("link", link.parse().unwrap());
                        }
                        // What the server read, for the test to check the encoding.
                        res.headers_mut()
                            .insert("x-path", uri.path().parse().unwrap());
                        res
                    },
                ),
            )
            .route(
                "/api/v4/echo/{name}",
                get(
                    |uri: axum::http::Uri, Query(q): Query<HashMap<String, String>>| async move {
                        axum::Json(json!({"path": uri.path(), "query": q}))
                    },
                ),
            )
            .route(
                "/api/v4/offsets",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    let from = q.get("offset").and_then(|v| v.parse().ok()).unwrap_or(0);
                    axum::Json(json!({"data": part(&q, "limit", from).0}))
                }),
            )
            .route(
                "/api/v4/big",
                get(|| async { axum::Json((0..501).collect::<Vec<u32>>()) }),
            )
            .route(
                "/api/v4/tickets",
                post(|body: axum::Json<Value>| async move {
                    let n = TICKETS.fetch_add(1, Ordering::SeqCst) + 1;
                    (
                        StatusCode::CREATED,
                        axum::Json(json!({"n": n, "got": body.0})),
                    )
                }),
            )
            .route(
                "/api/graphql",
                post(|body: axum::Json<Value>| async move {
                    let after = body["variables"]["after"].as_str().unwrap_or("");
                    if body["variables"]["repo"] == "nope" {
                        return axum::Json(
                            json!({"errors": [{"message": "secret text"}], "data": null}),
                        );
                    }
                    let (nodes, next) = match after {
                        "" => (json!([{"t": 1}, {"t": 2}]), json!("c1")),
                        "c1" => (json!([{"t": 3}]), json!("c2")),
                        _ => (json!([]), json!("c2")),
                    };
                    axum::Json(json!({"data": {"issues": {"nodes": nodes, "cursor": next}}}))
                }),
            );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

async fn forge(api: &Api<'_>) {
    let port = spawn_forge().await;
    api.connector(json!({
        "name": "forge", "kind": "rest", "host": "127.0.0.1", "port": port, "tls": false,
        "rest": {"base_path": "/api", "auth": "header", "header_name": "PRIVATE-TOKEN"},
        "password": {"value": "tok"}
    }))
    .await;
}

fn pipelines() -> Value {
    json!({
        "name": "List pipelines", "folder": "Forge/v4/CI", "connector": "forge", "kind": "http",
        "params": [
            {"name": "project", "type": "text"},
            {"name": "status", "type": "text", "optional": true},
            {"name": "size", "type": "integer", "default": 3},
            {"name": "pages", "type": "integer", "default": 2}
        ],
        "request": {"path": "/v4/projects/{{project}}/pipelines", "query": {"status": "{{status}}"}},
        "paging": {"paging": "link", "size_param": "per_page",
                   "page_size": "{{size}}", "max_pages": "{{pages}}"}
    })
}

fn ids(v: &Value) -> Vec<i64> {
    let rows = v["rows"].as_array().unwrap_or_else(|| panic!("{v}"));
    rows.iter().map(|r| r["id"].as_i64().unwrap()).collect()
}

#[tokio::test]
#[serial]
async fn a_paged_read_stops_says_so_and_goes_on() {
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        forge(&api).await;
        let id = api.save(pipelines()).await;

        let (s, one) = api.test(&id, json!({"params": {"project": "a/b"}})).await;
        assert_eq!(s, 200, "{one}");
        assert_eq!(ids(&one), [0, 1, 2, 3, 4, 5], "{one}");
        assert_eq!((&one["truncated"], &one["status"]), (&json!(true), &json!(200)));
        let next = one["next"].as_str().unwrap().to_string();
        assert!(!next.contains("pipelines") && !next.contains("127"), "{next}");

        let (_, rest) = api
            .test(&id, json!({"params": {"project": "a/b"}, "after": next}))
            .await;
        assert_eq!(ids(&rest), [6], "{rest}");
        assert_eq!((&rest["truncated"], &rest["next"]), (&json!(false), &Value::Null));

        // A `next` opens for the same values only, and is never read as written by hand.
        for (project, after) in [("other", next.as_str()), ("a/b", "x.y.z"), ("a/b", "http://evil")] {
            let (s, e) = api
                .test(&id, json!({"params": {"project": project}, "after": after}))
                .await;
            assert_eq!((s, &e["errors"]["fields"]["after"]), (400, &json!("invalid")), "{e}");
        }

        // An offset follows the rows given: the server caps its pages under the size asked.
        let offsets = api
            .save(json!({
                "name": "Offsets", "connector": "forge", "kind": "http", "records": "/data",
                "request": {"path": "/v4/offsets"},
                "paging": {"paging": "offset", "page_param": "offset", "size_param": "limit", "page_size": 5}
            }))
            .await;
        let (_, all) = api.test(&offsets, json!({})).await;
        assert_eq!(ids(&all), [0, 1, 2, 3, 4, 5, 6], "{all}");
        assert_eq!(all["truncated"], false);

        let big = api
            .save(json!({"name": "Big", "connector": "forge", "kind": "http", "request": {"path": "/v4/big"}}))
            .await;
        let (s, e) = api.test(&big, json!({})).await;
        assert_eq!((s, &e["error"]), (422, &json!("named-request-page-too-large")), "{e}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn values_stay_in_their_place() {
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        forge(&api).await;
        let echo = api
            .save(json!({
                "name": "Echo", "connector": "forge", "kind": "http",
                "params": [{"name": "who", "type": "text"}, {"name": "q", "type": "text", "optional": true}],
                "request": {"path": "/v4/echo/{{who}}", "query": {"q": "{{q}}", "fixed": "1"}}
            }))
            .await;
        let (_, r) = api
            .test(&echo, json!({"params": {"who": "../../x?y#é", "q": "a&admin=1 é"}}))
            .await;
        let got = &r["rows"][0];
        assert_eq!(got["path"], "/api/v4/echo/..%2F..%2Fx%3Fy%23%C3%A9", "{r}");
        assert_eq!(got["query"], json!({"q": "a&admin=1 é", "fixed": "1"}), "{r}");
        let (_, r) = api.test(&echo, json!({"params": {"who": "x"}})).await;
        assert_eq!(r["rows"][0]["query"], json!({"fixed": "1"}), "{r}");
        let (s, e) = api.test(&echo, json!({"params": {"who": ".."}})).await;
        assert_eq!((s, &e["errors"]["fields"]["params.who"]), (400, &json!("invalid")), "{e}");

        // GraphQL: pages by a variable, and a failure told with a code only.
        let issues = api
            .save(json!({
                "name": "Issues", "connector": "forge", "kind": "graphql", "records": "/data/issues/nodes",
                "params": [{"name": "repo", "type": "text"}],
                "graphql": {"path": "/graphql",
                            "query": "query($repo: String!, $after: String) { issues(r: $repo, after: $after) { nodes { t } cursor } }",
                            "variables": {"repo": "{{repo}}"}},
                "paging": {"paging": "cursor", "cursor_param": "after", "cursor_pointer": "/data/issues/cursor"}
            }))
            .await;
        let (s, r) = api.test(&issues, json!({"params": {"repo": "x"}})).await;
        assert_eq!((s, &r["rows"]), (200, &json!([{"t": 1}, {"t": 2}, {"t": 3}])), "{r}");
        let (s, e) = api.test(&issues, json!({"params": {"repo": "nope"}})).await;
        assert_eq!((s, &e["error"]), (422, &json!("connector-query-invalid")), "{e}");
        assert!(!e.to_string().contains("secret text"), "{e}");

        // An HTTP write leaves for good: it needs a yes, and goes once.
        let ticket = api
            .save(json!({
                "name": "Ticket", "connector": "forge", "kind": "http", "mode": "write",
                "params": [{"name": "title", "type": "text"}, {"name": "n", "type": "integer"}],
                "request": {"method": "post", "path": "/v4/tickets", "body": {"title": "{{title}}", "n": "{{n}}"}}
            }))
            .await;
        let params = json!({"title": "a\", \"x\": 1", "n": 4});
        let (s, e) = api.test(&ticket, json!({"params": params})).await;
        assert_eq!((s, &e["errors"]["fields"]["confirm"]), (400, &json!("required")), "{e}");
        let (s, r) = api.test(&ticket, json!({"params": params, "confirm": true})).await;
        assert_eq!((s, &r["status"]), (200, &json!(201)), "{r}");
        assert_eq!(r["rows"][0], json!({"n": 1, "got": params}), "{r}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn sql_binds_its_values_and_a_test_undoes_its_write() {
    with_app(|server, [alice, _], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let url = std::env::var("TEST_DATABASE_URL")
            .unwrap_or_else(|_| "postgres://pnex:pnex@localhost:5432/pnex_test".to_string());
        let u = reqwest::Url::parse(&url).unwrap();
        api.connector(json!({
            "name": "erp", "kind": "postgres", "host": u.host_str(), "port": u.port().unwrap_or(5432),
            "database": u.path().trim_start_matches('/'), "username": u.username(), "tls": false,
            "password": {"value": u.password()}
        }))
        .await;
        sql(&ctx.db, "DROP TABLE IF EXISTS outside_orders").await;
        sql(
            &ctx.db,
            "CREATE TABLE outside_orders AS SELECT i AS id, 'c' || (i % 2) AS customer, \
               DATE '2026-01-01' + i AS day, i * 1.5 AS total FROM generate_series(1, 600) i",
        )
        .await;
        let orders = api
            .save(json!({
                "name": "Orders", "connector": "erp",
                "params": [{"name": "customer", "type": "text"}, {"name": "since", "type": "date", "optional": true},
                           {"name": "size", "type": "integer", "default": 2}],
                "sql": "SELECT id, day, total FROM outside_orders WHERE customer = {{customer}} \
                        AND ({{since}} IS NULL OR day >= {{since}}) ORDER BY id LIMIT {{size}};"
            }))
            .await;
        let (s, r) = api
            .test(&orders, json!({"params": {"customer": "c1", "since": "2026-01-04"}}))
            .await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(
            r["rows"],
            json!([{"id": 3, "day": "2026-01-04", "total": 4.5}, {"id": 5, "day": "2026-01-06", "total": 7.5}])
        );
        let (_, r) = api
            .test(&orders, json!({"params": {"customer": "x' OR '1'='1"}}))
            .await;
        assert_eq!(r["rows"], json!([]), "{r}");

        let all = api
            .save(json!({"name": "All", "connector": "erp", "sql": "SELECT * FROM outside_orders"}))
            .await;
        let (_, r) = api.test(&all, json!({})).await;
        assert_eq!((r["rows"].as_array().unwrap().len(), &r["truncated"]), (500, &json!(true)));

        // A read cannot write, whatever its text; the server's words stay in the logs.
        let sly = api
            .save(json!({"name": "Sly", "connector": "erp",
                "sql": "SELECT 1) q; DELETE FROM outside_orders; --"}))
            .await;
        let (s, e) = api.test(&sly, json!({})).await;
        assert_eq!((s, &e["error"]), (422, &json!("connector-query-invalid")), "{e}");
        let sly = api
            .save(json!({"name": "Sly 2", "connector": "erp",
                "sql": "WITH d AS (DELETE FROM outside_orders RETURNING 1) SELECT * FROM d"}))
            .await;
        assert_eq!(api.test(&sly, json!({})).await.0, 422);

        for (name, text, rows) in [
            ("Count", "UPDATE outside_orders SET total = {{t}} WHERE id <= 3", json!([])),
            ("Back", "DELETE FROM outside_orders WHERE id = 1 AND total < {{t}} RETURNING id", json!([{"id": 1}])),
        ] {
            let id = api
                .save(json!({"name": name, "connector": "erp", "mode": "write", "sql": text,
                             "params": [{"name": "t", "type": "number"}]}))
                .await;
            let (s, r) = api.test(&id, json!({"params": {"t": 9.5}})).await;
            assert_eq!((s, &r["rows"], &r["rolled_back"]), (200, &rows, &json!(true)), "{r}");
            assert!(r["affected"].as_u64().unwrap() > 0, "{r}");
        }
        let (_, r) = api.test(&orders, json!({"params": {"customer": "c1", "size": 1}})).await;
        assert_eq!(r["rows"][0]["total"], 1.5, "the writes were undone: {r}");
        sql(&ctx.db, "DROP TABLE outside_orders").await;
    })
    .await;
}

#[tokio::test]
#[serial]
async fn versions_folders_and_rights() {
    with_app(|server, [alice, bob], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        // No connector of that name, or of another kind: refused where it is written.
        let (s, e) = api.call("POST", "/named-requests", pipelines()).await;
        assert_eq!(
            (s, &e["errors"]["fields"]["connector"]),
            (400, &json!("invalid")),
            "{e}"
        );
        forge(&api).await;
        let (s, e) = api
            .call(
                "POST",
                "/named-requests",
                json!({"name": "S", "connector": "forge", "sql": "SELECT 1"}),
            )
            .await;
        assert_eq!(
            (s, &e["errors"]["fields"]["connector"]),
            (400, &json!("invalid")),
            "{e}"
        );
        let mut bad = pipelines();
        bad["request"]["path"] = json!("https://evil.example/{{project}}");
        bad["folder"] = json!("a//b");
        let (s, e) = api.call("POST", "/named-requests", bad).await;
        assert_eq!(s, 400, "{e}");
        assert_eq!(
            e["errors"]["fields"],
            json!({"folder": "invalid", "request.path": "invalid"})
        );

        let id = api.save(pipelines()).await;
        let path = format!("/named-requests/{id}");
        let (s, e) = api.call("POST", "/named-requests", pipelines()).await;
        assert_eq!(
            (s, &e["error"]),
            (409, &json!("named-request-name-taken")),
            "{e}"
        );

        let mut next = pipelines();
        next["description"] = json!("Second");
        let put = json!({"expected_version": 1, "definition": next});
        let (s, q) = api.call("PUT", &path, put.clone()).await;
        assert_eq!((s, &q["version"]), (200, &json!(2)), "{q}");
        let (s, e) = api.call("PUT", &path, put).await;
        assert_eq!(
            (s, &e["errors"]["args"]["current"]),
            (409, &json!(2)),
            "{e}"
        );

        // A folder is a place in a list: no new version.
        let (s, q) = api.call("PATCH", &path, json!({"folder": "Old/v3"})).await;
        assert_eq!(
            (s, &q["folder"], &q["version"]),
            (200, &json!("Old/v3"), &json!(2)),
            "{q}"
        );
        let (_, v) = api
            .call("GET", &format!("{path}/versions"), Value::Null)
            .await;
        assert_eq!(v["count"], 2, "{v}");
        assert_eq!(
            v["results"][1]["definition"].get("description"),
            None,
            "{v}"
        );
        let (s, _) = api
            .test(&id, json!({"version": 1, "params": {"project": "1"}}))
            .await;
        assert_eq!(s, 200);
        let (s, e) = api
            .test(&id, json!({"version": 9, "params": {"project": "1"}}))
            .await;
        assert_eq!(
            (s, &e["error"]),
            (404, &json!("named-request-not-found")),
            "{e}"
        );

        // Another org sees nothing of it.
        let bobs = Api {
            server: &server,
            token: &bob,
            org: personal_org(&server, &bob).await,
        };
        assert_eq!(bobs.call("GET", &path, Value::Null).await.0, 404);
        assert_eq!(
            bobs.call("GET", "/named-requests", Value::Null).await.1["count"],
            0
        );
        assert_eq!(
            bobs.test(&id, json!({"params": {"project": "1"}})).await.0,
            404
        );
        assert_eq!(bobs.call("DELETE", &path, Value::Null).await.0, 404);
        assert_eq!(
            bobs.call("PATCH", &path, json!({"folder": ""})).await.0,
            404
        );

        // A member runs what an admin saved, and changes nothing; a viewer does neither.
        let role = |role: &'static str| {
            let db = &ctx.db;
            async move {
                sql(
                    db,
                    &format!(
                        "UPDATE organization_members SET role = '{role}' WHERE org_id = {org}"
                    ),
                )
                .await;
            }
        };
        role("member").await;
        let (s, _) = api.test(&id, json!({"params": {"project": "1"}})).await;
        assert_eq!(s, 200);
        let writes = [
            ("POST", "/named-requests".to_string(), pipelines()),
            (
                "POST",
                "/named-requests/copy".to_string(),
                json!({"id": "x.y"}),
            ),
            (
                "PUT",
                path.clone(),
                json!({"expected_version": 2, "definition": pipelines()}),
            ),
            ("PATCH", path.clone(), json!({"folder": ""})),
            ("DELETE", path.clone(), Value::Null),
        ];
        // Running one that writes outside is a right apart (D1239).
        let mut write = pipelines();
        write["name"] = json!("Retry a pipeline");
        write["mode"] = json!("write");
        write["request"]["method"] = json!("post");
        write.as_object_mut().unwrap().remove("paging");
        role("owner").await;
        let wid = api.save(write).await;
        role("member").await;
        let go = json!({"params": {"project": "1"}, "confirm": true});
        let (s, e) = api.test(&wid, go).await;
        assert_eq!((s, &e["error"]), (403, &json!("access-denied")), "{e}");
        for (m, p, b) in writes {
            assert_eq!(api.call(m, &p, b).await.0, 403, "{m} {p}");
        }
        role("viewer").await;
        assert_eq!(
            api.test(&id, json!({"params": {"project": "1"}})).await.0,
            403
        );
        for p in [
            "/named-requests".to_string(),
            path.clone(),
            format!("{path}/versions"),
        ] {
            assert_eq!(api.call("GET", &p, Value::Null).await.0, 403, "{p}");
        }
        role("owner").await;

        // The connector goes: the request says which one it misses.
        let (_, c) = api.call("GET", "/connectors", Value::Null).await;
        let cid = c["results"][0]["id"].as_str().unwrap().to_string();
        api.call("DELETE", &format!("/connectors/{cid}"), Value::Null)
            .await;
        let (s, e) = api.test(&id, json!({"params": {"project": "1"}})).await;
        assert_eq!(
            (s, &e["errors"]["args"]["connector"]),
            (409, &json!("forge")),
            "{e}"
        );
        assert_eq!(api.call("DELETE", &path, Value::Null).await.0, 204);
        assert_eq!(api.call("GET", &path, Value::Null).await.0, 404);
    })
    .await;
}
