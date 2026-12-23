//! Datasets API (pipelines.md D569): load, view, time travel, refusals,
//! org isolation (R1), viewer read-only (R2), and a bench that a large file is
//! not held in memory.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL) and the compose `rustfs` service.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::artifact_store::S3Store;
use pnex_backend::services::datasets;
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

async fn get(server: &axum_test::TestServer, path: &str, token: &str, org: i64) -> (u16, Value) {
    let res = server
        .get(path)
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .await;
    (res.status_code().as_u16(), res.json::<Value>())
}

async fn create(server: &axum_test::TestServer, token: &str, org: i64, name: &str) -> (u16, Value) {
    let res = server
        .post("/api/v1/datasets")
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .json(&json!({ "name": name }))
        .await;
    (res.status_code().as_u16(), res.json::<Value>())
}

/// Loads `csv` with the query string `query`.
async fn load(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    id: &str,
    query: &str,
    csv: &str,
) -> (u16, Value) {
    let res = server
        .post(&format!("/api/v1/datasets/{id}/transactions/csv{query}"))
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .text(csv.to_string())
        .await;
    (res.status_code().as_u16(), res.json::<Value>())
}

#[tokio::test]
#[serial]
async fn snapshot_append_and_time_travel() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let (s, d) = create(&server, &env.alice, org, "partners").await;
        assert_eq!(s, 201, "{d}");
        let id = d["id"].as_str().unwrap().to_string();
        let (s, e) = create(&server, &env.alice, org, "partners").await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "dataset-name-taken");

        // A quoted newline in a middle column, like the real open data file.
        let first = "\"code\";\"title\";\"state\"\r\n\"A\";\"line one\nline two\";\"on\"\r\n\"B\";;\"off\"\r\n";
        let (s, t) = load(&server, &env.alice, org, &id, "", first).await;
        assert_eq!(s, 201, "{t}");
        assert_eq!(t["state"], "committed");
        assert_eq!(t["rows"], 2);
        let sample = format!("/api/v1/datasets/{id}/sample");
        let (_, v) = get(&server, &sample, &env.alice, org).await;
        assert_eq!(v["columns"], json!(["code", "title", "state"]));
        assert_eq!(v["rows"][0][1], "line one\nline two");
        assert_eq!(v["rows"][1][1], Value::Null);
        // A version is read by the commit time it answers: rounded, it would fall before it.
        let (s, v) = get(&server, &format!("{sample}?as_of={}", t["committed_at"].as_str().unwrap()), &env.alice, org).await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["rows"].as_array().unwrap().len(), 2, "{t} {v}");
        let profile = format!("/api/v1/datasets/{id}/profile");
        let (s, p) = get(&server, &profile, &env.alice, org).await;
        assert_eq!(s, 200, "{p}");
        assert_eq!(p["rows"], 2);
        assert_eq!(p["columns"][0]["nulls"], 0, "{p}");
        assert_eq!(p["columns"][1]["nulls"], 1, "{p}");

        let (_, t) = load(&server, &env.alice, org, &id, "?kind=append", "code;title;state\nC;c;on\n").await;
        assert_eq!(t["state"], "committed");
        let (_, p) = get(&server, &profile, &env.alice, org).await;
        assert_eq!(p["rows"], 3, "two files of one view");
        assert_eq!(p["columns"][1]["nulls"], 1, "{p}");
        let (_, d) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(d["rows"], 3, "{d}");
        // The page says how far back a date can be read: the first write.
        assert!(d["readable_since"].as_str().unwrap() < t["committed_at"].as_str().unwrap(), "{d}");
        let since = d["readable_since"].as_str().unwrap();
        let (s, v) = get(&server, &format!("{sample}?as_of={since}"), &env.alice, org).await;
        assert_eq!((s, v["rows"].as_array().unwrap().len()), (200, 2), "{v}");
        let before_snapshot = chrono::Utc::now();

        // An append must keep the columns; the refusal leaves the view alone.
        let (s, e) = load(&server, &env.alice, org, &id, "?kind=append", "other\nX\n").await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "dataset-schema-mismatch");
        assert_eq!(e["errors"]["args"]["columns"], json!(["code", "title", "state"]));

        // A snapshot replaces the view, its columns with it.
        let (s, t) = load(&server, &env.alice, org, &id, "?delimiter=,", "x,y\n1,2\n").await;
        assert_eq!(s, 201, "{t}");
        let (_, d) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(d["rows"], 1);
        assert_eq!(d["columns"][0]["name"], "x");

        // Reading in the past gives the old view, whole.
        let at = before_snapshot.to_rfc3339().replace('+', "%2B");
        let (s, v) = get(&server, &format!("{sample}?as_of={at}"), &env.alice, org).await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["columns"][0], "code");
        assert_eq!(v["rows"].as_array().unwrap().len(), 3);
        // Before the dataset had any row: empty.
        let (s, v) = get(&server, &format!("{sample}?as_of=2000-01-01T00:00:00Z"), &env.alice, org).await;
        assert_eq!(s, 200);
        assert!(v["rows"].as_array().unwrap().is_empty());

        // Emptied by the move to Iceberg (migration 226): a date before it is
        // refused, not answered as an empty Table (O97).
        let (_, old) = create(&server, &env.alice, org, "older").await;
        let old = old["id"].as_str().unwrap().to_string();
        let files = format!("/api/v1/datasets/{old}/files?as_of=2021-01-01T00:00:00Z");
        let (s, v) = get(&server, &files, &env.alice, org).await;
        assert_eq!((s, &v["count"]), (200, &json!(0)), "not created yet: {v}");
        sql(&ctx.db, &format!("UPDATE datasets SET created_at = '2020-01-01' WHERE id = '{old}'")).await;
        let (s, v) = get(&server, &files, &env.alice, org).await;
        assert_eq!((s, &v["error"]), (410, &json!("dataset-version-purged")), "{v}");
        // Since then, a Table nothing was written to is empty.
        let (s, v) = get(&server, &format!("/api/v1/datasets/{old}/files"), &env.alice, org).await;
        assert_eq!((s, &v["count"]), (200, &json!(0)), "{v}");
        let at = chrono::Utc::now().to_rfc3339().replace('+', "%2B");
        let (s, v) = get(&server, &format!("/api/v1/datasets/{old}/files?as_of={at}"), &env.alice, org).await;
        assert_eq!((s, &v["count"]), (200, &json!(0)), "{v}");

        // The refused load is journaled with its code, and not counted.
        let (_, list) = get(&server, &format!("/api/v1/datasets/{id}/transactions"), &env.alice, org).await;
        assert_eq!(list["count"], 4);
        let aborted: Vec<&Value> = list["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["state"] == "aborted")
            .collect();
        assert_eq!(aborted.len(), 1);
        assert_eq!(aborted[0]["code"], "dataset-schema-mismatch");
        let (_, all) = get(&server, "/api/v1/datasets", &env.alice, org).await;
        assert_eq!(all["count"], 2);

        // Delete removes the files too.
        let store = datasets::store_of(&ctx.config).unwrap();
        let prefix = format!("org_{org}/datasets/{id}/");
        assert!(!store.list_prefix(&prefix).await.unwrap().is_empty());
        let res = server
            .delete(&format!("/api/v1/datasets/{id}"))
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 204);
        assert!(store.list_prefix(&prefix).await.unwrap().is_empty());
        let (s, _) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(s, 404);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_bad_file_is_refused_and_leaves_nothing_visible() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = create(&server, &env.alice, org, "bad").await;
        let id = d["id"].as_str().unwrap().to_string();

        let (s, e) = load(&server, &env.alice, org, &id, "", "a;b\n1;2\n3\n").await;
        assert_eq!(s, 400);
        assert_eq!(e["error"], "dataset-csv-invalid");
        assert_eq!(e["errors"]["args"]["reason"], "field_count");
        assert_eq!(e["errors"]["args"]["expected"], 2);
        let (s, e) = load(&server, &env.alice, org, &id, "", "").await;
        assert_eq!(s, 400);
        assert_eq!(e["errors"]["args"]["reason"], "empty");
        let (s, e) = load(&server, &env.alice, org, &id, "?delimiter=ab", "a\n").await;
        assert_eq!(s, 400);
        assert_eq!(e["error"], "field-invalid");

        let (_, d) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(d["rows"], 0);

        // The aborted loads are removed by the purge, then the next load works:
        // a failed one does not hold the dataset.
        let store = datasets::store_of(&ctx.config).unwrap();
        datasets::purge(&ctx.db, &store).await.unwrap();
        let prefix = format!("org_{org}/datasets/{id}/");
        assert!(store.list_prefix(&prefix).await.unwrap().is_empty());
        let (s, t) = load(&server, &env.alice, org, &id, "", "a\n1\n").await;
        assert_eq!(s, 201, "{t}");
        // Committed files survive the purge.
        datasets::purge(&ctx.db, &store).await.unwrap();
        assert_eq!(data_files(&store, &prefix).await.len(), 1);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_replaced_version_lives_as_long_as_its_dataset_keeps_it() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let store = datasets::store_of(&ctx.config).unwrap();
        let mut prefixes = Vec::new();
        for name in ["default_kept", "one_day", "unreadable"] {
            let (_, d) = create(&server, &env.alice, org, name).await;
            let id = d["id"].as_str().unwrap().to_string();
            for body in ["a\n1\n", "a\n2\n"] {
                let (s, t) = load(&server, &env.alice, org, &id, "", body).await;
                assert_eq!(s, 201, "{t}");
            }
            prefixes.push(format!("org_{org}/datasets/{id}/"));
        }
        // What a transform's `retain_days: 1` writes; the other keeps the default (90).
        let one_day = format!("UPDATE datasets SET retain_days = 1 WHERE org_id = {org} AND name <> 'default_kept'");
        sql(&ctx.db, &one_day).await;
        // One Table that cannot be read does not hold the retention of the others.
        sql(&ctx.db, "UPDATE datasets SET metadata = 'nowhere.json' WHERE name = 'unreadable'").await;
        let aged = format!(
            "UPDATE dataset_transactions SET committed_at = now() - interval '2 days' WHERE org_id = {org}"
        );
        sql(&ctx.db, &aged).await;
        datasets::purge(&ctx.db, &store).await.unwrap();
        assert_eq!(data_files(&store, &prefixes[0]).await.len(), 2);
        // The latest version is never purged, whatever the retention.
        assert_eq!(data_files(&store, &prefixes[1]).await.len(), 1);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn isolation_between_orgs_and_viewer_read_only() {
    with_app(|server, env, _ctx| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        let (_, d) = create(&server, &env.alice, org_a, "private").await;
        let id = d["id"].as_str().unwrap().to_string();
        let (s, _) = load(&server, &env.alice, org_a, &id, "", "a\nsecret\n").await;
        assert_eq!(s, 201);

        // Another org sees nothing of it (R1), even with the right id.
        for path in [
            format!("/api/v1/datasets/{id}"),
            format!("/api/v1/datasets/{id}/sample"),
            format!("/api/v1/datasets/{id}/profile"),
            format!("/api/v1/datasets/{id}/transactions"),
        ] {
            let (s, e) = get(&server, &path, &env.bob, org_b).await;
            assert_eq!(s, 404, "{path}");
            assert_eq!(e["error"], "dataset-not-found");
        }
        let (s, _) = load(&server, &env.bob, org_b, &id, "", "a\nx\n").await;
        assert_eq!(s, 404);

        // A viewer reads, never writes (R2).
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org_a,
            "bob@example.com",
            "viewer",
        )
        .await;
        let (s, _) = get(
            &server,
            &format!("/api/v1/datasets/{id}/sample"),
            &env.bob,
            org_a,
        )
        .await;
        assert_eq!(s, 200);
        let (s, e) = create(&server, &env.bob, org_a, "nope").await;
        assert_eq!(s, 403);
        assert_eq!(e["error"], "access-denied");
        let (s, e) = load(&server, &env.bob, org_a, &id, "", "a\nx\n").await;
        assert_eq!(s, 403);
        assert_eq!(e["error"], "access-denied");
        let res = server
            .delete(&format!("/api/v1/datasets/{id}"))
            .add_header("Authorization", format!("Bearer {}", env.bob))
            .add_header("X-Org-Id", org_a.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 403);
    })
    .await;
}

fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|l| l.split_whitespace().next()?.parse().ok())
        .unwrap()
}

/// The OP1.1 acceptance: 500 MB of CSV loaded without being held in memory.
/// `cargo test -p pnex-backend --test datasets --release -- --ignored --nocapture`.
#[tokio::test]
#[serial]
#[ignore]
async fn half_a_gigabyte_is_not_held_in_memory() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = create(&server, &env.alice, org, "large").await;
        let id: uuid::Uuid = d["id"].as_str().unwrap().parse().unwrap();
        let store = datasets::store_of(&ctx.config).unwrap();

        const CHUNKS: usize = 500;
        const CHUNK: usize = 1024 * 1024;
        let start_rss = peak_rss_kb();
        let mut n = 0u64;
        let chunks = (0..CHUNKS).map(move |c| {
            let mut s = String::with_capacity(CHUNK + 256);
            if c == 0 {
                s.push_str("id;siret;name;city\n");
            }
            while s.len() < CHUNK {
                n += 1;
                let h = n.wrapping_mul(0x9E3779B97F4A7C15);
                s.push_str(&format!(
                    "{n};{:014};Organisation {h:x};City {}\n",
                    h % 100_000_000,
                    h % 500
                ));
            }
            Ok::<_, std::io::Error>(bytes::Bytes::from(s))
        });
        let begin = std::time::Instant::now();
        let t = datasets::load_csv(
            &ctx.db,
            &store,
            org,
            id,
            pnex_core::datasets::DatasetTransactionKind::Snapshot,
            None,
            None,
            100 * 1024 * 1024,
            futures_util::stream::iter(chunks),
        )
        .await
        .expect("load");
        let grown_mb = (peak_rss_kb() - start_rss) / 1024;
        println!(
            "500 MB: {} rows, {} MB of Parquet, {:?}, peak memory grew by {grown_mb} MB",
            t.rows,
            t.bytes / 1024 / 1024,
            begin.elapsed()
        );
        assert!(grown_mb < 400, "held in memory: {grown_mb} MB");

        // Erasing the person of the first row reads the file twice and rewrites it.
        let (s, e) = send(&server, "POST", "/api/v1/ontology/packs/prospecting_b2b/install", &env.alice, org, json!({})).await;
        assert_eq!(s, 200, "{e}");
        let declare = json!({ "columns": [{ "column": "name", "type_key": "person", "property": "$title" }] });
        let path = format!("/api/v1/datasets/{id}/identity");
        let (s, e) = send(&server, "PUT", &path, &env.alice, org, declare).await;
        assert_eq!(s, 200, "{e}");
        let first = person(&server, &env.alice, org, "Organisation 9e3779b97f4a7c15").await;
        let path = format!("/api/v1/ontology/objects/{first}/erase");
        let (s, e) = send(&server, "POST", &path, &env.alice, org, json!({})).await;
        assert_eq!(s, 200, "{e}");
        let begin = std::time::Instant::now();
        let before_rss = peak_rss_kb();
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 1);
        println!(
            "erasure: {:?}, peak memory grew by {} MB",
            begin.elapsed(),
            (peak_rss_kb() - before_rss) / 1024
        );
        let (_, after) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(after["rows"], t.rows - 1, "{after}");
        datasets::delete(&ctx.db, &store, org, id).await.unwrap();
    })
    .await;
}

async fn send(
    server: &axum_test::TestServer,
    method: &str,
    path: &str,
    token: &str,
    org: i64,
    body: Value,
) -> (u16, Value) {
    let req = match method {
        "PUT" => server.put(path),
        _ => server.post(path),
    };
    let res = req
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .json(&body)
        .await;
    let status = res.status_code().as_u16();
    (
        status,
        serde_json::from_str(&res.text()).unwrap_or(Value::Null),
    )
}

async fn person(server: &axum_test::TestServer, token: &str, org: i64, title: &str) -> String {
    let (s, o) = send(
        server,
        "POST",
        "/api/v1/ontology/objects",
        token,
        org,
        json!({ "type_key": "person", "title": title, "properties": {} }),
    )
    .await;
    assert_eq!(s, 201, "{o}");
    o["id"].as_str().unwrap().to_string()
}

/// The data files of a Table in the store: its metadata aside.
async fn data_files(store: &S3Store, prefix: &str) -> Vec<String> {
    let listed = store.list_prefix(prefix).await.unwrap();
    let keys = listed.into_iter().map(|(k, _, _)| k);
    keys.filter(|k| !k.contains("/metadata/")).collect()
}

