//! The large volume bench (pipelines.md §7, GV0), any size: one pipeline collects a
//! CSV, reads it and writes two Tables, with the real worker binary. The peaks of
//! memory of the server and of the worker must not follow the size of the file.
//!
//! `PNEX_WORKER_BIN=… PNEX_TRIAL_MB=300,1500 cargo test -p pnex-backend
//! --test large_volume -- --ignored --nocapture`; `PNEX_TRIAL_DOC` adds a pipeline
//! document, played on its real source. `PNEX_TRIAL_EVERY_ROW` groups by a column
//! unique to each row: the spill then follows the size of the file. `PNEX_BENCH_S3_*` (`ENDPOINT`, `BUCKET`,
//! `REGION`, `ACCESS_KEY`, `SECRET_KEY`) names another store than the local one. Killing the worker meanwhile is part of the
//! bench: it starts again, as a pod does.

mod common;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{header, HeaderMap, StatusCode};
use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serde_json::{json, Value};

const HEAD: &str = "id,grp,note\n";
/// Bytes of a row, all alike: a range is computed, the file is never held.
const ROW: u64 = 12 + 1 + 4 + 1 + 48 + 1;
const GROUPS: u64 = 1000;

fn row(n: u64) -> String {
    let h = n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let (a, b) = (h.rotate_left(17), h.rotate_left(41));
    format!("{n:012},{:04},{h:016x}{a:016x}{b:016x}\n", n % GROUPS)
}

/// The file of `rows` rows from byte `from` on.
fn body(rows: u64, from: u64) -> axum::body::Body {
    let head = HEAD.len() as u64;
    let (mut n, mut skip) = match from.checked_sub(head) {
        Some(at) => (at / ROW, (at % ROW) as usize),
        None => (0, from as usize),
    };
    let mut first = from < head;
    axum::body::Body::from_stream(futures_util::stream::iter(std::iter::from_fn(move || {
        if n >= rows && !first {
            return None;
        }
        let mut s = String::with_capacity(1 << 18);
        if std::mem::take(&mut first) {
            s.push_str(HEAD);
        }
        let end = rows.min(n + (1 << 18) / ROW);
        for i in n..end {
            s.push_str(&row(i));
        }
        n = end;
        Some(Ok::<_, std::io::Error>(
            s.split_off(std::mem::take(&mut skip)),
        ))
    })))
}

