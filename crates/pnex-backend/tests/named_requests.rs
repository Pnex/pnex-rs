//! Named requests on a connector (connectors.md D1160–D1170, D1232–D1236): saved in
//! versions by those who may use connectors, run within limits by members. And on the
//! Tables of the org (D1240).
//!
//! Needs PostgreSQL (TEST_DATABASE_URL, which also plays the outside database).

mod common;

use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use loco_rs::testing::request::RequestConfigBuilder;
use pnex_backend::app::App;
use pnex_backend::services::connectors::ACCEPT_JSON;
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
        let auth = format!("Bearer {}", self.token);
        let path = common::fresh(self.server, method, &path, auth, self.org.to_string()).await;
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
    // The forge is on this machine: an address written in a node reaches it.
    unsafe { std::env::set_var("PNEX_EGRESS", "open") };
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
    let tickets = std::sync::Arc::new(AtomicU32::new(0));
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
                "/page",
                get(|uri: axum::http::Uri| async move {
                    format!("<h1>{}</h1>", uri.query().unwrap_or_default())
                }),
            )
            .route(
                "/api/v4/offsets",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    let from = q.get("offset").and_then(|v| v.parse().ok()).unwrap_or(0);
                    axum::Json(json!({"data": part(&q, "limit", from).0}))
                }),
            )
            // Two full pages, then 404, as Django REST framework answers past the last.
            .route(
                "/api/v4/numbered",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    let page: usize = q.get("page").and_then(|v| v.parse().ok()).unwrap_or(1);
                    if page > 2 {
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    let rows: Vec<Value> =
                        (0..3).map(|i| json!({"id": (page - 1) * 3 + i})).collect();
                    axum::Json(json!({"results": rows})).into_response()
                }),
            )
            .route(
                "/api/v4/big",
                get(|| async { axum::Json((0..501).collect::<Vec<u32>>()) }),
            )
            .route(
                "/api/v4/tickets",
                post(move |body: axum::Json<Value>| async move {
                    let n = tickets.fetch_add(1, Ordering::SeqCst) + 1;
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
                        "" => (json!([{"t": 1}, {"t": 2}]), json!("c0")),
                        // Filtered after paging: an empty page in the middle.
                        "c0" => (json!([]), json!("c1")),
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
        assert!(!next.contains("pipelines") && !next.contains("127.0.0.1"), "{next}");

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

        // A 404 past the first page ends the pages; on the first, it stays an error (D1567).
        let numbered = |path: &str| {
            json!({
                "name": format!("Numbered {path}"), "connector": "forge", "kind": "http",
                "records": "/results", "request": {"path": path},
                "paging": {"paging": "page", "page_param": "page", "size_param": "size", "page_size": 3}
            })
        };
        let pages = api.save(numbered("/v4/numbered")).await;
        let (s, all) = api.test(&pages, json!({})).await;
        assert_eq!(s, 200, "{all}");
        assert_eq!(ids(&all), [0, 1, 2, 3, 4, 5], "{all}");
        assert_eq!(all["truncated"], false);
        let gone = api.save(numbered("/v4/gone")).await;
        let (s, e) = api.test(&gone, json!({})).await;
        assert_eq!((s, &e["error"]), (422, &json!("connector-rest-not-found")), "{e}");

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
            // The word is a value here, not a clause.
            ("Word", "UPDATE outside_orders SET id = id WHERE 'returning' <> '' AND total < {{t}}", json!([])),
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
        let by = &v["results"][0]["provenance"];
        assert!(
            by["source_ref"].as_str().unwrap().starts_with("manual:")
                && by["ai_generated"] == false,
            "{v}"
        );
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

const FLOW_TOKEN: &str = "named-requests-runtime-token";

/// What the runtime asks for a node of a deployed flow.
async fn play(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    flow: i64,
    node: &str,
    body: Value,
) -> (u16, Value) {
    let mut asked = json!({
        "node": {"org_id": org, "flow_id": flow, "version": 1, "node_id": node}, "params": {}
    });
    for (k, v) in body.as_object().unwrap() {
        asked[k] = v.clone();
    }
    let res = server
        .post("/internal/flow/named-request")
        .add_header(pnex_core::flow::FLOW_TOKEN_HEADER, token)
        .json(&asked)
        .await;
    let text = res.text();
    (
        res.status_code().as_u16(),
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

#[tokio::test]
#[serial]
async fn a_flow_plays_a_saved_request_with_the_right_of_who_deployed_it() {
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", FLOW_TOKEN) };
    with_app(|server, [alice, bob], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let bob_org = personal_org(&server, &bob).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        forge(&api).await;
        let read = api.save(pipelines()).await;
        let ticket = api
            .save(json!({
                "name": "Ticket", "connector": "forge", "kind": "http", "mode": "write",
                "params": [{"name": "items", "type": "json"}],
                "request": {"method": "post", "path": "/v4/tickets", "body": {"items": "{{items}}"}}
            }))
            .await;
        let flow = common::deploy_nodes(
            &ctx.db,
            org,
            json!([
                {"id": "read", "kind": "named_request", "config": {"saved": {"id": read, "version": 1}}},
                {"id": "write", "kind": "named_request", "config": {"saved": {"id": ticket, "version": 1}}},
                {"id": "gone", "kind": "named_request", "config": {"saved": {"id": ticket, "version": 7}}}
            ]),
        )
        .await;
        let project = json!({"params": {"project": "a/b"}});
        assert_eq!(play(&server, "nope", org, flow, "read", project.clone()).await.0, 401);
        let call = |org: i64, node: &'static str, body: Value| {
            let server = &server;
            async move { play(server, FLOW_TOKEN, org, flow, node, body).await }
        };
        // Nobody deployed it: no right to borrow.
        let (s, e) = call(org, "read", project.clone()).await;
        assert_eq!((s, &e["code"]), (403, &json!("access-denied")), "{e}");
        let deployed_by_alice = format!(
            "UPDATE flows SET deployed_by = (SELECT id FROM users WHERE email = 'alice@example.com') \
             WHERE id = {flow}"
        );
        sql(&ctx.db, &deployed_by_alice).await;

        let (s, one) = call(org, "read", project.clone()).await;
        assert_eq!(s, 200, "{one}");
        assert_eq!(ids(&one), [0, 1, 2, 3, 4, 5], "{one}");
        let (s, rest) = call(org, "read", json!({"params": {"project": "a/b"}, "after": one["next"]})).await;
        assert_eq!((s, ids(&rest)), (200, vec![6]), "{rest}");
        let items = json!([{"t": "\"x\""}, 2]);
        let (s, r) = call(org, "write", json!({"params": {"items": items}})).await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(r["rows"][0]["got"]["items"], items, "a list goes as a list: {r}");

        // A value that is missing never leaves; a version that is gone says so.
        let (s, e) = call(org, "read", json!({})).await;
        assert_eq!((s, &e["args"]["param"]), (422, &json!("project")), "{e}");
        let (s, e) = call(org, "gone", json!({})).await;
        assert_eq!((s, &e["code"]), (404, &json!("named-request-not-found")), "{e}");
        // Another org, another node: not this flow.
        assert_eq!(call(bob_org, "read", project.clone()).await.0, 403);
        assert_eq!(call(org, "other", project.clone()).await.0, 403);

        // Who deployed it may still read, and no longer write.
        sql(&ctx.db, &format!("UPDATE organization_members SET role = 'member' WHERE org_id = {org}")).await;
        assert_eq!(call(org, "read", project.clone()).await.0, 200);
        let (s, e) = call(org, "write", json!({"params": {"items": []}})).await;
        assert_eq!((s, &e["args"]["permission"]), (403, &json!("named-requests:write")), "{e}");
        // Neither deploys a flow that writes, nor reads the journal.
        let graph = json!({"nodes": [{
            "id": "w", "kind": "named_request", "config": {"saved": {"id": ticket, "version": 1}}
        }, {
            "id": "v", "kind": "named_request", "config": {"saved": {"id": read}}
        }]});
        let (s, f) = api.call("POST", "/flows", json!({"name": "by a member", "graph": graph})).await;
        assert_eq!(s, 201, "{f}");
        let (s, e) = api.call("POST", &format!("/flows/{}/deploy", f["id"]), json!({})).await;
        assert_eq!(s, 400, "{e}");
        assert!(e.to_string().contains("access-denied"), "{e}");
        assert!(e.to_string().contains("named_request_unresolved"), "{e}");
        assert_eq!(api.call("GET", "/external-calls", Value::Null).await.0, 403);
        sql(&ctx.db, &format!("UPDATE organization_members SET role = 'owner' WHERE org_id = {org}")).await;

        // Every call that left has its line, the refused ones have none.
        let (s, all) = api.call("GET", "/external-calls", Value::Null).await;
        assert_eq!((s, &all["count"]), (200, &json!(4)), "{all}");
        let (_, w) = api.call("GET", "/external-calls?writes=true&system=forge", Value::Null).await;
        assert_eq!(w["count"], 1, "{w}");
        let line = &w["results"][0];
        assert_eq!(
            (&line["source"], &line["source_name"], &line["method"], &line["status"], &line["version"]),
            (&json!(format!("flow:{flow}@1:write")), &json!("office"), &json!("POST"), &json!(201), &json!(1)),
            "{line}"
        );
        assert!(!all.to_string().contains("a/b"), "no value in the journal: {all}");
        let bobs = Api { server: &server, token: &bob, org: bob_org };
        assert_eq!(bobs.call("GET", "/external-calls", Value::Null).await.1["count"], 0);

        // A request a deployed flow plays stays.
        let (s, e) = api.call("DELETE", &format!("/named-requests/{read}"), Value::Null).await;
        assert_eq!((s, &e["errors"]["args"]["name"]), (409, &json!("office")), "{e}");
        sql(&ctx.db, &format!("UPDATE flows SET deployed_version_id = NULL WHERE id = {flow}")).await;
        assert_eq!(api.call("DELETE", &format!("/named-requests/{read}"), Value::Null).await.0, 204);
    })
    .await;
    unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
}

/// D1240: a bounded question on the Tables, with the rights of who deployed the flow.
#[tokio::test]
#[serial]
async fn a_flow_asks_a_bounded_question_on_the_tables() {
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", FLOW_TOKEN) };
    with_app(|server, [alice, _], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        sql(&ctx.db, "DELETE FROM analysis_queries").await;
        let (s, t) = api
            .call("POST", "/datasets", json!({"name": "companies"}))
            .await;
        assert_eq!(s, 201, "{t}");
        let by_name = json!({
            "name": "By name", "params": [{"name": "name", "type": "text"}],
            "sql": "SELECT siren, size FROM companies WHERE name = {{name}}"
        });
        let id = api.save(by_name.clone()).await;
        // Read only, and nothing but SQL.
        for bad in [
            json!({"name": "W", "mode": "write", "sql": "DELETE FROM companies"}),
            json!({"name": "H", "kind": "http", "request": {"path": ""}}),
        ] {
            let (s, e) = api.call("POST", "/named-requests", bad).await;
            assert_eq!(
                (s, &e["errors"]["fields"]["connector"]),
                (400, &json!("required")),
                "{e}"
            );
        }

        let flow = common::deploy_nodes(&ctx.db, org, json!([
            {"id": "saved", "kind": "named_request", "config": {"saved": {"id": id, "version": 1}}},
            {"id": "here", "kind": "named_request", "config": {"inline": {"definition": by_name}}},
            {"id": "table", "kind": "named_request", "config": {"params": {"source": "companies"},
                "inline": {"definition": {"name": "Any", "params": [{"name": "source", "type": "table"}],
                    "sql": "SELECT siren, size FROM {{source}}"}}}}
        ])).await;
        let ask = |node: &'static str, body: Value| {
            let server = &server;
            async move { play(server, FLOW_TOKEN, org, flow, node, body).await }
        };
        let who = json!({"params": {"name": "L'Atelier"}});
        assert_eq!(ask("saved", who.clone()).await.0, 403, "nobody deployed it");
        sql(
            &ctx.db,
            &format!(
                "UPDATE flows SET deployed_by = \
            (SELECT id FROM users WHERE email = 'alice@example.com') WHERE id = {flow}"
            ),
        )
        .await;

        let rows = json!({"columns": ["siren", "size"], "types": ["text", "integer"],
                          "rows": [["012", "41"]], "truncated": false});
        for node in ["saved", "here"] {
            let ((s, r), (text, tables)) = tokio::join!(
                ask(node, who.clone()),
                common::answer(&ctx.db, rows.clone())
            );
            assert_eq!(
                (s, &r["rows"]),
                (200, &json!([{"siren": "012", "size": 41}])),
                "{r}"
            );
            assert!(r["next"].is_null(), "{r}");
            assert!(text.ends_with("name = 'L''Atelier'"), "{text}");
            assert_eq!(tables["companies"], t["id"], "{tables}");
        }
        // The Table is the one of the node, whatever the message says (D1374).
        let ((s, r), (text, _)) = tokio::join!(
            ask("table", json!({"params": {"source": "salaries"}})),
            common::answer(&ctx.db, rows.clone())
        );
        assert_eq!(s, 200, "{r}");
        assert!(text.ends_with("FROM \"companies\""), "{text}");
        // A person tries it the same way.
        let (tried, _) = tokio::join!(
            api.test(&id, who.clone()),
            common::answer(&ctx.db, rows.clone())
        );
        assert_eq!(
            (tried.0, &tried.1["rows"][0]["size"]),
            (200, &json!(41)),
            "{}",
            tried.1
        );

        // Too many rows: refused, never cut.
        let many = json!({"columns": ["n"], "types": ["integer"], "truncated": false,
                          "rows": (0..501).map(|i| json!([i.to_string()])).collect::<Vec<_>>()});
        let ((s, e), _) = tokio::join!(ask("here", who.clone()), common::answer(&ctx.db, many));
        assert_eq!(
            (s, &e["code"]),
            (422, &json!("analysis-result-too-large")),
            "{e}"
        );
        let (s, e) = ask("here", json!({"params": {"name": "x"}, "after": "y"})).await;
        assert_eq!((s, &e["args"]["param"]), (422, &json!("after")), "{e}");
        // Nothing stays of them, and none is an outside call.
        let left = ctx
            .db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT count(*) AS n FROM analysis_queries",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(left.try_get::<i64>("", "n").unwrap(), 0);
        assert_eq!(
            api.call("GET", "/external-calls", Value::Null).await.1["count"],
            0
        );

        // Who deployed it lost the right to ask.
        sql(
            &ctx.db,
            &format!("UPDATE organization_members SET role = 'viewer' WHERE org_id = {org}"),
        )
        .await;
        let (s, e) = ask("here", who).await;
        assert_eq!(
            (s, &e["args"]["permission"]),
            (403, &json!("analysis:run")),
            "{e}"
        );
        sql(
            &ctx.db,
            &format!("UPDATE organization_members SET role = 'owner' WHERE org_id = {org}"),
        )
        .await;

        // The questions a pack ships are in the same list.
        let (s, e) = api
            .call("POST", "/ontology/packs/markets/install", Value::Null)
            .await;
        assert!(s < 300, "{s} {e}");
        let (s, q) = api
            .call("GET", "/named-requests/markets.market_moves", Value::Null)
            .await;
        assert_eq!((s, &q["pack"]), (200, &json!("markets")), "{q}");
    })
    .await;
    unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
}

#[tokio::test]
#[serial]
async fn a_flow_plays_a_request_written_in_its_node() {
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", FLOW_TOKEN) };
    with_app(|server, [alice, _], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let port = spawn_forge().await;
        let here = format!("http://127.0.0.1:{port}/api");
        let mut definition = pipelines();
        definition.as_object_mut().unwrap().remove("connector");
        let text = json!({"name": "Page", "kind": "http", "request": {"path": ""}});
        let graph = json!({"nodes": [
            {"id": "list", "kind": "named_request", "config": {"inline": {
                "target": {"url": here, "auth": {"mode": "header", "name": "PRIVATE-TOKEN", "value": {"value": "tok"}}},
                "definition": definition
            }}},
            {"id": "page", "kind": "named_request", "config": {"inline": {
                "target": {"url": format!("http://127.0.0.1:{port}/page?fixed=1")}, "definition": text
            }}}
        ]});
        let (s, f) = api.call("POST", "/flows", json!({"name": "by hand", "graph": graph})).await;
        assert_eq!(s, 201, "{f}");
        assert!(!f.to_string().contains("\"tok\""), "the key went to the vault: {f}");
        let flow = common::deploy_nodes(&ctx.db, org, f["graph"]["nodes"].clone()).await;
        let call = |node: &'static str, body: Value| {
            let server = &server;
            async move { play(server, FLOW_TOKEN, org, flow, node, body).await }
        };
        let (s, one) = call("list", json!({"params": {"project": "a/b"}})).await;
        assert_eq!((s, ids(&one)), (200, vec![0, 1, 2, 3, 4, 5]), "{one}");
        let (s, rest) = call("list", json!({"params": {"project": "a/b"}, "after": one["next"]})).await;
        assert_eq!((s, ids(&rest)), (200, vec![6]), "{rest}");
        // An answer that is not JSON is its text.
        let (s, r) = call("page", json!({})).await;
        assert_eq!((s, &r["rows"]), (200, &json!(["<h1>fixed=1</h1>"])), "{r}");
        let (_, all) = api.call("GET", "/external-calls?system=127.0.0.1", Value::Null).await;
        assert_eq!(all["count"], 3, "{all}");
        assert!(!all.to_string().contains("/api"), "no address in the journal: {all}");
    })
    .await;
    unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
}