async fn sql(db: &sea_orm::DatabaseConnection, text: &str) -> Vec<sea_orm::QueryResult> {
    use sea_orm::ConnectionTrait;
    db.query_all_raw(sea_orm::Statement::from_string(
        sea_orm::DatabaseBackend::Postgres,
        text.to_string(),
    ))
    .await
    .unwrap()
}

/// A person leaves every readable version, under any case or accent; a file
/// without them is left alone; what their rows fed is purged and queued again.
#[tokio::test]
#[serial]
async fn erasing_an_object_removes_its_rows_from_every_version() {
    with_app(|server, env, ctx| async move {
        let store = datasets::store_of(&ctx.config).expect("store");
        let org = personal_org(&server, &env.alice).await;
        let bob_org = personal_org(&server, &env.bob).await;
        let (s, e) = send(
            &server,
            "POST",
            "/api/v1/ontology/packs/prospecting_b2b/install",
            &env.alice,
            org,
            json!({}),
        )
        .await;
        assert_eq!(s, 200, "{e}");

        let (_, d) = create(&server, &env.alice, org, "people").await;
        let id = d["id"].as_str().unwrap().to_string();
        assert_eq!(d["identity"], json!([]));
        load(&server, &env.alice, org, &id, "", "name;city\nAnn Smith;Lyon\nBob Jones;Nice\n").await;
        let old = chrono::Utc::now().to_rfc3339().replace('+', "%2B");
        load(&server, &env.alice, org, &id, "", "name;city\nANN  SMITH;Lyon\nCara Lee;Metz\nBob Jones;Nice\n").await;
        load(&server, &env.alice, org, &id, "?kind=append", "name;city\nÀnn Smith;Pau\n").await;

        // Refused: a column it does not have, an unknown type, an unknown property.
        let path = format!("/api/v1/datasets/{id}/identity");
        let declare = |column: &str, type_key: &str, property: &str| {
            json!({ "columns": [{ "column": column, "type_key": type_key, "property": property }] })
        };
        for (body, field) in [
            (declare("nope", "person", "$title"), "columns.0.column"),
            (declare("name", "nope", "$title"), "columns.0.type_key"),
            (declare("name", "person", "nope"), "columns.0.property"),
        ] {
            let (s, e) = send(&server, "PUT", &path, &env.alice, org, body).await;
            assert_eq!(s, 400, "{e}");
            assert_eq!(e["errors"]["fields"][field], "invalid", "{e}");
        }
        // Another org does not see it (R1).
        let body = declare("name", "person", "$title");
        let (s, _) = send(&server, "PUT", &path, &env.bob, bob_org, body.clone()).await;
        assert_eq!(s, 404);
        let (s, d) = send(&server, "PUT", &path, &env.alice, org, body).await;
        assert_eq!(s, 200, "{d}");
        assert_eq!(d["identity"][0]["column"], "name");

        // A dataset computed from it, and one that is not.
        let (_, derived) = create(&server, &env.alice, org, "report").await;
        let derived = derived["id"].as_str().unwrap().to_string();
        load(&server, &env.alice, org, &derived, "", "who\nann\n").await;
        let (_, other) = create(&server, &env.alice, org, "unrelated").await;
        let other = other["id"].as_str().unwrap().to_string();
        load(&server, &env.alice, org, &other, "", "name\nAnn Smith\n").await;
        let (s, p) = send(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            json!({ "name": "report", "document": common::sql_pipeline("report", &[("p", "people")], "SELECT name AS who FROM p") }),
        )
        .await;
        assert_eq!(s, 201, "{p}");
        let pipeline = p["id"].as_str().unwrap();
        sql(&ctx.db, &format!(
            "INSERT INTO dataset_transaction_inputs (transaction_id, input_transaction_id, pipeline_id, pipeline_version) \
             SELECT o.id, i.id, '{pipeline}', 1 FROM dataset_transactions o, dataset_transactions i \
             WHERE o.dataset_id = '{derived}' AND i.dataset_id = '{id}'"
        )).await;

        // The same through a pipeline deleted since: its output is still reached.
        let (_, gone) = create(&server, &env.alice, org, "left over").await;
        let gone = gone["id"].as_str().unwrap().to_string();
        load(&server, &env.alice, org, &gone, "", "who\nann\n").await;
        let (s, p2) = send(
            &server,
            "POST",
            "/api/v1/pipelines",
            &env.alice,
            org,
            json!({ "name": "gone", "document": common::sql_pipeline("left over", &[("p", "people")], "SELECT name AS who FROM p") }),
        )
        .await;
        assert_eq!(s, 201, "{p2}");
        let gone_pipeline = p2["id"].as_str().unwrap();
        sql(&ctx.db, &format!(
            "INSERT INTO dataset_transaction_inputs (transaction_id, input_transaction_id, pipeline_id, pipeline_version) \
             SELECT o.id, i.id, '{gone_pipeline}', 1 FROM dataset_transactions o, dataset_transactions i \
             WHERE o.dataset_id = '{gone}' AND i.dataset_id = '{id}'"
        )).await;
        let res = server
            .delete(&format!("/api/v1/pipelines/{gone_pipeline}"))
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 204);

        // A huge cell is cut when sampled.
        let (_, wide) = create(&server, &env.alice, org, "wide").await;
        let wide = wide["id"].as_str().unwrap().to_string();
        let cell = "x".repeat(2 * 1024 * 1024);
        load(&server, &env.alice, org, &wide, "", &format!("a\n{cell}\n{cell}\n")).await;
        let (s, v) = get(&server, &format!("/api/v1/datasets/{wide}/sample"), &env.alice, org).await;
        assert_eq!(s, 200);
        assert_eq!(v["rows"][1][0].as_str().unwrap().len(), 1000);

        // A person with no row: nothing rewritten, nothing recomputed.
        let nobody = person(&server, &env.alice, org, "Nobody Here").await;
        let erase = |object: String| format!("/api/v1/ontology/objects/{object}/erase");
        let (s, e) = send(&server, "POST", &erase(nobody), &env.alice, org, json!({})).await;
        assert_eq!(s, 200, "{e}");
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 1);
        let mut rewritten = data_files(&store, &format!("org_{org}/datasets/{id}/")).await;
        rewritten.retain(|k| k.contains("erased-"));
        assert!(rewritten.is_empty());
        let (s, _) = get(&server, &format!("/api/v1/datasets/{derived}/sample"), &env.alice, org).await;
        assert_eq!(s, 200);

        // Queued with the object; a run in progress makes it wait.
        let ann = person(&server, &env.alice, org, "Ann Smith").await;
        let (s, e) = send(&server, "POST", &erase(ann), &env.alice, org, json!({})).await;
        assert_eq!(s, 200, "{e}");
        let queued = sql(&ctx.db, "SELECT value FROM dataset_erasures WHERE done_at IS NULL").await;
        assert_eq!(queued.len(), 1);
        // Not the value: it stays in this table for good.
        assert_eq!(queued[0].try_get::<String>("", "value").unwrap().len(), 64);
        sql(&ctx.db, &format!(
            "INSERT INTO pipeline_jobs (org_id, pipeline_id, version, trigger, state, heartbeat_at) \
             VALUES ({org}, '{pipeline}', 1, 'manual', 'running', now())"
        )).await;
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 0);
        sql(&ctx.db, "DELETE FROM pipeline_jobs").await;
        // A sync runs without a job.
        sql(&ctx.db, &format!(
            "INSERT INTO pipeline_runs (id, org_id, pipeline, version, state, started_at, heartbeat_at) \
             VALUES (gen_random_uuid(), {org}, 'sync', '1', 'running', now(), now())"
        )).await;
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 0);
        sql(&ctx.db, "DELETE FROM pipeline_runs").await;
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 1);
        assert!(sql(&ctx.db, "SELECT 1 FROM dataset_erasures WHERE done_at IS NULL").await.is_empty());

        // Gone from the current view and from the past, the counts follow.
        let sample = format!("/api/v1/datasets/{id}/sample");
        let (_, v) = get(&server, &sample, &env.alice, org).await;
        assert_eq!(v["rows"], json!([["Cara Lee", "Metz"], ["Bob Jones", "Nice"]]));
        let (_, d) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(d["rows"], 2, "{d}");
        let (s, v) = get(&server, &format!("{sample}?as_of={old}"), &env.alice, org).await;
        assert_eq!((s, &v["error"]), (410, &json!("dataset-version-purged")), "{v}");

        // The store holds no file the current version does not name.
        let files = format!("org_{org}/datasets/{id}/");
        let named = datasets::current_files(&ctx.db, &store, org, id.parse().unwrap()).await.unwrap();
        let mut named: Vec<String> = named.into_iter().map(|f| f.key).collect();
        named.sort();
        let mut listed = data_files(&store, &files).await;
        listed.sort();
        assert_eq!(listed, named);

        // What it fed is gone and queued; what it did not feed is untouched.
        let (s, e) = get(&server, &format!("/api/v1/datasets/{derived}/sample"), &env.alice, org).await;
        assert_eq!(s, 410, "{e}");
        let (s, e) = get(&server, &format!("/api/v1/datasets/{gone}/sample"), &env.alice, org).await;
        assert_eq!(s, 410, "{e}");
        let jobs = sql(&ctx.db, &format!(
            "SELECT 1 FROM pipeline_jobs WHERE pipeline_id = '{pipeline}' AND state = 'queued' AND trigger = 'erasure'"
        )).await;
        assert_eq!(jobs.len(), 1);
        let (_, v) = get(&server, &format!("/api/v1/datasets/{other}/sample"), &env.alice, org).await;
        assert_eq!(v["rows"], json!([["Ann Smith"]]));

        // One file empty, the Table stays readable.
        sql(&ctx.db, "DELETE FROM pipeline_jobs").await;
        let bob = person(&server, &env.alice, org, "Bob Jones").await;
        send(&server, "POST", &erase(bob), &env.alice, org, json!({})).await;
        // The old file a pass left when it died after its commit goes too.
        let orphan = format!("{}/left.parquet", named[0].rsplit_once('/').unwrap().0);
        let mut upload = store.writer(&orphan).await.unwrap();
        upload.write(bytes::Bytes::from_static(b"left over")).await.unwrap();
        upload.close().await.unwrap();
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 1);
        let (s, v) = get(&server, &sample, &env.alice, org).await;
        assert_eq!((s, &v["rows"]), (200, &json!([["Cara Lee", "Metz"]])), "{v}");
        assert_eq!(v["columns"], json!(["name", "city"]));
        let listed = data_files(&store, &files).await;
        assert!(!listed.contains(&orphan), "{orphan}");

        // A source that still holds the person does not bring them back.
        load(&server, &env.alice, org, &id, "", "name;city\nann smith;Lyon\nDan Roe;Caen\n").await;
        let (_, v) = get(&server, &sample, &env.alice, org).await;
        assert_eq!(v["rows"], json!([["Dan Roe", "Caen"]]));
        let (_, d) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(d["rows"], 1, "{d}");

        // The hashes belong to the org: a Table deleted, then made again with the
        // same declaration, still leaves the person out when loaded.
        datasets::delete(&ctx.db, &store, org, id.parse().unwrap()).await.unwrap();
        let (_, again) = create(&server, &env.alice, org, "people").await;
        let again = again["id"].as_str().unwrap().to_string();
        load(&server, &env.alice, org, &again, "", "name;city\nAnn Smith;Lyon\nEve Ray;Brest\n").await;
        let identity = |dataset: &str| format!("/api/v1/datasets/{dataset}/identity");
        let (s, d) = send(&server, "PUT", &identity(&again), &env.alice, org, declare("name", "person", "$title")).await;
        assert_eq!(s, 200, "{d}");
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 1);
        let again_sample = format!("/api/v1/datasets/{again}/sample");
        let (_, v) = get(&server, &again_sample, &env.alice, org).await;
        assert_eq!(v["rows"], json!([["Eve Ray", "Brest"]]));
        load(&server, &env.alice, org, &again, "", "name;city\nBob Jones;Nice\nEve Ray;Brest\n").await;
        let (_, v) = get(&server, &again_sample, &env.alice, org).await;
        assert_eq!(v["rows"], json!([["Eve Ray", "Brest"]]));
        // A Table that declares the column after its load: the rows already there go.
        let (s, d) = send(&server, "PUT", &identity(&other), &env.alice, org, declare("name", "person", "$title")).await;
        assert_eq!(s, 200, "{d}");
        assert_eq!(datasets::erasure::erase_pass(&ctx.db, &store).await.unwrap(), 1);
        let (_, v) = get(&server, &format!("/api/v1/datasets/{other}/sample"), &env.alice, org).await;
        assert_eq!(v["rows"], json!([]));

        for dataset in [again, derived, other, gone, wide] {
            let dataset = dataset.parse().unwrap();
            datasets::delete(&ctx.db, &store, org, dataset).await.unwrap();
        }
    })
    .await;
}

