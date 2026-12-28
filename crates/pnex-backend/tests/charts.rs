//! Charts as code (viz.md D1179-D1185): documents saved in versions, those of the
//! installed packs read only, and what a document may not carry.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use loco_rs::testing::request::RequestConfigBuilder;
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;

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

    async fn save(&self, document: &str) -> (u16, Value) {
        self.call("POST", "/charts", json!({ "document": document }))
            .await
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

/// A chart with these fields in its `spec`.
fn manifest(key: &str, name: &str, spec: &str) -> String {
    let spec = spec.replace('\n', "\n  ");
    format!(
        "# kept as written\napiVersion: pnex.io/v1\nkind: Chart\nmetadata: {{ name: {key} }}\n\
         spec:\n  name: {name}\n  {spec}\n"
    )
}

/// A bar chart on a query of its own.
fn chart(key: &str, name: &str) -> String {
    let spec = "data: { query: { sql: \"SELECT 1 AS a\" } }\n\
                echarts: { series: [{ type: bar, encode: { x: a } }] }";
    manifest(key, name, spec)
}

/// A line chart on the query `query`, with `params`.
fn on_query(query: &str, params: &str) -> String {
    let data = format!("data: {{ query: {query}, params: {params} }}");
    manifest(
        "q",
        "q",
        &format!("{data}\necharts: {{ series: [{{ type: line }}] }}"),
    )
}

#[tokio::test]
#[serial]
async fn charts_are_versioned_documents() {
    common::use_real_runtime();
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
    let (alice, bob) = (token("a", "alice"), token("b", "bob"));
    loco_rs::testing::request::request_with_config::<App, _, _>(
        RequestConfigBuilder::new().build(),
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let org = personal_org(&server, &alice).await;
            let api = Api {
                server: &server,
                token: &alice,
                org,
            };
            let other = Api {
                server: &server,
                token: &bob,
                org: personal_org(&server, &bob).await,
            };

            // The text comes back as written; a key is taken once per org.
            let text = chart("sales", "Sales");
            let (s, c) = api.save(&text).await;
            assert_eq!((s, &c["current_version_number"]), (201, &json!(1)), "{c}");
            assert_eq!(c["document"], json!(text));
            let (s, e) = api.save(&text).await;
            assert_eq!((s, &e["error"]), (409, &json!("chart-key-taken")));
            assert_eq!(other.save(&text).await.0, 201, "a key is the org's");
            let path = format!("/charts/{}", c["id"].as_str().unwrap());
            let (s, k) = api.call("GET", "/charts/sales", Value::Null).await;
            assert_eq!((s, &k["id"]), (200, &c["id"]), "a dashboard names the key");

            // The next version goes over the one that was read, under the same key.
            let next =
                |n: i32, text: &str| json!({ "expected_version_number": n, "document": text });
            let (s, c) = api
                .call("PATCH", &path, next(1, &chart("sales", "Sales 2")))
                .await;
            assert_eq!(
                (s, &c["name"], &c["current_version_number"]),
                (200, &json!("Sales 2"), &json!(2))
            );
            let (s, e) = api.call("PATCH", &path, next(1, &text)).await;
            assert_eq!((s, &e["error"]), (409, &json!("chart-version-conflict")));
            let (s, e) = api
                .call("PATCH", &path, next(2, &chart("other", "Sales")))
                .await;
            assert_eq!(
                (s, &e["errors"]["violations"][0]["path"]),
                (400, &json!("metadata.name")),
                "{e}"
            );
            let (s, v) = api
                .call("GET", &format!("{path}/versions"), Value::Null)
                .await;
            assert_eq!(
                (s, &v["count"], &v["results"][0]["version_number"]),
                (200, &json!(2), &json!(2))
            );
            let (s, v) = api
                .call("GET", &format!("{path}/versions/1"), Value::Null)
                .await;
            assert_eq!((s, &v["document"]), (200, &json!(text)));
            assert!(v["provenance"]["source_ref"]
                .as_str()
                .unwrap()
                .starts_with("manual:"));
            assert_eq!(
                api.call("GET", &format!("{path}/versions/9"), Value::Null)
                    .await
                    .0,
                404
            );

            // What a document may not carry, with its place.
            let (s, e) = api
                .save(&manifest(
                    "k",
                    "n",
                    "data: { query: { sql: \"SELECT 1\" } }\necharts: { dataset: { source: [] } }",
                ))
                .await;
            assert_eq!((s, &e["error"]), (400, &json!("chart-invalid")));
            assert_eq!(
                e["errors"]["violations"],
                json!([{ "path": "spec.echarts.dataset.source", "token": "chart-inline-data" }])
            );

            // Another org sees nothing of it.
            for method in ["GET", "DELETE"] {
                let (s, e) = other.call(method, &path, Value::Null).await;
                assert_eq!(
                    (s, &e["error"]),
                    (404, &json!("chart-not-found")),
                    "{method}"
                );
            }
            assert_eq!(other.call("PATCH", &path, next(2, &text)).await.0, 404);
            assert_eq!(
                other
                    .call("GET", &format!("{path}/versions/1"), Value::Null)
                    .await
                    .0,
                404
            );

            // A pack's chart and its query come with the pack, read only.
            let pack = "/charts/markets.market_events_by_kind";
            let dates = "{ from: \"2026-11-01\", to: $until }";
            let moves = on_query("markets/market_moves", dates);
            let (s, e) = api.save(&moves).await;
            assert_eq!(
                (s, &e["errors"]["violations"][0]["token"]),
                (400, &json!("unknown")),
                "{e}"
            );
            assert_eq!(api.call("GET", pack, Value::Null).await.0, 404);
            let (s, e) = api
                .call("POST", "/ontology/packs/markets/install", Value::Null)
                .await;
            assert!(s < 300, "{e}");
            let (s, p) = api.call("GET", pack, Value::Null).await;
            assert_eq!(
                (s, &p["key"]),
                (200, &json!("markets/market_events_by_kind"))
            );
            assert_eq!(api.call("PATCH", pack, next(1, &text)).await.0, 404);
            assert_eq!(api.call("DELETE", pack, Value::Null).await.0, 404);
            let (s, q) = api.save(&moves).await;
            assert_eq!(s, 201, "{q}");
            // Its rows, under the filter bound to a parameter.
            let rows = format!("/charts/{}/query", q["id"].as_str().unwrap());
            let until = |v: &str| json!({ "filters": { "until": v } });
            let found = json!({ "columns": ["n"], "types": ["integer"], "rows": [["7"]] });
            let ((s, r), (sql, _)) = tokio::join!(
                api.call("POST", &rows, until("2026-11-30")),
                common::answer(&ctx.db, found)
            );
            assert_eq!((s, &r["rows"]), (200, &json!([{ "n": 7 }])), "{r}");
            assert!(sql.contains("2026-11-30"), "{sql}");
            let (s, e) = api.call("POST", &rows, until("soon")).await;
            assert_eq!(s, 400, "{e}");
            assert!(e.to_string().contains("params.to"), "{e}");
            assert_eq!(other.call("POST", &rows, json!({})).await.0, 404);
            let (s, e) = api
                .save(&on_query("markets/market_moves", "{ from: soon }"))
                .await;
            assert_eq!(
                (s, &e["errors"]["violations"][0]["path"]),
                (400, &json!("spec.data.params.from"))
            );
            // A dashboard declares the filters its charts name (D1186).
            let board = |filters: Value| {
                json!({ "name": "Board", "layout": {
                    "canvas": { "width": 800, "height": 600 },
                    "filters": filters,
                    "widgets": [{ "id": "w1", "type": "chart", "x": 0, "y": 0, "w": 400, "h": 300,
                        "options": { "chart": q["key"] } }],
                }})
            };
            let (s, e) = api.call("POST", "/dashboards", board(json!([]))).await;
            assert_eq!(s, 400, "{e}");
            assert!(e.to_string().contains("chart_filter_missing"), "{e}");
            let declared = json!([{ "name": "until", "type": "date" }]);
            let (s, d) = api.call("POST", "/dashboards", board(declared)).await;
            assert_eq!(s, 201, "{d}");
            assert_eq!(d["layout"]["filters"][0]["name"], json!("until"), "{d}");
            // A chart on the object shown needs a type dashboard (D187).
            let (s, c) = api
                .save(&manifest(
                    "shown",
                    "Shown",
                    "data: { source: { metric: \"\", device_id: \"\", window: 1h, object_property: temperature } }\n\
                     echarts: { series: [{ type: line }] }",
                ))
                .await;
            assert_eq!(s, 201, "{c}");
            let typed = |kind: Value| {
                let mut b = board(json!([]));
                b["layout"]["object_type"] = kind;
                b["layout"]["widgets"][0]["options"]["chart"] = c["key"].clone();
                b
            };
            let (s, e) = api.call("POST", "/dashboards", typed(Value::Null)).await;
            assert_eq!(s, 400, "{e}");
            assert!(e.to_string().contains("object_source_without_type"), "{e}");
            let (s, d) = api.call("POST", "/dashboards", typed(json!("pump"))).await;
            assert_eq!(s, 201, "{d}");
            let (_, l) = api.call("GET", "/charts", Value::Null).await;
            assert_eq!(l["count"], json!(4), "{l}");
            let (_, l) = api.call("GET", "/charts?search=MARKET", Value::Null).await;
            assert_eq!(
                (&l["count"], &l["results"][0]["pack"]),
                (&json!(1), &json!("markets"))
            );

            // A member writes charts, not calls on a connector (D1167); a viewer reads.
            let role = async |role: &str| {
                ctx.db
                    .execute_raw(Statement::from_string(
                        DatabaseBackend::Postgres,
                        format!(
                            "UPDATE organization_members SET role = '{role}' WHERE org_id = {org}"
                        ),
                    ))
                    .await
                    .unwrap();
            };
            let call = &manifest(
                "c",
                "c",
                "data: { query: { connector: erp, sql: \"SELECT 1\" } }\n\
                        echarts: { series: [{ type: bar }] }",
            );
            let (s, e) = api.save(call).await;
            let first = &e["errors"]["violations"][0]["path"];
            assert_eq!(
                (s, first),
                (400, &json!("spec.data.query.connector")),
                "no such connector"
            );
            role("member").await;
            let (s, e) = api.save(call).await;
            assert_eq!((s, &e["error"]), (403, &json!("access-denied")), "{e}");
            assert_eq!(api.save(&chart("mine", "Mine")).await.0, 201);
            role("viewer").await;
            assert_eq!(api.call("GET", &path, Value::Null).await.0, 200);
            assert_eq!(api.save(&chart("no", "No")).await.0, 403);
            let (s, e) = api.call("POST", &rows, until("2026-11-30")).await;
            assert_eq!((s, &e["error"]), (403, &json!("access-denied")), "{e}");
            assert_eq!(api.call("PATCH", &path, next(2, &text)).await.0, 403);
            assert_eq!(api.call("DELETE", &path, Value::Null).await.0, 403);

            // The assistant writes through the same service: its version keeps the mark of
            // the AI, over the version it read, and never a call on a connector.
            {
                use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
                use pnex_backend::services::ai::tools::{execute, ToolDeps};
                let deps = |role: OrgMemberRole| ToolDeps {
                    db: &ctx.db,
                    org_id: org,
                    grants: pnex_backend::services::iam::Grants::managed(&role),
                    prov: pnex_core::provenance::Provenance {
                        source_ref: "assistant:1".into(),
                        ai_generated: true,
                        ..Default::default()
                    },
                    o2: None,
                    config: None,
                    app: None,
                    actor: None,
                    frozen_at: None,
                    caller: None,
                    scope: None,
                    headers: None,
                };
                let owner = deps(OrgMemberRole::Owner);
                let write = json!({ "document": chart("drawn", "Drawn") });
                let made = execute(&owner, "create_chart", &write).await.unwrap().value;
                assert_eq!((&made["key"], &made["version"]), (&json!("drawn"), &json!(1)));
                let id = made["id"].as_str().unwrap();
                let (_, v) = api
                    .call("GET", &format!("/charts/{id}/versions/1"), Value::Null)
                    .await;
                assert_eq!(v["provenance"]["ai_generated"], json!(true), "{v}");
                let again = |version: i64| {
                    json!({ "chart_id": id, "expected_version": version, "document": chart("drawn", "Again") })
                };
                let done = execute(&owner, "update_chart", &again(1)).await.unwrap();
                assert_eq!(done.value["version"], json!(2));
                let e = execute(&owner, "update_chart", &again(1)).await.unwrap_err();
                assert_eq!(e.code, Some("chart-version-conflict"));
                let e = execute(&owner, "create_chart", &json!({ "document": call }))
                    .await
                    .unwrap_err();
                assert!(e.message.contains("Tables only"), "{}", e.message);
                let viewer = deps(OrgMemberRole::Viewer);
                let e = execute(&viewer, "create_chart", &write).await.unwrap_err();
                assert_eq!(e.code, Some("access-denied"));
                let read = execute(&viewer, "get_chart", &json!({ "chart_id": id })).await;
                assert!(read.unwrap().value["document"].is_string());
            }

            role("owner").await;
            // A client of the MCP server writes charts too, but no call on a connector,
            // even for an owner, who may write one on the page.
            let mcp = async |document: &str| {
                let args = json!({ "body": { "document": document } });
                let msg = common::mcp_call("charts_create", args);
                let (s, r) = api.call("POST", "/mcp", msg).await;
                assert_eq!(s, 200, "{r}");
                r["result"].clone()
            };
            let r = mcp(&chart("by_mcp", "By MCP")).await;
            assert_eq!(r["isError"], json!(false), "{r}");
            assert!(!r.to_string().contains("refused"), "{r}");
            let refused = mcp(call).await["content"][0]["text"].to_string();
            assert!(refused.contains("refused") && refused.contains("403"), "{refused}");
            assert_eq!(api.call("DELETE", &path, Value::Null).await.0, 204);
            assert_eq!(api.call("GET", &path, Value::Null).await.0, 404);
        },
    )
    .await;
}
