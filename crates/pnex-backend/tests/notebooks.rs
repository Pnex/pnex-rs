//! Notebooks (notebooks.md D1346–D1349): documents saved in versions, cell by cell or
//! whole, and what the run of a cell fixes before the worker reads a row. The sandbox
//! is a script here: the real one is tested in `pnex-flow-runtime/tests/notebook_cells.rs`,
//! the calculation in `pnex-pipeline-worker/tests/run.rs`.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL) and the compose `rustfs` service.

mod common;

use loco_rs::testing::request::RequestConfigBuilder;
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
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
            "PUT" => self.server.put(&path),
            "DELETE" => self.server.delete(&path),
            _ => unreachable!(),
        }
        .add_header("Authorization", format!("Bearer {}", self.token))
        .add_header("X-Org-Id", self.org.to_string());
        let res = match body {
            Value::Null => req.await,
            Value::String(text) => req.text(text).await,
            body => req.json(&body).await,
        };
        let text = res.text();
        (
            res.status_code().as_u16(),
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn run(&self, document: &str, cell: &str) -> (u16, Value) {
        let body = json!({ "document": document, "cell": cell });
        self.call("POST", "/notebooks/run", body).await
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

async fn sql(db: &DatabaseConnection, text: &str) -> Vec<sea_orm::QueryResult> {
    db.query_all_raw(Statement::from_string(DatabaseBackend::Postgres, text))
        .await
        .unwrap()
}

const DOC: &str = "# kept as written
apiVersion: pnex.io/v1
kind: Notebook
metadata: { name: rooms }
spec:
  name: Cold rooms
  cells:
    - name: raw
      type: sql
      code: SELECT * FROM staff
    - name: base
      type: starlark
      code: s = table(\"staff\")
    - name: hot
      type: starlark
      code: show(s)
    - { name: note, type: text, text: Hello }
";

/// A sandbox that answers `answer` and keeps the request it got.
fn sandbox(dir: &std::path::Path, answer: &Value) {
    use std::os::unix::fs::PermissionsExt;
    let (asked, said) = (dir.join("asked.json"), dir.join("said.json"));
    std::fs::write(&said, format!("{answer}\n")).unwrap();
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = --notebook-cells ] || exit 1\n/bin/cp \"$2\" '{}'\n/bin/cat '{}'\n",
        asked.display(),
        said.display()
    );
    let path = dir.join("runtime.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn environment(dir: &std::path::Path) {
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "true") };
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_CMD", dir.join("runtime.sh")) };
    unsafe { std::env::set_var("PNEX_FLOW_STATE_DIR", dir) };
}