/// A killed process leaves its multipart upload behind, out of every object listing.
#[tokio::test]
#[serial]
async fn an_upload_left_behind_is_aborted_once_old() {
    use pnex_backend::services::artifact_store::S3Config;
    use std::time::Duration;
    with_app(|_server, _env, ctx| async move {
        let store = datasets::store_of(&ctx.config).unwrap();
        // Unique, so that a sweep at zero age cannot touch a concurrent run's upload.
        let marker = uuid::Uuid::new_v4().to_string();
        let key = format!("org_0/datasets/{marker}/part-0.parquet");
        let mut writer = store.writer(&key).await.unwrap();
        // Over the 8 MiB chunk: at least one part really reaches the store.
        for _ in 0..3 {
            writer.write(vec![7u8; 6 * 1024 * 1024]).await.unwrap();
        }
        drop(writer);
        assert!(store
            .list_prefix(&format!("org_0/datasets/{marker}/"))
            .await
            .unwrap()
            .is_empty());
        tokio::time::sleep(Duration::from_millis(1100)).await;

        let config = S3Config::from_config(&ctx.config);
        let hour = Duration::from_secs(3600);
        assert_eq!(config.abort_stale_uploads(&marker, hour).await.unwrap(), 0);
        assert_eq!(
            config
                .abort_stale_uploads(&marker, Duration::ZERO)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            config
                .abort_stale_uploads(&marker, Duration::ZERO)
                .await
                .unwrap(),
            0
        );
    })
    .await;
}

async fn put_part(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    path: &str,
    bytes: Vec<u8>,
) -> (u16, Value) {
    let res = server
        .put(path)
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .bytes(bytes.into())
        .await;
    let status = res.status_code().as_u16();
    (
        status,
        serde_json::from_str(&res.text()).unwrap_or(Value::Null),
    )
}

