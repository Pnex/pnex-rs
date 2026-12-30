//! Continuous pipelines from end to end (pipelines.md D1607-D1611): rows of a Table to
//! Iggy, Arroyo, results in a Table. Exact through a stop, a kill, and a late start.
//!
//! Needs PostgreSQL, RustFS, Iggy (PNEX_TEST_APP_IGGY_URL) and, for the last test,
//! Arroyo (PNEX_ARROYO_BIN); without it, that test is skipped.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use arrow_array::{Float64Array, RecordBatch, StringArray, TimestampMicrosecondArray};
use arrow_schema::{DataType, Field, Schema, TimeUnit};
use loco_rs::app::AppContext;
use pnex_backend::app::App;
use pnex_backend::services::{artifact_store::S3Store, datasets, pipeline_stream};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

struct Env {
    server: axum_test::TestServer,
    ctx: AppContext,
    store: S3Store,
    alice: String,
    bob: String,
    org: i64,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let token = |n: &str, name: &str| {
        let id = format!("00000000-0000-0000-0000-00000000000{n}");
        common::valid_token(&base, &id, name, &format!("{name}@example.com"))
    };
    let (alice, bob) = (token("a", "alice"), token("b", "bob"));
    let config = loco_rs::testing::request::RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let worker = common::spawn_pipeline_worker();
            let store = datasets::store_of(&ctx.config).unwrap();
            let me = server
                .get("/api/v1/user-info")
                .add_header("Authorization", format!("Bearer {alice}"))
                .await
                .json::<Value>();
            let org = me["orgs"][0]["id"].as_i64().unwrap();
            let ctx = ctx.clone();
            f(Env {
                server,
                ctx,
                store,
                alice,
                bob,
                org,
            })
            .await;
            worker.abort();
        },
    )
    .await;
}

impl Env {
    async fn call(&self, token: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let path = format!("/api/v1{path}");
        let req = match method {
            "GET" => self.server.get(&path),
            "PUT" => self.server.put(&path).json(&body),
            "DELETE" => self.server.delete(&path),
            _ => self.server.post(&path).json(&body),
        };
        let res = req
            .add_header("Authorization", format!("Bearer {token}"))
            .add_header("X-Org-Id", self.org.to_string())
            .await;
        let body = serde_json::from_str(&res.text()).unwrap_or(Value::Null);
        (res.status_code().as_u16(), body)
    }

    async fn stream(&self, id: &str, act: &str) -> (u16, Value) {
        let path = format!("/pipelines/{id}/stream{act}");
        let method = if act.is_empty() { "GET" } else { "POST" };
        self.call(&self.alice, method, &path, Value::Null).await
    }

    /// Rows `(second, host, value)` committed as one write.
    async fn write(&self, table: Uuid, rows: &[(i64, &str, f64)]) {
        let at = rows.iter().map(|r| r.0 * 1_000_000);
        let at = TimestampMicrosecondArray::from_iter_values(at).with_timezone("+00:00");
        let time = DataType::Timestamp(TimeUnit::Microsecond, Some("+00:00".into()));
        let schema = Schema::new(vec![
            Field::new("at", time, true),
            Field::new("host", DataType::Utf8, true),
            Field::new("value", DataType::Float64, true),
        ]);
        let batch = RecordBatch::try_new(
            Arc::new(schema),
            vec![
                Arc::new(at),
                Arc::new(StringArray::from_iter_values(rows.iter().map(|r| r.1))),
                Arc::new(Float64Array::from_iter_values(rows.iter().map(|r| r.2))),
            ],
        )
        .unwrap();
        datasets::append_batch(&self.ctx.db, &self.store, self.org, table, &batch)
            .await
            .unwrap();
    }

    async fn sql(&self, q: &str) -> Vec<Value> {
        let q = format!("SELECT to_jsonb(t) AS j FROM ({q}) t");
        self.ctx
            .db
            .query_all_raw(Statement::from_string(DatabaseBackend::Postgres, q))
            .await
            .unwrap()
            .iter()
            .map(|r| r.try_get("", "j").unwrap())
            .collect()
    }