#[tokio::test]
#[serial]
async fn notebooks_are_versioned_documents_of_cells() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let token = |id: &str, name: &str| {
        let sub = format!("00000000-0000-0000-0000-00000000000{id}");
        common::valid_token(&base, &sub, name, &format!("{name}@example.com"))
    };
    let (alice, bob) = (token("a", "alice"), token("b", "bob"));
    loco_rs::testing::request::request_with_config::<App, _, _>(
        RequestConfigBuilder::new().build(),
        move |server, _ctx| async move {
            let org = personal_org(&server, &alice).await;
            let a = Api {
                server: &server,
                token: &alice,
                org,
            };
            let code = |v: &Value| v["error"].as_str().unwrap_or_default().to_string();

            let (s, n) = a
                .call("POST", "/notebooks", json!({ "document": DOC }))
                .await;
            assert_eq!(
                (s, n["key"].as_str(), n["document"].as_str()),
                (201, Some("rooms"), Some(DOC)),
                "{n}"
            );
            let path = format!("/notebooks/{}", n["id"].as_str().unwrap());
            let (s, e) = a
                .call("POST", "/notebooks", json!({ "document": DOC }))
                .await;
            assert_eq!((s, code(&e)), (409, "notebook-key-taken".into()));
            let twice = DOC.replace("name: hot", "name: base");
            let (s, e) = a
                .call("POST", "/notebooks", json!({ "document": twice }))
                .await;
            assert_eq!((s, code(&e)), (400, "notebook-invalid".into()));
            assert_eq!(
                e["errors"]["violations"][0],
                json!({ "path": "spec.cells[2].name", "token": "duplicate" })
            );

            // One cell: moved first and changed, then removed. Each is a version.
            let cell = json!({ "name": "title", "type": "text", "text": "Rooms" });
            let put = json!({ "expected_version_number": 1, "cell": cell, "position": 0 });
            let (s, n) = a
                .call("PUT", &format!("{path}/cells/note"), put.clone())
                .await;
            assert_eq!((s, &n["cells"][0]), (200, &cell), "{n}");
            assert_eq!(n["cells"].as_array().unwrap().len(), 4);
            let (s, e) = a.call("PUT", &format!("{path}/cells/note"), put).await;
            assert_eq!((s, code(&e)), (409, "notebook-version-conflict".into()));
            assert_eq!(
                e["errors"]["args"],
                json!({ "expected": "1", "current": "2" }),
                "{e}"
            );
            let gone = |v: i32| format!("{path}/cells/title?expected_version_number={v}");
            let (s, n) = a.call("DELETE", &gone(2), Value::Null).await;
            assert_eq!((s, n["cells"].as_array().unwrap().len()), (200, 3), "{n}");
            let (s, e) = a.call("DELETE", &gone(3), Value::Null).await;
            assert_eq!((s, code(&e)), (404, "notebook-not-found".into()));

            // The whole document, in JSON; its key stays.
            let json_doc = |key: &str| {
                json!({ "apiVersion": "pnex.io/v1", "kind": "Notebook", "metadata": { "name": key },
                        "spec": { "name": "Freezers", "cells": [cell] } })
                .to_string()
            };
            let save =
                |key: &str| json!({ "expected_version_number": 3, "document": json_doc(key) });
            let (s, e) = a.call("PUT", &path, save("other")).await;
            assert_eq!(
                (s, e["errors"]["violations"][0]["token"].as_str()),
                (400, Some("immutable")),
                "{e}"
            );
            let (s, n) = a.call("PUT", &path, save("rooms")).await;
            assert_eq!((s, n["name"].as_str()), (200, Some("Freezers")), "{n}");
            let (_, v) = a
                .call("GET", &format!("{path}/versions?limit=1"), Value::Null)
                .await;
            assert_eq!(
                (
                    v["count"].as_i64(),
                    v["results"][0]["version_number"].as_i64()
                ),
                (Some(4), Some(4))
            );
            let (_, v) = a
                .call("GET", &format!("{path}/versions/1"), Value::Null)
                .await;
            assert_eq!(v["document"], DOC, "the first text, with its comment");

            let (_, l) = a.call("GET", "/notebooks?search=freez", Value::Null).await;
            assert_eq!(
                (l["count"].as_i64(), l["results"][0].get("document")),
                (Some(1), None),
                "{l}"
            );
            let (_, l) = a
                .call("GET", "/notebooks?search=nothing", Value::Null)
                .await;
            assert_eq!(l["count"], 0);

            // Another org does not see it; a viewer reads it, and neither writes nor runs.
            let own = personal_org(&server, &bob).await;
            let other = Api {
                server: &server,
                token: &bob,
                org: own,
            };
            assert_eq!(other.call("GET", &path, Value::Null).await.0, 404);
            assert_eq!(other.call("DELETE", &path, Value::Null).await.0, 404);
            common::join_org(&server, &alice, &bob, org, "bob@example.com", "viewer").await;
            let b = Api {
                server: &server,
                token: &bob,
                org,
            };
            assert_eq!(b.call("GET", &path, Value::Null).await.0, 200);
            for (method, path, body) in [
                ("POST", "/notebooks".to_string(), json!({ "document": DOC })),
                ("PUT", path.clone(), save("rooms")),
                ("DELETE", path.clone(), Value::Null),
                ("DELETE", gone(4), Value::Null),
                (
                    "POST",
                    "/notebooks/run".into(),
                    json!({ "document": DOC, "cell": "raw" }),
                ),
            ] {
                let (s, e) = b.call(method, &path, body).await;
                assert_eq!(
                    (s, code(&e)),
                    (403, "access-denied".into()),
                    "{method} {path}"
                );
            }
            assert_eq!(a.call("DELETE", &path, Value::Null).await.0, 204);
            assert_eq!(a.call("GET", &path, Value::Null).await.0, 404);
        },
    )
    .await;
}