async fn upload_end(server: &axum_test::TestServer, token: &str, org: i64, path: &str) -> Value {
    for _ in 0..120 {
        let (s, u) = get(server, path, token, org).await;
        assert_eq!(s, 200, "{u}");
        if u["state"] == "done" || u["state"] == "failed" {
            return u;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    panic!("upload never ended");
}

/// A file too large for one request behind a proxy: parts in any order, sent again, a
/// record cut across two of them. A real background conversion, then no staging left.
#[tokio::test]
#[serial]
async fn a_file_sent_in_parts_becomes_one_version() {
    with_app(|server, env, ctx| async move {
        let store = datasets::store_of(&ctx.config).unwrap();
        let org = personal_org(&server, &env.alice).await;
        let bob_org = personal_org(&server, &env.bob).await;
        let (_, d) = create(&server, &env.alice, org, "parts").await;
        let id = d["id"].as_str().unwrap().to_string();
        let uploads = format!("/api/v1/datasets/{id}/uploads");
        let (s, u) = send(&server, "POST", &uploads, &env.alice, org, json!({ "delimiter": ";" })).await;
        assert_eq!(s, 201, "{u}");
        assert_eq!(u["state"], "open");
        let upload = format!("{uploads}/{}", u["id"].as_str().unwrap());
        let part = |n: i32| format!("{upload}/parts/{n}");

        // Another org reaches neither the table nor the upload (R1), a stranger is refused.
        let (s, e) = put_part(&server, &env.bob, bob_org, &part(1), b"x".to_vec()).await;
        assert_eq!(s, 404, "{e}");
        assert_eq!(e["error"], "dataset-upload-not-found", "{e}");
        let (s, e) = put_part(&server, &env.bob, org, &part(1), b"x".to_vec()).await;
        assert_eq!(s, 403, "{e}");

        let (s, e) = put_part(&server, &env.alice, org, &part(0), b"x".to_vec()).await;
        assert_eq!(s, 400, "{e}");
        let (s, e) = put_part(&server, &env.alice, org, &part(1), vec![b'a'; 64 * 1024 * 1024 + 1]).await;
        assert_eq!(s, 413, "{e}");
        assert_eq!(e["error"], "dataset-upload-part-too-large", "{e}");

        let (s, u) = put_part(&server, &env.alice, org, &part(2), b"WRONG".to_vec()).await;
        assert_eq!(s, 200, "{u}");
        let (s, u) = put_part(&server, &env.alice, org, &part(2), b"eur\nb;Nice\n".to_vec()).await;
        assert_eq!(s, 200, "{u}");
        assert_eq!(u["parts"], 1, "sent again, not added: {u}");
        assert_eq!(u["bytes"], 11, "{u}");

        let complete = format!("{upload}/complete");
        let (s, e) = send(&server, "POST", &complete, &env.alice, org, json!({ "parts": 2 })).await;
        assert_eq!(s, 409, "part 1 is missing: {e}");
        assert_eq!(e["error"], "dataset-upload-parts-missing", "{e}");
        let (s, u) = put_part(&server, &env.alice, org, &part(1), b"name;city\na;Ang".to_vec()).await;
        assert_eq!(s, 200, "{u}");
        let (s, e) = send(&server, "POST", &complete, &env.alice, org, json!({ "parts": 3 })).await;
        assert_eq!(s, 409, "part 3 was never sent: {e}");
        let (s, e) = send(&server, "POST", &complete, &env.alice, org, json!({ "parts": 1 })).await;
        assert_eq!(s, 409, "part 2 would be dropped: {e}");
        let (s, u) = send(&server, "POST", &complete, &env.alice, org, json!({ "parts": 2 })).await;
        assert_eq!(s, 202, "{u}");
        let (s, e) = put_part(&server, &env.alice, org, &part(3), b"late".to_vec()).await;
        assert_eq!(s, 409, "{e}");
        assert_eq!(e["error"], "dataset-upload-closed", "{e}");

        let end = upload_end(&server, &env.alice, org, &upload).await;
        assert_eq!(end["state"], "done", "{end}");
        assert!(end["transaction_id"].is_string(), "{end}");
        let (_, v) = get(&server, &format!("/api/v1/datasets/{id}/sample"), &env.alice, org).await;
        assert_eq!(v["rows"], json!([["a", "Angeur"], ["b", "Nice"]]), "{v}");
        let files = store.list_prefix(&format!("org_{org}/datasets/{id}/")).await.unwrap();
        assert!(files.iter().all(|f| !f.0.contains("/uploads/")), "{files:?}");

        // A file that does not read: the failure says why, with its arguments.
        let (_, u) = send(&server, "POST", &uploads, &env.alice, org, json!({})).await;
        let upload = format!("{uploads}/{}", u["id"].as_str().unwrap());
        let (s, _) = put_part(&server, &env.alice, org, &format!("{upload}/parts/1"), b"a,b\n1,2,3\n".to_vec()).await;
        assert_eq!(s, 200);
        send(&server, "POST", &format!("{upload}/complete"), &env.alice, org, json!({ "parts": 1 })).await;
        let end = upload_end(&server, &env.alice, org, &upload).await;
        assert_eq!(end["state"], "failed", "{end}");
        assert_eq!(end["code"], "dataset-csv-invalid", "{end}");
        assert_eq!(end["args"]["reason"], "field_count", "{end}");
        let (_, v) = get(&server, &format!("/api/v1/datasets/{id}/sample"), &env.alice, org).await;
        assert_eq!(v["rows"].as_array().unwrap().len(), 2, "the table keeps its version: {v}");

        // A new upload replaces one left open, and frees its parts.
        let (_, first) = send(&server, "POST", &uploads, &env.alice, org, json!({})).await;
        let first = format!("{uploads}/{}", first["id"].as_str().unwrap());
        put_part(&server, &env.alice, org, &format!("{first}/parts/1"), b"a\n1\n".to_vec()).await;
        let (s, second) = send(&server, "POST", &uploads, &env.alice, org, json!({})).await;
        assert_eq!(s, 201, "{second}");
        let (s, e) = put_part(&server, &env.alice, org, &format!("{first}/parts/2"), b"x".to_vec()).await;
        assert_eq!(s, 409, "{e}");
        let (_, old) = get(&server, &first, &env.alice, org).await;
        assert_eq!(old["code"], "dataset-upload-expired", "{old}");

        // Left unfinished for a day: its parts go with the purge.
        let second = format!("{uploads}/{}", second["id"].as_str().unwrap());
        put_part(&server, &env.alice, org, &format!("{second}/parts/1"), b"a\n1\n".to_vec()).await;
        sql(&ctx.db, "UPDATE dataset_uploads SET updated_at = now() - interval '2 days' WHERE state = 'open'").await;
        datasets::purge(&ctx.db, &store).await.unwrap();
        let (_, old) = get(&server, &second, &env.alice, org).await;
        assert_eq!(old["state"], "failed", "{old}");
        let files = store.list_prefix(&format!("org_{org}/datasets/{id}/")).await.unwrap();
        assert!(files.iter().all(|f| !f.0.contains("/uploads/")), "{files:?}");
    })
    .await;
}

/// Lost with its server: another pod takes it, and it stops after too many of them.
#[tokio::test]
#[serial]
async fn a_conversion_lost_with_its_server_starts_again_a_few_times() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = create(&server, &env.alice, org, "lost").await;
        let uploads = format!("/api/v1/datasets/{}/uploads", d["id"].as_str().unwrap());
        let start = || async {
            let (_, u) = send(&server, "POST", &uploads, &env.alice, org, json!({})).await;
            let upload = format!("{uploads}/{}", u["id"].as_str().unwrap());
            put_part(
                &server,
                &env.alice,
                org,
                &format!("{upload}/parts/1"),
                b"a\n1\n".to_vec(),
            )
            .await;
            let (s, u) = send(
                &server,
                "POST",
                &format!("{upload}/complete"),
                &env.alice,
                org,
                json!({ "parts": 1 }),
            )
            .await;
            assert_eq!(s, 202, "{u}");
            upload
        };
        // Four minutes without a beat is lost (C7): no need to wait ten.
        let lost = |attempts: i32| {
            format!(
                "UPDATE dataset_uploads SET state = 'converting', attempts = {attempts}, \
                 heartbeat_at = now() - interval '4 minutes' WHERE state IN ('ready', 'converting')"
            )
        };
        let upload = start().await;
        sql(&ctx.db, &lost(1)).await;
        // The lost pod had opened its transaction: it does not hold the table.
        sql(
            &ctx.db,
            &format!(
                "INSERT INTO dataset_transactions (org_id, dataset_id, kind, heartbeat_at) \
                 VALUES ({org}, '{}', 'snapshot', now() - interval '4 minutes')",
                d["id"].as_str().unwrap()
            ),
        )
        .await;
        let end = upload_end(&server, &env.alice, org, &upload).await;
        assert_eq!(end["state"], "done", "{end}");

        let upload = start().await;
        sql(&ctx.db, &lost(3)).await;
        let end = upload_end(&server, &env.alice, org, &upload).await;
        assert_eq!(end["state"], "failed", "{end}");
        assert_eq!(end["code"], "dataset-upload-lost", "{end}");
    })
    .await;
}