/// GitLab comes from the catalogue alone (D1236, D1324): added, its connector given its host
/// and its token, its requests reach the address and the body GitLab documents.
#[tokio::test]
#[serial]
async fn the_gitlab_of_the_catalogue_reaches_its_addresses() {
    with_app(|server, [alice, _], _| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, _) = api
            .call("POST", "/ontology/packs/gitlab/install", Value::Null)
            .await;
        assert_eq!(s, 404, "one GitLab, not two");
        let (s, e) = api.call("POST", "/api-services/gitlab", json!({})).await;
        assert_eq!(s, 201, "{e}");

        // Answers what it was asked, for the test to read.
        let echo = axum::Router::new().fallback(
            |m: axum::http::Method, h: HeaderMap, uri: axum::http::Uri, body: String| async move {
                let ok = h.get("authorization").is_some_and(|v| v == "Bearer tok");
                let code = if ok {
                    StatusCode::OK
                } else {
                    StatusCode::UNAUTHORIZED
                };
                let sent: Value = serde_json::from_str(&body).unwrap_or_default();
                (
                    code,
                    axum::Json(json!([{"call": format!("{m} {}", uri.path()), "sent": sent,
                                       "accept": h.get("accept").and_then(|v| v.to_str().ok()),
                                       "type": h.get("content-type").and_then(|v| v.to_str().ok()),
                                       "raw": body}])),
                )
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, echo).await.unwrap() });

        let (_, all) = api.call("GET", "/connectors", Value::Null).await;
        let c = all["results"][0].clone();
        assert_eq!(
            (&c["name"], &c["host"]),
            (&json!("gitlab"), &json!("gitlab.com")),
            "{all}"
        );
        let path = format!("/connectors/{}", c["id"].as_str().unwrap());
        let body = json!({
            "name": "gitlab", "kind": "rest", "host": "127.0.0.1", "port": port, "tls": false,
            "collection": c["collection"], "rest": c["rest"],
            "password": {"value": "tok"}, "expected_version": c["version"],
        });
        let (s, e) = api.call("PUT", &path, body).await;
        assert_eq!(s, 200, "{e}");

        let p = "/api/v4/projects/a%2Fb";
        let cases = [
            (
                "get_api_v4_projects",
                json!({"search": "x y"}),
                "GET /api/v4/projects".to_string(),
                json!(null),
            ),
            (
                "get_api_v4_projects_id_issues",
                json!({"id": "a/b", "labels": "bug"}),
                format!("GET {p}/issues"),
                json!(null),
            ),
            (
                "post_api_v4_projects_id_issues",
                json!({"id": "a/b", "body": {"title": "T"}}),
                format!("POST {p}/issues"),
                json!({"title": "T"}),
            ),
            (
                "post_api_v4_projects_id_pipeline",
                json!({"id": "a/b", "body": {"ref": "main"}}),
                format!("POST {p}/pipeline"),
                json!({"ref": "main"}),
            ),
        ];
        for (key, params, call, sent) in cases {
            let body = json!({"params": params, "confirm": true});
            let (s, r) = api.test(&format!("api.gitlab.{key}"), body).await;
            assert_eq!(
                (s, &r["rows"][0]["call"]),
                (200, &json!(call)),
                "{key}: {r}"
            );
            assert_eq!(r["rows"][0]["sent"], sent, "{key}");
            // Some servers answer HTML to a call that does not ask for JSON.
            assert_eq!(r["rows"][0]["accept"], json!(ACCEPT_JSON), "{key}");
        }

        // A form body leaves url-encoded, a list as its JSON text (D1285).
        let form = api
            .save(json!({
                "name": "Form", "connector": "gitlab", "kind": "http", "mode": "write",
                "params": [{"name": "title", "type": "text"}, {"name": "tags", "type": "json"},
                           {"name": "note", "type": "text", "optional": true}],
                "request": {"method": "post", "path": "/f",
                            "form": {"title": "{{title}}", "tags": "{{tags}}", "note": "{{note}}"}}
            }))
            .await;
        let given = json!({"params": {"title": "T x", "tags": [1]}, "confirm": true});
        let (s, r) = api.test(&form, given).await;
        assert_eq!(s, 200, "{r}");
        let row = &r["rows"][0];
        assert_eq!(
            row["type"],
            json!("application/x-www-form-urlencoded"),
            "{r}"
        );
        assert_eq!(row["raw"], json!("tags=%5B1%5D&title=T+x"), "{r}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn collections_hold_requests_and_a_node_picks_the_instance() {
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", FLOW_TOKEN) };
    with_app(|server, [alice, _], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        // A collection may be empty; two never share a name.
        let (s, empty) = api
            .call("POST", "/named-request-collections", json!({"name": "Forge instances"}))
            .await;
        assert_eq!((s, &empty["requests"]), (201, &json!(0)), "{empty}");
        let cid = empty["id"].as_str().unwrap().to_string();
        let (s, e) = api
            .call("POST", "/named-request-collections", json!({"name": "FORGE instances"}))
            .await;
        assert_eq!(
            (s, &e["error"]),
            (409, &json!("named-request-collection-name-taken")),
            "{e}"
        );
        let (s, _) = api
            .call("POST", "/named-request-collections", json!({"name": " "}))
            .await;
        assert_eq!(s, 400);

        // Two instances of one system: the second serves the collection.
        forge(&api).await;
        let port = spawn_forge().await;
        let (s, e) = api
            .call(
                "POST",
                "/connectors",
                json!({"name": "forge_b", "kind": "rest", "host": "127.0.0.1", "port": port,
                       "tls": false, "collection": "nope",
                       "rest": {"base_path": "/api", "auth": "header", "header_name": "PRIVATE-TOKEN"},
                       "password": {"value": "tok"}}),
            )
            .await;
        assert_eq!((s, &e["errors"]["fields"]["collection"]), (400, &json!("invalid")), "{e}");
        api.connector(json!({
            "name": "forge_b", "kind": "rest", "host": "127.0.0.1", "port": port, "tls": false,
            "collection": cid,
            "rest": {"base_path": "/api", "auth": "header", "header_name": "PRIVATE-TOKEN"},
            "password": {"value": "tok"}
        }))
        .await;
        let mut read = pipelines();
        read["collection"] = json!(cid);
        read["folder"] = json!("v4/CI");
        let id = api.save(read).await;
        // Without a collection, a request goes to the one of its connector.
        let mut other = pipelines();
        other["name"] = json!("Other");
        let (_, o) = api.call("POST", "/named-requests", other).await;
        assert_ne!(o["collection"], json!(cid), "{o}");

        let (_, list) = api.call("GET", "/named-request-collections", Value::Null).await;
        let forge_c = list["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == json!(cid))
            .cloned()
            .unwrap();
        assert_eq!(
            (&forge_c["requests"], &forge_c["connectors"]),
            (&json!(1), &json!(["forge", "forge_b"])),
            "{list}"
        );
        let (_, mine) = api
            .call("GET", &format!("/named-requests?collection={cid}&search=ci%20PIPELINES"), Value::Null)
            .await;
        assert_eq!(mine["count"], 1, "{mine}");

        // A test, then a deployed node, on the second instance.
        let (s, r) = api
            .test(&id, json!({"params": {"project": "1"}, "connector": "forge_b"}))
            .await;
        assert_eq!(s, 200, "{r}");
        let flow = common::deploy_nodes(
            &ctx.db,
            org,
            json!([{"id": "b", "kind": "named_request",
                    "config": {"saved": {"id": id, "version": 1, "connector": "forge_b"}}}]),
        )
        .await;
        sql(
            &ctx.db,
            &format!(
                "UPDATE flows SET deployed_by = (SELECT id FROM users WHERE email = 'alice@example.com') \
                 WHERE id = {flow}"
            ),
        )
        .await;
        let (s, r) = play(&server, FLOW_TOKEN, org, flow, "b", json!({"params": {"project": "1"}})).await;
        assert_eq!(s, 200, "{r}");
        let (_, calls) = api
            .call("GET", &format!("/external-calls?collection={cid}&source=flow:{flow}"), Value::Null)
            .await;
        assert_eq!(calls["count"], 1, "{calls}");
        let line = &calls["results"][0];
        assert_eq!(
            (&line["system"], &line["request_id"], &line["collection"]),
            (&json!("forge_b"), &json!(id), &json!(cid)),
            "{line}"
        );
        let (_, by_request) = api
            .call("GET", &format!("/external-calls?request={id}&failed=false"), Value::Null)
            .await;
        assert_eq!(by_request["count"], 2, "{by_request}");
        let (_, later) = api
            .call("GET", "/external-calls?from=2999-01-01T00:00:00Z", Value::Null)
            .await;
        assert_eq!(later["count"], 0, "{later}");

        // A node may not send a question on the Tables outside, nor to a missing instance.
        let tables = api.save(json!({"name": "T", "sql": "SELECT 1 AS one"})).await;
        let graph = json!({"nodes": [
            {"id": "t", "kind": "named_request",
             "config": {"saved": {"id": tables, "version": 1, "connector": "forge"}}},
            {"id": "m", "kind": "named_request",
             "config": {"saved": {"id": id, "version": 1, "connector": "missing"}}}
        ]});
        let (_, f) = api.call("POST", "/flows", json!({"name": "wrong places", "graph": graph})).await;
        let (s, e) = api.call("POST", &format!("/flows/{}/deploy", f["id"]), json!({})).await;
        assert_eq!(s, 400, "{e}");
        let text = e.to_string();
        assert!(text.contains("named_request_invalid"), "{e}");
        assert!(text.contains("named-request-connector-missing"), "{e}");

        // A collection that holds something stays; a member creates none.
        let path = format!("/named-request-collections/{cid}");
        let (s, e) = api.call("DELETE", &path, Value::Null).await;
        assert_eq!(
            (s, &e["errors"]["args"]),
            (409, &json!({"requests": 1, "connectors": 1})),
            "{e}"
        );
        let (s, renamed) = api.call("PATCH", &path, json!({"name": "Forge B"})).await;
        assert_eq!((s, &renamed["name"]), (200, &json!("Forge B")), "{renamed}");
        sql(&ctx.db, &format!("UPDATE organization_members SET role = 'member' WHERE org_id = {org}")).await;
        let (s, _) = api.call("POST", "/named-request-collections", json!({"name": "X"})).await;
        assert_eq!(s, 403);
        assert_eq!(api.call("PATCH", &path, json!({"name": "Y"})).await.0, 403);
        assert_eq!(api.call("DELETE", &path, Value::Null).await.0, 403);
        sql(&ctx.db, &format!("UPDATE organization_members SET role = 'viewer' WHERE org_id = {org}")).await;
        assert_eq!(api.call("GET", "/named-request-collections", Value::Null).await.0, 403);
        sql(&ctx.db, &format!("UPDATE organization_members SET role = 'owner' WHERE org_id = {org}")).await;
        let (s, _) = api.call("DELETE", "/named-request-collections/gitlab", Value::Null).await;
        assert_eq!(s, 404);
    })
    .await;
    unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
}