#[tokio::test]
#[serial]
async fn a_run_fixes_what_the_cell_may_read() {
    let dir = std::env::temp_dir().join(format!("pnex-notebooks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    environment(&dir);
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let sub = "00000000-0000-0000-0000-00000000000a";
    let alice = common::valid_token(&base, sub, "alice", "alice@example.com");
    let files = dir.clone();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        RequestConfigBuilder::new().build(),
        move |server, ctx| async move {
            let org = personal_org(&server, &alice).await;
            let a = Api {
                server: &server,
                token: &alice,
                org,
            };
            sql(&ctx.db, "DELETE FROM analysis_queries").await;
            let mut ids = Vec::new();
            for name in ["staff", "secret"] {
                let (s, d) = a.call("POST", "/datasets", json!({ "name": name })).await;
                assert_eq!(s, 201, "{d}");
                let id = d["id"].as_str().unwrap().to_string();
                let csv = Value::String("name\nAda\n".into());
                let (s, d) = a
                    .call("POST", &format!("/datasets/{id}/transactions/csv"), csv)
                    .await;
                assert!(s < 300, "{d}");
                ids.push(id);
            }
            a.call(
                "POST",
                "/governance/markings",
                json!({ "key": "hr", "name": "HR" }),
            )
            .await;
            let marked = format!("/datasets/{}/markings", ids[1]);
            a.call("POST", &marked, json!({ "markings": ["hr"] })).await;

            // A query cell is a query; text does not run; an unknown cell is not found.
            let (s, r) = a.run(DOC, "raw").await;
            assert_eq!(
                (s, r["query"]["sql"].as_str()),
                (200, Some("SELECT * FROM staff")),
                "{r}"
            );
            sql(&ctx.db, "DELETE FROM analysis_queries").await;
            assert_eq!(a.run(DOC, "note").await.0, 400);
            assert_eq!(a.run(DOC, "nope").await.0, 404);

            // Its plans reach the queue with the version each table had then.
            let plan = |name: &str, as_of: &str| {
                json!({ "outputs": [{ "view": "rows", "plan": {
                          "from": { "table": { "name": name, "as_of": as_of } } } }],
                        "prints": ["hi"], "error": null })
            };
            sandbox(&files, &plan("staff", "2999-01-01"));
            let (s, r) = a.run(DOC, "hot").await;
            assert_eq!(
                (s, &r["prints"], r["query"]["state"].as_str()),
                (200, &json!(["hi"]), Some("queued")),
                "{r}"
            );
            // The history: the caller's own queries, without their rows.
            sql(
                &ctx.db,
                "UPDATE analysis_queries SET started_at = now() - interval '2 seconds', \
                   finished_at = now(), state = 'done'",
            )
            .await;
            let (s, h) = a.call("GET", "/analysis/queries", Value::Null).await;
            let row = &h["results"][0];
            assert_eq!(
                (s, h["count"].as_i64(), row["language"].as_str()),
                (200, Some(1), Some("starlark")),
                "{h}"
            );
            assert_eq!(
                (&row["sql"], &row["state"], &row["duration_ms"]),
                (&json!("show(s)"), &json!("done"), &json!(2000))
            );
            // Its rows go out as CSV, unless a table it read is marked since.
            sql(
                &ctx.db,
                r#"UPDATE analysis_queries SET result = '{"outputs": [{"rows":
                   {"columns": ["name", "n"], "types": ["text", "integer"],
                    "rows": [["Ada, B", "1"], [null, "2"]], "truncated": false}}]}'"#,
            )
            .await;
            let export = format!(
                "/analysis/queries/{}/export",
                r["query"]["id"].as_str().unwrap()
            );
            let (s, csv) = a.call("GET", &export, Value::Null).await;
            assert_eq!((s, csv), (200, json!("name,n\r\n\"Ada, B\",1\r\n,2\r\n")));
            let none = format!("{export}?output=1");
            assert_eq!(a.call("GET", &none, Value::Null).await.0, 400);
            let staff = format!("/datasets/{}/markings", ids[0]);
            a.call("POST", &staff, json!({ "markings": ["hr"] })).await;
            // Under another name too: the run kept the id of what it read.
            let rename =
                |to: &str| format!("UPDATE datasets SET name = {to} WHERE id = '{}'", ids[0]);
            for name in ["name", "name || '_renamed'"] {
                sql(&ctx.db, &rename(name)).await;
                let (s, e) = a.call("GET", &export, Value::Null).await;
                assert_eq!((s, e["error"].as_str()), (403, Some("marking-required")));
            }
            sql(&ctx.db, &rename("replace(name, '_renamed', '')")).await;
            sql(
                &ctx.db,
                &format!(
                    "DELETE FROM dataset_markings WHERE dataset_id = '{}'",
                    ids[0]
                ),
            )
            .await;
            let mine = "UPDATE analysis_queries SET background = true";
            sql(&ctx.db, mine).await;
            let (_, h) = a.call("GET", "/analysis/queries", Value::Null).await;
            assert_eq!(h["count"], 0, "the query of a flow");
            sql(
                &ctx.db,
                "UPDATE analysis_queries SET background = false, state = 'queued'",
            )
            .await;
            let asked: Value =
                serde_json::from_slice(&std::fs::read(files.join("asked.json")).unwrap()).unwrap();
            let names: Vec<_> = asked
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["name"].clone())
                .collect();
            assert_eq!(
                names,
                ["base", "hot"],
                "the starlark cells, up to the one run"
            );
            let row = &sql(&ctx.db, "SELECT job, tables, refused FROM analysis_queries").await[0];
            let job: Value = row.try_get("", "job").unwrap();
            let current = &sql(
                &ctx.db,
                &format!(
                    "SELECT snapshot_id FROM dataset_transactions WHERE dataset_id = '{}'",
                    ids[0]
                ),
            )
            .await[0];
            let snapshot: i64 = current.try_get("", "snapshot_id").unwrap();
            assert_eq!(
                job["versions"],
                json!([{ "name": "staff", "as_of": "2999-01-01", "snapshot": snapshot }])
            );
            let tables: Value = row.try_get("", "tables").unwrap();
            assert_eq!(tables["staff"], ids[0]);
            assert!(tables.get("secret").is_none());
            assert_eq!(
                row.try_get::<Value>("", "refused").unwrap(),
                json!(["secret"])
            );

            // Done: each result with the way to show it.
            let rows = json!({ "rows": { "columns": ["name"], "types": ["text"],
                                         "rows": [["Ada"]], "truncated": false } });
            sql(
                &ctx.db,
                &format!(
                "UPDATE analysis_queries SET state = 'done', finished_at = now(), result = '{}'",
                json!({ "outputs": [rows] })),
            )
            .await;
            let id = r["query"]["id"].as_str().unwrap();
            let (_, q) = a
                .call("GET", &format!("/analysis/queries/{id}"), Value::Null)
                .await;
            assert_eq!(
                q["outputs"][0],
                json!({ "view": "rows", "result": rows }),
                "{q}"
            );

            // Nothing is queued: a version that never was, a plan over the limits, an error.
            for (said, status, code) in [
                (plan("staff", "2001-01-01"), 422, "dataset-version-purged"),
                (plan("staff", "yesterday"), 422, "notebook-plan-invalid"),
                (json!("broken"), 503, "flow-runtime"),
            ] {
                sandbox(&files, &said);
                let (s, e) = a.run(DOC, "hot").await;
                assert_eq!((s, e["error"].as_str()), (status, Some(code)), "{e}");
            }
            let error = json!({ "cell": "base", "line": 1, "col": 5, "message": "no" });
            sandbox(
                &files,
                &json!({ "outputs": [], "prints": [], "error": error }),
            );
            let (s, r) = a.run(DOC, "hot").await;
            assert_eq!(
                (s, &r["error"], &r["query"]),
                (200, &error, &Value::Null),
                "{r}"
            );
            assert_eq!(
                sql(&ctx.db, "SELECT 1 AS x FROM analysis_queries")
                    .await
                    .len(),
                1
            );
            sql(&ctx.db, "DELETE FROM analysis_queries").await;
        },
    )
    .await;
    let _ = std::fs::remove_dir_all(dir);
}