/// Parts sent at once all count, and one whose client is cut does not.
#[tokio::test]
#[serial]
async fn parts_at_once_all_count_and_a_cut_one_does_not() {
    with_app(|server, env, ctx| async move {
        let store = datasets::store_of(&ctx.config).unwrap();
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = create(&server, &env.alice, org, "many").await;
        let id: uuid::Uuid = d["id"].as_str().unwrap().parse().unwrap();
        let uploads = format!("/api/v1/datasets/{id}/uploads");
        let (_, u) = send(&server, "POST", &uploads, &env.alice, org, json!({})).await;
        let upload: uuid::Uuid = u["id"].as_str().unwrap().parse().unwrap();
        let path = format!("{uploads}/{upload}");

        // A client cut in the middle of part 1.
        let cut = futures_util::stream::iter(vec![
            Ok(bytes::Bytes::from_static(b"half of a part")),
            Err(std::io::Error::other("connection reset")),
        ]);
        let refused = datasets::uploads::put_part(&ctx.db, &store, org, id, upload, 1, cut).await;
        assert!(matches!(
            refused,
            Err(datasets::DatasetError::SourceInterrupted)
        ));
        let (_, u) = get(&server, &path, &env.alice, org).await;
        assert_eq!(u["parts"], 0, "{u}");

        let bodies: Vec<(usize, Vec<u8>)> = (1..=8)
            .map(|n| {
                let head = if n == 1 { "n\n" } else { "" };
                (n, format!("{head}{n}\n").into_bytes())
            })
            .collect();
        let sent = futures_util::future::join_all(bodies.into_iter().map(|(n, body)| {
            let part = format!("{path}/parts/{n}");
            let (server, token) = (&server, &env.alice);
            async move { put_part(server, token, org, &part, body).await.0 }
        }))
        .await;
        assert!(sent.iter().all(|s| *s == 200), "{sent:?}");
        let (_, u) = get(&server, &path, &env.alice, org).await;
        assert_eq!(u["parts"], 8, "a part overwrote another: {u}");

        let complete = format!("{path}/complete");
        let (s, u) = send(
            &server,
            "POST",
            &complete,
            &env.alice,
            org,
            json!({ "parts": 8 }),
        )
        .await;
        assert_eq!(s, 202, "{u}");
        let end = upload_end(&server, &env.alice, org, &path).await;
        assert_eq!(end["state"], "done", "{end}");
        let (_, t) = get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
        assert_eq!(t["rows"], 8, "{t}");
    })
    .await;
}

/// A large load is cut into several files, and the same one again is no new version.
#[tokio::test]
#[serial]
async fn a_large_csv_is_written_in_several_files() {
    with_app(|server, env, ctx| async move {
        let store = datasets::store_of(&ctx.config).unwrap();
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = create(&server, &env.alice, org, "large").await;
        let id: uuid::Uuid = d["id"].as_str().unwrap().parse().unwrap();
        // Values that do not shrink, to fill row groups of 64 MiB.
        let line = |i: u64| {
            let h = |k: u64| pnex_core::datasets::fingerprint(&format!("{i}-{k}")).unwrap();
            format!("{i},{}{}{}{}\n", h(1), h(2), h(3), h(4))
        };
        const ROWS: u64 = 600_000;
        let load = || {
            let chunks = (0..ROWS / 1000).map(move |c| {
                let head = if c == 0 { "n,v\n" } else { "" };
                let body: String = (c * 1000..(c + 1) * 1000).map(line).collect();
                Ok::<_, std::io::Error>(bytes::Bytes::from(format!("{head}{body}")))
            });
            datasets::load_csv(
                &ctx.db,
                &store,
                org,
                id,
                pnex_core::datasets::DatasetTransactionKind::Snapshot,
                None,
                None,
                1024 * 1024,
                futures_util::stream::iter(chunks),
            )
        };
        let t = load().await.unwrap();
        assert_eq!(t.rows, ROWS as i64);
        let files = datasets::current_files(&ctx.db, &store, org, id)
            .await
            .unwrap();
        assert!(files.len() > 1, "{} file", files.len());
        assert_eq!(files.iter().map(|f| f.bytes).sum::<u64>(), t.bytes as u64);
        assert_eq!(load().await.unwrap().id, t.id, "the same file again");
    })
    .await;
}

/// The bytes waiting in parts are held to the org's budget, all its uploads together.
#[tokio::test]
#[serial]
async fn the_parts_of_an_org_keep_to_its_budget() {
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        datasets::set_quota(&ctx.db, org, Some(10), 1)
            .await
            .unwrap();
        let budget = datasets::run_bytes(&ctx.db, org).await.unwrap() as usize;
        let mut uploads = Vec::new();
        for name in ["first", "second"] {
            let (_, d) = create(&server, &env.alice, org, name).await;
            let path = format!("/api/v1/datasets/{}/uploads", d["id"].as_str().unwrap());
            let (s, u) = send(&server, "POST", &path, &env.alice, org, json!({})).await;
            assert_eq!(s, 201, "{u}");
            uploads.push(format!("{path}/{}/parts", u["id"].as_str().unwrap()));
        }
        let put = |upload: usize, part: i32, bytes: usize| {
            let path = format!("{}/{part}", uploads[upload]);
            let (server, token) = (&server, &env.alice);
            async move { put_part(server, token, org, &path, vec![b'a'; bytes]).await }
        };
        let (s, u) = put(0, 1, budget - 5).await;
        assert_eq!(s, 200, "{u}");
        let (s, e) = put(1, 1, 6).await;
        assert_eq!(s, 413, "{e}");
        assert_eq!(e["error"], "dataset-source-too-large", "{e}");
        assert_eq!(e["errors"]["args"]["max"], json!(budget), "{e}");
        let (s, u) = put(1, 1, 5).await;
        assert_eq!(s, 200, "{u}");
        // Sent again, a part takes the place of itself.
        let (s, u) = put(0, 1, budget - 5).await;
        assert_eq!(s, 200, "{u}");
    })
    .await;
}

/// D821: the table storage quota of an org is a platform setting.
#[tokio::test]
#[serial]
async fn the_quota_is_set_by_the_platform_admin_only() {
    use sea_orm::ConnectionTrait;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let path = format!("/api/v1/system/orgs/{org}/dataset-quota");
        let auth = format!("Bearer {}", env.alice);
        let call = |method: &'static str, body: Option<Value>| {
            let req = match method {
                "PUT" => server.put(&path).json(&body.unwrap()),
                _ => server.get(&path),
            }
            .add_header("Authorization", auth.clone());
            async move {
                let res = req.await;
                (res.status_code().as_u16(), res.json::<Value>())
            }
        };
        // The org's owner is not enough: anyone who signs up owns an org.
        let (s, e) = call("PUT", Some(json!({ "bytes": 1 }))).await;
        assert_eq!(s, 403, "{e}");
        assert_eq!(e["error"], "platform-admin-required");
        ctx.db
            .execute_unprepared(
                "UPDATE users SET platform_admin = true WHERE email = 'alice@example.com'",
            )
            .await
            .unwrap();
        let (s, q) = call("GET", None).await;
        assert_eq!(s, 200, "{q}");
        assert_eq!(q["bytes"], Value::Null);
        assert_eq!(q["default_bytes"], datasets::QUOTA_BYTES);
        let (s, q) = call("PUT", Some(json!({ "bytes": 0 }))).await;
        assert_eq!(s, 200, "{q}");
        assert_eq!(q["bytes"], 0);

        let (s, d) = create(&server, &env.alice, org, "full").await;
        assert_eq!(s, 201, "{d}");
        let id = d["id"].as_str().unwrap().to_string();
        let (s, e) = load(&server, &env.alice, org, &id, "", "a\n1\n").await;
        assert_eq!(e["error"], "dataset-quota", "{s} {e}");

        let (s, q) = call("PUT", Some(json!({ "bytes": null }))).await;
        assert_eq!(s, 200, "{q}");
        assert_eq!(q["bytes"], Value::Null);
        let (s, t) = load(&server, &env.alice, org, &id, "", "a\n1\n").await;
        assert_eq!(s, 201, "{t}");
    })
    .await;
}

/// D1086: the cap on an org's pipelines at once is a platform setting.
#[tokio::test]
#[serial]
async fn the_pipeline_concurrency_cap_is_set_by_the_platform_admin_only() {
    use sea_orm::ConnectionTrait;
    with_app(|server, env, ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let path = format!("/api/v1/system/orgs/{org}/pipeline-concurrency");
        let auth = format!("Bearer {}", env.alice);
        let call = |method: &'static str, body: Option<Value>| {
            let req = match method {
                "PUT" => server.put(&path).json(&body.unwrap()),
                _ => server.get(&path),
            }
            .add_header("Authorization", auth.clone());
            async move {
                let res = req.await;
                (res.status_code().as_u16(), res.json::<Value>())
            }
        };
        let (s, e) = call("PUT", Some(json!({ "cap": { "runs": 9, "items": 9 } }))).await;
        assert_eq!(
            (s, &e["error"]),
            (403, &json!("platform-admin-required")),
            "{e}"
        );
        ctx.db
            .execute_unprepared(
                "UPDATE users SET platform_admin = true WHERE email = 'alice@example.com'",
            )
            .await
            .unwrap();
        let (s, c) = call("GET", None).await;
        assert_eq!(s, 200, "{c}");
        assert_eq!(
            (&c["cap"], &c["default"]),
            (&Value::Null, &json!({ "runs": 2, "items": 4 }))
        );
        let (s, e) = call("PUT", Some(json!({ "cap": { "runs": 0, "items": 4 } }))).await;
        assert_eq!(
            (s, &e["errors"]["fields"]["cap.runs"]),
            (400, &json!("range:1..64")),
            "{e}"
        );
        let (s, c) = call("PUT", Some(json!({ "cap": { "runs": 3, "items": 8 } }))).await;
        assert_eq!(
            (s, &c["cap"]),
            (200, &json!({ "runs": 3, "items": 8 })),
            "{c}"
        );
        let (_, c) = call("PUT", Some(json!({ "cap": null }))).await;
        assert_eq!(c["cap"], Value::Null);
    })
    .await;
}