    async fn pipeline(&self, name: &str) -> String {
        let body = json!({ "name": name, "document": document(name) });
        let (s, p) = self.call(&self.alice, "POST", "/pipelines", body).await;
        assert_eq!(s, 201, "{p}");
        p["id"].as_str().unwrap().to_string()
    }

    async fn measures(&self) -> Uuid {
        let body = json!({ "name": "Measures" });
        let (s, t) = self.call(&self.alice, "POST", "/datasets", body).await;
        assert_eq!(s, 201, "{t}");
        let id = t["id"].as_str().unwrap().parse().unwrap();
        // Rows of before the start: never read.
        self.write(id, &[(1_000, "old", 1.0)]).await;
        id
    }
}

fn document(result: &str) -> String {
    format!(
        "key: live\nsteps:\n  - stream:\n      as: r\n      late: 1s\n      tables: {{m: {{table: Measures, time: at}}}}\n      sql: \"SELECT w.start AS at, host, n, total FROM (SELECT tumble(interval '10 seconds') AS w, host, count(*) AS n, sum(value) AS total FROM m GROUP BY 1, 2)\"\n  - write: {{from: r, table: {{name: \"{result}\", key: [at, host]}}}}\n"
    )
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_continuous_pipeline_is_started_and_stopped_by_who_may() {
    with_app(|e| async move {
        e.measures().await;
        let bad = document("Live").replace("sum(value)", "sum(nothing)");
        let body = json!({ "name": "bad", "document": bad });
        let (s, b) = e.call(&e.alice, "POST", "/pipelines", body).await;
        assert_eq!(
            (s, &b["error"]),
            (409, &json!("pipeline-sql-invalid")),
            "{b}"
        );
        let bad = document("Live").replace("key: [at, host]", "key: [at, city]");
        let body = json!({ "name": "bad", "document": bad });
        let (s, b) = e.call(&e.alice, "POST", "/pipelines", body).await;
        assert_eq!(
            (s, &b["error"]),
            (409, &json!("pipeline-sql-invalid")),
            "{b}"
        );

        let id = e.pipeline("Live").await;
        let (s, b) = e.stream(&id, "").await;
        assert_eq!((s, &b["state"]), (200, &json!("stopped")), "{b}");
        let runs = format!("/pipelines/{id}/runs");
        let (s, b) = e.call(&e.alice, "POST", &runs, json!({})).await;
        assert_eq!(
            (s, &b["error"]),
            (409, &json!("pipeline-continuous")),
            "{b}"
        );

        let schedule = format!("/pipelines/{id}/schedule");
        let hourly = json!({ "recurrence": "1h" });
        let (s, b) = e.call(&e.alice, "PUT", &schedule, hourly).await;
        assert_eq!(
            (s, &b["error"]),
            (409, &json!("pipeline-continuous")),
            "{b}"
        );

        // Another org, then a reader of this one.
        let start = format!("/pipelines/{id}/stream/start");
        let (s, _) = e.call(&e.bob, "POST", &start, Value::Null).await;
        assert_eq!(s, 403);
        common::join_org(
            &e.server,
            &e.alice,
            &e.bob,
            e.org,
            "bob@example.com",
            "viewer",
        )
        .await;
        let (s, b) = e.call(&e.bob, "POST", &start, Value::Null).await;
        assert_eq!((s, &b["error"]), (403, &json!("access-denied")), "{b}");
        let stop = format!("/pipelines/{id}/stream/stop");
        let (s, _) = e.call(&e.bob, "POST", &stop, Value::Null).await;
        assert_eq!(s, 403);

        let (s, b) = e.stream(&id, "/start").await;
        assert_eq!((s, &b["state"]), (200, &json!("starting")), "{b}");
        let (s, b) = e.stream(&id, "/start").await;
        assert_eq!(
            (s, &b["error"]),
            (409, &json!("pipeline-run-active")),
            "{b}"
        );
        let (s, b) = e
            .call(&e.alice, "DELETE", &format!("/pipelines/{id}"), Value::Null)
            .await;
        assert_eq!(
            (s, &b["error"]),
            (409, &json!("pipeline-run-active")),
            "{b}"
        );
        for name in ["Live 2", "Live 3"] {
            let other = e.pipeline(name).await;
            assert_eq!(e.stream(&other, "/start").await.0, 200);
        }
        let other = e.pipeline("Live 4").await;
        let (s, b) = e.stream(&other, "/start").await;
        assert_eq!(
            (s, &b["error"]),
            (409, &json!("pipeline-stream-limit")),
            "{b}"
        );

        let (s, b) = e.stream(&id, "/stop").await;
        assert_eq!((s, &b["state"]), (200, &json!("stopped")), "{b}");
        let ended = e
            .sql(&format!(
                "SELECT state FROM pipeline_runs WHERE pipeline = '{id}'"
            ))
            .await;
        assert_eq!(ended, [json!({ "state": "stopped" })]);

        // Who started it leaves the org: it stops within the minute.
        e.ctx
            .db
            .execute_unprepared(
                "UPDATE pipeline_streams SET started_by = 999999 WHERE state = 'starting'",
            )
            .await
            .unwrap();
        pipeline_stream::pass(&e.ctx, &mut pipeline_stream::Passes::default()).await;
        let states = e
            .sql("SELECT DISTINCT state FROM pipeline_streams WHERE started_by = 999999")
            .await;
        assert_eq!(states, [json!({ "state": "failed" })]);
    })
    .await;
}

/// Kills, as a crash would, what runs the pipeline.
fn crash(pipeline: &str) -> usize {
    let mut killed = 0;
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        let line = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        if String::from_utf8_lossy(&line).contains(&format!("pipeline-streams/{pipeline}")) {
            // SAFETY: plain syscall on a process this test started.
            killed += (unsafe { libc::kill(pid, libc::SIGKILL) } == 0) as usize;
        }
    }
    killed
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn every_row_counts_once_through_a_stop_and_a_crash() {
    let Some(settings) = pnex_pipeline_worker::arroyo::Settings::from_env() else {
        eprintln!("PNEX_ARROYO_BIN unset — skipped");
        return;
    };
    with_app(|e| async move {
        let table = e.measures().await;
        let id = e.pipeline("Live").await;
        let (s, b) = e.stream(&id, "/start").await;
        assert_eq!(s, 200, "{b}");

        let (leave, left) = tokio::sync::watch::channel(false);
        let worker = common::pipeline_worker().await;
        let arroyo = tokio::spawn(async move {
            pnex_pipeline_worker::arroyo::supervise(&worker, settings, left).await
        });
        let ctx = e.ctx.clone();
        let server = tokio::spawn(async move {
            let mut kept = pipeline_stream::Passes::default();
            loop {
                pipeline_stream::pass(&ctx, &mut kept).await;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });

        let until = |want: &'static str, limit: u64| {
            let (e, id) = (&e, id.clone());
            async move {
                let started = Instant::now();
                loop {
                    let (_, b) = e.stream(&id, "").await;
                    let done = match want.parse::<i64>() {
                        Ok(rows) => b["rows"].as_i64() >= Some(rows),
                        Err(_) => b["state"] == want,
                    };
                    if done {
                        return b;
                    }
                    let waited = started.elapsed().as_secs();
                    assert!(waited < limit, "no {want} after {waited} s: {b}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        };
        let t0 = chrono::Utc::now().timestamp() / 10 * 10;
        let window = |n: i64| -> Vec<(i64, &str, f64)> {
            (0..10)
                .flat_map(|s| [(t0 + n * 10 + s, "a", 1.0), (t0 + n * 10 + s, "b", 2.0)])
                .collect()
        };
        // Arroyo's time is the one of the oldest row of its last batch: a window closes
        // with the first batch that holds only later rows, its last one more than a second
        // after the last one of the batch before.
        let batch = || tokio::time::sleep(Duration::from_secs(5));
        until("running", 120).await;
        e.write(table, &window(0)).await;
        e.write(table, &window(1)).await;
        // A device whose clock is a year ahead holds nothing back.
        e.write(table, &[(t0 + 31_536_000, "ahead", 1.0)]).await;
        batch().await;

        // A crash in the middle of a window.
        e.write(table, &window(2)[..10]).await;
        until("2", 120).await;
        assert!(crash(&id) > 0);
        e.write(table, &window(2)[10..]).await;
        e.write(table, &window(3)).await;
        // The state still says running until the worker sees the crash.
        until("restarting", 60).await;
        until("running", 180).await;
        batch().await;
        e.write(table, &window(4)[..4]).await;
        until("6", 180).await;
        assert!(e.stream(&id, "").await.1["restarts"].as_i64() >= Some(1));

        // Stopped, rows go on, started again: it carries on.
        assert_eq!(e.stream(&id, "/stop").await.0, 200);
        e.write(table, &window(4)[4..]).await;
        assert_eq!(e.stream(&id, "/start").await.0, 200);
        e.write(table, &window(5)).await;
        let mut waited = 0;
        let result = loop {
            let (_, tables) = e.call(&e.alice, "GET", "/datasets", Value::Null).await;
            let all = tables["results"].as_array().unwrap();
            let t = all.iter().find(|t| t["name"] == "Live").unwrap().clone();
            if t["rows"].as_i64() >= Some(12) || waited > 180 {
                break t["id"].as_str().unwrap().to_string();
            }
            // Time goes on after window 5: it closes.
            e.write(table, &[(t0 + 600 + waited * 2, "end", 0.0)]).await;
            waited += 1;
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        let path = format!("/datasets/{result}/sample?limit=100");
        let (s, sample) = e.call(&e.alice, "GET", &path, Value::Null).await;
        assert_eq!(s, 200, "{sample}");
        let mut got: Vec<String> = sample["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.to_string())
            .filter(|r| !r.contains("\"end\""))
            .collect();
        got.sort();
        println!("{got:#?}");
        assert_eq!(got.len(), 12, "each window and host once");
        for (n, r) in got.iter().enumerate() {
            // Sorted by time then host: `a` sums 10 rows of 1, `b` 10 rows of 2.
            let total = if n % 2 == 0 { "10.0" } else { "20.0" };
            assert!(r.contains(total) && !r.contains("old"), "{r}");
        }

        // Rows are erased while Arroyo runs: it stops, forgets them, and starts again.
        pipeline_stream::erased(&e.ctx.db, table).await.unwrap();
        let started = Instant::now();
        let again = loop {
            let (_, b) = e.stream(&id, "").await;
            if b["code"] == "pipeline-stream-lost" && b["checkpoint_at"].is_string() {
                break b;
            }
            assert!(started.elapsed().as_secs() < 120, "not started again: {b}");
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        assert_eq!(again["state"], "running", "{again}");

        // A total that never ends: only Arroyo knows that it cannot write it.
        let endless = "key: live\nsteps:\n  - stream:\n      as: r\n      tables: {m: {table: Measures, time: at}}\n      sql: \"SELECT host, count(*) AS n FROM m GROUP BY host\"\n  - write: {from: r, table: {name: Endless, key: [host]}}\n";
        let body = json!({ "name": "Endless", "document": endless });
        let (s, p) = e.call(&e.alice, "POST", "/pipelines", body).await;
        assert_eq!(s, 201, "{p}");
        let endless = p["id"].as_str().unwrap();
        assert_eq!(e.stream(endless, "/start").await.0, 200);
        let started = Instant::now();
        let refused = loop {
            let (_, b) = e.stream(endless, "").await;
            if b["state"] == "failed" || started.elapsed().as_secs() > 60 {
                break b;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        assert_eq!(refused["code"], "pipeline-sql-invalid", "{refused}");
        assert!(refused["args"]["reason"].as_str().unwrap().len() > 10);

        let _ = leave.send(true);
        arroyo.await.unwrap();
        assert_eq!(crash(&id), 0, "nothing outlives the worker");
        server.abort();
    })
    .await;
}