/// An API of the catalogue (connector-catalog.md D1324): added with its connector, played
/// as a request of a pack, then taken away.
#[tokio::test]
#[serial]
async fn an_org_adds_an_api_of_the_catalogue_and_plays_it() {
    with_app(|server, [alice, bob], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, all) = api.call("GET", "/api-services?limit=1", Value::Null).await;
        assert_eq!(s, 200, "{all}");
        assert!(all["count"].as_i64().unwrap() > 2_000, "{all}");
        let find = "/api-services?search=forgejo";
        let (_, found) = api.call("GET", find, Value::Null).await;
        let forgejo = &found["results"][0];
        assert_eq!(
            (&forgejo["key"], &forgejo["host"], &forgejo["added"]),
            (&json!("forgejo"), &json!(""), &json!(false)),
            "{found}"
        );
        // Each org has its own server: its address is asked for.
        let (s, e) = api.call("POST", "/api-services/forgejo", json!({})).await;
        assert_eq!(
            (s, &e["errors"]["fields"]["host"]),
            (400, &json!("required")),
            "{e}"
        );
        let (s, e) = api
            .call(
                "POST",
                "/api-services/jira",
                json!({"host": "j.example.com"}),
            )
            .await;
        assert_eq!(
            (s, &e["errors"]["fields"]["username"]),
            (400, &json!("required")),
            "{e}"
        );
        let (s, _) = api
            .call("POST", "/api-services/..%2Fgitlab", json!({}))
            .await;
        assert_eq!(s, 404);
        // Keycloak gives its own tokens, on the server of the org.
        let own = json!({"host": "sso.example.com", "username": "pnex"});
        let (s, e) = api.call("POST", "/api-services/keycloak", own).await;
        assert_eq!(s, 201, "{e}");
        let (_, all) = api.call("GET", "/connectors", Value::Null).await;
        let c = &all["results"][0];
        assert_eq!(
            c["rest"]["token_url"],
            "https://sso.example.com/realms/master/protocol/openid-connect/token",
            "{all}"
        );
        let path = format!("/connectors/{}", c["id"].as_str().unwrap());
        assert_eq!(api.call("DELETE", &path, Value::Null).await.0, 204);
        let hidden = "/named-requests/api.forgejo.get_version";
        assert_eq!(api.call("GET", hidden, Value::Null).await.0, 404);

        let host = json!({"host": "forge.example.com"});
        let (s, c) = api
            .call("POST", "/api-services/forgejo", host.clone())
            .await;
        assert_eq!(
            (s, &c["id"], &c["connectors"]),
            (201, &json!("api.forgejo"), &json!(["forgejo"])),
            "{c}"
        );
        assert_eq!(c["requests"], forgejo["requests"]);
        assert_eq!(api.call("POST", "/api-services/forgejo", host).await.0, 201);
        let (_, found) = api.call("GET", find, Value::Null).await;
        assert_eq!(found["results"][0]["added"], json!(true));

        // Its connector is the org's to change, and the request leaves as written.
        let port = spawn_forge().await;
        let (_, connectors) = api.call("GET", "/connectors", Value::Null).await;
        let c = connectors["results"][0].clone();
        let body = json!({
            "name": "forgejo", "kind": "rest", "host": "127.0.0.1", "port": port, "tls": false,
            "collection": c["collection"], "rest": c["rest"],
            "password": {"value": "tok"}, "expected_version": c["version"],
        });
        let path = format!("/connectors/{}", c["id"].as_str().unwrap());
        let (s, e) = api.call("PUT", &path, body).await;
        assert_eq!(s, 200, "{e}");
        let (s, r) = api
            .test("api.forgejo.get_version", json!({"confirm": true}))
            .await;
        let (_, calls) = api
            .call("GET", "/external-calls?collection=api.forgejo", Value::Null)
            .await;
        assert_eq!(calls["count"], 1, "{s} {r} {calls}");

        // Another org sees none of it, and a member adds none.
        let other = personal_org(&server, &bob).await;
        let theirs = Api {
            server: &server,
            token: &bob,
            org: other,
        };
        assert_eq!(theirs.call("GET", hidden, Value::Null).await.0, 404);
        let role = async |role: &str| {
            sql(
                &ctx.db,
                &format!("UPDATE organization_members SET role = '{role}' WHERE org_id = {org}"),
            )
            .await;
        };
        role("member").await;
        assert_eq!(
            api.call("POST", "/api-services/gitlab", json!({})).await.0,
            403
        );
        assert_eq!(
            api.call("DELETE", "/api-services/forgejo", Value::Null)
                .await
                .0,
            403
        );
        role("owner").await;

        assert_eq!(
            api.call("DELETE", "/api-services/forgejo", Value::Null)
                .await
                .0,
            204
        );
        assert_eq!(
            api.call("DELETE", "/api-services/forgejo", Value::Null)
                .await
                .0,
            404
        );
        assert_eq!(api.call("GET", hidden, Value::Null).await.0, 404);
    })
    .await;
}