/// D823: training code lists the Parquet files of a view and reads each whole.
#[tokio::test]
#[serial]
async fn the_files_of_a_view_are_read_as_parquet() {
    with_app(|server, env, _ctx| async move {
        let org = personal_org(&server, &env.alice).await;
        let (s, d) = create(&server, &env.alice, org, "bars").await;
        assert_eq!(s, 201, "{d}");
        let id = d["id"].as_str().unwrap().to_string();
        let (s, t) = load(
            &server,
            &env.alice,
            org,
            &id,
            "?kind=append",
            "a,b\n1,x\n2,y\n",
        )
        .await;
        assert_eq!(s, 201, "{t}");
        let as_of = t["committed_at"].as_str().unwrap().to_string();
        let (s, t) = load(&server, &env.alice, org, &id, "?kind=append", "a,b\n3,z\n").await;
        assert_eq!(s, 201, "{t}");

        let (s, list) = get(
            &server,
            &format!("/api/v1/datasets/{id}/files"),
            &env.alice,
            org,
        )
        .await;
        assert_eq!(s, 200, "{list}");
        assert_eq!(list["count"], 2);
        assert_eq!(list["results"][0]["index"], 0);
        assert_eq!(list["results"][0]["rows"], 2);
        assert_eq!(list["results"][1]["rows"], 1);
        let (_, old) = get(
            &server,
            &format!("/api/v1/datasets/{id}/files?as_of={as_of}"),
            &env.alice,
            org,
        )
        .await;
        assert_eq!(old["count"], 1, "{old}");

        let res = server
            .get(&format!("/api/v1/datasets/{id}/files/1"))
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 200);
        assert_eq!(
            res.headers()["content-type"],
            "application/vnd.apache.parquet"
        );
        let body = bytes::Bytes::from(res.as_bytes().to_vec());
        assert!(body.starts_with(b"PAR1"));
        let reader = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(body)
            .unwrap()
            .build()
            .unwrap();
        let rows: usize = reader.map(|b| b.unwrap().num_rows()).sum();
        assert_eq!(rows, 1);

        let (s, e) = get(
            &server,
            &format!("/api/v1/datasets/{id}/files/2"),
            &env.alice,
            org,
        )
        .await;
        assert_eq!(s, 404, "{e}");
        let bob_org = personal_org(&server, &env.bob).await;
        let (s, _) = get(
            &server,
            &format!("/api/v1/datasets/{id}/files/0"),
            &env.bob,
            bob_org,
        )
        .await;
        assert_eq!(s, 404, "another org's table is not found");
    })
    .await;
}

/// MK13 (markets-research.md D808): how the current view of a table holds
/// up under many `append` transactions. Prints timings, asserts the rows.
/// `VIEW_APPENDS` sets the count (default 100 000).
#[tokio::test]
#[serial]
#[ignore = "writes up to 100 000 transactions to the object store"]
async fn the_view_holds_many_appends() {
    use std::sync::Arc;
    with_app(|server, env, ctx| async move {
        use arrow_array::{Int64Array, RecordBatch};
        use arrow_schema::{DataType, Field, Schema};
        let org = personal_org(&server, &env.alice).await;
        let id: uuid::Uuid = datasets::create(&ctx.db, org, "many")
            .await
            .unwrap()
            .id
            .parse()
            .unwrap();
        let store = datasets::store_of(&ctx.config).unwrap();
        let total: usize = std::env::var("VIEW_APPENDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(100_000);
        let schema = Arc::new(Schema::new(vec![Field::new("n", DataType::Int64, false)]));
        let started = std::time::Instant::now();
        let mut next_mark = 1_000;
        for i in 0..total {
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![Arc::new(Int64Array::from(vec![i as i64]))],
            )
            .unwrap();
            datasets::append_batch(&ctx.db, &store, org, id, &batch)
                .await
                .unwrap();
            if i + 1 == next_mark || i + 1 == total {
                let t = std::time::Instant::now();
                let files = datasets::current_files(&ctx.db, &store, org, id)
                    .await
                    .unwrap();
                let list = t.elapsed();
                let t = std::time::Instant::now();
                let (s, sample) = get(
                    &server,
                    &format!("/api/v1/datasets/{id}/sample?limit=10"),
                    &env.alice,
                    org,
                )
                .await;
                let read = t.elapsed();
                let t = std::time::Instant::now();
                let (_, one) =
                    get(&server, &format!("/api/v1/datasets/{id}"), &env.alice, org).await;
                eprintln!(
                    "{} appends in {:?}: files listed in {list:?}, sample {s} in {read:?}, \
                     dataset read in {:?}, rows {}",
                    i + 1,
                    started.elapsed(),
                    t.elapsed(),
                    one["rows"]
                );
                assert_eq!(files.len(), i + 1);
                assert_eq!(sample["rows"].as_array().map(Vec::len), Some(10));
                next_mark *= 10;
            }
        }
    })
    .await;
}

