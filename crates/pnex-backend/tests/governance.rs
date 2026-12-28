//! Data governance (governance.md D798–D803): a marked table reads only with a
//! clearance for each marking, owner included; what is computed from it inherits
//! its markings; clearances end on revocation; declassification needs a reason.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL) and the compose `rustfs` service.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::ontology::proposals;
use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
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
        "DELETE" => server.delete(path),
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
async fn a_marked_table_reads_only_with_a_clearance() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let bob_own = personal_org(&server, &env.bob).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let (a, b) = (env.alice.as_str(), env.bob.as_str());
        let staff = table(&server, a, org, "staff").await;
        let sample = format!("/api/v1/datasets/{staff}/sample");

        let (s, m) = call(&server, a, org, "POST", "/api/v1/governance/markings",
            Some(json!({ "key": "hr", "name": "HR" }))).await;
        assert_eq!(s, 201, "{m}");
        // One key, one name per org (case aside): pick lists stay unambiguous.
        let (s, e) = call(&server, a, org, "POST", "/api/v1/governance/markings",
            Some(json!({ "key": "hr", "name": "Other" }))).await;
        assert_eq!((s, e["error"].as_str()), (409, Some("marking-key-taken")), "{e}");
        let (s, e) = call(&server, a, org, "POST", "/api/v1/governance/markings",
            Some(json!({ "key": "hr2", "name": "hr" }))).await;
        assert_eq!((s, e["error"].as_str()), (409, Some("marking-name-taken")), "{e}");
        let (s, _) = call(&server, b, org, "POST", "/api/v1/governance/markings",
            Some(json!({ "key": "x", "name": "X" }))).await;
        assert_eq!(s, 403, "a member does not set markings");
        let (s, d) = call(&server, a, org, "POST", &format!("/api/v1/datasets/{staff}/markings"),
            Some(json!({ "markings": ["hr"] }))).await;
        assert_eq!((s, d["markings"].clone()), (200, json!(["hr"])), "{d}");

        // Nobody reads it without a clearance, the owner neither.
        for t in [a, b] {
            let (s, e) = call(&server, t, org, "GET", &sample, None).await;
            assert_eq!((s, e["error"].as_str()), (403, Some("marking-required")), "{e}");
            assert_eq!(e["errors"]["args"]["markings"], json!(["hr"]), "{e}");
        }
        let (s, _) = call(&server, b, org, "GET", &format!("/api/v1/datasets/{staff}/profile"), None).await;
        assert_eq!(s, 403);
        // Its labels need the clearance too, and a label never reveals it (D218).
        let labels = format!("/api/v1/resources/dataset/{staff}/labels");
        for (t, method, body) in [(b, "GET", None), (a, "PUT", Some(json!({"labels": {"pay": null}})))] {
            let (s, e) = call(&server, t, org, method, &labels, body).await;
            assert_eq!((s, e["error"].as_str()), (403, Some("marking-required")), "{e}");
        }
        sql(&ctx.db, &format!("INSERT INTO resource_labels (org_id, resource_kind, resource_id, labels) VALUES ({org}, 'dataset', '{staff}', '{{\"pay\": null}}')")).await;
        let (_, l) = call(&server, b, org, "GET", "/api/v1/datasets?label=pay", None).await;
        assert_eq!(l["count"], 0, "{l}");
        // Its name and columns stay visible; markings are listed to anyone.
        let (s, d) = call(&server, b, org, "GET", &format!("/api/v1/datasets/{staff}"), None).await;
        assert_eq!((s, d["markings"].clone()), (200, json!(["hr"])));
        let (s, l) = call(&server, b, org, "GET", "/api/v1/governance/markings", None).await;
        assert_eq!((s, l["results"][0]["uses"].as_i64()), (200, Some(1)), "{l}");

        // A clearance for a purpose: bob reads; a stranger cannot be cleared.
        let bob_id: i64 = sql(&ctx.db, "SELECT id FROM users WHERE email = 'bob@example.com'").await[0]
            .try_get("", "id").unwrap();
        let (s, e) = call(&server, a, org, "POST", "/api/v1/governance/clearances",
            Some(json!({ "user_id": 999_999, "marking_key": "hr", "purpose": "payroll", "days": 30 }))).await;
        assert_eq!(s, 400, "{e}");
        let (s, c) = call(&server, a, org, "POST", "/api/v1/governance/clearances",
            Some(json!({ "user_id": bob_id, "marking_key": "hr", "purpose": "payroll 2026", "days": 30 }))).await;
        assert_eq!((s, c["active"].as_bool()), (201, Some(true)), "{c}");
        let (s, r) = call(&server, b, org, "GET", &sample, None).await;
        assert_eq!(s, 200, "{r}");
        assert!(r.to_string().contains("Ada"), "{r}");

        // From another org, the id names nothing: no marking leaks.
        let (s, e) = call(&server, b, bob_own, "GET", &sample, None).await;
        assert_eq!(s, 404, "{e}");

        // What a run computes from it inherits the marking (trigger on lineage).
        let derived = table(&server, a, org, "payroll").await;
        let p = sql(&ctx.db, &format!(
            "INSERT INTO pipelines (org_id, name, document) VALUES ({org}, 'p', '') RETURNING id")).await[0]
            .try_get::<uuid::Uuid>("", "id").unwrap();
        let tx = |d: &str| format!(
            "(SELECT id FROM dataset_transactions WHERE dataset_id = '{d}' AND state = 'committed' LIMIT 1)");
        sql(&ctx.db, &format!(
            "INSERT INTO dataset_transaction_inputs (transaction_id, input_transaction_id, pipeline_id, pipeline_version) \
             VALUES ({}, {}, '{p}', 1)", tx(&derived), tx(&staff))).await;
        let (_, d) = call(&server, a, org, "GET", &format!("/api/v1/datasets/{derived}"), None).await;
        assert_eq!(d["markings"], json!(["hr"]), "{d}");

        // Declassified only with a reason; a used marking is not deleted.
        let declassify = format!("/api/v1/datasets/{derived}/declassify");
        let (s, _) = call(&server, a, org, "POST", &declassify,
            Some(json!({ "marking": "hr", "justification": "no" }))).await;
        assert_eq!(s, 400);
        let (s, d) = call(&server, a, org, "POST", &declassify,
            Some(json!({ "marking": "hr", "justification": "salaries replaced by bands" }))).await;
        assert_eq!((s, d["markings"].clone()), (200, json!([])), "{d}");
        let mid = m["id"].as_str().unwrap();
        let (s, e) = call(&server, a, org, "DELETE", &format!("/api/v1/governance/markings/{mid}"), None).await;
        assert_eq!((s, e["error"].as_str()), (409, Some("marking-in-use")), "{e}");

        // Revoked: bob is refused again at once.
        let cid = c["id"].as_str().unwrap();
        let (s, _) = call(&server, a, org, "POST", &format!("/api/v1/governance/clearances/{cid}/revoke"), None).await;
        assert_eq!(s, 204);
        let (s, _) = call(&server, b, org, "GET", &sample, None).await;
        assert_eq!(s, 403);
        let (_, list) = call(&server, a, org, "GET", "/api/v1/governance/clearances", None).await;
        assert_eq!(list["results"][0]["active"], false, "{list}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_marked_object_is_masked_and_cannot_be_written() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let (a, b) = (env.alice.as_str(), env.bob.as_str());
        let (s, t) = call(&server, a, org, "POST", "/api/v1/ontology/types", Some(json!({
            "def": { "key": "employee", "name": "Employee",
                     "properties": [{ "key": "salary", "name": "Salary", "kind": "text", "max_len": 16 }] } }))).await;
        assert_eq!(s, 201, "{t}");
        let mk = |title: &str, salary: &str| json!({ "type_key": "employee", "title": title,
                                                    "properties": { "salary": salary } });
        let (_, ada) = call(&server, a, org, "POST", "/api/v1/ontology/objects", Some(mk("Ada", "5000"))).await;
        let (_, joe) = call(&server, a, org, "POST", "/api/v1/ontology/objects", Some(mk("Joe", "3000"))).await;
        let ada_id = ada["id"].as_str().unwrap().to_string();
        // One person in two records: the link must not answer for the marked one.
        let (s, l) = call(&server, a, org, "POST", "/api/v1/ontology/links", Some(json!({
            "link_type": "same_as", "source_id": ada_id, "target_id": joe["id"],
            "attributes": { "reason": "same badge" } }))).await;
        assert_eq!(s, 201, "{l}");
        call(&server, a, org, "POST", "/api/v1/governance/markings",
            Some(json!({ "key": "hr", "name": "HR" }))).await;
        let (s, m) = call(&server, a, org, "POST", &format!("/api/v1/ontology/objects/{ada_id}/markings"),
            Some(json!({ "markings": ["hr"] }))).await;
        assert_eq!((s, m["markings"].clone()), (200, json!(["hr"])), "{m}");

        // Masked whole for everyone not cleared, owner included.
        let one = format!("/api/v1/ontology/objects/{ada_id}");
        for t in [a, b] {
            let (s, o) = call(&server, t, org, "GET", &one, None).await;
            assert_eq!(s, 200, "{o}");
            assert!(o["title"].as_str().unwrap().starts_with("••••"), "{o}");
            assert!(o["properties"].as_object().unwrap().is_empty(), "{o}");
        }
        // A query neither lists it nor counts it: a filter on salary would tell.
        let (s, q) = call(&server, b, org, "POST", "/api/v1/ontology/query",
            Some(json!({ "type_key": "employee" }))).await;
        assert_eq!(s, 200, "{q}");
        assert_eq!(q["count"], 1, "{q}");
        assert_eq!(q["rows"][0]["object"]["id"], joe["id"], "{q}");
        // Nor does a visible object linked to it say that a filter matched it (SEC-126).
        let same = json!([{ "link_type": "same_as" }]);
        for q in [
            json!({ "type_key": "employee", "resolve_identity": true,
                    "filters": [{ "key": "salary", "op": "eq", "value": "5000" }] }),
            json!({ "type_key": "employee", "resolve_identity": true, "text": "Ada" }),
            json!({ "type_key": "employee", "traverse": same,
                    "filters": [{ "key": "salary", "op": "eq", "value": "5000" }] }),
            json!({ "type_key": "employee", "traverse": same, "resolve_identity": true,
                    "reached": [{ "key": "salary", "op": "eq", "value": "5000" }] }),
        ] {
            let (s, r) = call(&server, b, org, "POST", "/api/v1/ontology/query", Some(q.clone())).await;
            assert_eq!((s, r["count"].as_i64()), (200, Some(0)), "{q} -> {r}");
        }
        // No write on what one cannot read.
        let (s, e) = call(&server, b, org, "DELETE", &one, None).await;
        assert_eq!((s, e["error"].as_str()), (403, Some("marking-required")), "{e}");

        // Nor does a proposal open the way: accepting it is writing the object.
        let (_, seen) = call(&server, b, org, "GET", &one, None).await;
        let base_version = seen["version"].as_i64().map(|v| v.try_into().unwrap());
        assert!(base_version.is_some(), "{seen}");
        let propose = async |kind, values: Value| {
            let input = ProposalInput {
                kind: Some(kind),
                type_key: "employee".into(),
                target_id: Some(ada_id.clone()),
                values: values.as_object().cloned().unwrap_or_default(),
                base_version,
                origin: "flow:1/n".into(),
                ..Default::default()
            };
            let id = proposals::propose(&ctx.db, org, &input).await.unwrap().unwrap();
            format!("/api/v1/proposals/{id}/decision")
        };
        let raise = propose(ProposalKind::ObjectUpdate, json!({ "salary": "6000" })).await;
        let erase = propose(ProposalKind::ObjectErase, json!({})).await;
        for (path, body) in [
            (&raise, json!({ "decision": "accept" })),
            (&raise, json!({ "decision": "accept", "values": { "salary": "1" } })),
            (&erase, json!({ "decision": "accept" })),
        ] {
            for t in [a, b] {
                let (s, e) = call(&server, t, org, "POST", path, Some(body.clone())).await;
                assert_eq!((s, e["error"].as_str()), (403, Some("marking-required")), "{e}");
            }
        }
        let (s, e) = call(&server, a, org, "POST", &erase, Some(json!({ "decision": "reject" }))).await;
        assert_eq!(s, 200, "a refusal writes nothing: {e}");

        // Cleared, bob reads it as it is.
        let bob_id: i64 = sql(&ctx.db, "SELECT id FROM users WHERE email = 'bob@example.com'").await[0]
            .try_get("", "id").unwrap();
        call(&server, a, org, "POST", "/api/v1/governance/clearances",
            Some(json!({ "user_id": bob_id, "marking_key": "hr", "purpose": "payroll", "days": 1 }))).await;
        let (_, o) = call(&server, b, org, "GET", &one, None).await;
        assert_eq!((o["title"].as_str(), o["properties"]["salary"].as_str()), (Some("Ada"), Some("5000")), "{o}");
        let (s, e) = call(&server, b, org, "POST", &raise, Some(json!({ "decision": "accept" }))).await;
        assert_eq!(s, 200, "{e}");
        let (_, q) = call(&server, b, org, "POST", "/api/v1/ontology/query",
            Some(json!({ "type_key": "employee" }))).await;
        assert_eq!(q["count"], 2, "{q}");

        // Declassified with a reason: alice reads it too.
        let (s, m) = call(&server, a, org, "POST", &format!("/api/v1/ontology/objects/{ada_id}/declassify"),
            Some(json!({ "marking": "hr", "justification": "salary moved to the payroll table" }))).await;
        assert_eq!((s, m["markings"].clone()), (200, json!([])), "{m}");
        let (_, o) = call(&server, a, org, "GET", &one, None).await;
        assert_eq!(o["title"], "Ada", "{o}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_pipeline_needs_a_cleared_starter_and_marks_what_it_writes() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let a = env.alice.as_str();
        let (s, t) = call(&server, a, org, "POST", "/api/v1/ontology/types", Some(json!({
            "def": { "key": "employee", "name": "Employee",
                     "properties": [{ "key": "code", "name": "Code", "kind": "text", "max_len": 16,
                                      "unique": true }] } }))).await;
        assert_eq!(s, 201, "{t}");
        let (s, d) = call(&server, a, org, "POST", "/api/v1/datasets", Some(json!({ "name": "staff" }))).await;
        assert_eq!(s, 201, "{d}");
        let staff = d["id"].as_str().unwrap().to_string();
        let res = server
            .post(&format!("/api/v1/datasets/{staff}/transactions/csv"))
            .add_header("Authorization", format!("Bearer {a}"))
            .add_header("X-Org-Id", org.to_string())
            .text("code,name\nA1,Ada\nB2,Bob\n".to_string())
            .await;
        assert!(res.status_code().is_success(), "{}", res.text());
        call(&server, a, org, "POST", "/api/v1/governance/markings", Some(json!({ "key": "hr", "name": "HR" }))).await;
        call(&server, a, org, "POST", &format!("/api/v1/datasets/{staff}/markings"),
            Some(json!({ "markings": ["hr"] }))).await;

        let mapping = "objects:\n  - as: e\n    type: employee\n    key: code\n    title: { from: name }\n    properties:\n      code: { from: code }\n";
        let document = common::objects_pipeline("staff", mapping, true);
        let id = common::create_pipeline(&server, a, org, "staff", &document).await;

        // Its starter is not cleared: the run does not start (D801).
        let runs = format!("/api/v1/pipelines/{id}/runs");
        let (s, e) = call(&server, a, org, "POST", &runs, None).await;
        assert_eq!(e["error"], "marking-required", "{s} {e}");

        let alice: i64 = sql(&ctx.db, "SELECT id FROM users WHERE email = 'alice@example.com'").await[0]
            .try_get("", "id").unwrap();
        call(&server, a, org, "POST", "/api/v1/governance/clearances",
            Some(json!({ "user_id": alice, "marking_key": "hr", "purpose": "staff sync", "days": 1 }))).await;
        let worker = common::spawn_pipeline_worker();
        let r = common::run_org_pipeline(&server, &ctx, a, org, &id).await;
        assert_eq!(r["state"], "done", "{r}");
        let marked: i64 = sql(&ctx.db, &format!(
            "SELECT count(*) AS n FROM object_markings om JOIN objects o ON o.id = om.object_id \
             WHERE o.org_id = {org} AND o.type_key = 'employee'")).await[0]
            .try_get("", "n").unwrap();
        assert_eq!(marked, 2, "what the pipeline wrote carries the table's marking: {r}");

        // So does what an org pipeline reading the table writes (D802, D1050).
        let document = "key: staff\nsteps:\n  - sql: { as: rows, tables: { s: staff }, sql: \"SELECT 'C3' AS code, 'Cyd' AS name FROM s LIMIT 1\" }\n  - write:\n      from: rows\n      objects:\n        objects:\n          - { as: e, type: employee, key: code, title: { from: name }, properties: { code: { from: code } } }\n";
        let (s, p) = call(&server, a, org, "POST", "/api/v1/pipelines",
            Some(json!({ "name": "staff copy", "document": document }))).await;
        assert_eq!(s, 201, "{p}");
        let runs = format!("/api/v1/pipelines/{}/runs", p["id"].as_str().unwrap());
        let (s, r) = call(&server, a, org, "POST", &runs, None).await;
        assert_eq!(s, 202, "{r}");
        assert!(pnex_backend::services::pipelines::run_next(&ctx).await.unwrap());
        let (_, done) = call(&server, a, org, "GET", &format!("{runs}/{}", r["id"].as_str().unwrap()), None).await;
        worker.abort();
        assert_eq!(done["state"], "done", "{done}");
        let marked: i64 = sql(&ctx.db, &format!(
            "SELECT count(*) AS n FROM object_markings om JOIN objects o ON o.id = om.object_id \
             WHERE o.org_id = {org} AND o.properties ->> 'code' = 'C3'")).await[0]
            .try_get("", "n").unwrap();
        assert_eq!(marked, 1, "what the pipeline wrote carries the table's marking");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn the_audit_trail_downloads_to_the_admin_only() {
    with_app(|server, env, _ctx| async move {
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
        let (s, _) = call(&server, &env.bob, org, "GET", "/api/v1/audit/export", None).await;
        assert_eq!(s, 403);
        // A period over 31 days, a stream outside the trail, an unreadable instant.
        for bad in [
            "from=2026-01-01T00:00:00Z&to=2026-03-01T00:00:00Z",
            "streams=llm_usage",
            "to=tomorrow",
        ] {
            let (s, e) = call(
                &server,
                &env.alice,
                org,
                "GET",
                &format!("/api/v1/audit/export?{bad}"),
                None,
            )
            .await;
            assert_eq!(s, 400, "{bad}: {e}");
        }
        let res = server
            .get("/api/v1/audit/export?streams=iam_decisions,governance_reads")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        let status = res.status_code().as_u16();
        let text = res.text();
        // OpenObserve may be absent where the tests run: then a coded refusal.
        match status {
            200 => assert!(
                text.lines().all(|l| {
                    let v: serde_json::Value = serde_json::from_str(l).unwrap();
                    v["event_id"].is_string() && v["stream"].is_string()
                }),
                "{text}"
            ),
            503 => assert!(text.contains("audit-unavailable"), "{text}"),
            other => panic!("{other}: {text}"),
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn the_journal_exports_to_the_admin_only() {
    with_app(|server, env, _ctx| async move {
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
        let (s, _) = call(
            &server,
            &env.bob,
            org,
            "GET",
            "/api/v1/governance/journal",
            None,
        )
        .await;
        assert_eq!(s, 403);
        let (s, e) = call(
            &server,
            &env.alice,
            org,
            "GET",
            "/api/v1/governance/journal?from=yesterday",
            None,
        )
        .await;
        assert_eq!(s, 400, "{e}");
        let res = server
            .get("/api/v1/governance/journal")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        let status = res.status_code().as_u16();
        let text = res.text();
        // OpenObserve may be absent where the tests run: then a coded refusal.
        match status {
            200 => assert!(text.starts_with("_timestamp,action,user_id"), "{text}"),
            503 => assert!(text.contains("governance-journal-unavailable"), "{text}"),
            other => panic!("{other}: {text}"),
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn personal_data_in_a_table_is_proposed_not_marked() {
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
        let (a, b) = (env.alice.as_str(), env.bob.as_str());
        let (_, d) = call(
            &server,
            a,
            org,
            "POST",
            "/api/v1/datasets",
            Some(json!({ "name": "contacts" })),
        )
        .await;
        let id = d["id"].as_str().unwrap().to_string();
        let csv = "name,email,city\nAda,ada@example.org,Lyon\nBob,bob@example.org,Nantes\n\
                   Cy,cy@example.net,Brest\nDi,di@example.com,Paris\nEd,ed@example.fr,Lille\n";
        let res = server
            .post(&format!("/api/v1/datasets/{id}/transactions/csv"))
            .add_header("Authorization", format!("Bearer {a}"))
            .add_header("X-Org-Id", org.to_string())
            .text(csv.to_string())
            .await;
        assert!(res.status_code().is_success(), "{}", res.text());

        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let n = pnex_backend::services::governance::detect_pass(&ctx.db, &store)
            .await
            .unwrap();
        assert!(n >= 1, "one column of e-mails");
        // Read once: a second pass on the same version proposes nothing.
        let again = pnex_backend::services::governance::detect_pass(&ctx.db, &store)
            .await
            .unwrap();
        assert_eq!(again, 0);

        // Nothing changed by itself.
        let (_, t) = call(
            &server,
            a,
            org,
            "GET",
            &format!("/api/v1/datasets/{id}"),
            None,
        )
        .await;
        assert_eq!(t["markings"], json!([]), "{t}");
        let (_, l) = call(
            &server,
            a,
            org,
            "GET",
            "/api/v1/proposals?status=proposed",
            None,
        )
        .await;
        let p = l["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["kind"] == "dataset_mark")
            .cloned()
            .expect("a proposal");
        assert_eq!(
            (
                p["values"]["column"].as_str(),
                p["values"]["category"].as_str()
            ),
            (Some("email"), Some("email")),
            "{p}"
        );
        let pid = p["id"].as_str().unwrap();
        let decide = format!("/api/v1/proposals/{pid}/decision");

        // A member may decide proposals, not set a marking.
        let (s, e) = call(
            &server,
            b,
            org,
            "POST",
            &decide,
            Some(json!({ "decision": "accept" })),
        )
        .await;
        assert_eq!(s, 403, "{e}");
        let (s, v) = call(
            &server,
            a,
            org,
            "POST",
            &decide,
            Some(json!({ "decision": "accept" })),
        )
        .await;
        assert_eq!((s, v["status"].as_str()), (200, Some("accepted")), "{v}");
        let (_, t) = call(
            &server,
            a,
            org,
            "GET",
            &format!("/api/v1/datasets/{id}"),
            None,
        )
        .await;
        assert_eq!(t["markings"], json!(["personal"]), "{t}");
        let (s, _) = call(
            &server,
            a,
            org,
            "GET",
            &format!("/api/v1/datasets/{id}/sample"),
            None,
        )
        .await;
        assert_eq!(s, 403, "marked now: a clearance is needed");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn an_object_exports_whole_to_the_admin_masked_by_markings() {
    with_app(|server, env, _ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let a = env.alice.as_str();
        let (_, _) = call(&server, a, org, "POST", "/api/v1/ontology/types", Some(json!({
            "def": { "key": "client", "name": "Client",
                     "properties": [{ "key": "phone", "name": "Phone", "kind": "text", "max_len": 32 }] } }))).await;
        let (_, o) = call(&server, a, org, "POST", "/api/v1/ontology/objects",
            Some(json!({ "type_key": "client", "title": "Ada", "properties": { "phone": "0612345678" } }))).await;
        let id = o["id"].as_str().unwrap().to_string();
        let export = format!("/api/v1/ontology/objects/{id}/export");

        let (s, _) = call(&server, &env.bob, org, "GET", &export, None).await;
        assert_eq!(s, 403);
        let (s, e) = call(&server, a, org, "GET", &export, None).await;
        assert_eq!(s, 200, "{e}");
        assert_eq!((e["object"]["title"].as_str(), e["object"]["properties"]["phone"].as_str()),
            (Some("Ada"), Some("0612345678")), "{e}");
        assert!(e["links"].is_array() && e["history"].is_array(), "{e}");

        // Marked and not cleared: the export hides it like any read.
        call(&server, a, org, "POST", "/api/v1/governance/markings", Some(json!({ "key": "vip", "name": "VIP" }))).await;
        call(&server, a, org, "POST", &format!("/api/v1/ontology/objects/{id}/markings"),
            Some(json!({ "markings": ["vip"] }))).await;
        let (_, e) = call(&server, a, org, "GET", &export, None).await;
        assert!(!e.to_string().contains("0612345678"), "{e}");
    })
    .await;
}

/// D801: a pipeline runs under its starter's rights; reading a marked table
/// needs a clearance for each of its markings.
#[tokio::test]
#[serial]
async fn a_pipeline_run_needs_a_cleared_starter() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let a = env.alice.as_str();
        let (s, d) = call(
            &server,
            a,
            org,
            "POST",
            "/api/v1/datasets",
            Some(json!({ "name": "staff" })),
        )
        .await;
        assert_eq!(s, 201, "{d}");
        let staff = d["id"].as_str().unwrap().to_string();
        call(
            &server,
            a,
            org,
            "POST",
            "/api/v1/governance/markings",
            Some(json!({ "key": "hr", "name": "HR" })),
        )
        .await;
        call(
            &server,
            a,
            org,
            "POST",
            &format!("/api/v1/datasets/{staff}/markings"),
            Some(json!({ "markings": ["hr"] })),
        )
        .await;
        let doc = common::sql_pipeline("staff_copy", &[("s", "staff")], "SELECT * FROM s");
        let (s, p) = call(
            &server,
            a,
            org,
            "POST",
            "/api/v1/pipelines",
            Some(json!({ "name": "copy", "document": doc })),
        )
        .await;
        assert_eq!(s, 201, "{p}");
        let runs = format!("/api/v1/pipelines/{}/runs", p["id"].as_str().unwrap());

        let (s, e) = call(&server, a, org, "POST", &runs, None).await;
        assert_eq!(
            (s, e["error"].as_str()),
            (403, Some("marking-required")),
            "{e}"
        );
        assert_eq!(e["errors"]["args"]["markings"], json!(["hr"]), "{e}");

        let alice: i64 = sql(
            &ctx.db,
            "SELECT id FROM users WHERE email = 'alice@example.com'",
        )
        .await[0]
            .try_get("", "id")
            .unwrap();
        call(
            &server,
            a,
            org,
            "POST",
            "/api/v1/governance/clearances",
            Some(json!({ "user_id": alice, "marking_key": "hr", "purpose": "copy", "days": 1 })),
        )
        .await;
        let (s, r) = call(&server, a, org, "POST", &runs, None).await;
        assert_eq!(s, 202, "{r}");
    })
    .await;
}

/// A Table is an ontology object (catalog.md D1189): described, answered for by a unit of
/// the company, which is not an access team, put in a domain and tied to a term; search finds it. Marked, it is hidden with its
/// Table, and the global search tells no title of a marked object (SEC-109).
#[tokio::test]
#[serial]
async fn a_table_is_described_in_the_catalog_and_hidden_when_marked() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let (a, b) = (env.alice.as_str(), env.bob.as_str());
        for pack in ["investigation", "data_catalog"] {
            let (s, r) = call(&server, a, org, "POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
            assert!(s < 300, "{pack}: {r}");
        }
        let id = table(&server, a, org, "Customer orders").await;
        let (s, obj) = call(&server, b, org, "GET", &format!("/api/v1/ontology/resolve/dataset/{id}"), None).await;
        assert_eq!((s, obj["title"].as_str()), (200, Some("Customer orders")), "{obj}");
        let obj_id = obj["id"].as_str().unwrap().to_string();
        let one = format!("/api/v1/ontology/objects/{obj_id}");

        let (s, o) = call(&server, a, org, "PUT", &one, Some(json!({
            "type_key": "dataset", "title": "Customer orders",
            "properties": { "description": "One row per order" }, "expected_version": obj["version"] }))).await;
        assert_eq!(s, 200, "{o}");
        assert_eq!(o["properties"]["description"], "One row per order", "{o}");

        let mk = |type_key: &str, title: &str, properties: Value| json!({ "type_key": type_key, "title": title, "properties": properties });
        let (s, domain) = call(&server, a, org, "POST", "/api/v1/ontology/objects", Some(mk("data_domain", "Sales", json!({})))).await;
        assert_eq!(s, 201, "{domain}");
        let (s, unit) = call(&server, a, org, "POST", "/api/v1/ontology/objects",
            Some(mk("org_unit", "Finance data", json!({ "kind": "department" })))).await;
        assert_eq!(s, 201, "{unit}");
        // The access team stays out of the ontology; it may name the unit it stands for.
        let (s, team) = call(&server, a, org, "POST", "/api/v1/iam/teams",
            Some(json!({ "name": "Finance data", "description": "" }))).await;
        assert!(s < 300, "{team}");
        let team_path = format!("/api/v1/iam/teams/{}", team["id"].as_str().unwrap());
        let (s, e) = call(&server, a, org, "PATCH", &team_path, Some(json!({ "unit_id": domain["id"] }))).await;
        assert_eq!((s, e["errors"]["fields"]["unit_id"].as_str()), (400, Some("invalid")), "{e}");
        let (s, t) = call(&server, a, org, "PATCH", &team_path, Some(json!({ "unit_id": unit["id"] }))).await;
        assert_eq!((s, &t["unit_id"]), (200, &unit["id"]), "{t}");
        let (_, found) = call(&server, a, org, "GET", "/api/v1/search?q=finance", None).await;
        assert_eq!(found["count"], 1, "the unit only: {found}");
        // A term is born a draft: nobody creates it approved.
        let (s, e) = call(&server, a, org, "POST", "/api/v1/ontology/objects",
            Some(mk("glossary_term", "Order", json!({ "definition": "A purchase", "status": "approved" })))).await;
        assert!((400..500).contains(&s), "{e}");
        let (s, term) = call(&server, a, org, "POST", "/api/v1/ontology/objects",
            Some(mk("glossary_term", "Order", json!({ "definition": "A purchase", "status": "draft" })))).await;
        assert_eq!(s, 201, "{term}");
        for (link, target, attributes) in [
            ("stewarded_by", &unit, json!({ "role": "business" })),
            ("in_domain", &domain, json!({})),
            ("defined_by", &term, json!({})),
        ] {
            let (s, l) = call(&server, a, org, "POST", "/api/v1/ontology/links", Some(json!({
                "link_type": link, "source_id": obj_id, "target_id": target["id"], "attributes": attributes }))).await;
            assert_eq!(s, 201, "{link}: {l}");
        }
        let (_, found) = call(&server, b, org, "GET", "/api/v1/search?q=customer", None).await;
        assert_eq!(found["groups"][0]["entity_type"], "table", "{found}");
        assert_eq!(found["groups"][0]["results"][0]["id"], id.as_str(), "{found}");
        assert_eq!(found["groups"][0]["results"][0]["subtitle"], "One row per order", "{found}");

        // Marked from its object: the Table carries the marking, and both are hidden.
        call(&server, a, org, "POST", "/api/v1/governance/markings", Some(json!({ "key": "hr", "name": "HR" }))).await;
        let (s, m) = call(&server, a, org, "POST", &format!("{one}/markings"), Some(json!({ "markings": ["hr"] }))).await;
        assert_eq!((s, m["markings"].clone()), (200, json!(["hr"])), "{m}");
        let (s, e) = call(&server, b, org, "GET", &format!("/api/v1/datasets/{id}/sample"), None).await;
        assert_eq!((s, e["error"].as_str()), (403, Some("marking-required")), "{e}");
        let (_, o) = call(&server, b, org, "GET", &one, None).await;
        assert!(o["title"].as_str().unwrap().starts_with("••••"), "{o}");
        assert!(o["properties"].as_object().unwrap().is_empty(), "{o}");
        let (_, found) = call(&server, b, org, "GET", "/api/v1/search?q=customer", None).await;
        assert_eq!(found["count"], 0, "{found}");
        // Erasing answers with the object: refused too (SEC-111).
        let (s, e) = call(&server, b, org, "POST", &format!("{one}/erase"), None).await;
        assert_eq!((s, e["error"].as_str()), (403, Some("marking-required")), "{e}");
        // So is any marked object.
        let domain_id = domain["id"].as_str().unwrap();
        let (_, found) = call(&server, b, org, "GET", "/api/v1/search?q=sales", None).await;
        assert_eq!(found["count"], 1, "{found}");
        call(&server, a, org, "POST", &format!("/api/v1/ontology/objects/{domain_id}/markings"), Some(json!({ "markings": ["hr"] }))).await;
        let (_, found) = call(&server, b, org, "GET", "/api/v1/search?q=sales", None).await;
        assert_eq!(found["count"], 0, "{found}");
        let (s, m) = call(&server, a, org, "POST", &format!("{one}/declassify"),
            Some(json!({ "marking": "hr", "justification": "no personal data in it" }))).await;
        assert_eq!((s, m["markings"].clone()), (200, json!([])), "{m}");

        // Deleted, the Table closes its object and its links.
        let (s, e) = call(&server, a, org, "DELETE", &format!("/api/v1/datasets/{id}"), None).await;
        assert!(s < 300, "{e}");
        let open = sql(&ctx.db, &format!(
            "SELECT count(*) AS n FROM resource_edges WHERE source_id = '{id}' AND valid_to IS NULL")).await;
        assert_eq!(open[0].try_get::<i64>("", "n").unwrap(), 0);
        let closed = sql(&ctx.db, &format!("SELECT valid_to IS NOT NULL AS c FROM objects WHERE id = '{obj_id}'")).await;
        assert!(closed[0].try_get::<bool>("", "c").unwrap());

        // A marked Table deleted leaves its object hidden (SEC-110).
        let id = table(&server, a, org, "Salaries").await;
        let (_, obj) = call(&server, a, org, "GET", &format!("/api/v1/ontology/resolve/dataset/{id}"), None).await;
        call(&server, a, org, "POST", &format!("/api/v1/datasets/{id}/markings"), Some(json!({ "markings": ["hr"] }))).await;
        let (s, e) = call(&server, a, org, "DELETE", &format!("/api/v1/datasets/{id}"), None).await;
        assert!(s < 300, "{e}");
        let path = format!("/api/v1/ontology/objects/{}", obj["id"].as_str().unwrap());
        let (_, o) = call(&server, b, org, "GET", &path, None).await;
        assert!(o["title"].as_str().unwrap().starts_with("••••"), "{o}");
    })
    .await;
}
