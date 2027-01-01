//! Pipelines API (pipelines.md D934, D571, D573, D574): an org's engine
//! documents, their tests, versions, run queue, org isolation (R1),
//! permissions (R2). The worker has its own tests.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

fn doc() -> String {
    common::sql_pipeline("out", &[("r", "raw")], "SELECT * FROM r")
}

/// A pipeline read from the network, with one test on its inline answer.
fn tested(rows: u64) -> String {
    format!(
        "key: p\nhosts: [data.example.io]\nsteps:\n  - fetch: {{as: page, url: \"https://data.example.io/a.csv\"}}\n  - read: {{as: rows, from: page, format: csv}}\n  - write: {{from: rows, table: {{name: out}}}}\ntests:\n  - given: {{\"https://data.example.io/a.csv\": \"n\\n1\\n2\\n\"}}\n    expect: {{rows: {{rows: {rows}}}}}\n"
    )
}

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
            let worker = common::spawn_pipeline_worker();
            f(server, env, ctx.clone()).await;
            worker.abort();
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
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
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
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

#[tokio::test]
#[serial]
async fn documents_versions_and_runs() {
    with_app(|server, env, _ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let (s, p) = call(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            Some(json!({ "name": "fc", "document": doc() })),
        )
        .await;
        assert_eq!(s, 201, "{p}");
        assert_eq!(p["version"], 1);
        let id = p["id"].as_str().unwrap().to_string();
        let path = format!("/api/v1/pipelines/{id}");

        let (s, e) = call(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            Some(json!({ "name": "fc", "document": doc() })),
        )
        .await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "pipeline-name-taken");

        // A bad document says where, in machine tokens.
        for (document, field, token) in [
            ("steps: [".to_string(), "document", "yaml"),
            ("key: p\nsteps: []".to_string(), "steps", "required"),
            (
                format!("schedule: 1h\n{}", doc()),
                "schedule",
                "org_unsupported",
            ),
            // Its test does not hold: the save is refused where it fails.
            (tested(3), "tests.0.expect.rows", "rows:2"),
        ] {
            let (s, e) = call(
                &server,
                "PUT",
                &path,
                &env.alice,
                org,
                Some(json!({ "document": document, "expected_version": 1 })),
            )
            .await;
            assert_eq!(s, 400, "{document}");
            assert_eq!(e["error"], "pipeline-document-invalid");
            assert_eq!(e["errors"]["violations"][0]["path"], field);
            assert_eq!(e["errors"]["violations"][0]["token"], token);
        }

        // A new version, on the version that was read.
        let two = doc().replace("name: \"out\"", "name: \"out2\"");
        let (s, p) = call(
            &server,
            "PUT",
            &path,
            &env.alice,
            org,
            Some(json!({ "document": two, "expected_version": 1 })),
        )
        .await;
        assert_eq!(s, 200, "{p}");
        assert_eq!(p["version"], 2);
        let (s, e) = call(
            &server,
            "PUT",
            &path,
            &env.alice,
            org,
            Some(json!({ "document": doc(), "expected_version": 1 })),
        )
        .await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "pipeline-version-conflict");
        assert_eq!(e["errors"]["args"]["current"], 2);
        let (_, v) = call(
            &server,
            "GET",
            &format!("{path}/versions"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(v["count"], 2);
        assert_eq!(v["results"][1]["document"], doc());
        assert!(
            v["results"][0]["source_ref"]
                .as_str()
                .unwrap_or_default()
                .starts_with("manual:"),
            "{v}"
        );

        // A draft is checked without being saved, with the same answers as a save.
        let check = "/api/v1/pipelines/validate";
        let (s, parsed) = call(
            &server,
            "POST",
            check,
            &env.alice,
            org,
            Some(json!({ "document": doc() })),
        )
        .await;
        assert_eq!(s, 200, "{parsed}");
        assert_eq!(parsed["reads"], json!(["raw"]), "{parsed}");
        assert_eq!(parsed["writes"], json!(["out"]), "{parsed}");
        assert_eq!(parsed["steps"], json!(["sql", "write"]), "{parsed}");
        let (s, held) = call(
            &server,
            "POST",
            check,
            &env.alice,
            org,
            Some(json!({ "document": tested(2) })),
        )
        .await;
        assert_eq!((s, &held["tests"]), (200, &json!(1)), "{held}");
        for (document, token) in [("key: p\nsteps: []", "required"), ("not: [yaml", "yaml")] {
            let (s, e) = call(
                &server,
                "POST",
                check,
                &env.alice,
                org,
                Some(json!({ "document": document })),
            )
            .await;
            assert_eq!(s, 400, "{e}");
            assert_eq!(e["error"], "pipeline-document-invalid");
            assert_eq!(e["errors"]["violations"][0]["token"], token, "{e}");
        }
        let (_, again) = call(
            &server,
            "GET",
            &format!("{path}/versions"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(again["count"], 2, "a check saves nothing");
        assert!(
            v["results"][1]["source_ref"]
                .as_str()
                .unwrap_or_default()
                .starts_with("manual:"),
            "{v}"
        );

        // A run is queued for the worker, once.
        let runs = format!("{path}/runs");
        let (s, r) = call(&server, "POST", &runs, &env.alice, org, None).await;
        assert_eq!(s, 202, "{r}");
        assert_eq!(r["state"], "queued");
        assert_eq!(r["version"], 2);
        let run_id = r["id"].as_str().unwrap().to_string();
        let (s, e) = call(&server, "POST", &runs, &env.alice, org, None).await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "pipeline-run-active");
        let (s, r) = call(
            &server,
            "GET",
            &format!("{runs}/{run_id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(r["state"], "queued");
        // The journal lists a run once it starts (D1077).
        let (_, l) = call(&server, "GET", &runs, &env.alice, org, None).await;
        assert_eq!(l["count"], 0, "{l}");

        // Not deletable while it runs.
        let (s, e) = call(&server, "DELETE", &path, &env.alice, org, None).await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "pipeline-run-active");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn isolation_between_orgs_and_viewer_read_only() {
    with_app(|server, env, _ctx| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        let (_, p) = call(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org_a,
            Some(json!({ "name": "private", "document": doc() })),
        )
        .await;
        let id = p["id"].as_str().unwrap().to_string();
        let path = format!("/api/v1/pipelines/{id}");
        let runs = format!("{path}/runs");

        for (m, p, body) in [
            ("GET", path.clone(), None),
            ("GET", format!("{path}/versions"), None),
            ("GET", runs.clone(), None),
            ("POST", runs.clone(), None),
            (
                "PUT",
                path.clone(),
                Some(json!({ "document": doc(), "expected_version": 1 })),
            ),
            ("DELETE", path.clone(), None),
        ] {
            let (s, e) = call(&server, m, &p, &env.bob, org_b, body).await;
            assert_eq!(s, 404, "{m} {p}");
            assert_eq!(e["error"], "pipeline-not-found");
        }

        // A check goes through the org of the caller like everything else (R1).
        let (s, _) = call(
            &server,
            "POST",
            "/api/v1/pipelines/validate",
            &env.bob,
            org_a,
            Some(json!({ "document": doc() })),
        )
        .await;
        assert_eq!(s, 403);
        // The list holds the caller's org only (R1), and needs a member of it.
        for path in [
            "/api/v1/pipelines/board",
            "/api/v1/pipelines/packs/markets/histdata_m1",
            "/api/v1/pipelines/packs/markets/histdata_m1/runs/00000000-0000-0000-0000-000000000000",
        ] {
            let (s, _) = call(&server, "GET", path, &env.bob, org_a, None).await;
            assert_eq!(s, 403, "{path}");
        }
        let (s, b) = call(
            &server,
            "GET",
            "/api/v1/pipelines/board",
            &env.bob,
            org_b,
            None,
        )
        .await;
        assert_eq!(s, 200, "{b}");
        assert!(!b.to_string().contains(&id), "{b}");

        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org_a,
            "bob@example.com",
            "viewer",
        )
        .await;
        let (s, _) = call(&server, "GET", &path, &env.bob, org_a, None).await;
        assert_eq!(s, 200);
        for (m, p, body) in [
            (
                "POST",
                "/api/v1/pipelines".to_string(),
                Some(json!({ "name": "v", "document": doc() })),
            ),
            (
                "PUT",
                path.clone(),
                Some(json!({ "document": doc(), "expected_version": 1 })),
            ),
            ("POST", runs.clone(), None),
            ("DELETE", path.clone(), None),
        ] {
            let (s, e) = call(&server, m, &p, &env.bob, org_a, body).await;
            assert_eq!(s, 403, "{m} {p}");
            assert_eq!(e["error"], "access-denied");
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn lineage_of_a_dataset_nothing_computed_is_empty() {
    with_app(|server, env, _ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = call(
            &server,
            "POST",
            "/api/v1/datasets",
            &env.alice,
            org,
            Some(json!({ "name": "raw" })),
        )
        .await;
        let id = d["id"].as_str().unwrap();
        let path = format!("/api/v1/datasets/{id}/lineage");
        let (s, l) = call(&server, "GET", &path, &env.alice, org, None).await;
        assert_eq!(s, 200, "{l}");
        assert_eq!(
            l,
            json!({ "upstream": [], "downstream": [], "stale": false })
        );
        let org_b = personal_org(&server, &env.bob).await;
        let (s, e) = call(&server, "GET", &path, &env.bob, org_b, None).await;
        assert_eq!(s, 404);
        assert_eq!(e["error"], "dataset-not-found");
    })
    .await;
}

/// D1089: the lineage of a pipeline, a Table and a flow, from the edges kept
/// at save; a Table under a marking is counted, never named; another org
/// sees nothing.
#[tokio::test]
#[serial]
async fn lineage_reads_kept_edges_and_hides_what_the_caller_cannot_read() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let get = |path: String| {
            let (server, token) = (&server, env.alice.clone());
            async move { call(server, "GET", &path, &token, org, None).await }
        };
        let mut tables = std::collections::HashMap::new();
        for name in ["raw", "out", "seed"] {
            let (_, d) = call(&server, "POST", "/api/v1/datasets", &env.alice, org, Some(json!({ "name": name }))).await;
            tables.insert(name, d["id"].as_str().unwrap().to_string());
        }
        let (_, p) = call(&server, "POST", "/api/v1/pipelines", &env.alice, org, Some(json!({ "name": "clean", "document": doc() }))).await;
        let id = p["id"].as_str().unwrap().to_string();
        // A deployed flow that starts on the pipeline.
        let flow = sql(&ctx, "INSERT INTO flows (name, status, org_id) VALUES ('on clean', 'deployed', $1) RETURNING id::text", vec![org.into()]).await[0][0].as_str().unwrap().to_string();
        let graph = json!({"nodes": [{"id": "n1", "kind": "pipeline_trigger", "config": {"pipeline": id, "on": "succeeded"}}]});
        sql(&ctx, "WITH v AS (INSERT INTO flow_versions (version_number, graph, flow_id, source_ref) VALUES (1, $1, $2::bigint, 'manual') RETURNING id) UPDATE flows SET deployed_version_id = (SELECT id FROM v) WHERE id = $2::bigint", vec![graph.into(), flow.clone().into()]).await;

        let (s, l) = get(format!("/api/v1/lineage/pipeline:{id}")).await;
        assert_eq!(s, 200, "{l}");
        assert_eq!(l["center"]["name"], "clean");
        assert_eq!(l["center"]["pipeline_state"], "up_to_date", "{l}");
        let group = |l: &Value, dir: &str, kind: &str| -> Value {
            l["groups"].as_array().unwrap().iter().find(|g| g["direction"] == dir && g["kind"] == kind).cloned().unwrap_or(Value::Null)
        };
        assert_eq!(group(&l, "upstream", "table")["nodes"][0]["name"], "raw", "{l}");
        assert_eq!(group(&l, "downstream", "table")["nodes"][0]["node"], format!("table:{}", tables["out"]));
        let f = &group(&l, "downstream", "flow")["nodes"][0];
        assert_eq!((f["name"].as_str(), f["edge"].as_str(), f["stopped"].as_bool()), (Some("on clean"), Some("trigger"), Some(false)), "{l}");
        assert!(l["last_run"].is_null(), "{l}");

        // A pipeline reading what `clean` writes: a neighbor through that Table.
        let report = common::sql_pipeline("summary", &[("o", "out")], "SELECT * FROM o");
        let (_, r) = call(&server, "POST", "/api/v1/pipelines", &env.alice, org, Some(json!({ "name": "report", "document": report }))).await;
        let report_id = r["id"].as_str().unwrap().to_string();
        let (_, l) = get(format!("/api/v1/lineage/pipeline:{id}")).await;
        let down = &group(&l, "downstream", "pipeline")["nodes"][0];
        assert_eq!((down["node"].clone(), down["via"].clone()), (json!(format!("pipeline:{report_id}")), json!(["out"])), "{l}");
        let (_, l) = get(format!("/api/v1/lineage/pipeline:{report_id}")).await;
        assert_eq!(group(&l, "upstream", "pipeline")["nodes"][0]["via"], json!(["out"]), "{l}");

        // The board narrowed to one pipeline, for a page's header.
        let (s, b) = get(format!("/api/v1/pipelines/board?pipeline={id}")).await;
        assert_eq!((s, b["count"].as_i64(), b["results"][0]["name"].as_str()), (200, Some(1), Some("clean")), "{b}");
        let (_, b) = get(format!("/api/v1/pipelines/board?pipeline={}", uuid::Uuid::nil())).await;
        assert_eq!(b["count"], 0, "{b}");

        let (s, l) = get(format!("/api/v1/lineage/table:{}", tables["raw"])).await;
        assert_eq!(s, 200, "{l}");
        assert_eq!(group(&l, "downstream", "pipeline")["nodes"][0]["node"], format!("pipeline:{id}"));
        let (s, l) = get(format!("/api/v1/lineage/flow:{flow}")).await;
        assert_eq!(s, 200, "{l}");
        assert_eq!(group(&l, "upstream", "pipeline")["count"], 1, "{l}");

        // A trigger on an interface follows the types that implement it, both ways.
        sql(&ctx, "WITH t AS (INSERT INTO object_types (org_id, key) VALUES ($1, 'lead') RETURNING id) \
            INSERT INTO object_type_versions (org_id, object_type_id, version, definition, source_ref) \
            SELECT $1, id, 1, '{\"key\": \"lead\", \"implements\": {\"party\": {}}}', 'test' FROM t", vec![org.into()]).await;
        let graph = json!({"nodes": [{"id": "n1", "kind": "ontology_trigger", "config": {"object_type": "party"}}]});
        sql(&ctx, "UPDATE flow_versions SET graph = $1 WHERE flow_id = $2::bigint", vec![graph.into(), flow.clone().into()]).await;
        let (s, l) = get("/api/v1/lineage/type:lead".into()).await;
        assert_eq!((s, &group(&l, "downstream", "flow")["nodes"][0]["name"]), (200, &json!("on clean")), "{l}");
        let (_, l) = get(format!("/api/v1/lineage/flow:{flow}")).await;
        assert_eq!(group(&l, "upstream", "type")["nodes"][0]["node"], "type:lead", "{l}");

        // An edit re-indexes: the pipeline now reads `out`.
        let doc2 = common::sql_pipeline("raw", &[("r", "out")], "SELECT * FROM r");
        let (s, _) = call(&server, "PUT", &format!("/api/v1/pipelines/{id}"), &env.alice, org, Some(json!({ "document": doc2, "expected_version": 1 }))).await;
        assert_eq!(s, 200);
        let (_, l) = get(format!("/api/v1/lineage/pipeline:{id}")).await;
        assert_eq!(group(&l, "upstream", "table")["nodes"][0]["name"], "out", "{l}");

        // A pipeline writing `out`, now read by `clean`.
        let (_, f) = call(&server, "POST", "/api/v1/pipelines", &env.alice, org, Some(json!({ "name": "feeder", "document": common::sql_pipeline("out", &[("s", "seed")], "SELECT * FROM s") }))).await;
        let feeder = format!("pipeline:{}", f["id"].as_str().unwrap_or_else(|| panic!("{f}")));

        // A marking the caller lacks: the Table is counted, not named, and
        // its own lineage is not found.
        call(&server, "POST", "/api/v1/governance/markings", &env.alice, org, Some(json!({ "key": "erp", "name": "ERP" }))).await;
        let (s, _) = call(&server, "POST", &format!("/api/v1/datasets/{}/markings", tables["out"]), &env.alice, org, Some(json!({ "markings": ["erp"] }))).await;
        assert!(s < 300, "{s}");
        let (_, l) = get(format!("/api/v1/lineage/pipeline:{id}")).await;
        let up = group(&l, "upstream", "table");
        assert_eq!((up["count"].as_i64(), up["hidden"].as_i64()), (Some(0), Some(1)), "{l}");
        assert!(!l.to_string().contains(&tables["out"]), "{l}");
        // The pipeline beyond it stays, without naming the Table between.
        let fed = &group(&l, "upstream", "pipeline")["nodes"][0];
        assert_eq!((fed["node"].as_str(), fed["via"].clone()), (Some(feeder.as_str()), json!([])), "{l}");
        let (s, e) = get(format!("/api/v1/lineage/table:{}", tables["out"])).await;
        assert_eq!((s, e["error"].as_str()), (404, Some("lineage-node-not-found")));

        // Paging a group, and its validation.
        let (s, page) = get(format!("/api/v1/lineage/pipeline:{id}/neighbors?direction=downstream&kind=table&limit=1")).await;
        assert_eq!(s, 200, "{page}");
        assert_eq!((page["count"].as_i64(), page["results"][0]["name"].as_str()), (Some(1), Some("raw")), "{page}");
        let (s, _) = get(format!("/api/v1/lineage/pipeline:{id}/neighbors?direction=sideways&kind=table")).await;
        assert_eq!(s, 400);
        for bad in ["nope", "table:raw", "pipeline:00000000-0000-0000-0000-000000000000"] {
            let (s, _) = get(format!("/api/v1/lineage/{bad}")).await;
            assert_eq!(s, 404, "{bad}");
        }

        // Another org: no member, 403; its own org, 404 (R1).
        let org_b = personal_org(&server, &env.bob).await;
        let path = format!("/api/v1/lineage/pipeline:{id}");
        assert_eq!(call(&server, "GET", &path, &env.bob, org, None).await.0, 403);
        assert_eq!(call(&server, "GET", &format!("{path}/neighbors?direction=upstream&kind=table"), &env.bob, org, None).await.0, 403);
        assert_eq!(call(&server, "GET", &path, &env.bob, org_b, None).await.0, 404);
    })
    .await;
}

/// The OP1.2 acceptance, end to end: two real France Compétences files through
/// the API, joined by the real worker binary. Needs `OP1_FC_DIR` (the unzipped
/// export), `OP1_FC_ACTIVE_ROWS` (the count to reach, computed apart) and
/// `PNEX_WORKER_BIN`.
#[tokio::test]
#[serial]
#[ignore]
async fn france_competences_join_through_the_worker() {
    fn file(dir: &str, part: &str) -> Vec<u8> {
        let path = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.to_string_lossy().contains(part))
            .expect(part);
        std::fs::read(path).unwrap()
    }
    let dir = std::env::var("OP1_FC_DIR").expect("OP1_FC_DIR");
    let want: i64 = std::env::var("OP1_FC_ACTIVE_ROWS")
        .unwrap()
        .parse()
        .unwrap();
    let bin = std::env::var("PNEX_WORKER_BIN").expect("PNEX_WORKER_BIN");
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        for (name, part) in [("partners", "_Partenaires_"), ("sheets", "_Standard_")] {
            let (_, d) = call(
                &server,
                "POST",
                "/api/v1/datasets",
                &env.alice,
                org,
                Some(json!({ "name": name })),
            )
            .await;
            let res = server
                .post(&format!(
                    "/api/v1/datasets/{}/transactions/csv",
                    d["id"].as_str().unwrap()
                ))
                .add_header("Authorization", format!("Bearer {}", env.alice))
                .add_header("X-Org-Id", org.to_string())
                .bytes(file(&dir, part).into())
                .await;
            assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
        }
        let document = common::sql_pipeline(
            "active_partners",
            &[("p", "partners"), ("s", "sheets")],
            "SELECT p.Numero_Fiche AS code, left(digits(p.Siret_Partenaire), 9) AS siren, \
             p.Habilitation_Partenaire AS scope \
             FROM p JOIN s ON p.Numero_Fiche = s.Numero_Fiche WHERE s.Actif = 'ACTIVE'",
        );
        let (s, p) = call(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            Some(json!({ "name": "france competences", "document": document })),
        )
        .await;
        assert_eq!(s, 201, "{p}");
        let runs = format!("/api/v1/pipelines/{}/runs", p["id"].as_str().unwrap());
        let (s, r) = call(&server, "POST", &runs, &env.alice, org, None).await;
        assert_eq!(s, 202, "{r}");
        let run = format!("{runs}/{}", r["id"].as_str().unwrap());

        let db = std::env::var("TEST_DATABASE_URL").unwrap();
        let mut worker = std::process::Command::new(bin)
            .env("PNEX_PIPELINE_DATABASE_URL", db)
            .env("PNEX_PIPELINE_DATABASE_ROLE", "pnex_pipeline_worker")
            .env("PNEX_S3_ENDPOINT", "http://localhost:9000")
            .env("PNEX_S3_BUCKET", "pnex-test")
            .spawn()
            .unwrap();
        // The server takes the run; the worker runs its query.
        assert!(pnex_backend::services::pipelines::run_next(&ctx)
            .await
            .unwrap());
        let mut state = Value::Null;
        for _ in 0..120 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            state = call(&server, "GET", &run, &env.alice, org, None).await.1;
            if state["state"] == "done" || state["state"] == "failed" {
                break;
            }
        }
        worker.kill().unwrap();
        worker.wait().unwrap();
        assert_eq!(state["state"], "done", "{state}");

        let (_, all) = call(&server, "GET", "/api/v1/datasets", &env.alice, org, None).await;
        let out = all["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == "active_partners")
            .expect("output dataset");
        assert_eq!(out["rows"], want, "{out}");
        let id = out["id"].as_str().unwrap();
        // The server reads what the worker wrote.
        let (s, sample) = call(
            &server,
            "GET",
            &format!("/api/v1/datasets/{id}/sample?limit=3"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(s, 200, "{sample}");
        assert_eq!(sample["columns"], json!(["code", "siren", "scope"]));
        assert_eq!(sample["rows"].as_array().unwrap().len(), 3);
        assert_eq!(sample["rows"][0][1].as_str().unwrap().len(), 9);
        let (_, l) = call(
            &server,
            "GET",
            &format!("/api/v1/datasets/{id}/lineage"),
            &env.alice,
            org,
            None,
        )
        .await;
        let names: Vec<&str> = l["upstream"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["dataset_name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["partners", "sheets"], "{l}");
        assert_eq!(l["stale"], false);
    })
    .await;
}

/// D934: the server takes a queued run of an org's own pipeline and plays
/// it; its table is written and the run says so. A member who lost a
/// right its writes need sees the run refused when it starts (R2).
#[tokio::test]
#[serial]
async fn an_org_pipeline_runs_on_the_server() {
    with_app(|server, env, ctx| async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().route("/a.csv", axum::routing::get(|| async { "n\n1\n2\n" }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("data.example.io", &base);

        let org = personal_org(&server, &env.alice).await;
        let (s, p) = call(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            Some(json!({ "name": "numbers", "document": tested(2) })),
        )
        .await;
        assert_eq!(s, 201, "{p}");
        let runs = format!("/api/v1/pipelines/{}/runs", p["id"].as_str().unwrap());
        let (s, r) = call(&server, "POST", &runs, &env.alice, org, None).await;
        assert_eq!(s, 202, "{r}");
        assert!(pnex_backend::services::pipelines::run_next(&ctx)
            .await
            .unwrap());
        let run = format!("{runs}/{}", r["id"].as_str().unwrap());
        let (_, done) = call(&server, "GET", &run, &env.alice, org, None).await;
        assert_eq!(done["state"], "done", "{done}");
        let (_, all) = call(&server, "GET", "/api/v1/datasets", &env.alice, org, None).await;
        let out = all["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == "out")
            .expect("its table");
        assert_eq!(out["rows"], 2, "{out}");

        // The starter lost the right to write tables before the run started.
        let (s, r) = call(&server, "POST", &runs, &env.alice, org, None).await;
        assert_eq!(s, 202, "{r}");
        sea_orm::ConnectionTrait::execute_unprepared(
            &ctx.db,
            &format!("UPDATE organization_members SET role = 'viewer' WHERE org_id = {org}"),
        )
        .await
        .unwrap();
        assert!(pnex_backend::services::pipelines::run_next(&ctx)
            .await
            .unwrap());
        let (_, refused) = call(
            &server,
            "GET",
            &format!("{runs}/{}", r["id"].as_str().unwrap()),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(refused["state"], "failed", "{refused}");
        assert_eq!(refused["code"], "access-denied", "{refused}");
    })
    .await;
}

/// Q-PE2: an org's pipeline navigates; its row resumes with the extracts
/// under the rights its starter still holds (R2).
#[tokio::test]
#[serial]
async fn an_org_pipeline_browses_and_resumes_under_its_starters_rights() {
    with_app(|server, env, ctx| async move {
        use sea_orm::ConnectionTrait;
        let org = personal_org(&server, &env.alice).await;
        let document = "key: b\nhosts: [www.example.org]\nsteps:\n  - enumerate: {as: p, track: true, cross: [{as: url, objects: {type: person, property: url}}]}\n  - browse: {as: page, for_each: p, site: www.example.org, steps: [{open: \"{{url}}\"}, {extract: {all_text: true, as: profile}}]}\n  - write: {from: page, table: {name: Pages}}\n";
        let (s, p) = call(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            Some(json!({ "name": "pages", "document": document })),
        )
        .await;
        assert_eq!(s, 201, "{p}");
        let id = p["id"].as_str().unwrap().to_string();
        let alice: i64 = ctx
            .db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT user_id FROM organization_members WHERE org_id = {org}"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "user_id")
            .unwrap();
        let waiting = |item: &str| {
            format!(
                "INSERT INTO pipeline_items (org_id, pipeline, item, state, args, updated_at) \
                 VALUES ({org}, '{id}', '{item}', 'waiting', '{{\"row\": {{\"url\": \"https://www.example.org/{item}\"}}}}', now())"
            )
        };
        let state = |item: &'static str| {
            let (db, id) = (ctx.db.clone(), id.clone());
            async move {
                let r = db
                    .query_one_raw(sea_orm::Statement::from_string(
                        sea_orm::DatabaseBackend::Postgres,
                        format!("SELECT state, code FROM pipeline_items WHERE org_id = {org} AND pipeline = '{id}' AND item = '{item}'"),
                    ))
                    .await
                    .unwrap()
                    .unwrap();
                (
                    r.try_get::<String>("", "state").unwrap(),
                    r.try_get::<Option<String>>("", "code").unwrap(),
                )
            }
        };
        use pnex_backend::services::pipeline_engine::store::resume_row;
        let text = || Some(vec![("profile".to_string(), "Hello".to_string())]);

        ctx.db.execute_unprepared(&waiting("a")).await.unwrap();
        resume_row(&ctx, org, &id, "a", Some(alice), text()).await.unwrap();
        assert_eq!(state("a").await.0, "done");
        let (_, all) = call(&server, "GET", "/api/v1/datasets", &env.alice, org, None).await;
        let pages = all["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == "Pages")
            .expect("its table");
        assert_eq!(pages["rows"], 1, "{pages}");

        // The starter lost their rights while the page was read.
        ctx.db.execute_unprepared(&waiting("b")).await.unwrap();
        ctx.db
            .execute_unprepared(&format!(
                "UPDATE organization_members SET role = 'viewer' WHERE org_id = {org}"
            ))
            .await
            .unwrap();
        resume_row(&ctx, org, &id, "b", Some(alice), text()).await.unwrap();
        assert_eq!(state("b").await, ("failed".into(), Some("access-denied".into())));
    })
    .await;
}

/// A probe reads a draft up to a step on live sources and keeps nothing
/// (D944): its writes are left out, an unknown step or a navigation refused.
#[tokio::test]
#[serial]
async fn a_probe_reads_up_to_a_step_and_writes_nothing() {
    with_app(|server, env, ctx| async move {
        serve_numbers().await;
        let org = personal_org(&server, &env.alice).await;
        let doc = "key: p\nhosts: [data.example.io]\nsteps:\n  - fetch: {as: page, url: \"https://data.example.io/a.csv\"}\n  - read: {as: rows, from: page, format: csv}\n  - write: {from: rows, table: {name: probed}}\n";
        let probe = |step: &str| json!({ "document": doc, "step": step });
        let (s, r) = call(&server, "POST", "/api/v1/pipelines/validate", &env.alice, org, Some(json!({ "document": doc }))).await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(r["probes"], json!(["page", "rows"]));
        let (s, r) = call(&server, "POST", "/api/v1/pipelines/probe", &env.alice, org, Some(probe("rows"))).await;
        assert_eq!(s, 200, "{r}");
        let steps: Vec<&str> = r["steps"].as_array().unwrap().iter().map(|x| x["step"].as_str().unwrap()).collect();
        assert_eq!(steps, ["fetch", "read"]);
        assert_eq!(r["sample"], json!([{ "n": "1" }, { "n": "2" }]));

        let (s, r) = call(&server, "POST", "/api/v1/pipelines/probe", &env.alice, org, Some(probe("page"))).await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(r["sample"][0]["file"], "n\n1\n2\n");

        let (s, r) = call(&server, "POST", "/api/v1/pipelines/probe", &env.alice, org, Some(probe("nope"))).await;
        assert_eq!(s, 400, "{r}");
        assert!(r.to_string().contains("step"), "{r}");
        let n = sql(&ctx, "SELECT name FROM datasets WHERE org_id = $1 AND name = 'probed'", vec![org.into()]).await;
        assert!(n.is_empty(), "a probe wrote: {n:?}");
    })
    .await;
}

/// A `call` step without a pack names a Starlark function of the org, at its
/// current version (D934); another org's function of that name is not seen.
#[tokio::test]
#[serial]
async fn an_org_pipeline_calls_a_function_of_the_org() {
    with_app(|server, env, ctx| async move {
        use pnex_backend::services::{pipeline_engine::store::own_functions, pipelines::checked};
        let org = personal_org(&server, &env.alice).await;
        let other = personal_org(&server, &env.bob).await;
        let doc = checked(
            "key: p\nhosts: [data.example.io]\nsteps:\n  - fetch: {as: page, url: \"https://data.example.io/a.csv\"}\n  - read: {as: rows, from: page, format: csv}\n  - call: {as: kept, from: rows, function: keep_two}\n  - write: {from: kept, table: {name: out}}\n",
        )
        .unwrap();
        assert!(own_functions(&ctx.db, org, &doc).await.unwrap().is_empty());

        let code = "def handle(rows):\n    return rows[:2]\n";
        let (s, f) = call(
            &server,
            "POST",
            "/api/v1/functions",
            &env.alice,
            org,
            Some(json!({ "name": "keep_two", "language": "starlark", "code": code })),
        )
        .await;
        assert_eq!(s, 201, "{f}");
        let found = own_functions(&ctx.db, org, &doc).await.unwrap();
        use pnex_core::FunctionLanguage;
        let starlark = (FunctionLanguage::Starlark, code.to_string());
        assert_eq!(found.get("keep_two"), Some(&starlark));

        let code = "function handle(rows) return { rows[1] } end";
        let (s, f) = call(
            &server,
            "POST",
            "/api/v1/functions",
            &env.alice,
            org,
            Some(json!({ "name": "keep_one", "language": "luau", "code": code })),
        )
        .await;
        assert_eq!(s, 201, "{f}");
        let mut luau_doc = doc.clone();
        if let Some(pnex_core::pipeline::Step::Call(c)) = luau_doc.steps.get_mut(2) {
            c.function = "keep_one".into();
        }
        let found = own_functions(&ctx.db, org, &luau_doc).await.unwrap();
        let luau = (FunctionLanguage::Luau, code.to_string());
        assert_eq!(found.get("keep_one"), Some(&luau));
        assert!(own_functions(&ctx.db, other, &doc).await.unwrap().is_empty());
    })
    .await;
}

/// D1050: an org pipeline writes objects as an import synced them. An edit made by
/// hand survives until the source changes that value; `snapshot` closes what the
/// rows no longer hold, unless that is more than 20 % of what the step holds; the
/// version's author must still be able to write objects.
#[tokio::test]
#[serial]
async fn an_org_pipeline_writes_objects_against_its_kept_base() {
    with_app(|server, env, ctx| async move {
        use std::sync::{Arc, Mutex};
        let csv = Arc::new(Mutex::new(String::new()));
        let served = csv.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().route(
            "/v.csv",
            axum::routing::get(move || {
                let served = served.clone();
                async move { served.lock().unwrap().clone() }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("data.example.io", &base);

        let org = personal_org(&server, &env.alice).await;
        let (s, e) = call(
            &server,
            "POST",
            "/api/v1/ontology/types",
            &env.alice,
            org,
            Some(json!({ "def": {
                "key": "vault", "name": "Vault",
                "properties": [
                    { "key": "code", "name": "Code", "kind": "text", "unique": true },
                    { "key": "label", "name": "Label", "kind": "text" }
                ]
            } })),
        )
        .await;
        assert_eq!(s, 201, "{e}");
        let document = "key: vaults\nhosts: [data.example.io]\nsteps:\n  - fetch: {as: page, url: \"https://data.example.io/v.csv\"}\n  - read: {as: rows, from: page, format: csv}\n  - write:\n      from: rows\n      objects:\n        snapshot: true\n        objects:\n          - {as: v, type: vault, key: code, close_missing: true, properties: {code: {from: code}, label: {from: label}}}\n";
        let (s, p) = call(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            Some(json!({ "name": "vaults", "document": document })),
        )
        .await;
        assert_eq!(s, 201, "{p}");
        let id = p["id"].as_str().unwrap().to_string();
        let runs = format!("/api/v1/pipelines/{id}/runs");
        let run = |source: &'static str| {
            let (server, ctx, runs, alice, csv) = (&server, &ctx, &runs, &env.alice, &csv);
            async move {
                *csv.lock().unwrap() = source.to_string();
                let (s, r) = call(server, "POST", runs, alice, org, None).await;
                assert_eq!(s, 202, "{r}");
                assert!(pnex_backend::services::pipelines::run_next(ctx).await.unwrap());
                let path = format!("{runs}/{}", r["id"].as_str().unwrap());
                call(server, "GET", &path, alice, org, None).await.1
            }
        };
        let label = |code: &'static str| {
            let ctx = &ctx;
            async move {
                sql(
                    ctx,
                    "SELECT properties ->> 'label', (valid_to IS NULL)::text FROM objects \
                     WHERE org_id = $1 AND type_key = 'vault' AND properties ->> 'code' = $2",
                    vec![org.into(), code.into()],
                )
                .await
                .first()
                .cloned()
                .unwrap_or(Value::Null)
            }
        };

        let done = run("code,label\nA1,one\nA2,two\nA3,three\nA4,four\nA5,five\n").await;
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(label("A2").await, json!(["two", "true"]));

        // A probe counts what the step would write against the kept base, and writes nothing.
        *csv.lock().unwrap() = "code,label\nA1,one\nA2,deux\nA3,three\nA4,four\nA5,five\nA6,six\n".into();
        let (s, p) = call(&server, "POST", "/api/v1/pipelines/probe", &env.alice, org,
            Some(json!({ "document": document, "step": "rows", "pipeline_id": id }))).await;
        assert_eq!(s, 200, "{p}");
        let c = &p["objects"]["counts"];
        assert_eq!((c["created"].clone(), c["updated"].clone(), c["closed"].clone()), (json!(1), json!(1), json!(0)), "{p}");
        assert_eq!(label("A2").await, json!(["two", "true"]), "nothing written");
        assert!(label("A6").await.is_null(), "nothing written");

        // A1 edited by hand; the source changes A2 only and drops A5 (1 of 5).
        sql(
            &ctx,
            "UPDATE objects SET properties = properties || '{\"label\": \"mine\"}', \
             version = version + 1 WHERE org_id = $1 AND properties ->> 'code' = 'A1'",
            vec![org.into()],
        )
        .await;
        let done = run("code,label\nA1,one\nA2,deux\nA3,three\nA4,four\n").await;
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(label("A1").await, json!(["mine", "true"]), "the edit survives");
        assert_eq!(label("A2").await, json!(["deux", "true"]));
        assert_eq!(label("A5").await, json!(["five", "false"]), "closed");

        // The source changes A1: its new value wins over the edit.
        let done = run("code,label\nA1,uno\nA2,deux\nA3,three\nA4,four\n").await;
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(label("A1").await, json!(["uno", "true"]));

        // Three of four gone at once: refused, nothing closed.
        let refused = run("code,label\nA1,uno\n").await;
        assert_eq!(refused["state"], "failed", "{refused}");
        assert_eq!(refused["code"], "ingest-suspicious-closures", "{refused}");
        assert_eq!(label("A4").await, json!(["four", "true"]));

        // The version's author is gone: its writes stop.
        sql(
            &ctx,
            "UPDATE pipeline_versions SET source_ref = 'unknown' WHERE pipeline_id = $1::uuid",
            vec![id.clone().into()],
        )
        .await;
        let refused = run("code,label\nA1,uno\nA2,dos\nA3,three\nA4,four\n").await;
        assert_eq!(refused["state"], "failed", "{refused}");
        assert_eq!(refused["code"], "ontology-write-forbidden", "{refused}");
        assert_eq!(label("A2").await, json!(["deux", "true"]));
    })
    .await;
}

/// D1050: the install of a pack copies its file import into an org pipeline that reads the
/// Table named after it and writes objects on a pack's role; an upgrade
/// replaces the copy the org left as is, never the one it edited (D424).
#[tokio::test]
#[serial]
async fn a_pack_copies_its_imports_into_org_pipelines() {
    with_app(|server, env, ctx| async move {
        use pnex_backend::services::ontology::{imports::install_copies, packs::shipped};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().route(
            "/list.csv",
            axum::routing::get(|| async {
                "list,name,company,email\nFair,Ann Lee,Acme,ann@acme.test\nFair,Bo Kim,Beta,bo@beta.test\n"
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("data.example.io", &base);

        let org = personal_org(&server, &env.alice).await;
        let path = "/api/v1/ontology/packs/prospecting_b2b/install";
        let (s, e) = call(&server, "POST", path, &env.alice, org, None).await;
        assert_eq!(s, 200, "{e}");
        let pack = shipped().into_iter().find(|p| p.key == "prospecting_b2b").unwrap();
        let name = "Trade show or association list (file)";
        let row = sql(
            &ctx,
            "SELECT p.id::text, p.pack, v.source_ref FROM pipelines p \
             JOIN pipeline_versions v ON v.pipeline_id = p.id WHERE p.org_id = $1 AND p.name = $2",
            vec![org.into(), name.into()],
        )
        .await;
        assert_eq!(row[0][1], "prospecting_b2b");
        assert!(row[0][2].as_str().unwrap_or_default().starts_with("pack:prospecting_b2b@"), "written by the pack: {row:?}");
        let id = row[0][0].as_str().unwrap().to_string();

        // The member sends the file into the Table named after the import;
        // the copy reads it through the worker.
        let feed = format!(
            "key: feed\nhosts: [data.example.io]\nsteps:\n  - fetch: {{as: page, url: \"https://data.example.io/list.csv\"}}\n  - read: {{as: rows, from: page, format: csv}}\n  - write: {{from: rows, table: {{name: \"{name}\", replace: true}}}}\n"
        );
        let (s, f) = call(&server, "POST", "/api/v1/pipelines", &env.alice, org,
            Some(json!({ "name": "feed", "document": feed }))).await;
        assert_eq!(s, 201, "{f}");
        for p in [f["id"].as_str().unwrap(), &id] {
            let runs = format!("/api/v1/pipelines/{p}/runs");
            let (s, r) = call(&server, "POST", &runs, &env.alice, org, None).await;
            assert_eq!(s, 202, "{r}");
            assert!(pnex_backend::services::pipelines::run_next(&ctx).await.unwrap());
            let done = call(&server, "GET", &format!("{runs}/{}", r["id"].as_str().unwrap()), &env.alice, org, None).await.1;
            assert_eq!(done["state"], "done", "{done}");
        }
        let n = sql(&ctx, "SELECT count(*)::text FROM objects WHERE org_id = $1 AND type_key = 'list_contact'",
            vec![org.into()]).await;
        assert_eq!(n[0][0], "2");

        let document = |ctx: &loco_rs::app::AppContext| {
            let (ctx, id) = (ctx.clone(), id.clone());
            async move {
                sql(&ctx, "SELECT document, version::text FROM pipelines WHERE id = $1::uuid", vec![id.into()]).await[0].clone()
            }
        };
        // Left as is, an older copy follows the pack.
        sql(&ctx, "UPDATE pipelines SET document = 'old', pack_written = '{\"written\": \"old\"}' WHERE id = $1::uuid",
            vec![id.clone().into()]).await;
        install_copies(&ctx.db, org, &pack, &[]).await.unwrap();
        let now = document(&ctx).await;
        assert_ne!(now[0], "old");
        assert_eq!(now[1], "2");

        // Edited by the org: kept, unless the upgrade takes it.
        let edited = now[0].as_str().unwrap().replace(name, "My list");
        let (s, e) = call(&server, "PUT", &format!("/api/v1/pipelines/{id}"), &env.alice, org,
            Some(json!({ "document": edited, "expected_version": 2 }))).await;
        assert_eq!(s, 200, "{e}");
        install_copies(&ctx.db, org, &pack, &[]).await.unwrap();
        assert_eq!(document(&ctx).await[0], edited.as_str());
        install_copies(&ctx.db, org, &pack, &[name.to_string()]).await.unwrap();
        assert_eq!(document(&ctx).await[0], now[0]);
    })
    .await;
}

/// Serves `a.csv` for `data.example.io`, so a `tested` pipeline runs.
async fn serve_numbers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().route("/a.csv", axum::routing::get(|| async { "n\n1\n2\n" }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    pnex_backend::services::pipeline_engine::store::route_for_tests("data.example.io", &base);
}

/// A pipeline of the org named `name`: its id.
async fn numbers(server: &axum_test::TestServer, token: &str, org: i64, name: &str) -> String {
    let (s, p) = call(
        server,
        "POST",
        "/api/v1/pipelines",
        token,
        org,
        Some(json!({ "name": name, "document": tested(2) })),
    )
    .await;
    assert_eq!(s, 201, "{p}");
    p["id"].as_str().unwrap().to_string()
}

async fn sql(ctx: &loco_rs::app::AppContext, q: &str, values: Vec<sea_orm::Value>) -> Vec<Value> {
    use sea_orm::{ConnectionTrait, Statement};
    ctx.db
        .query_all_raw(Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            q,
            values,
        ))
        .await
        .unwrap()
        .iter()
        .map(|r| {
            Value::Array(
                (0..r.column_names().len())
                    .map(|i| {
                        r.try_get_by_index::<Option<String>>(i)
                            .map(|v| v.map_or(Value::Null, Value::String))
                            .unwrap_or(Value::Null)
                    })
                    .collect(),
            )
        })
        .collect()
}

/// Queues a run of `id` straight in the table: its id.
async fn queued(ctx: &loco_rs::app::AppContext, org: i64, id: &str, extra: &str) -> String {
    let rows = sql(
        ctx,
        &format!(
            "INSERT INTO pipeline_jobs (org_id, pipeline_id, version, trigger{}) \
             SELECT $1, $2::uuid, 1, 'manual'{} RETURNING id::text",
            if extra.is_empty() {
                ""
            } else {
                ", state, attempts, heartbeat_at, started_at"
            },
            if extra.is_empty() {
                String::new()
            } else {
                format!(", {extra}")
            },
        ),
        vec![org.into(), id.into()],
    )
    .await;
    rows[0][0].as_str().unwrap().to_string()
}

async fn job_state(ctx: &loco_rs::app::AppContext, job: &str) -> (String, Option<String>) {
    let rows = sql(
        ctx,
        "SELECT state, code FROM pipeline_jobs WHERE id = $1::uuid",
        vec![job.into()],
    )
    .await;
    (
        rows[0][0].as_str().unwrap().to_string(),
        rows[0][1].as_str().map(str::to_string),
    )
}

/// A run that finds no room goes back to the queue, and stays when another worker takes
/// it again at once: a trigger plays that worker, at the worst moment each time.
#[tokio::test]
#[serial]
async fn a_run_without_room_is_never_lost() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let id = numbers(&server, &env.alice, org, "full").await;
        sql(
            &ctx,
            "INSERT INTO pipeline_runs (id, org_id, pipeline, version, state, started_at, heartbeat_at) \
             VALUES (gen_random_uuid(), $1, $2, '1', 'running', now(), now())",
            vec![org.into(), id.clone().into()],
        )
        .await;
        let job = queued(&ctx, org, &id, "").await;
        sql(
            &ctx,
            "CREATE OR REPLACE FUNCTION test_take_again() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
               UPDATE pipeline_jobs SET state = 'running', attempts = attempts + 1 WHERE id = NEW.id; \
               RETURN NULL; END $$",
            vec![],
        )
        .await;
        sql(
            &ctx,
            &format!(
                "CREATE OR REPLACE TRIGGER test_take_again AFTER UPDATE ON pipeline_jobs FOR EACH ROW \
                 WHEN (NEW.id = '{job}' AND OLD.state = 'running' AND NEW.state = 'queued') \
                 EXECUTE FUNCTION test_take_again()"
            ),
            vec![],
        )
        .await;
        let ran = pnex_backend::services::pipelines::run_next(&ctx).await.unwrap();
        sql(&ctx, "DROP FUNCTION test_take_again CASCADE", vec![]).await;
        assert!(!ran, "there was room");
        let left = sql(&ctx, "SELECT state FROM pipeline_jobs WHERE id = $1::uuid", vec![job.into()]).await;
        assert_eq!(left, [json!(["running"])]);
    })
    .await;
}

/// The org that waited most goes first, whatever one org has queued; a run
/// that took two servers down fails, one that took one is tried again.
#[tokio::test]
#[serial]
async fn the_run_queue_is_fair_and_gives_up_on_a_run_that_kills() {
    with_app(|server, env, ctx| async move {
        use pnex_backend::services::pipelines::run_next;
        serve_numbers().await;
        let busy = personal_org(&server, &env.alice).await;
        let quiet = personal_org(&server, &env.bob).await;
        let first = numbers(&server, &env.alice, busy, "first").await;
        queued(&ctx, busy, &first, "").await;
        assert!(run_next(&ctx).await.unwrap());
        let busy_job = queued(&ctx, busy, &first, "").await;
        let theirs = numbers(&server, &env.bob, quiet, "theirs").await;
        let quiet_job = queued(&ctx, quiet, &theirs, "").await;
        assert!(run_next(&ctx).await.unwrap());
        assert_eq!(job_state(&ctx, &quiet_job).await.0, "done");
        assert_eq!(job_state(&ctx, &busy_job).await.0, "queued");
        assert!(run_next(&ctx).await.unwrap());

        let dead = "'running', 2, now() - interval '12 minutes', now()";
        let twice = queued(&ctx, busy, &first, dead).await;
        run_next(&ctx).await.unwrap();
        assert_eq!(
            job_state(&ctx, &twice).await,
            (
                "failed".to_string(),
                Some("pipeline-worker-lost".to_string())
            )
        );
        let once = queued(
            &ctx,
            busy,
            &first,
            "'running', 1, now() - interval '12 minutes', now()",
        )
        .await;
        assert!(run_next(&ctx).await.unwrap(), "the run is tried again");
        assert_eq!(job_state(&ctx, &once).await.0, "done");

        // Audit 2026-12-05 #1: a dead run whose pipeline has a run queued
        // already fails, and the queue keeps moving.
        let sibling = queued(&ctx, busy, &first, "").await;
        let blocked = queued(
            &ctx,
            busy,
            &first,
            "'running', 1, now() - interval '12 minutes', now()",
        )
        .await;
        assert!(run_next(&ctx).await.unwrap(), "the queue still moves");
        assert_eq!(job_state(&ctx, &sibling).await.0, "done");

        // Audit #12: finished jobs past the retention are purged; a failed
        // one whose notice is not sent yet stays.
        sql(&ctx, "UPDATE pipeline_jobs SET finished_at = now() - interval '400 days' WHERE id IN ($1::uuid, $2::uuid)", vec![sibling.clone().into(), twice.clone().into()]).await;
        sql(&ctx, "UPDATE pipeline_jobs SET notified_at = NULL WHERE id = $1::uuid", vec![twice.clone().into()]).await;
        pnex_backend::services::pipeline_engine::observe::purge(&ctx.db).await.unwrap();
        let left = sql(&ctx, "SELECT id::text FROM pipeline_jobs WHERE id IN ($1::uuid, $2::uuid)", vec![sibling.clone().into(), twice.clone().into()]).await;
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(left[0][0].as_str(), Some(twice.as_str()));
        assert_eq!(
            job_state(&ctx, &blocked).await,
            (
                "failed".to_string(),
                Some("pipeline-worker-lost".to_string())
            )
        );
    })
    .await;
}

/// A pending erasure holds the org's runs back until it is done.
#[tokio::test]
#[serial]
async fn a_pending_erasure_holds_the_runs_of_the_org() {
    with_app(|server, env, ctx| async move {
        use pnex_backend::services::pipelines::run_next;
        serve_numbers().await;
        let org = personal_org(&server, &env.alice).await;
        let id = numbers(&server, &env.alice, org, "numbers").await;
        queued(&ctx, org, &id, "").await;
        assert!(run_next(&ctx).await.unwrap());
        sql(
            &ctx,
            "INSERT INTO dataset_erasures (org_id, dataset_id, column_name, value, type_key) \
             SELECT $1, id, 'n', 'v', 't' FROM datasets WHERE org_id = $1 AND name = 'out'",
            vec![org.into()],
        )
        .await;
        let job = queued(&ctx, org, &id, "").await;
        assert!(
            !run_next(&ctx).await.unwrap(),
            "a run started over a pending erasure"
        );
        sql(
            &ctx,
            "UPDATE dataset_erasures SET done_at = now() WHERE org_id = $1",
            vec![org.into()],
        )
        .await;
        assert!(run_next(&ctx).await.unwrap());
        assert_eq!(job_state(&ctx, &job).await.0, "done");
    })
    .await;
}