/// D1116–D1118: many small appends become one sorted file with the same rows,
/// later than nothing downstream sees; a past read keeps the old files; a
/// file changed under it aborts it; « compact now » is an org admin's.
#[tokio::test]
#[serial]
async fn a_compaction_keeps_the_rows_in_fewer_sorted_files() {
    use std::sync::Arc;
    with_app(|server, env, ctx| async move {
        use arrow_array::{Int64Array, RecordBatch, StringArray};
        use arrow_schema::{DataType, Field, Schema};
        use datasets::compaction;
        let org = personal_org(&server, &env.alice).await;
        let id: uuid::Uuid = datasets::create(&ctx.db, org, "telemetry")
            .await
            .unwrap()
            .id
            .parse()
            .unwrap();
        let store = datasets::store_of(&ctx.config).unwrap();
        let schema = Arc::new(Schema::new(vec![
            Field::new("device", DataType::Utf8, false),
            Field::new("n", DataType::Int64, false),
        ]));
        let append = |i: i64| {
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(StringArray::from(vec![if i % 2 == 0 { "b" } else { "a" }])),
                    Arc::new(Int64Array::from(vec![i])),
                ],
            )
            .unwrap();
            let (db, store) = (ctx.db.clone(), store.clone());
            async move {
                datasets::append_batch(&db, &store, org, id, &batch)
                    .await
                    .unwrap()
            }
        };
        for i in 0..20 {
            append(i).await;
        }
        let path = format!("/api/v1/datasets/{id}");
        let (_, before) = get(&server, &path, &env.alice, org).await;
        assert_eq!(
            (before["files"].as_i64(), before["small_files"].as_i64()),
            (Some(20), Some(20))
        );
        let past = chrono::Utc::now();

        let put_sort = |columns: Value| {
            server
                .put(&format!("{path}/compact-sort"))
                .add_header("Authorization", format!("Bearer {}", env.alice))
                .add_header("X-Org-Id", org.to_string())
                .json(&json!({ "columns": columns }))
        };
        let res = put_sort(json!(["device", "nope"])).await;
        assert_eq!(res.status_code().as_u16(), 400);
        let e = res.json::<Value>();
        assert_eq!(
            e["errors"]["fields"]["columns.1"].as_str(),
            Some("invalid"),
            "{e}"
        );
        let res = put_sort(json!(["device", "n"])).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());

        // Only the server writes a compaction.
        let (s, _) = load(
            &server,
            &env.alice,
            org,
            &id.to_string(),
            "?kind=compact",
            "device,n\na,1\n",
        )
        .await;
        assert_eq!(s, 400);

        // A member may not compact (R2): it is an org admin's.
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        let compact = |token: &str| {
            server
                .post(&format!("{path}/compactions"))
                .add_header("Authorization", format!("Bearer {token}"))
                .add_header("X-Org-Id", org.to_string())
        };
        let res = compact(&env.bob).await;
        assert_eq!(res.status_code().as_u16(), 403, "{}", res.text());
        let res = compact(&env.alice).await;
        assert_eq!(res.status_code().as_u16(), 202, "{}", res.text());
        let t = res.json::<Value>();
        assert_eq!(
            (t["kind"].as_str(), t["state"].as_str()),
            (Some("compact"), Some("open"))
        );
        let res = compact(&env.alice).await;
        assert_eq!(res.json::<Value>()["error"], "dataset-compaction-open");

        let worker = common::spawn_pipeline_worker();
        let wait = |want: &'static str| {
            let (db, store) = (ctx.db.clone(), store.clone());
            let tx = t["id"].as_str().unwrap().to_string();
            async move {
                for _ in 0..240 {
                    compaction::tick(&db, &store).await.unwrap();
                    let rows = sql(
                        &db,
                        &format!("SELECT state FROM dataset_transactions WHERE id = '{tx}'"),
                    )
                    .await;
                    let state: String = rows[0].try_get("", "state").unwrap();
                    if state != "open" {
                        assert_eq!(state, want);
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
                panic!("compaction still open");
            }
        };
        wait("committed").await;

        let (_, after) = get(&server, &path, &env.alice, org).await;
        assert_eq!(after["rows"], 20, "{after}");
        assert_eq!(after["files"], 1, "{after}");
        assert_eq!(
            after["committed_at"], before["committed_at"],
            "no new version (D1118)"
        );
        assert!(after["compacted_at"].is_string(), "{after}");
        let (_, sample) = get(
            &server,
            &format!("{path}/sample?limit=200"),
            &env.alice,
            org,
        )
        .await;
        let rows = sample["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 20);
        assert_eq!(
            (rows[0][0].as_str(), rows[0][1].as_str()),
            (Some("a"), Some("1")),
            "{sample}"
        );
        assert_eq!(rows[19][0], "b");
        let at = past.to_rfc3339().replace('+', "%2B");
        let files = datasets::view_files(&ctx.db, &store, org, id, Some(past))
            .await
            .unwrap();
        assert_eq!(files.len(), 20, "a read before it sees the old files");
        let (s, old) = get(
            &server,
            &format!("{path}/sample?limit=200&as_of={at}"),
            &env.alice,
            org,
        )
        .await;
        assert_eq!((s, old["rows"].as_array().map(Vec::len)), (200, Some(20)));
        let published = sql(
            &ctx.db,
            &format!(
                "SELECT published_at IS NOT NULL AS p FROM dataset_transactions WHERE id = '{}'",
                t["id"].as_str().unwrap()
            ),
        )
        .await;
        assert!(
            published[0].try_get::<bool>("", "p").unwrap(),
            "no dataset.committed event"
        );

        // The covered files leave before the commit: nothing is replaced.
        for i in 20..23 {
            append(i).await;
        }
        let res = compact(&env.alice).await;
        assert_eq!(res.status_code().as_u16(), 202, "{}", res.text());
        let t = res.json::<Value>();
        load(
            &server,
            &env.alice,
            org,
            &id.to_string(),
            "?kind=snapshot",
            "device,n\na,1\n",
        )
        .await;
        let tx = t["id"].as_str().unwrap().to_string();
        for _ in 0..240 {
            compaction::tick(&ctx.db, &store).await.unwrap();
            let r = sql(
                &ctx.db,
                &format!("SELECT state, code FROM dataset_transactions WHERE id = '{tx}'"),
            )
            .await;
            if r[0].try_get::<String>("", "state").unwrap() != "open" {
                assert_eq!(r[0].try_get::<String>("", "state").unwrap(), "aborted");
                assert_eq!(
                    r[0].try_get::<String>("", "code").unwrap(),
                    "dataset-compaction-conflict"
                );
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let (_, d) = get(&server, &path, &env.alice, org).await;
        assert_eq!(
            (d["rows"].as_i64(), d["files"].as_i64()),
            (Some(1), Some(1)),
            "{d}"
        );
        worker.abort();
    })
    .await;
}

/// A Parquet file sent in parts keeps its types; the pipeline worker reads its rows.
#[tokio::test]
#[serial]
async fn a_parquet_file_sent_in_parts_keeps_its_types() {
    use arrow_array::{Float64Array, RecordBatch, StringArray, TimestampMicrosecondArray};
    use arrow_schema::{DataType, Field, Schema, TimeUnit};
    let parquet = |price: &str, from: i64| {
        let schema = std::sync::Arc::new(Schema::new(vec![
            Field::new(
                "at",
                DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
                true,
            ),
            Field::new("symbol", DataType::Utf8, true),
            Field::new(price, DataType::Float64, true),
        ]));
        let at =
            TimestampMicrosecondArray::from_iter_values((from..from + 1000).map(|n| n * 1_000_000));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                std::sync::Arc::new(at.with_timezone("UTC")),
                std::sync::Arc::new(StringArray::from(vec!["eurusd"; 1000])),
                std::sync::Arc::new(Float64Array::from_iter_values(
                    (0..1000).map(|n| n as f64 / 4.0),
                )),
            ],
        )
        .unwrap();
        let mut out = Vec::new();
        let mut w = parquet::arrow::ArrowWriter::try_new(&mut out, schema, None).unwrap();
        w.write(&batch).unwrap();
        w.close().unwrap();
        out
    };
    with_app(|server, env, ctx| async move {
        let _worker = common::spawn_pipeline_worker();
        let store = datasets::store_of(&ctx.config).unwrap();
        let org = personal_org(&server, &env.alice).await;
        let (_, d) = create(&server, &env.alice, org, "ticks").await;
        let path = format!("/api/v1/datasets/{}", d["id"].as_str().unwrap());
        let upload = async |kind: &str, file: &[u8]| {
            let uploads = format!("{path}/uploads");
            let (s, u) = send(
                &server,
                "POST",
                &uploads,
                &env.alice,
                org,
                json!({ "kind": kind }),
            )
            .await;
            assert_eq!(s, 201, "{u}");
            let upload = format!("{uploads}/{}", u["id"].as_str().unwrap());
            let (a, b) = file.split_at(file.len() / 2);
            for (n, part) in [(1, a), (2, b)] {
                let to = format!("{upload}/parts/{n}");
                let (s, u) = put_part(&server, &env.alice, org, &to, part.to_vec()).await;
                assert_eq!(s, 200, "{u}");
            }
            let complete = format!("{upload}/complete");
            let (s, u) = send(
                &server,
                "POST",
                &complete,
                &env.alice,
                org,
                json!({ "parts": 2 }),
            )
            .await;
            assert_eq!(s, 202, "{u}");
            upload_end(&server, &env.alice, org, &upload).await
        };
        let end = upload("snapshot", &parquet("bid", 0)).await;
        assert_eq!(end["state"], "done", "{end}");
        let end = upload("append", &parquet("bid", 1000)).await;
        assert_eq!(end["state"], "done", "{end}");
        let (_, d) = get(&server, &path, &env.alice, org).await;
        assert_eq!(d["rows"], 2000, "{d}");
        let types: Vec<_> = d["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| &c["data_type"])
            .collect();
        assert_eq!(types, ["timestamp", "text", "float64"], "{d}");
        let by = sql(
            &ctx.db,
            "SELECT created_by FROM dataset_transactions WHERE state = 'committed'",
        )
        .await;
        assert!(by.iter().all(|r| r
            .try_get::<Option<i64>>("", "created_by")
            .unwrap()
            .is_some()));

        // Other columns, then a file cut short: the table keeps its version.
        let end = upload("append", &parquet("ask", 2000)).await;
        assert_eq!(end["code"], "dataset-schema-mismatch", "{end}");
        let whole = parquet("bid", 2000);
        let end = upload("append", &whole[..whole.len() - 100]).await;
        assert_eq!(end["code"], "dataset-parquet-invalid", "{end}");
        // Rows damaged, the footer whole: the worker says so.
        let mut damaged = whole;
        damaged[8..4000].fill(0xff);
        let end = upload("append", &damaged).await;
        assert_eq!(end["code"], "dataset-parquet-invalid", "{end}");
        let (_, d) = get(&server, &path, &env.alice, org).await;
        assert_eq!(d["rows"], 2000, "{d}");
        let files = store
            .list_prefix(&format!(
                "org_{org}/datasets/{}/",
                d["id"].as_str().unwrap()
            ))
            .await
            .unwrap();
        assert!(
            files.iter().all(|f| !f.0.contains("/uploads/")),
            "{files:?}"
        );
    })
    .await;
}