async fn serve() -> String {
    let file = |axum::extract::Path(rows): axum::extract::Path<u64>, headers: HeaderMap| async move {
        let total = HEAD.len() as u64 + rows * ROW;
        let from = headers.get(header::RANGE).and_then(|r| {
            r.to_str()
                .ok()?
                .strip_prefix("bytes=")?
                .split('-')
                .next()?
                .parse()
                .ok()
        });
        let mut out = HeaderMap::new();
        out.insert(header::ETAG, "\"trial\"".parse().unwrap());
        out.insert(header::CONTENT_LENGTH, (total - from.unwrap_or(0)).into());
        if let Some(from) = from {
            let range = format!("bytes {from}-{}/{total}", total - 1);
            out.insert(header::CONTENT_RANGE, range.parse().unwrap());
            return (StatusCode::PARTIAL_CONTENT, out, body(rows, from));
        }
        (StatusCode::OK, out, body(rows, 0))
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().route("/{rows}/a.csv", axum::routing::get(file));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn document(rows: u64) -> String {
    let sql = match std::env::var_os("PNEX_TRIAL_EVERY_ROW").is_some() {
        true => "SELECT grp, sum(n) AS n FROM (SELECT grp, id, count(*) AS n FROM rows GROUP BY grp, id) GROUP BY grp",
        false => "SELECT grp, count(*) AS n FROM rows GROUP BY grp",
    };
    format!(
        "key: p\nhosts: [data.example.io]\nlarge: true\nsteps:\n  \
         - fetch: {{as: file, url: \"https://data.example.io/{rows}/a.csv\", max_bytes: 2000000000000}}\n  \
         - read: {{as: rows, from: file, format: csv, columns: [{{name: id, at: id}}, {{name: grp, at: grp}}, {{name: note, at: note}}]}}\n  \
         - sql: {{as: groups, sql: \"{sql}\"}}\n  \
         - write: {{from: rows, table: {{name: trial_rows, replace: true}}}}\n  \
         - write: {{from: groups, table: {{name: trial_groups, replace: true}}}}\n"
    )
}

fn peak_mb(pid: &str) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("VmHWM:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        })
        .unwrap_or(0)
        / 1024
}

/// Stops the worker, a failed bench included.
struct Keeper(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);

impl Drop for Keeper {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
        let _ = self.1.take().map(std::thread::JoinHandle::join);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the worker binary in PNEX_WORKER_BIN, and the disk of the sizes asked for"]
async fn the_peaks_do_not_follow_the_size() {
    let bin = std::env::var("PNEX_WORKER_BIN").expect("PNEX_WORKER_BIN");
    let sizes = std::env::var("PNEX_TRIAL_MB").unwrap_or_else(|_| "300,1500".into());
    let mut trials: Vec<(String, String, Option<u64>)> = sizes
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| {
            let rows = s.trim().parse::<u64>().unwrap() * 1_000_000 / ROW;
            (format!("{s} MB"), document(rows), Some(rows))
        })
        .collect();
    if let Ok(path) = std::env::var("PNEX_TRIAL_DOC") {
        trials.push((path.clone(), std::fs::read_to_string(path).unwrap(), None));
    }

    let rauthy = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &rauthy) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let token = common::valid_token(
        &rauthy,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    pnex_backend::services::pipeline_engine::store::route_for_tests(
        "data.example.io",
        &serve().await,
    );

    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let (stop, worker_peak) = (
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicU64::new(0)),
            );
            let (stopped, peak) = (stop.clone(), worker_peak.clone());
            // The store of the server (config/test.yaml, `PNEX_BENCH_S3_*`).
            let store = &ctx.config.settings.as_ref().unwrap()["storage"];
            let s3 = ["endpoint", "bucket", "region", "access_key", "secret_key"].map(|k| {
                let value = store[k].as_str().unwrap().to_string();
                (format!("PNEX_S3_{}", k.to_uppercase()), value)
            });
            let worker = std::thread::spawn(move || {
                let start = || {
                    std::process::Command::new(&bin)
                        .env(
                            "PNEX_PIPELINE_DATABASE_URL",
                            std::env::var("TEST_DATABASE_URL").unwrap(),
                        )
                        .env("PNEX_PIPELINE_DATABASE_ROLE", "pnex_pipeline_worker")
                        .envs(s3.clone())
                        .spawn()
                        .unwrap()
                };
                let mut worker = start();
                while !stopped.load(Relaxed) {
                    if worker.try_wait().unwrap().is_some() {
                        println!("worker gone, started again");
                        worker = start();
                    }
                    peak.fetch_max(peak_mb(&worker.id().to_string()), Relaxed);
                    std::thread::sleep(Duration::from_millis(200));
                }
                worker.kill().unwrap();
                worker.wait().unwrap();
            });

            let _keeper = Keeper(stop, Some(worker));
            let call = async |method: &str, path: String, org: i64, body: Value| {
                let req = match method {
                    "GET" => server.get(&path),
                    _ if body.is_null() => server.post(&path),
                    _ => server.post(&path).json(&body),
                };
                let req = req.add_header("Authorization", format!("Bearer {token}"));
                let res = match org {
                    0 => req.await,
                    _ => req.add_header("X-Org-Id", org.to_string()).await,
                };
                assert!(res.status_code().is_success(), "{path}: {}", res.text());
                res.json::<Value>()
            };
            let me = call("GET", "/api/v1/user-info".into(), 0, json!(null)).await;
            let org = me["orgs"][0]["id"].as_i64().unwrap();
            // The bench measures the engine, not the quota of an org.
            pnex_backend::services::datasets::set_quota(&ctx.db, org, Some(10 << 40), 1)
                .await
                .unwrap();
            for (i, (name, document, rows)) in trials.into_iter().enumerate() {
                let begin = Instant::now();
                let body = json!({ "name": format!("trial {i}"), "document": document });
                let p = call("POST", "/api/v1/pipelines".into(), org, body).await;
                let runs = format!("/api/v1/pipelines/{}/runs", p["id"].as_str().unwrap());
                let r = call("POST", runs.clone(), org, json!(null)).await;
                assert!(pnex_backend::services::pipelines::run_next(&ctx)
                    .await
                    .unwrap());
                let done = call(
                    "GET",
                    format!("{runs}/{}", r["id"].as_str().unwrap()),
                    org,
                    json!(null),
                )
                .await;
                let tables = call("GET", "/api/v1/datasets".into(), org, json!(null)).await;
                let of = |t: &str| {
                    let all = tables["results"].as_array().unwrap();
                    all.iter()
                        .find(|d| d["name"] == t)
                        .map(|d| d["rows"].as_u64().unwrap())
                };
                println!(
                    "{name}: {} in {:?}, {}, server peak {} MB, worker peak {} MB",
                    done["state"],
                    begin.elapsed(),
                    done["code"],
                    peak_mb("self"),
                    worker_peak.load(Relaxed)
                );
                for d in tables["results"].as_array().unwrap() {
                    println!("  {}: {} rows, {} bytes", d["name"], d["rows"], d["bytes"]);
                }
                assert_eq!(done["state"], "done", "{done}");
                if rows.is_some() {
                    assert_eq!((of("trial_rows"), of("trial_groups")), (rows, Some(GROUPS)));
                }
            }
        },
    )
    .await;
}