/// Points the one connector of the org at a server of `connectors/` on this machine.
async fn point(api: &Api<'_>, port: u16, secret: String) {
    point_as(api, port, "", secret).await;
}

/// As `point`, with the user name that a basic sign-in sends with the secret.
async fn point_as(api: &Api<'_>, port: u16, username: &str, secret: String) {
    let (_, all) = api.call("GET", "/connectors", Value::Null).await;
    let c = all["results"][0].clone();
    let body = json!({
        "name": c["name"], "kind": "rest", "host": "127.0.0.1", "port": port, "tls": false,
        "collection": c["collection"], "rest": c["rest"], "username": username,
        "password": {"value": secret}, "expected_version": c["version"],
    });
    let path = format!("/connectors/{}", c["id"].as_str().unwrap());
    let (s, e) = api.call("PUT", &path, body).await;
    assert_eq!(s, 200, "{e}");
}

/// The Forgejo pack against a real Forgejo (connector-catalog.md §3.5), started and filled
/// by `connectors/forgejo`. CI gives its secret in `PNEX_LIVE_FORGEJO`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_forgejo_of_the_catalogue_plays_a_real_server() {
    let Ok(token) = std::env::var("PNEX_LIVE_FORGEJO") else {
        eprintln!(
            "skipped: PNEX_LIVE_FORGEJO holds the secret that connectors/forgejo/seed.sh prints"
        );
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/forgejo",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18101, token).await;
        let repo = json!({"owner": "pnex", "repo": "demo"});

        // 1 and 2: the issues of each seed, three a page, each once.
        let mut params = repo.clone();
        params["size"] = json!(3);
        params["pages"] = json!(100);
        params["state"] = json!("all");
        let (s, r) = api
            .test("api.forgejo.issue_list_issues", json!({"params": params}))
            .await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let title = format!("pnex-check-{}", std::process::id());
        let mut made = repo.clone();
        made["body"] = json!({"title": title});
        let (s, r) = api
            .test(
                "api.forgejo.issue_create_issue",
                json!({"params": made, "confirm": true}),
            )
            .await;
        assert_eq!((s, &r["status"]), (200, &json!(201)), "{r}");
        let mut one = repo.clone();
        one["index"] = r["rows"][0]["number"].clone();
        let (_, back) = api
            .test("api.forgejo.issue_get_issue", json!({"params": one}))
            .await;
        assert_eq!(back["rows"][0]["title"], json!(title), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18101, "token wrong".into()).await;
        let (s, r) = api
            .test("api.forgejo.issue_list_issues", json!({"params": repo}))
            .await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The Grafana pack against a real Grafana (connector-catalog.md §3.5), started and filled
/// by `connectors/grafana`. CI gives its secret in `PNEX_LIVE_GRAFANA`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_grafana_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_GRAFANA") else {
        eprintln!(
            "skipped: PNEX_LIVE_GRAFANA holds the secret that connectors/grafana/seed.sh prints"
        );
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/grafana",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18102, secret).await;

        // 1 and 2: the teams of each seed, three a page, each once.
        let paged = json!({"params": {"size": 3, "pages": 100}});
        let (s, r) = api.test("api.grafana.search_teams", paged).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"name": name}}, "confirm": true});
        let (s, r) = api.test("api.grafana.create_team", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let one = json!({"params": {"team_id": r["rows"][0]["teamId"].to_string()}});
        let (_, back) = api.test("api.grafana.get_team_by_id", one).await;
        assert_eq!(back["rows"][0]["name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18102, "Basic d3Jvbmc6d3Jvbmc=".into()).await;
        let (s, r) = api.test("api.grafana.search_teams", json!({})).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The Vikunja pack against a real Vikunja (connector-catalog.md §3.5), started and filled
/// by `connectors/vikunja`. CI gives its secret in `PNEX_LIVE_VIKUNJA`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_vikunja_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_VIKUNJA") else {
        eprintln!(
            "skipped: PNEX_LIVE_VIKUNJA holds the secret that connectors/vikunja/seed.sh prints"
        );
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/vikunja",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18103, secret).await;

        // 1 and 2: the tasks of each seed, three a page, each once.
        let paged = json!({"params": {"size": 3, "pages": 100}});
        let (s, r) = api.test("api.vikunja.get_tasks", paged).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let title = format!("pnex-check-{}", std::process::id());
        let project = r["rows"][0]["project_id"].clone();
        let made = json!({"params": {"id": project, "body": {"title": title}}, "confirm": true});
        let (s, r) = api.test("api.vikunja.put_projects_id_tasks", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(201)), "{r}");
        let one = json!({"params": {"id": r["rows"][0]["id"]}});
        let (_, back) = api.test("api.vikunja.get_tasks_id", one).await;
        assert_eq!(back["rows"][0]["title"], json!(title), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18103, "Bearer wrong".into()).await;
        let (s, r) = api.test("api.vikunja.get_tasks", json!({})).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The Meilisearch pack against a real Meilisearch (connector-catalog.md §3.5), started and
/// filled by `connectors/meilisearch`. CI gives its key in `PNEX_LIVE_MEILISEARCH`; without
/// it, skipped.
#[tokio::test]
#[serial]
async fn the_meilisearch_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_MEILISEARCH") else {
        eprintln!("skipped: PNEX_LIVE_MEILISEARCH holds the key that connectors/meilisearch/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/meilisearch",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18106, secret).await;

        // 1 and 2: the films of the seed, three a page, each once.
        let paged = json!({"params": {"index_uid": "films", "size": 3, "pages": 100}});
        let (s, r) = api.test("api.meilisearch.get_documents", paged).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back, once its task is done.
        let id = 1_000 + std::process::id();
        let body = json!([{"id": id, "title": "pnex-check"}]);
        let made = json!({"params": {"index_uid": "films", "body": body}, "confirm": true});
        let (s, r) = api.test("api.meilisearch.replace_documents", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(202)), "{r}");
        let one = json!({"params": {"index_uid": "films", "document_id": id.to_string()}});
        let mut back = Value::Null;
        for _ in 0..40 {
            back = api
                .test("api.meilisearch.get_document", one.clone())
                .await
                .1;
            if back["rows"][0]["title"] == "pnex-check" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        assert_eq!(back["rows"][0]["title"], json!("pnex-check"), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18106, "wrong".into()).await;
        let (s, r) = api
            .test(
                "api.meilisearch.get_documents",
                json!({"params": {"index_uid": "films"}}),
            )
            .await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The Gotify pack against a real Gotify (connector-catalog.md §3.5), started and filled by
/// `connectors/gotify`. CI gives its client token in `PNEX_LIVE_GOTIFY`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_gotify_of_the_catalogue_plays_a_real_server() {
    let Ok(token) = std::env::var("PNEX_LIVE_GOTIFY") else {
        eprintln!("skipped: PNEX_LIVE_GOTIFY holds the client token that connectors/gotify/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call("POST", "/api-services/gotify", json!({"host": "127.0.0.1"}))
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18104, format!("Bearer {token}")).await;

        // 1 and 2: the seven messages of each seed, three a page, each once.
        let (s, r) = api
            .test(
                "api.gotify.get_messages",
                json!({"params": {"size": 3, "pages": 100}}),
            )
            .await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"name": name}}, "confirm": true});
        let (s, r) = api.test("api.gotify.create_app", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let (_, apps) = api.test("api.gotify.get_apps", json!({})).await;
        assert!(
            apps["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["name"] == name),
            "{apps}"
        );

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18104, "Bearer wrong".into()).await;
        let (s, r) = api.test("api.gotify.get_apps", json!({})).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The listmonk pack against a real listmonk (connector-catalog.md §3.5), started and filled
/// by `connectors/listmonk`. CI gives its `user:token` in `PNEX_LIVE_LISTMONK`; without it,
/// skipped.
#[tokio::test]
#[serial]
async fn the_listmonk_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_LISTMONK") else {
        eprintln!(
            "skipped: PNEX_LIVE_LISTMONK holds the secret that connectors/listmonk/seed.sh prints"
        );
        return;
    };
    let (user, token) = secret.split_once(':').expect("user:token");
    let (user, token) = (user.to_owned(), token.to_owned());
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/listmonk",
                json!({"host": "127.0.0.1", "username": user}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point_as(&api, 18109, &user, token).await;

        // 1 and 2: the subscribers of the seed, three a page, each once.
        let paged = json!({"params": {"size": 3, "pages": 100}});
        let (s, r) = api.test("api.listmonk.get_subscribers", paged).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let email = format!("check-{}@example.org", std::process::id());
        let body = json!({"email": email, "name": "Check", "status": "enabled"});
        let made = json!({"params": {"body": body}, "confirm": true});
        let (s, r) = api.test("api.listmonk.create_subscriber", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0]["data"]["id"].to_string();
        let one = json!({"params": {"subscriber_id": id}});
        let (_, back) = api.test("api.listmonk.get_subscriber_by_id", one).await;
        assert_eq!(back["rows"][0]["data"]["email"], json!(email), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point_as(&api, 18109, &user, "wrong".into()).await;
        let (s, r) = api.test("api.listmonk.get_subscribers", json!({})).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The Qdrant pack against a real Qdrant (connector-catalog.md §3.5), started and filled by
/// `connectors/qdrant`: its scroll is a `POST` declared a read, paged in its body (D1286).
/// CI gives its key in `PNEX_LIVE_QDRANT`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_qdrant_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_QDRANT") else {
        eprintln!("skipped: PNEX_LIVE_QDRANT holds the key that connectors/qdrant/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call("POST", "/api-services/qdrant", json!({"host": "127.0.0.1"}))
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18105, secret).await;

        // 1 and 2: the points of the seed, three a page, each once.
        let paged = json!({"params": {"collection_name": "demo", "size": 3, "pages": 100}});
        let (s, r) = api.test("api.qdrant.scroll_points", paged).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let id = 1000 + i64::from(std::process::id() % 1000);
        let body = json!({"points": [{"id": id, "vector": [1, 1], "payload": {"n": id}}]});
        let made = json!({
            "params": {"collection_name": "demo", "wait": "true", "body": body},
            "confirm": true
        });
        let (s, r) = api.test("api.qdrant.upsert_points", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let one = json!({"params": {"collection_name": "demo", "id": id.to_string()}});
        let (_, back) = api.test("api.qdrant.get_point", one).await;
        assert_eq!(
            back["rows"][0]["result"]["payload"]["n"],
            json!(id),
            "{back}"
        );

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18105, "wrong".into()).await;
        let (s, r) = api
            .test(
                "api.qdrant.scroll_points",
                json!({"params": {"collection_name": "demo"}}),
            )
            .await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The company token in `PNEX_LIVE_INVOICE_NINJA`; without it, skipped. Every call carries
/// the fixed header the pack declares (D1570).
#[tokio::test]
#[serial]
async fn the_invoice_ninja_of_the_catalogue_plays_a_real_server() {
    let Ok(token) = std::env::var("PNEX_LIVE_INVOICE_NINJA") else {
        eprintln!(
            "skipped: PNEX_LIVE_INVOICE_NINJA holds what connectors/invoice-ninja/seed.sh prints"
        );
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/invoice_ninja",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18124, token).await;
        let ids = |r: &Value| -> Vec<String> {
            let rows = r["rows"].as_array().cloned().unwrap_or_default();
            rows.iter()
                .filter_map(|c| c["id"].as_str().map(str::to_owned))
                .collect()
        };

        // 1 and 2: the clients of the seed over pages of 5, each once.
        let paged = json!({"params": {"size": 5, "pages": 100}});
        let (s, r) = api
            .test("api.invoice_ninja.get_clients", paged.clone())
            .await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 12 && got.len() == count, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"name": name}}, "confirm": true});
        let (s, r) = api.test("api.invoice_ninja.store_client", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let one = json!({"params": {"id": r["rows"][0]["data"]["id"]}});
        let (_, back) = api.test("api.invoice_ninja.show_client", one).await;
        assert_eq!(back["rows"][0]["data"]["name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18124, "wrong".into()).await;
        let (s, r) = api.test("api.invoice_ninja.get_clients", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// An API key in `PNEX_LIVE_ODOO`; without it, skipped. Odoo has no OpenAPI document: the
/// pack comes from the description of its models, a read pages in its JSON body (D1286).
#[tokio::test]
#[serial]
async fn the_odoo_of_the_catalogue_plays_a_real_server() {
    let Ok(key) = std::env::var("PNEX_LIVE_ODOO") else {
        eprintln!("skipped: PNEX_LIVE_ODOO holds what connectors/odoo/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call("POST", "/api-services/odoo", json!({"host": "127.0.0.1"}))
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18123, key).await;

        // 1 and 2: the contacts of the seed over pages of 5, each once.
        let all = json!({"domain": [], "fields": ["name"]});
        let paged = json!({"params": {"body": all, "size": 5, "pages": 100}});
        let (s, r) = api
            .test("api.odoo.res_partner_search_read", paged.clone())
            .await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 12 && got.len() == count, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"vals_list": [{"name": name}]}}, "confirm": true});
        let (s, r) = api.test("api.odoo.res_partner_create", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let one = json!({"params": {"body": {"ids": [r["rows"][0]], "fields": ["name"]}}});
        let (_, back) = api.test("api.odoo.res_partner_read", one).await;
        assert_eq!(back["rows"][0]["name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18123, "wrong".into()).await;
        let (s, r) = api.test("api.odoo.res_partner_search_read", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The API key in `PNEX_LIVE_DOLIBARR`; without it, skipped. Its pages count from 0 and a
/// page past the last one answers 404 (D1567, D1571).
#[tokio::test]
#[serial]
async fn the_dolibarr_of_the_catalogue_plays_a_real_server() {
    let Ok(key) = std::env::var("PNEX_LIVE_DOLIBARR") else {
        eprintln!("skipped: PNEX_LIVE_DOLIBARR holds what connectors/dolibarr/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/dolibarr",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18122, key).await;
        let ids = |r: &Value| -> Vec<String> {
            let rows = r["rows"].as_array().cloned().unwrap_or_default();
            rows.iter()
                .filter_map(|t| t["id"].as_str().map(str::to_owned))
                .collect()
        };

        // 1 and 2: the third parties of the seed over pages of 5, the first one included.
        let paged = json!({"params": {"size": 5, "pages": 100}});
        let (s, r) = api
            .test("api.dolibarr.list_thirdparties", paged.clone())
            .await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 12 && got.len() == count, "{r}");

        // 3: a write is read back. Dolibarr answers the new id alone.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"name": name, "client": 1}}, "confirm": true});
        let (s, r) = api.test("api.dolibarr.create_thirdparties", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0].clone();
        let (_, back) = api
            .test(
                "api.dolibarr.retrieve_thirdparties",
                json!({"params": {"id": id}}),
            )
            .await;
        assert_eq!(back["rows"][0]["name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18122, "wrong".into()).await;
        let (s, r) = api.test("api.dolibarr.list_thirdparties", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The key of an API user in `PNEX_LIVE_ESPOCRM`; without it, skipped. A list pages by
/// `offset` and `maxSize`, declared by the selection (D1564).
#[tokio::test]
#[serial]
async fn the_espocrm_of_the_catalogue_plays_a_real_server() {
    let Ok(key) = std::env::var("PNEX_LIVE_ESPOCRM") else {
        eprintln!("skipped: PNEX_LIVE_ESPOCRM holds what connectors/espocrm/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/espocrm",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18125, key).await;
        let ids = |r: &Value| -> Vec<String> {
            let rows = r["rows"].as_array().cloned().unwrap_or_default();
            rows.iter()
                .filter_map(|t| t["id"].as_str().map(str::to_owned))
                .collect()
        };

        // 1 and 2: the accounts of the seed over pages of 5, each one once.
        let paged = json!({"params": {"size": 5, "pages": 100}});
        let (s, r) = api.test("api.espocrm.get_account", paged.clone()).await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 12 && got.len() == count, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"name": name}}, "confirm": true});
        let (s, r) = api.test("api.espocrm.post_account", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0]["id"].clone();
        let (_, back) = api
            .test("api.espocrm.get_account_id", json!({"params": {"id": id}}))
            .await;
        assert_eq!(back["rows"][0]["name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18125, "wrong".into()).await;
        let (s, r) = api.test("api.espocrm.get_account", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// A personal access token in `PNEX_LIVE_FIREFLY_III`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_firefly_iii_of_the_catalogue_plays_a_real_server() {
    let Ok(token) = std::env::var("PNEX_LIVE_FIREFLY_III") else {
        eprintln!(
            "skipped: PNEX_LIVE_FIREFLY_III holds what connectors/firefly-iii/seed.sh prints"
        );
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/firefly_iii",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18126, token).await;
        let ids = |r: &Value| -> Vec<String> {
            let rows = r["rows"].as_array().cloned().unwrap_or_default();
            rows.iter()
                .filter_map(|t| t["id"].as_str().map(str::to_owned))
                .collect()
        };

        // 1 and 2: the accounts of the seed over pages of 5, each one once.
        let paged = json!({"params": {"size": 5, "pages": 100}});
        let (s, r) = api
            .test("api.firefly_iii.list_account", paged.clone())
            .await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 12 && got.len() == count, "{r}");

        // 3: a write is read back. Firefly III answers the account in `data`.
        let name = format!("pnex-check-{}", std::process::id());
        let body = json!({"name": name, "type": "asset", "account_role": "defaultAsset"});
        let made = json!({"params": {"body": body}, "confirm": true});
        let (s, r) = api.test("api.firefly_iii.store_account", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0]["data"]["id"].clone();
        let (_, back) = api
            .test("api.firefly_iii.get_account", json!({"params": {"id": id}}))
            .await;
        assert_eq!(
            back["rows"][0]["data"]["attributes"]["name"],
            json!(name),
            "{back}"
        );

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18126, "wrong".into()).await;
        let (s, r) = api.test("api.firefly_iii.list_account", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// An access token in `PNEX_LIVE_MATTERMOST`; without it, skipped. Its pages count from 0
/// (D1571).
#[tokio::test]
#[serial]
async fn the_mattermost_of_the_catalogue_plays_a_real_server() {
    let Ok(token) = std::env::var("PNEX_LIVE_MATTERMOST") else {
        eprintln!("skipped: PNEX_LIVE_MATTERMOST holds what connectors/mattermost/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/mattermost",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18121, token).await;
        let ids = |r: &Value| -> Vec<String> {
            let rows = r["rows"].as_array().cloned().unwrap_or_default();
            rows.iter()
                .filter_map(|u| u["id"].as_str().map(str::to_owned))
                .collect()
        };

        // 1 and 2: the users of the seed over pages of 5, the first one included.
        let paged = json!({"params": {"size": 5, "pages": 100}});
        let (s, r) = api.test("api.mattermost.get_users", paged.clone()).await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 13 && got.len() == count, "{r}");

        // 3: a write is read back.
        let name = format!("check{}", std::process::id());
        let made = json!({
            "params": {"body": {"username": name, "email": format!("{name}@example.com"),
                                "password": "pnex-Check-2026-new!"}},
            "confirm": true
        });
        let (s, r) = api.test("api.mattermost.create_user", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(201)), "{r}");
        let one = json!({"params": {"user_id": r["rows"][0]["id"]}});
        let (_, back) = api.test("api.mattermost.get_user", one).await;
        assert_eq!(back["rows"][0]["username"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18121, "wrong".into()).await;
        let (s, r) = api.test("api.mattermost.get_users", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// `user:app_password` in `PNEX_LIVE_NEXTCLOUD`; without it, skipped. Every call carries
/// the fixed header the pack declares (D1570).
#[tokio::test]
#[serial]
async fn the_nextcloud_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_NEXTCLOUD") else {
        eprintln!("skipped: PNEX_LIVE_NEXTCLOUD holds what connectors/nextcloud/seed.sh prints");
        return;
    };
    let (user, key) = secret.split_once(':').expect("user:app_password");
    let (user, key) = (user.to_owned(), key.to_owned());
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/nextcloud",
                json!({"host": "127.0.0.1", "username": user}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point_as(&api, 18120, &user, key).await;
        let users = |r: &Value| -> Vec<String> {
            let rows = r["rows"].as_array().cloned().unwrap_or_default();
            rows.iter()
                .filter_map(|u| u.as_str().map(str::to_owned))
                .collect()
        };

        // 1 and 2: the users of the seed, over pages of 5, each once.
        let paged = json!({"params": {"size": 5, "pages": 100}});
        let (s, r) = api
            .test("api.nextcloud.users_get_users", paged.clone())
            .await;
        assert_eq!(s, 200, "{r}");
        let mut got = users(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 13 && got.len() == count, "{r}");

        // 3: a write is read back. A user needs the password of the account again, never
        // an app password: a link to the file of the seed does not.
        let label = format!("pnex-check-{}", std::process::id());
        let made = json!({
            "params": {"body": {"path": "/check.txt", "shareType": 3, "label": label}},
            "confirm": true
        });
        let (s, r) = api.test("api.nextcloud.shareapi_create_share", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0]["ocs"]["data"]["id"].clone();
        let (_, back) = api
            .test(
                "api.nextcloud.shareapi_get_share",
                json!({"params": {"id": id}}),
            )
            .await;
        assert_eq!(
            back["rows"][0]["ocs"]["data"][0]["label"],
            json!(label),
            "{back}"
        );

        // 4: a wrong secret is told, not read as an empty list.
        point_as(&api, 18120, &user, "wrong".into()).await;
        let (s, r) = api.test("api.nextcloud.users_get_users", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// `email:key` in `PNEX_LIVE_ZULIP`; without it, skipped. Zulip writes with a form body
/// (D1285). It pages by an anchor message and the pack declares no paged read: three
/// checks (D1563).
#[tokio::test]
#[serial]
async fn the_zulip_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_ZULIP") else {
        eprintln!("skipped: PNEX_LIVE_ZULIP holds what connectors/zulip/seed.sh prints");
        return;
    };
    let (email, key) = secret.split_once(':').expect("email:key");
    let (email, key) = (email.to_owned(), key.to_owned());
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/zulip",
                json!({"host": "127.0.0.1", "username": email}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point_as(&api, 18119, &email, key).await;

        // 1: the messages of the seed, each once.
        let all = json!({"params": {"anchor": "newest", "num_before": 100, "num_after": 0}});
        let (s, r) = api.test("api.zulip.get_messages", all.clone()).await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 12 && got.len() == count, "{r}");

        // 3: a write, sent as a form, is read back.
        let content = format!("pnex-check-{}", std::process::id());
        let made = json!({
            "params": {"type": "stream", "to": "general", "topic": "pnex", "content": content},
            "confirm": true
        });
        let (s, r) = api.test("api.zulip.send_message", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let one = json!({"params": {"message_id": r["rows"][0]["id"]}});
        let (_, back) = api.test("api.zulip.get_message", one).await;
        let text = back["rows"][0]["raw_content"].as_str().unwrap_or_default();
        assert_eq!(text, content, "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point_as(&api, 18119, &email, "wrong".into()).await;
        let (s, r) = api.test("api.zulip.get_messages", all).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The API key in `PNEX_LIVE_MISP`; without it, skipped. Its `restSearch` changes nothing
/// and pages in its body (D1286).
#[tokio::test]
#[serial]
async fn the_misp_of_the_catalogue_plays_a_real_server() {
    let Ok(key) = std::env::var("PNEX_LIVE_MISP") else {
        eprintln!("skipped: PNEX_LIVE_MISP holds what connectors/misp/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call("POST", "/api-services/misp", json!({"host": "127.0.0.1"}))
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18118, key).await;

        // 1 and 2: the events of the seed, three a page, each once.
        let paged = json!({"params": {"body": {"returnFormat": "json"}, "size": 3, "pages": 100}});
        let (s, r) = api.test("api.misp.rest_search_events", paged.clone()).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let rows = r["rows"].as_array().unwrap_or_else(|| panic!("{r}"));
        let mut got: Vec<&str> = rows
            .iter()
            .map(|e| e["Event"]["id"].as_str().unwrap())
            .collect();
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 12 && got.len() == count, "{r}");

        // 3: a write is read back.
        let info = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"info": info, "distribution": 0}}, "confirm": true});
        let (s, r) = api.test("api.misp.add_event", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let one = json!({"params": {"event_id": r["rows"][0]["Event"]["id"]}});
        let (_, back) = api.test("api.misp.get_event_by_id", one).await;
        assert_eq!(back["rows"][0]["Event"]["info"], json!(info), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18118, "wrong".into()).await;
        let (s, r) = api.test("api.misp.rest_search_events", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// `user:password` in `PNEX_LIVE_OPENSEARCH`; without it, skipped. Its search pages by
/// `from` and `size`, declared by the selection (D1564).
#[tokio::test]
#[serial]
async fn the_opensearch_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_OPENSEARCH") else {
        eprintln!("skipped: PNEX_LIVE_OPENSEARCH holds what connectors/opensearch/seed.sh prints");
        return;
    };
    let (user, password) = secret.split_once(':').expect("user:password");
    let (user, password) = (user.to_owned(), password.to_owned());
    with_app(|server, [alice, _], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/opensearch",
                json!({"host": "127.0.0.1", "username": user}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point_as(&api, 18116, &user, password).await;

        // 1 and 2: the documents of the seed, three a page, each once.
        let paged = json!({"params": {"index": "items", "size": 3, "pages": 100}});
        let (s, r) = api.test("api.opensearch.search_2", paged.clone()).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let rows = r["rows"].as_array().unwrap_or_else(|| panic!("{r}"));
        let mut got: Vec<&str> = rows.iter().map(|h| h["_id"].as_str().unwrap()).collect();
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 12 && got.len() == all, "{r}");

        // 3: a write is read back.
        let n = i64::from(std::process::id());
        let made = json!({"params": {"index": "items", "body": {"n": n}}, "confirm": true});
        let (s, r) = api.test("api.opensearch.index_0", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(201)), "{r}");
        let one = json!({"params": {"index": "items", "id": r["rows"][0]["_id"]}});
        let (_, back) = api.test("api.opensearch.get_0", one).await;
        assert_eq!(back["rows"][0]["_source"]["n"], json!(n), "{back}");

        // The audit trail through the same connector: a real `_bulk`, read back (D1581).
        let (_, all) = api.call("GET", "/connectors", Value::Null).await;
        let body = json!({"connector_id": all["results"][0]["id"], "format": "elastic_bulk",
            "path": "/pnex-audit/_bulk"});
        let (s, dest) = api.call("POST", "/audit/destinations", body).await;
        assert_eq!(s, 201, "{dest}");
        let now = chrono::Utc::now().timestamp_micros();
        let events: Vec<(i64, String)> = (0..3)
            .map(|i| {
                let line = json!({"stream": "iam_decisions", "event_id": format!("e{n}-{i}"),
                    "action": "role_granted"});
                (now + i, line.to_string())
            })
            .collect();
        let ring = pnex_backend::services::markets::keyring().unwrap();
        let id = uuid::Uuid::parse_str(dest["id"].as_str().unwrap()).unwrap();
        pnex_backend::services::audit_export::deliver(&ctx, ring, org, id, events, now + 10)
            .await
            .unwrap();
        let one = json!({"params": {"index": "pnex-audit", "id": format!("e{n}-2")}});
        let (_, back) = api.test("api.opensearch.get_0", one).await;
        assert_eq!(
            back["rows"][0]["_source"]["action"], "role_granted",
            "{back}"
        );

        // 4: a wrong secret is told, not read as an empty list.
        point_as(&api, 18116, &user, "wrong".into()).await;
        let (s, r) = api.test("api.opensearch.search_2", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// `account:token` in `PNEX_LIVE_CHATWOOT`; without it, skipped. Contacts come 15 a page.
#[tokio::test]
#[serial]
async fn the_chatwoot_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_CHATWOOT") else {
        eprintln!("skipped: PNEX_LIVE_CHATWOOT holds what connectors/chatwoot/seed.sh prints");
        return;
    };
    let (account, key) = secret.split_once(':').expect("account:token");
    let (account, key) = (account.to_owned(), key.to_owned());
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/chatwoot",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18115, key).await;

        // 1 and 2: the contacts of the seed, over two pages, each once.
        let paged = json!({"params": {"account_id": account, "pages": 100}});
        let (s, r) = api.test("api.chatwoot.contact_list", paged.clone()).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 20 && got.len() == all, "{r}");

        // 3: a write is read back.
        let email = format!("pnex-check-{}@example.org", std::process::id());
        let made = json!({
            "params": {"account_id": account, "body": {"name": "Check", "email": email}},
            "confirm": true
        });
        let (s, r) = api.test("api.chatwoot.contact_create", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0]["payload"]["contact"]["id"].to_string();
        let one = json!({"params": {"account_id": account, "id": id}});
        let (_, back) = api.test("api.chatwoot.contact_details", one).await;
        assert_eq!(back["rows"][0]["payload"]["email"], json!(email), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18115, "wrong".into()).await;
        let (s, r) = api.test("api.chatwoot.contact_list", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The token of akadmin in `PNEX_LIVE_AUTHENTIK`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_authentik_of_the_catalogue_plays_a_real_server() {
    let Ok(key) = std::env::var("PNEX_LIVE_AUTHENTIK") else {
        eprintln!("skipped: PNEX_LIVE_AUTHENTIK holds what connectors/authentik/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/authentik",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18114, key).await;

        // 1 and 2: the groups of the seed, three a page, each once.
        let paged = json!({"params": {"size": 3, "pages": 100}});
        let (s, r) = api
            .test("api.authentik.core_groups_list", paged.clone())
            .await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let rows = r["rows"].as_array().unwrap_or_else(|| panic!("{r}"));
        let mut got: Vec<&str> = rows.iter().map(|g| g["pk"].as_str().unwrap()).collect();
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({"params": {"body": {"name": name}}, "confirm": true});
        let (s, r) = api.test("api.authentik.core_groups_create", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(201)), "{r}");
        let one = json!({"params": {"group_uuid": r["rows"][0]["pk"]}});
        let (_, back) = api.test("api.authentik.core_groups_retrieve", one).await;
        assert_eq!(back["rows"][0]["name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18114, "wrong".into()).await;
        let (s, r) = api.test("api.authentik.core_groups_list", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// A real authentik pushes people and groups to the SCIM server of an org (D1573–D1577).
/// The token of akadmin in `PNEX_LIVE_AUTHENTIK`; without it, skipped. The container reaches
/// this test through the docker bridge, so the server listens on its gateway address.
#[tokio::test]
#[serial]
async fn the_authentik_scim_of_the_catalogue_plays_a_real_server() {
    let Ok(key) = std::env::var("PNEX_LIVE_AUTHENTIK") else {
        eprintln!("skipped: PNEX_LIVE_AUTHENTIK holds what connectors/authentik/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, t) = api.call("POST", "/iam/directory/token", Value::Null).await;
        assert_eq!(s, 201, "{t}");
        let router = ctx
            .shared_store
            .get::<pnex_backend::services::mcp::WeakAppRouter>()
            .and_then(|w| w.0.upgrade())
            .expect("router");
        let listener = tokio::net::TcpListener::bind("172.17.0.1:0")
            .await
            .expect("the docker bridge gateway");
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, (*router).clone()).await });

        let http = reqwest::Client::new();
        let ak = |method: reqwest::Method, path: String, body: Value| {
            let req = http
                .request(method, format!("http://127.0.0.1:18114/api/v3/{path}"))
                .bearer_auth(&key)
                .json(&body);
            async move {
                let res = req.send().await.unwrap();
                let status = res.status().as_u16();
                (status, res.json::<Value>().await.unwrap_or(Value::Null))
            }
        };
        let (_, maps) = ak(
            reqwest::Method::GET,
            "propertymappings/provider/scim/".into(),
            Value::Null,
        )
        .await;
        let map = |m: &str| {
            maps["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["managed"] == format!("goauthentik.io/providers/scim/{m}"))
                .map(|r| r["pk"].clone())
                .unwrap_or_else(|| panic!("{maps}"))
        };
        let n = std::process::id();
        let (s, provider) = ak(
            reqwest::Method::POST,
            "providers/scim/".into(),
            json!({"name": format!("pnex-{n}"), "url": format!("http://172.17.0.1:{port}/scim/v2"),
                "token": t["token"], "property_mappings": [map("user")],
                "property_mappings_group": [map("group")], "exclude_users_service_account": true}),
        )
        .await;
        assert_eq!(s, 201, "{provider}");
        let (s, app) = ak(
            reqwest::Method::POST,
            "core/applications/".into(),
            json!({"name": format!("pnex-{n}"), "slug": format!("pnex-{n}"),
                "backchannel_providers": [provider["pk"]]}),
        )
        .await;
        assert_eq!(s, 201, "{app}");
        let email = format!("dana-{n}@example.com");
        let (s, dana) = ak(
            reqwest::Method::POST,
            "core/users/".into(),
            json!({"username": format!("dana-{n}"), "name": "Dana Doe", "email": email,
                "is_active": true}),
        )
        .await;
        assert_eq!(s, 201, "{dana}");

        // The directory sends a login, not an address: the primary email is the one read.
        let mut proposal = Value::Null;
        for _ in 0..60 {
            let (_, inbox) = api
                .call("GET", "/proposals?status=proposed", Value::Null)
                .await;
            if let Some(p) = inbox["results"].as_array().and_then(|r| {
                r.iter()
                    .find(|p| p["kind"] == "member_add" && p["values"]["user_name"] == email)
            }) {
                proposal = p.clone();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        assert_ne!(proposal, Value::Null, "no person came from authentik");

        let (s, group) = ak(
            reqwest::Method::POST,
            "core/groups/".into(),
            json!({"name": format!("pnex-team-{n}"), "users": [dana["pk"]]}),
        )
        .await;
        assert_eq!(s, 201, "{group}");
        let scim = |path: String| {
            let req = server.get(&path).add_header(
                "Authorization",
                format!("Bearer {}", t["token"].as_str().unwrap()),
            );
            async move { serde_json::from_str::<Value>(&req.await.text()).unwrap_or(Value::Null) }
        };
        let mut members = Value::Null;
        for _ in 0..60 {
            let l = scim("/scim/v2/Groups".into()).await;
            if let Some(g) = l["Resources"].as_array().and_then(|r| {
                r.iter()
                    .find(|g| g["displayName"] == format!("pnex-team-{n}"))
            }) {
                members = g["members"].clone();
                if members.as_array().is_some_and(|m| !m.is_empty()) {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        assert_eq!(members.as_array().map(Vec::len), Some(1), "{members}");

        // A person turned off in the directory is turned off here.
        let (s, off) = ak(
            reqwest::Method::PATCH,
            format!("core/users/{}/", dana["pk"]),
            json!({"is_active": false}),
        )
        .await;
        assert_eq!(s, 200, "{off}");
        let filter = format!("/scim/v2/Users?filter=userName%20eq%20%22{email}%22");
        let mut active = Value::Null;
        for _ in 0..60 {
            active = scim(filter.clone()).await["Resources"][0]["active"].clone();
            if active == json!(false) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        assert_eq!(active, json!(false));
    })
    .await;
}

/// `project:token` in `PNEX_LIVE_OPENPROJECT`; without it, skipped. Its `offset` numbers
/// pages from 1.
#[tokio::test]
#[serial]
async fn the_openproject_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_OPENPROJECT") else {
        eprintln!(
            "skipped: PNEX_LIVE_OPENPROJECT holds what connectors/openproject/seed.sh prints"
        );
        return;
    };
    let (project, key) = secret.split_once(':').expect("project:token");
    let (project, key) = (project.to_owned(), key.to_owned());
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/openproject",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        // The pack gives the user, the person pastes the key alone (D1568).
        let (_, all) = api.call("GET", "/connectors", Value::Null).await;
        assert_eq!(all["results"][0]["username"], json!("apikey"), "{all}");
        point_as(&api, 18113, "apikey", key).await;

        // 1 and 2: the work packages of the seed, three a page, each once.
        let paged = json!({"params": {"size": 3, "pages": 100}});
        let (s, r) = api
            .test("api.openproject.list_work_packages", paged.clone())
            .await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let subject = format!("pnex-check-{}", std::process::id());
        let made = json!({
            "params": {"id": project, "body": {"subject": subject}},
            "confirm": true
        });
        let (s, r) = api
            .test("api.openproject.create_project_work_package", made)
            .await;
        assert_eq!((s, &r["status"]), (200, &json!(201)), "{r}");
        let one = json!({"params": {"id": r["rows"][0]["id"].to_string()}});
        let (_, back) = api.test("api.openproject.get_work_package", one).await;
        assert_eq!(back["rows"][0]["subject"], json!(subject), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point_as(&api, 18113, "apikey", "wrong".into()).await;
        let (s, r) = api.test("api.openproject.list_work_packages", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// `table:key` in `PNEX_LIVE_BASEROW`, a table and a database token; without it, skipped.
#[tokio::test]
#[serial]
async fn the_baserow_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_BASEROW") else {
        eprintln!("skipped: PNEX_LIVE_BASEROW holds what connectors/baserow/seed.sh prints");
        return;
    };
    let (table, key) = secret.split_once(':').expect("table:key");
    let (table, key) = (table.to_owned(), key.to_owned());
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/baserow",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18112, key).await;

        // 1 and 2: the rows of the seed, three a page, each once.
        let paged = json!({"params": {"table_id": table, "user_field_names": "true",
                                      "size": 3, "pages": 100}});
        let (s, r) = api
            .test("api.baserow.list_database_table_rows", paged.clone())
            .await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 7 && got.len() == all, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({
            "params": {"table_id": table, "user_field_names": "true", "body": {"Name": name}},
            "confirm": true
        });
        let (s, r) = api
            .test("api.baserow.create_database_table_row", made)
            .await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let one = json!({"params": {"table_id": table, "user_field_names": "true",
                                    "row_id": r["rows"][0]["id"].to_string()}});
        let (_, back) = api.test("api.baserow.get_database_table_row", one).await;
        assert_eq!(back["rows"][0]["Name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18112, "wrong".into()).await;
        let (s, r) = api
            .test("api.baserow.list_database_table_rows", paged)
            .await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// Metabase, paged by the selection since its spec leaves the paging out (D1564): the API key
/// of an administrator in `PNEX_LIVE_METABASE`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_metabase_of_the_catalogue_plays_a_real_server() {
    let Ok(key) = std::env::var("PNEX_LIVE_METABASE") else {
        eprintln!("skipped: PNEX_LIVE_METABASE holds what connectors/metabase/seed.sh prints");
        return;
    };
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call(
                "POST",
                "/api-services/metabase",
                json!({"host": "127.0.0.1"}),
            )
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18111, key).await;

        // 1 and 2: the people of the seed, three a page, each once.
        let paged = json!({"params": {"size": 3, "pages": 100}});
        let (s, r) = api.test("api.metabase.get_api_user", paged.clone()).await;
        assert_eq!((s, &r["truncated"]), (200, &json!(false)), "{r}");
        let mut got = ids(&r);
        let all = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(all >= 8 && got.len() == all, "{r}");

        // 3: a write is read back.
        let email = format!("pnex-check-{}@example.org", std::process::id());
        let made = json!({"params": {"body": {"email": email}}, "confirm": true});
        let (s, r) = api.test("api.metabase.post_api_user", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0]["id"].to_string();
        let (_, back) = api
            .test(
                "api.metabase.get_api_user_id",
                json!({"params": {"id": id}}),
            )
            .await;
        assert_eq!(back["rows"][0]["email"], json!(email), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18111, "wrong".into()).await;
        let (s, r) = api.test("api.metabase.get_api_user", paged).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}

/// The Grist pack against a real Grist (connector-catalog.md §3.5), started and filled by
/// `connectors/grist`. Grist has no paged read: check 2 does not apply (D1563). CI gives
/// `document:key` in `PNEX_LIVE_GRIST`; without it, skipped.
#[tokio::test]
#[serial]
async fn the_grist_of_the_catalogue_plays_a_real_server() {
    let Ok(secret) = std::env::var("PNEX_LIVE_GRIST") else {
        eprintln!("skipped: PNEX_LIVE_GRIST holds what connectors/grist/seed.sh prints");
        return;
    };
    let (doc, key) = secret.split_once(':').expect("document:key");
    let (doc, key) = (doc.to_owned(), key.to_owned());
    with_app(|server, [alice, _], _ctx| async move {
        let org = personal_org(&server, &alice).await;
        let api = Api {
            server: &server,
            token: &alice,
            org,
        };
        let (s, e) = api
            .call("POST", "/api-services/grist", json!({"host": "127.0.0.1"}))
            .await;
        assert_eq!(s, 201, "{e}");
        point(&api, 18110, key).await;

        // 1: the rows of the seed, each once.
        let all = json!({"params": {"doc_id": doc, "table_id": "Items"}});
        let (s, r) = api.test("api.grist.list_records", all.clone()).await;
        assert_eq!(s, 200, "{r}");
        let mut got = ids(&r);
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        assert!(count >= 7 && got.len() == count, "{r}");

        // 3: a write is read back.
        let name = format!("pnex-check-{}", std::process::id());
        let made = json!({
            "params": {"doc_id": doc, "table_id": "Items",
                       "records": [{"fields": {"Name": name}}]},
            "confirm": true
        });
        let (s, r) = api.test("api.grist.add_records", made).await;
        assert_eq!((s, &r["status"]), (200, &json!(200)), "{r}");
        let id = r["rows"][0]["records"][0]["id"].clone();
        let one = json!({"params": {"doc_id": doc, "table_id": "Items",
                                    "filter": json!({"id": [id]}).to_string()}});
        let (_, back) = api.test("api.grist.list_records", one).await;
        assert_eq!(back["rows"][0]["fields"]["Name"], json!(name), "{back}");

        // 4: a wrong secret is told, not read as an empty list.
        point(&api, 18110, "wrong".into()).await;
        let (s, r) = api.test("api.grist.list_records", all).await;
        assert_eq!(
            (s, &r["error"]),
            (422, &json!("connector-rest-denied")),
            "{r}"
        );
    })
    .await;
}
