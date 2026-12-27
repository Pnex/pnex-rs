//! The pipeline engine on a real base (pipelines.md D937, D941): runs
//! write the org's table and keep the state of each row, so that a row done
//! is never asked again and an empty one waits its days.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{TimeZone, Utc};
use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::datasets;
use pnex_backend::services::pipeline_engine::blob::Blob;
use pnex_backend::services::pipeline_engine::store::{fixture, run_for_org, shipped, DatasetSink};
use pnex_backend::services::pipeline_engine::{Failure, Req, Sink, Transport};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{json, Value};
use serial_test::serial;

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, loco_rs::app::AppContext, String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let token = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let worker = common::spawn_pipeline_worker();
            f(server, ctx.clone(), token).await;
            worker.abort();
        },
    )
    .await;
}

/// The fixtures of the pack's own test, counted.
struct Fixtures {
    calls: AtomicUsize,
}

impl Fixtures {
    fn answer(&self, url: &reqwest::Url) -> Option<Blob> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let base = "https://www.histdata.com/download-free-forex-historical-data/?/metatrader/1-minute-bar-quotes/eurusd/";
        let file = match url.as_str() {
            u if u == format!("{base}2024") => "histdata_page_2024.html",
            u if u == format!("{base}2025") => "histdata_page_2025.html",
            "https://www.histdata.com/get.php" => "histdata_eurusd_2024.zip",
            _ => return None,
        };
        fixture("markets", file).map(|b| Blob::Mem(b.to_vec().into()))
    }
}

impl Transport for Fixtures {
    async fn get(&self, url: &reqwest::Url, _: &Req) -> Result<Option<Blob>, Failure> {
        Ok(self.answer(url))
    }

    async fn post_form(
        &self,
        url: &reqwest::Url,
        _: Option<&reqwest::Url>,
        fields: &[(String, String)],
        _: &Req,
    ) -> Result<Option<Blob>, Failure> {
        assert!(
            fields.iter().any(|(k, v)| k == "tk" && !v.is_empty()),
            "{fields:?}"
        );
        Ok(self.answer(url))
    }
}

/// D1333: the small files of a run make one version of the table (O98), and a
/// write that fails marks none of its items.
#[tokio::test]
#[serial]
async fn a_run_of_small_files_is_one_transaction() {
    struct Days;
    impl Transport for Days {
        async fn get(&self, _: &reqwest::Url, _: &Req) -> Result<Option<Blob>, Failure> {
            Ok(fixture("markets", "dukascopy_xauusd_bid_m1.bi5")
                .map(|b| Blob::Mem(b.to_vec().into())))
        }

        async fn post_form(
            &self,
            url: &reqwest::Url,
            _: Option<&reqwest::Url>,
            _: &[(String, String)],
            r: &Req,
        ) -> Result<Option<Blob>, Failure> {
            self.get(url, r).await
        }
    }
    with_app(|server, ctx, token| async move {
        let auth = format!("Bearer {token}");
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", auth.clone())
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let res = server
            .post("/api/v1/ontology/packs/markets/install")
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert!(res.status_code().is_success(), "{}", res.text());
        let res = server
            .patch(&common::fresh(&server, "PATCH", "/api/v1/ontology/packs/markets/settings", auth.clone(), org.to_string()).await)
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({ "values": { "dukascopy_m1_symbols": "xauusd", "dukascopy_m1_from": "2024-03-04" } }))
            .await;
        assert!(res.status_code().is_success(), "{}", res.text());
        let sp = shipped().iter().find(|p| p.id() == "markets/dukascopy_m1").unwrap();
        let store = datasets::store_of(&ctx.config).unwrap();
        let now = Utc.with_ymd_and_hms(2024, 3, 8, 12, 0, 0).unwrap();

        // The table has other columns: nothing is written, so no item is marked
        // and the next run reads them.
        let other = datasets::create(&ctx.db, org, "dukascopy_ohlcv_1m").await.unwrap().id;
        let res = server
            .post(&format!("/api/v1/datasets/{other}/transactions/csv"))
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .text("a;b\n1;2\n")
            .await;
        assert_eq!(res.status_code(), 201, "{}", res.text());
        let out = run_for_org(&ctx.db, &store, org, sp, &Days, now, None).await.unwrap();
        assert_eq!(out.failure.map(|f| f.code), Some("schema"));
        assert!(out.items.is_empty(), "{:?}", out.items);
        let res = server
            .delete(&format!("/api/v1/datasets/{other}"))
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(res.status_code(), 204, "{}", res.text());

        let out = run_for_org(&ctx.db, &store, org, sp, &Days, now, None).await.unwrap();
        assert!(out.failure.is_none(), "{:?}", out.failure);
        assert!(out.items.len() > 1, "{:?}", out.items);
        let r = ctx
            .db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT count(*) AS n, sum(t.rows)::bigint AS rows FROM dataset_transactions t \
                     JOIN datasets d ON d.id = t.dataset_id WHERE d.org_id = {org} \
                     AND d.name = 'dukascopy_ohlcv_1m' AND t.state = 'committed'"
                ),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.try_get::<i64>("", "n").unwrap(), 1);
        assert_eq!(r.try_get::<i64>("", "rows").unwrap() as u64, out.written);

        // The server stops after the append and before the marks: the next run marks the days
        // it reads again and appends none of them twice (D1535, O102).
        let sql = |q: String| Statement::from_string(sea_orm::DatabaseBackend::Postgres, q);
        ctx.db
            .execute_raw(sql(format!(
                "DELETE FROM pipeline_items WHERE org_id = {org} AND pipeline = 'markets/dukascopy_m1'"
            )))
            .await
            .unwrap();
        let again = run_for_org(&ctx.db, &store, org, sp, &Days, now, None).await.unwrap();
        assert!(again.failure.is_none(), "{:?}", again.failure);
        assert_eq!(again.items.len(), out.items.len());
        let rows = ctx
            .db
            .query_one_raw(sql(format!(
                "SELECT rows FROM datasets WHERE org_id = {org} AND name = 'dukascopy_ohlcv_1m'"
            )))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rows.try_get::<i64>("", "rows").unwrap() as u64, out.written);
    })
    .await;
}

/// D1335: the months of a year, then its yearly file: no bar twice, and the
/// yearly file fills what the months lacked.
#[tokio::test]
#[serial]
async fn a_yearly_file_adds_only_the_bars_its_months_lacked() {
    struct Site;
    impl Transport for Site {
        async fn get(&self, url: &reqwest::Url, _: &Req) -> Result<Option<Blob>, Failure> {
            // The yearly page and July's carry a file, the other months none.
            let file = match url.as_str().ends_with("/2024") || url.as_str().ends_with("/2024/7") {
                true => "histdata_page_2024.html",
                false => "histdata_page_2025.html",
            };
            Ok(fixture("markets", file).map(|b| Blob::Mem(b.to_vec().into())))
        }

        async fn post_form(
            &self,
            _: &reqwest::Url,
            page: Option<&reqwest::Url>,
            _: &[(String, String)],
            _: &Req,
        ) -> Result<Option<Blob>, Failure> {
            let file = match page.is_some_and(|p| p.as_str().ends_with("/2024/7")) {
                true => "histdata_eurusd_2024-07.zip",
                false => "histdata_eurusd_2024.zip",
            };
            Ok(fixture("markets", file).map(|b| Blob::Mem(b.to_vec().into())))
        }
    }
    with_app(|server, ctx, token| async move {
        let auth = format!("Bearer {token}");
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", auth.clone())
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let res = server
            .post("/api/v1/ontology/packs/markets/install")
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert!(res.status_code().is_success(), "{}", res.text());
        let res = server
            .patch(
                &common::fresh(
                    &server,
                    "PATCH",
                    "/api/v1/ontology/packs/markets/settings",
                    auth.clone(),
                    org.to_string(),
                )
                .await,
            )
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({ "values": { "histdata_pairs": "eurusd", "histdata_from": "2024" } }))
            .await;
        assert!(res.status_code().is_success(), "{}", res.text());
        let store = datasets::store_of(&ctx.config).unwrap();
        let now = Utc.with_ymd_and_hms(2025, 1, 10, 12, 0, 0).unwrap();
        let of = |id: &str| shipped().iter().find(|p| p.id() == id).unwrap();

        let (mut items, mut written) = (0, 0);
        for _ in 0..12 {
            let out = run_for_org(
                &ctx.db,
                &store,
                org,
                of("markets/histdata_m1_months"),
                &Site,
                now,
                None,
            )
            .await
            .unwrap();
            assert!(out.failure.is_none(), "{:?}", out.failure);
            items += out.items.len();
            written += out.written;
        }
        assert_eq!(
            (items, written),
            (12, 2),
            "twelve months, July alone has a file"
        );
        // The yearly file holds July's two bars and one of January.
        let out = run_for_org(
            &ctx.db,
            &store,
            org,
            of("markets/histdata_m1"),
            &Site,
            now,
            None,
        )
        .await
        .unwrap();
        assert!(out.failure.is_none(), "{:?}", out.failure);
        assert_eq!((out.items.len(), out.written), (1, 1));
    })
    .await;
}

#[tokio::test]
#[serial]
async fn rows_done_are_kept_and_empty_ones_wait_their_days() {
    with_app(|server, ctx, token| async move {
        let auth = format!("Bearer {token}");
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", auth.clone())
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let call = |method: &'static str, path: String, body: Option<Value>| {
            let auth = auth.clone();
            let server = &server;
            async move {
                let path = common::fresh(server, method, &path, auth.clone(), org.to_string()).await;
                let req = match method {
                    "POST" => server.post(&path),
                    _ => server.patch(&path),
                }
                .add_header("Authorization", auth)
                .add_header("X-Org-Id", org.to_string());
                let r = match body {
                    Some(b) => req.json(&b).await,
                    None => req.await,
                };
                assert!(r.status_code().is_success(), "{path}: {}", r.text());
            }
        };
        call("POST", "/api/v1/ontology/packs/markets/install".into(), None).await;
        call(
            "PATCH",
            "/api/v1/ontology/packs/markets/settings".into(),
            Some(json!({ "values": { "histdata_pairs": "eurusd", "histdata_from": "2024" } })),
        )
        .await;
        let sp = shipped().iter().find(|p| p.id() == "markets/histdata_m1").unwrap();
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let net = Fixtures { calls: AtomicUsize::new(0) };
        let day = |d: u32| Utc.with_ymd_and_hms(2026, 2, d, 12, 0, 0).unwrap();
        let states = || async {
            ctx.db
                .query_all_raw(Statement::from_string(
                    sea_orm::DatabaseBackend::Postgres,
                    format!(
                        "SELECT item || ':' || state || ':' || rows AS s FROM pipeline_items \
                         WHERE org_id = {org} AND pipeline = 'markets/histdata_m1' AND item <> '' \
                         AND item NOT LIKE '@%' AND state <> 'pending' ORDER BY item"
                    ),
                ))
                .await
                .unwrap()
                .iter()
                .map(|r| r.try_get::<String>("", "s").unwrap())
                .collect::<Vec<_>>()
        };

        // One row per run (per_run 1): the year with a file, then the empty one.
        for d in [10, 10] {
            let out = run_for_org(&ctx.db, &store, org, sp, &net, day(d), None).await.unwrap();
            assert!(out.failure.is_none(), "{:?}", out.failure);
        }
        assert_eq!(states().await, ["EURUSD/2024:done:3", "EURUSD/2025:empty:0"]);
        let calls = net.calls.load(Ordering::SeqCst);
        assert_eq!(calls, 3, "two pages and one file");

        // Nothing is due: a done year is never asked again, an empty one waits a week.
        let out = run_for_org(&ctx.db, &store, org, sp, &net, day(12), None).await.unwrap();
        assert!(out.items.is_empty());
        assert_eq!(net.calls.load(Ordering::SeqCst), calls);
        // D1082: each run ends an event; the partition completes and the source
        // catches up once, at the second run.
        let events = ctx
            .db
            .query_all_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT payload->>'event' AS event, payload->'payload' AS payload FROM flow_events \
                     WHERE org_id = {org} AND kind = 'pipeline' \
                     AND payload->>'pipeline' = 'markets/histdata_m1' ORDER BY id"
                ),
            ))
            .await
            .unwrap();
        let names: Vec<String> = events.iter().map(|r| r.try_get("", "event").unwrap()).collect();
        assert_eq!(
            names,
            [
                "pipeline.run_finished",
                "pipeline.run_finished",
                "pipeline.partition_completed",
                "pipeline.caught_up",
                "pipeline.run_finished",
            ]
        );
        let done: Value = events[2].try_get("", "payload").unwrap();
        assert_eq!(done["partition"], "EURUSD", "{done}");
        assert!(done["tables"]["histdata_m1"].is_string(), "{done}");
        let out = run_for_org(&ctx.db, &store, org, sp, &net, day(18), None).await.unwrap();
        assert_eq!(out.items.len(), 1);
        assert_eq!(out.items[0].0.key, "EURUSD/2025");

        // The table holds UTC instants of the New York wall clock (D939).
        let rows = ctx
            .db
            .query_all_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT id FROM datasets WHERE org_id = {org} AND name = 'histdata_m1'"),
            ))
            .await
            .unwrap();
        assert_eq!(rows.len(), 1, "one table, made by the first write");
        let id: uuid::Uuid = rows[0].try_get("", "id").unwrap();
        let sample = server
            .get(&format!("/api/v1/datasets/{id}/sample"))
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .await
            .text();
        assert!(sample.contains("2024-07-05T20:59:00"), "{sample}");
        assert!(sample.contains("2024-01-02T13:30:00"), "{sample}");
        // D1085: the transaction names the pack pipeline and the installed pack's version.
        let t = server
            .get(&format!("/api/v1/datasets/{id}/transactions"))
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .await
            .json::<Value>();
        let writer = &t["results"][0]["pipeline"];
        assert_eq!(writer["ref"], "markets/histdata_m1", "{t}");
        assert!(!writer["version"].as_str().unwrap().is_empty(), "{t}");

        // D1077: the journal keeps each run with how it ended.
        let ended = ctx
            .db
            .query_all_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT state FROM pipeline_runs WHERE org_id = {org} \
                     AND pipeline = 'markets/histdata_m1' ORDER BY started_at"
                ),
            ))
            .await
            .unwrap()
            .iter()
            .map(|r| r.try_get::<String>("", "state").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ended, ["done", "empty", "empty", "empty"]);

        // D1076, D1078: the progress of a pack pipeline, by partition.
        let get = |path: String| {
            server
                .get(&path)
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
        };
        let res = get("/api/v1/pipelines/packs/markets/histdata_m1/progress".into()).await;
        assert_eq!(res.status_code(), 200, "{}", res.text());
        let p = res.json::<Value>();
        let items = &p["positions"][0];
        assert_eq!(items["kind"], "items", "{p}");
        assert_eq!(items["progress_axis"], "year");
        assert_eq!(items["partitions_count"], 1);
        let part = &items["partitions"][0];
        assert_eq!(part["label"], "EURUSD", "{p}");
        assert_eq!(part["partition"]["instrument"], "EURUSD");
        assert_eq!(part["state"], "active");
        assert_eq!((part["total"].as_i64(), part["by_state"]["done"].as_i64()), (Some(2), Some(1)));
        // 2025 answered empty and is asked again: complete through 2024 only.
        assert_eq!(part["complete_through"], "2024");
        assert_eq!(p["last_run"]["reason"], "empty");
        assert_eq!(p["tables"][0]["table"], "histdata_m1");
        assert!(p["tables"][0]["transaction_id"].is_string(), "{p}");
        let res = get("/api/v1/pipelines/packs/markets/nope/progress".into()).await;
        assert_eq!(res.status_code(), 404);
        // The partitions page by page, in the same form.
        let res = get("/api/v1/pipelines/packs/markets/histdata_m1/partitions?limit=1".into()).await;
        assert_eq!(res.status_code(), 200, "{}", res.text());
        let page = res.json::<Value>();
        assert_eq!((page["count"].as_i64(), &page["results"][0]["label"]), (Some(1), &json!("EURUSD")));

        // O100: a day with a rate promises no end while nothing is read.
        ctx.db
            .execute_unprepared(&format!(
                "UPDATE pipeline_progress SET pending = 1 WHERE org_id = {org} \
                   AND pipeline = 'markets/histdata_m1'; \
                 UPDATE pipeline_runs SET items = CASE state WHEN 'done' THEN 24 ELSE 0 END, \
                   finished_at = now() - CASE state WHEN 'done' THEN interval '3 hours' \
                     ELSE interval '1 minute' END \
                 WHERE org_id = {org} AND pipeline = 'markets/histdata_m1'"
            ))
            .await
            .unwrap();
        let progress = "/api/v1/pipelines/packs/markets/histdata_m1/progress";
        let p = get(progress.into()).await.json::<Value>();
        let stalled = json!({ "at": null, "reason": "stalled" });
        assert_eq!(p["eta"], stalled, "{p}");
        assert_eq!(p["positions"][0]["partitions"][0]["eta"], stalled, "{p}");
        // SV1b: said once, and again only after it read something.
        let told = || async {
            pnex_backend::services::data_builds::tick(&ctx.db).await.unwrap();
            let rows = ctx
                .db
                .query_all_raw(Statement::from_string(
                    sea_orm::DatabaseBackend::Postgres,
                    "SELECT notified_at::text AS at FROM pipeline_stalls",
                ))
                .await
                .unwrap();
            rows.iter()
                .map(|r| r.try_get::<String>("", "at").unwrap())
                .collect::<Vec<_>>()
        };
        let first = told().await;
        assert_eq!(first.len(), 1);
        assert_eq!(told().await, first);
        ctx.db
            .execute_unprepared(&format!(
                "UPDATE pipeline_runs SET finished_at = now() \
                 WHERE org_id = {org} AND pipeline = 'markets/histdata_m1' AND state = 'done'"
            ))
            .await
            .unwrap();
        assert!(told().await.is_empty());
        ctx.db
            .execute_unprepared(&format!(
                "UPDATE pipeline_runs SET finished_at = now() - interval '3 hours' \
                 WHERE org_id = {org} AND pipeline = 'markets/histdata_m1' AND state = 'done'"
            ))
            .await
            .unwrap();
        // Between two runs hours apart, the last one read: an end is given.
        ctx.db
            .execute_unprepared(&format!(
                "UPDATE pipeline_runs SET finished_at = now() - interval '5 hours' \
                 WHERE org_id = {org} AND pipeline = 'markets/histdata_m1' AND state <> 'done'"
            ))
            .await
            .unwrap();
        let p = get(progress.into()).await.json::<Value>();
        assert!(p["eta"]["at"].is_string(), "{p}");

        // D1086: an org may lower a pack pipeline's concurrency, never raise it.
        let path = "/api/v1/pipelines/packs/markets/histdata_m1/concurrency";
        let c = get(path.into()).await.json::<Value>();
        assert_eq!((&c["document"], &c["lowered"], &c["effective"]), (&json!({ "runs": 1, "items": 1 }), &Value::Null, &json!({ "runs": 1, "items": 1 })), "{c}");
        let put = |body: Value| {
            server
                .put(path)
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .json(&body)
        };
        let res = put(json!({ "concurrency": { "runs": 2, "items": 1 } })).await;
        assert_eq!(res.status_code(), 400, "{}", res.text());
        assert_eq!(res.json::<Value>()["errors"]["fields"]["concurrency.runs"], "max:1");
        let res = put(json!({ "concurrency": { "runs": 1, "items": 1 } })).await;
        assert_eq!(res.json::<Value>()["lowered"], json!({ "runs": 1, "items": 1 }));
        let res = put(json!({ "concurrency": null })).await;
        assert_eq!(res.json::<Value>()["lowered"], Value::Null);

        // D1077: the journal of a pack pipeline, filtered by how runs ended.
        let j = get("/api/v1/pipelines/packs/markets/histdata_m1/runs?reason=empty".into()).await.json::<Value>();
        assert_eq!(j["count"], 3, "{j}");
        assert_eq!(j["results"][0]["reason"], "empty");
        // A pack run journals its steps, read on one run.
        let run = j["results"][0]["id"].as_str().unwrap().to_string();
        let d = get(format!("/api/v1/pipelines/packs/markets/histdata_m1/runs/{run}")).await.json::<Value>();
        assert_eq!((d["id"].as_str(), d["reason"].as_str()), (Some(run.as_str()), Some("empty")), "{d}");
        assert!(!d["journal"].as_array().unwrap().is_empty(), "{d}");
        // The lineage's center carries the last run.
        let l = get("/api/v1/lineage/pipeline:markets%2Fhistdata_m1".to_string()).await.json::<Value>();
        let last = get("/api/v1/pipelines/packs/markets/histdata_m1/runs?limit=1".into()).await.json::<Value>();
        assert_eq!(l["last_run"]["id"], last["results"][0]["id"], "{l}");
        assert!(l["last_run"]["id"].is_string(), "{l}");
        let res = get(format!("/api/v1/pipelines/packs/markets/histdata_m1/runs/{}", uuid::Uuid::nil())).await;
        assert_eq!(res.status_code(), 404);
        assert_eq!(res.json::<Value>()["error"], "pipeline-run-not-found");

        // D1081: the coverage by year and pair; a year never asked is `pending`.
        let c = get("/api/v1/pipelines/packs/markets/histdata_m1/coverage".into()).await.json::<Value>();
        assert_eq!(c["step"], "year", "{c}");
        assert_eq!(c["partitions"], 1, "{c}");
        assert_eq!(c["rows"][0]["partition"], "EURUSD", "{c}");
        let cells = c["rows"][0]["cells"].as_array().unwrap();
        assert_eq!((&cells[0]["period"], &cells[0]["done"], &cells[0]["rows"]), (&json!("2024"), &json!(1), &json!(3)), "{c}");
        assert_eq!(cells[1]["empty"], 1, "{c}");
        let pending = cells.iter().map(|x| x["pending"].as_i64().unwrap()).sum::<i64>();
        let enumerated = ctx
            .db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT count(*) FILTER (WHERE state = 'pending') AS n FROM pipeline_items \
                     WHERE org_id = {org} AND pipeline = 'markets/histdata_m1'"
                ),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "n")
            .unwrap();
        assert_eq!(pending, enumerated, "{c}");
        let res = get("/api/v1/pipelines/packs/markets/histdata_m1/coverage?step=month".into()).await;
        assert_eq!(res.status_code(), 400, "a year axis does not split into months");

        // §6.3: the list shows the pack pipeline with the state its progress gives.
        let b = get("/api/v1/pipelines/board?origin=pack&q=histdata".into()).await.json::<Value>();
        let row = b["results"].as_array().unwrap().iter().find(|r| r["ref"] == "markets/histdata_m1").expect("listed");
        assert_eq!((&row["origin"], &row["pack"]), (&json!("pack"), &json!("markets")), "{b}");
        assert_eq!(row["state"], p["state"], "{b}");
        assert_eq!(row["ticks"], json!(["done", "empty", "empty", "empty"]), "{b}");
        assert_eq!((&row["position"]["kind"], &row["position"]["done"], &row["position"]["total"]), (&json!("items"), &json!(2), &json!(2)), "{b}");
        assert!(row["writes"].as_array().unwrap().contains(&json!("histdata_m1")), "{b}");
        assert_eq!((&row["position"]["complete_through"], &row["last_rows"]), (&json!("2024"), &json!(0)), "{b}");
        assert!(b["counts"].as_array().unwrap().iter().any(|c| c["state"] == row["state"]), "{b}");
        let b = get("/api/v1/pipelines/board?origin=org&q=histdata".into()).await.json::<Value>();
        assert_eq!(b["count"], 0, "{b}");
        let res = get("/api/v1/pipelines/board?state=nope".into()).await;
        assert_eq!(res.status_code(), 400);
        // §6.3: the pack pipeline's own page reads its document, read-only.
        let res = get("/api/v1/pipelines/packs/markets/histdata_m1".into()).await;
        assert_eq!(res.status_code(), 200, "{}", res.text());
        let one = res.json::<Value>();
        assert_eq!((&one["ref"], &one["pack"]), (&json!("markets/histdata_m1"), &json!("markets")), "{one}");
        assert!(one["document"].as_str().unwrap().contains("key: histdata_m1"), "{one}");
        assert_eq!(one["steps"][0], "enumerate", "{one}");
        assert!(!one["pack_version"].as_str().unwrap().is_empty(), "{one}");
        assert_eq!(get("/api/v1/pipelines/packs/markets/nope".into()).await.status_code(), 404);
        // D218: a pack pipeline carries the org's labels by its ref, and the list filters on them.
        let labels = "/api/v1/resources/pipeline/markets%2Fhistdata_m1/labels";
        let fresh = common::fresh(&server, "PUT", labels, auth.clone(), org.to_string()).await;
        let res = server
            .put(&fresh)
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({ "labels": { "fx": null } }))
            .await;
        assert_eq!(res.status_code(), 200, "{}", res.text());
        let b = get("/api/v1/pipelines/board?label=fx".into()).await.json::<Value>();
        assert_eq!((&b["count"], &b["results"][0]["ref"]), (&json!(1), &json!("markets/histdata_m1")), "{b}");
        let res = get("/api/v1/resources/pipeline/markets%2Fnope/labels".into()).await;
        assert_eq!(res.status_code(), 404, "a pack pipeline the org does not have has no labels");

        // D1083: failed items grouped by code, taken again by the next run.
        ctx.db
            .execute_unprepared(&format!(
                "INSERT INTO pipeline_items (org_id, pipeline, item, state, code, args, failures, partition, period, updated_at) VALUES \
                 ({org}, 'markets/histdata_m1', 'GBPUSD/2023', 'failed', 'http_status', '{{\"status\": 500}}', 3, 'GBPUSD', '2023', now()), \
                 ({org}, 'markets/histdata_m1', 'GBPUSD/2022', 'failed', 'http_status', '{{\"status\": 502}}', 1, 'GBPUSD', '2022', now()), \
                 ({org}, 'markets/histdata_m1', 'JPYUSD/2022', 'failed', 'schema', '{{}}', 5, 'JPYUSD', '2022', now())"
            ))
            .await
            .unwrap();
        let errs = get("/api/v1/pipelines/packs/markets/histdata_m1/errors".into()).await.json::<Value>();
        assert_eq!(errs["failed"], 3, "{errs}");
        assert_eq!((&errs["groups"][0]["code"], &errs["groups"][0]["count"]), (&json!("http_status"), &json!(2)));
        assert_eq!(errs["groups"][0]["items"].as_array().unwrap().len(), 2);
        assert_eq!(errs["groups"][1]["items"][0]["partition"], "JPYUSD");
        let retried = server
            .post("/api/v1/pipelines/packs/markets/histdata_m1/items/retry")
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({ "code": "http_status" }))
            .await
            .json::<Value>();
        assert_eq!(retried["items"], 2, "{retried}");
        let errs = get("/api/v1/pipelines/packs/markets/histdata_m1/errors".into()).await.json::<Value>();
        let item = &errs["groups"][0]["items"][0];
        assert_eq!(item["failures"], 0, "{errs}");
        assert!(item["retry_at"].is_string(), "{errs}");
        assert_eq!(errs["groups"][1]["items"][0]["retry_at"], Value::Null, "the other code waits");

        // R2: without `datasets:read` the progress is refused.
        let me = get("/api/v1/user-info".into()).await.json::<Value>()["id"].clone();
        let post = |path: &'static str, body: Value| {
            server
                .post(path)
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .json(&body)
        };
        let role = post(
            "/api/v1/iam/roles",
            json!({ "key": "no-tables", "name": "No tables",
                    "statements": [{ "effect": "deny", "permissions": ["datasets:read", "pipelines:write", "pipelines:read", "pipelines:run"] }] }),
        )
        .await
        .json::<Value>();
        let res = post("/api/v1/iam/assignments", json!({ "user_id": me, "role_id": role["id"] })).await;
        assert_eq!(res.status_code(), 201, "{}", res.text());
        for route in ["progress", "partitions", "coverage"] {
            let res = get(format!("/api/v1/pipelines/packs/markets/histdata_m1/{route}")).await;
            assert_eq!(res.status_code(), 403, "{}", res.text());
            assert_eq!(res.json::<Value>()["errors"]["args"]["permission"], "datasets:read");
        }
        let res = put(json!({ "concurrency": null })).await;
        assert_eq!(res.status_code(), 403, "{}", res.text());
        assert_eq!(res.json::<Value>()["errors"]["args"]["permission"], "pipelines:write");
        for route in ["errors", "runs"] {
            let res = get(format!("/api/v1/pipelines/packs/markets/histdata_m1/{route}")).await;
            assert_eq!(res.status_code(), 403, "{}", res.text());
        }
        let res = server
            .post("/api/v1/pipelines/packs/markets/histdata_m1/items/retry")
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({}))
            .await;
        assert_eq!(res.status_code(), 403, "{}", res.text());
    })
    .await;
}

/// D941: a pipeline's `write: objects` updates the org's objects at once,
/// without preview, its provenance the pipeline.
#[tokio::test]
#[serial]
async fn a_pipeline_writes_objects_without_preview() {
    with_app(|server, ctx, token| async move {
        let auth = format!("Bearer {token}");
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", auth.clone())
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let post = |path: &'static str, body: Option<Value>| {
            let req = server
                .post(path)
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string());
            async move {
                let r = match body {
                    Some(b) => req.json(&b).await,
                    None => req.await,
                };
                assert!(r.status_code().is_success(), "{path}: {}", r.text());
                r.json::<Value>()
            }
        };
        post("/api/v1/ontology/packs/companies/install", None).await;
        let acme = post(
            "/api/v1/ontology/objects",
            Some(json!({ "type_key": "organization", "title": "ACME", "properties": { "lei": "529900T8BM49AURSDO55" } })),
        )
        .await;
        let doc: pnex_core::pipeline::doc::Document = serde_saphyr::from_str(
            "key: t\nsteps:\n\
             - enumerate: { as: o, cross: [{ as: lei, objects: { type: organization, property: lei } }] }\n\
             - sql: { as: rows, sql: \"SELECT lei, 'FR' AS country FROM o\" }\n\
             - write: { from: rows, objects: { objects: [{ as: org, type: organization, key: lei, create: false, update: true, properties: { lei: lei, country: country } }] } }\n",
        )
        .unwrap();
        assert!(doc.violations().is_empty(), "{:?}", doc.violations());
        let sp = pnex_backend::services::pipeline_engine::store::Shipped {
            pack: "companies".into(),
            doc,
            text: "",
        };
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let net = Fixtures { calls: AtomicUsize::new(0) };
        let out = run_for_org(&ctx.db, &store, org, &sp, &net, Utc::now(), None).await.unwrap();
        assert!(out.failure.is_none(), "{:?}", out.failure);
        assert_eq!(out.written, 1);
        let read = server
            .get(&format!("/api/v1/ontology/objects/{}", acme["id"].as_str().unwrap()))
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.to_string())
            .await
            .json::<Value>();
        assert_eq!(read["properties"]["country"], "FR", "{read}");
    })
    .await;
}

/// D934 parity with a transform (D571): a table write keeps the org tables
/// its `sql` steps read (D574), sets its retention, and its checks compare
/// with the current version (D576).
#[tokio::test]
#[serial]
async fn a_table_write_keeps_lineage_retention_and_checks() {
    with_app(|server, ctx, token| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let net = Fixtures { calls: AtomicUsize::new(0) };
        let run = |steps: &str| {
            let doc: pnex_core::pipeline::doc::Document =
                serde_saphyr::from_str(&format!("key: t\nsteps:\n{steps}")).unwrap();
            assert!(doc.violations().is_empty(), "{:?}", doc.violations());
            let sp = pnex_backend::services::pipeline_engine::store::Shipped {
                pack: "companies".into(),
                doc,
                text: "",
            };
            let (db, store, net) = (&ctx.db, &store, &net);
            async move { run_for_org(db, store, org, &sp, net, Utc::now(), None).await.unwrap() }
        };
        let out = run(
            "- sql: { as: rows, sql: \"SELECT 'a' AS k UNION ALL SELECT 'b' AS k\" }\n\
             - write: { from: rows, table: { name: src, replace: true } }\n",
        )
        .await;
        assert!(out.failure.is_none(), "{:?}", out.failure);
        let derived = |filter: &str| {
            format!(
                "- sql: {{ as: rows, tables: {{ s: src }}, sql: \"SELECT k FROM s {filter}\" }}\n\
                 - write: {{ from: rows, table: {{ name: derived, replace: true, retain_days: 30, \
                   checks: {{ max_drop_pct: 10, same_columns: true }} }} }}\n"
            )
        };
        let out = run(&derived("")).await;
        assert!(out.failure.is_none(), "{:?}", out.failure);
        assert_eq!(out.written, 2);
        let row = ctx
            .db
            .query_one_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT d.retain_days, \
                   (SELECT count(*) FROM dataset_transaction_inputs i \
                    JOIN dataset_transactions o ON o.id = i.transaction_id \
                    JOIN dataset_transactions it ON it.id = i.input_transaction_id \
                    JOIN datasets s ON s.id = it.dataset_id \
                    WHERE o.dataset_id = d.id AND s.name = 'src' AND i.pipeline_id IS NULL) AS inputs \
                 FROM datasets d WHERE d.org_id = $1 AND d.name = 'derived'",
                vec![org.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<Option<i32>>("", "retain_days").unwrap(), Some(30));
        assert_eq!(row.try_get::<i64>("", "inputs").unwrap(), 1);
        // Half the rows gone: the current version stays.
        let out = run(&derived("WHERE k = 'a'")).await;
        let f = out.failure.expect("the drop is refused");
        assert_eq!(f.code, pnex_core::err_codes::PIPELINE_CHECK_FAILED);
        assert_eq!(
            f.args,
            json!({ "output": "derived", "check": "max_drop_pct", "column": null, "value": "50", "limit": "10" })
        );
    })
    .await;
}

/// Runs `steps` as a pipeline of the org, its `sql` steps on the worker.
async fn run_steps(
    ctx: &loco_rs::app::AppContext,
    org: i64,
    steps: &str,
) -> pnex_backend::services::pipeline_engine::RunOutcome {
    let doc: pnex_core::pipeline::doc::Document =
        serde_saphyr::from_str(&format!("key: t\nsteps:\n{steps}")).unwrap();
    assert!(doc.violations().is_empty(), "{:?}", doc.violations());
    let sp = pnex_backend::services::pipeline_engine::store::Shipped {
        pack: "companies".into(),
        doc,
        text: "",
    };
    let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
    let net = Fixtures {
        calls: AtomicUsize::new(0),
    };
    run_for_org(&ctx.db, &store, org, &sp, &net, Utc::now(), None)
        .await
        .unwrap()
}

async fn first_org(server: &axum_test::TestServer, token: &str) -> i64 {
    server
        .get("/api/v1/user-info")
        .add_header("Authorization", format!("Bearer {token}"))
        .await
        .json::<Value>()["orgs"][0]["id"]
        .as_i64()
        .unwrap()
}

/// Committed versions of a table of the org: (rows) in order.
async fn committed(ctx: &loco_rs::app::AppContext, org: i64, table: &str) -> Vec<i64> {
    ctx.db
        .query_all_raw(Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT t.rows FROM dataset_transactions t JOIN datasets d ON d.id = t.dataset_id \
             WHERE d.org_id = $1 AND d.name = $2 AND t.state = 'committed' ORDER BY t.created_at",
            vec![org.into(), table.into()],
        ))
        .await
        .unwrap()
        .iter()
        .map(|r| r.try_get::<i64>("", "rows").unwrap())
        .collect()
}

/// D1221: a written table keeps the org tables its rows come from, through
/// the working tables, and not the others its pass read.
#[tokio::test]
#[serial]
async fn a_table_write_names_only_the_tables_its_rows_come_from() {
    with_app(|server, ctx, token| async move {
        let org = first_org(&server, &token).await;
        for name in ["wages", "products"] {
            let seed = format!(
                "- sql: {{ as: rows, sql: \"SELECT 'a' AS k\" }}\n\
                 - write: {{ from: rows, table: {{ name: {name}, replace: true }} }}\n"
            );
            let out = run_steps(&ctx, org, &seed).await;
            assert!(out.failure.is_none(), "{:?}", out.failure);
        }
        let out = run_steps(
            &ctx,
            org,
            "- sql: { as: w, tables: { s: wages }, sql: \"SELECT k FROM s\" }\n\
             - sql: { as: p, tables: { s: products }, sql: \"SELECT k FROM s\" }\n\
             - sql: { as: w2, sql: \"SELECT k FROM w\" }\n\
             - sql: { as: both, sql: \"SELECT p.k FROM p JOIN w2 ON w2.k = p.k\" }\n\
             - write: { from: w2, table: { name: from_wages, replace: true } }\n\
             - write: { from: p, table: { name: from_products, replace: true } }\n\
             - write: { from: both, table: { name: from_both, replace: true } }\n",
        )
        .await;
        assert!(out.failure.is_none(), "{:?}", out.failure);
        let edges: Vec<(String, String)> = ctx
            .db
            .query_all_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT o.name AS output, s.name AS input FROM dataset_transaction_inputs i \
                 JOIN dataset_transactions t ON t.id = i.transaction_id \
                 JOIN datasets o ON o.id = t.dataset_id \
                 JOIN dataset_transactions it ON it.id = i.input_transaction_id \
                 JOIN datasets s ON s.id = it.dataset_id \
                 WHERE o.org_id = $1 ORDER BY o.name, s.name",
                vec![org.into()],
            ))
            .await
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r.try_get("", "output").unwrap(),
                    r.try_get("", "input").unwrap(),
                )
            })
            .collect();
        let edge = |o: &str, i: &str| (o.to_string(), i.to_string());
        assert_eq!(
            edges,
            [
                edge("from_both", "products"),
                edge("from_both", "wages"),
                edge("from_products", "products"),
                edge("from_wages", "wages"),
            ]
        );
        // D1229: each version names a run of the journal.
        let orphans = ctx
            .db
            .query_one_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT count(*) AS n FROM dataset_transactions t \
                 LEFT JOIN pipeline_runs r ON r.id = t.run_id AND r.pipeline = t.pipeline_ref \
                 WHERE t.org_id = $1 AND r.id IS NULL",
                vec![org.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(orphans.try_get::<i64>("", "n").unwrap(), 0);

        // SEC-112: after a compaction the writes of a table are purged; an erasure
        // must still reach what is built from it.
        for sql in [
            "UPDATE dataset_transactions SET purged_at = now() \
             WHERE dataset_id = (SELECT id FROM datasets WHERE name = 'wages')",
            "DELETE FROM dataset_transaction_inputs",
        ] {
            ctx.db.execute_unprepared(sql).await.unwrap();
        }
        let late = "- sql: { as: w, tables: { s: wages }, sql: \"SELECT k FROM s\" }\n\
                    - write: { from: w, table: { name: late, replace: true } }\n";
        let out = run_steps(&ctx, org, late).await;
        assert!(out.failure.is_none(), "{:?}", out.failure);
        let inputs = ctx
            .db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT count(*) AS n FROM dataset_transaction_inputs",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(inputs.try_get::<i64>("", "n").unwrap(), 1);
    })
    .await;
}

/// D576 (ported from the worker's transforms): each check alone refuses with
/// what it measured, and the committed version stays the only one.
#[tokio::test]
#[serial]
async fn each_table_check_alone_refuses_and_keeps_the_version() {
    with_app(|server, ctx, token| async move {
        let org = first_org(&server, &token).await;
        let seed = "- sql: { as: rows, sql: \"SELECT 'a' AS k, '1' AS v UNION ALL SELECT 'b', '2' \
                    UNION ALL SELECT 'c', '3' UNION ALL SELECT 'd', '4'\" }\n\
                    - write: { from: rows, table: { name: raw, replace: true } }\n";
        assert!(run_steps(&ctx, org, seed).await.failure.is_none());
        let clean = |checks: &str, sql: &str| {
            format!(
                "- sql: {{ as: rows, tables: {{ r: raw }}, sql: \"{sql}\" }}\n\
                 - write: {{ from: rows, table: {{ name: clean, replace: true, checks: {checks} }} }}\n"
            )
        };
        let all = "SELECT k, v FROM r";
        let out = run_steps(
            &ctx,
            org,
            &clean("{ min_rows: 1, unique: [k], max_empty_pct: { v: 0 } }", all),
        )
        .await;
        assert!(out.failure.is_none(), "{:?}", out.failure);
        assert_eq!(committed(&ctx, org, "clean").await, [4]);

        let doubled = "SELECT k, v FROM r UNION ALL SELECT k, v FROM r";
        let blanks = "SELECT k, CASE WHEN k = 'a' THEN v ELSE ' ' END AS v FROM r";
        let renamed = "SELECT k, v AS other FROM r";
        let few = "SELECT k, v FROM r WHERE k = 'a'";
        for (checks, sql, check, value) in [
            ("{ min_rows: 5 }", all, "min_rows", "4"),
            ("{ max_rows: 3 }", all, "max_rows", "4"),
            ("{ unique: [k] }", doubled, "unique", "4"),
            ("{ unique: [gone] }", all, "unique", "-1"),
            ("{ max_empty_pct: { v: 50 } }", blanks, "max_empty_pct", "75"),
            ("{ max_empty_pct: { gone: 100 } }", all, "max_empty_pct", "100"),
            ("{ max_drop_pct: 50 }", few, "max_drop_pct", "75"),
            ("{ same_columns: true }", renamed, "same_columns", "k, other"),
        ] {
            let f = run_steps(&ctx, org, &clean(checks, sql))
                .await
                .failure
                .unwrap_or_else(|| panic!("{checks} passed"));
            assert_eq!(f.code, pnex_core::err_codes::PIPELINE_CHECK_FAILED, "{checks}");
            assert_eq!(f.args["check"], check, "{checks}: {}", f.args);
            assert_eq!(f.args["value"], value, "{checks}: {}", f.args);
            assert_eq!(committed(&ctx, org, "clean").await, [4], "{checks}");
        }
    })
    .await;
}

/// The table of an import is not written by a pipeline, and a refused run
/// leaves it as it is. A value declared erased never comes back in a table a
/// pipeline writes. A failed `sql` step does not repeat a cell (R4).
#[tokio::test]
#[serial]
async fn a_table_write_spares_import_tables_erasures_and_cells() {
    with_app(|server, ctx, token| async move {
        let org = first_org(&server, &token).await;
        let exec = |sql: &str, values: Vec<sea_orm::Value>| {
            let db = ctx.db.clone();
            let st = Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values);
            async move { db.execute_raw(st).await.unwrap() }
        };
        // An import left, until its conversion at boot (D1050).
        exec(
            "INSERT INTO datasets (org_id, name, import_id, retain_days) \
             VALUES ($1, 'imported', gen_random_uuid(), 30)",
            vec![org.into()],
        )
        .await;
        // An org's own pipeline: a pack's may feed its import.
        let yaml = "key: t\nsteps:\n- sql: { as: rows, sql: \"SELECT 'a' AS k\" }\n\
                    - write: { from: rows, table: { name: imported, replace: true } }\n";
        let doc = pnex_backend::services::pipelines::checked(yaml).unwrap();
        let net = Fixtures { calls: AtomicUsize::new(0) };
        let out = pnex_backend::services::pipeline_engine::store::run_own(
            &ctx,
            org,
            uuid::Uuid::new_v4(),
            1,
            &doc,
            None,
            Vec::new(),
            &net,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(out.failure.map(|f| f.code), Some("table_reserved"));
        assert!(committed(&ctx, org, "imported").await.is_empty());

        let partners = "- sql: { as: rows, sql: \"SELECT '732829320' AS siren UNION ALL SELECT '552081317'\" }\n\
                        - write: { from: rows, table: { name: partners, replace: true } }\n";
        assert!(run_steps(&ctx, org, partners).await.failure.is_none());
        exec(
            "INSERT INTO dataset_erasures (org_id, dataset_id, column_name, value, type_key, done_at) \
             SELECT $1, id, 'siren', $2, 't', now() FROM datasets WHERE org_id = $1 AND name = 'partners'",
            vec![
                org.into(),
                pnex_core::datasets::fingerprint("732829320").unwrap().into(),
            ],
        )
        .await;
        assert!(run_steps(&ctx, org, partners).await.failure.is_none());
        assert_eq!(committed(&ctx, org, "partners").await, [2, 1]);

        let f = run_steps(
            &ctx,
            org,
            "- sql: { as: rows, tables: { p: partners }, sql: \"SELECT CAST(siren || 'x' AS BIGINT) AS n FROM p\" }\n\
             - write: { from: rows, table: { name: cast, replace: true } }\n",
        )
        .await
        .failure
        .expect("the cast fails");
        assert!(!f.args.to_string().contains("552081317"), "{}", f.args);
    })
    .await;
}

/// D1086: a run is admitted while its pipeline and its org have room, and
/// an item a live run reserved is not read by another one.
#[tokio::test]
#[serial]
async fn runs_are_admitted_under_the_caps_and_reserve_their_items() {
    use pnex_backend::services::pipeline_engine::{concurrency, observe};
    with_app(|server, ctx, token| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let db = &ctx.db;
        let room = observe::Admission {
            runs: 1,
            org_runs: 2,
        };
        let open = |p: &'static str| observe::open(db, org, p, "1", room, None);
        let a = open("t/a").await.unwrap().expect("room for a first run");
        assert!(
            open("t/a").await.unwrap().is_none(),
            "the pipeline holds one run"
        );
        let b = open("t/b").await.unwrap().expect("the org holds two");
        assert!(open("t/c").await.unwrap().is_none(), "the org is full");

        let keys = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mine = concurrency::reserve(db, org, "t/a", a.id, &keys(&["x", "y"]))
            .await
            .unwrap();
        assert_eq!(mine, ["x", "y"]);
        let theirs = concurrency::reserve(db, org, "t/a", b.id, &keys(&["y", "z"]))
            .await
            .unwrap();
        assert_eq!(theirs, ["z"], "y is held by a live run");
        // The run that held y ended: its reservation is taken over.
        db.execute_unprepared(&format!(
            "UPDATE pipeline_runs SET state = 'done' WHERE id = '{}'",
            a.id
        ))
        .await
        .unwrap();
        let theirs = concurrency::reserve(db, org, "t/a", b.id, &keys(&["y"]))
            .await
            .unwrap();
        assert_eq!(theirs, ["y"]);
        assert!(
            open("t/c").await.unwrap().is_some(),
            "a's end freed a place"
        );
        concurrency::release(db, b.id).await.unwrap();
    })
    .await;
}

/// How the source of [`source`] answers.
#[derive(Clone, Copy, PartialEq)]
enum Serves {
    /// Ranges and a strong ETag.
    Ranges,
    /// The whole file each time.
    Whole,
    /// Ranges, with another ETag and other bytes after the first answer.
    Changed,
}

fn file_bytes(seed: usize) -> Vec<u8> {
    (0..5_000_000usize)
        .map(|i| ((i * 31 + i / 977 + seed) % 251) as u8)
        .collect()
}

/// A source that cuts the connection after `cuts[i]` bytes of its `i`-th
/// answer. Gives its address and the first byte each answer started from.
async fn source(
    serves: Serves,
    cuts: Vec<usize>,
) -> (reqwest::Url, std::sync::Arc<std::sync::Mutex<Vec<usize>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file.csv", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let (mut head, mut buf) = (Vec::new(), [0u8; 4096]);
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut buf).await.unwrap();
                head.extend_from_slice(&buf[..n]);
            }
            let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
            let header = |name: &str| {
                head.lines()
                    .find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string()))
            };
            let i = seen.lock().unwrap().len();
            let version = if serves == Serves::Changed && i > 0 {
                1
            } else {
                0
            };
            let (body, etag) = (file_bytes(version), format!("\"v{version}\""));
            let from = header("range: bytes=")
                .filter(|_| serves != Serves::Whole && header("if-range:") == Some(etag.clone()))
                .map_or(0, |r| r.trim_end_matches('-').parse().unwrap());
            seen.lock().unwrap().push(from);
            let total = body.len();
            let status = match from {
                0 => "200 OK".to_string(),
                _ => format!(
                    "206 Partial Content\r\nContent-Range: bytes {from}-{}/{total}",
                    total - 1
                ),
            };
            let tag = if serves == Serves::Whole {
                String::new()
            } else {
                format!("ETag: {etag}\r\n")
            };
            let _ = s
                .write_all(
                    format!(
                        "HTTP/1.1 {status}\r\n{tag}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        total - from
                    )
                    .as_bytes(),
                )
                .await;
            let end = cuts.get(i).map_or(total, |n| total.min(from + n));
            let _ = s.write_all(&body[from..end]).await;
            let _ = s.shutdown().await;
        }
    });
    (reqwest::Url::parse(&url).unwrap(), asked)
}

/// D1309: a file larger than the memory goes to the object store in parts; a
/// cut goes on from the byte it reached, and nothing is left once it is read.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_cut_collection_goes_on_and_gives_the_same_file() {
    use pnex_backend::services::pipeline_engine::raw::{self, Budget, Zone};
    with_app(|server, ctx, token| async move {
        let org = first_org(&server, &token).await;
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let zone = Zone {
            db: ctx.db.clone(),
            store: store.clone(),
            org,
            pipeline: "test/raw".into(),
            part_bytes: 1_000_000,
            budget: Budget::new(u64::MAX),
            run: None,
        };
        let http = reqwest::Client::new();
        let get = |url: reqwest::Url, max: u64| {
            let (zone, http) = (zone.clone(), http.clone());
            async move {
                raw::collect(
                    Some(&zone),
                    &url,
                    max,
                    true,
                    || http.get(url.clone()),
                    |_| None,
                )
                .await
            }
        };
        let read = |b: Blob| async move {
            let Blob::Raw(f) = &b else { panic!("{b:?}") };
            let print = f.fingerprint.clone();
            let bytes = tokio::task::spawn_blocking(move || b.bytes(u64::MAX).unwrap().to_vec())
                .await
                .unwrap();
            (bytes, print)
        };
        let left = || async {
            let n = ctx
                .db
                .query_one_raw(Statement::from_sql_and_values(
                    sea_orm::DbBackend::Postgres,
                    "SELECT count(*) AS n FROM pipeline_raw_objects WHERE org_id = $1",
                    vec![org.into()],
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "n")
                .unwrap();
            let keys = store
                .list_prefix(&format!("org_{org}/datasets/_raw/"))
                .await
                .unwrap();
            (n, keys.len())
        };
        let gone = || async {
            for _ in 0..50 {
                if left().await == (0, 0) {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            panic!("raw file left behind: {:?}", left().await);
        };

        // A test stopped halfway left its objects, and the org's number comes back.
        let prefix = format!("org_{org}/datasets/_raw/");
        for (key, ..) in store.list_prefix(&prefix).await.unwrap() {
            store.delete_key(&key).await.unwrap();
        }

        // No cut: the reference.
        let (url, _) = source(Serves::Ranges, vec![]).await;
        let (bytes, whole) = read(get(url, u64::MAX).await.unwrap().unwrap()).await;
        assert!(bytes == file_bytes(0));
        gone().await;

        // Two cuts, one inside the last part.
        let (url, asked) = source(Serves::Ranges, vec![2_500_000, 2_100_000]).await;
        let (bytes, print) = read(get(url, u64::MAX).await.unwrap().unwrap()).await;
        assert!(bytes == file_bytes(0));
        assert_eq!(print, whole);
        assert_eq!(*asked.lock().unwrap(), [0, 2_500_000, 4_600_000]);
        gone().await;

        // No ranges: from zero, the same file.
        let (url, asked) = source(Serves::Whole, vec![2_500_000]).await;
        let (bytes, print) = read(get(url, u64::MAX).await.unwrap().unwrap()).await;
        assert!(bytes == file_bytes(0));
        assert_eq!(
            (print, asked.lock().unwrap().clone()),
            (whole.clone(), vec![0, 0])
        );
        gone().await;

        // Another file after the cut: only its bytes.
        let (url, asked) = source(Serves::Changed, vec![2_500_000]).await;
        let (bytes, print) = read(get(url, u64::MAX).await.unwrap().unwrap()).await;
        assert!(bytes == file_bytes(1));
        assert_ne!(print, whole);
        assert_eq!(*asked.lock().unwrap(), [0, 0]);
        gone().await;

        // Past the cap: refused, nothing kept.
        let (url, _) = source(Serves::Ranges, vec![]).await;
        assert_eq!(get(url, 4_500_000).await.unwrap_err().code, "too_large");
        gone().await;

        // The run stops at once (a killed pod): its stored parts stay, and
        // the next run takes them once the beat is old.
        let (url, asked) = source(Serves::Ranges, vec![2_500_000]).await;
        let stored = async {
            // Noted, not only sent: a part without its row is collected again.
            loop {
                let noted = ctx
                    .db
                    .query_one_raw(Statement::from_string(
                        sea_orm::DbBackend::Postgres,
                        "SELECT count(*) AS n FROM pipeline_raw_parts",
                    ))
                    .await
                    .unwrap()
                    .unwrap();
                if noted.try_get::<i64>("", "n").unwrap() == 2 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            _ = get(url.clone(), u64::MAX) => panic!("killed too late"),
            () = stored => {}
        }
        assert_eq!(left().await, (1, 2));
        ctx.db
            .execute_unprepared(
                "UPDATE pipeline_raw_objects SET beat_at = now() - interval '4 minutes'",
            )
            .await
            .unwrap();
        let (bytes, print) = read(get(url, u64::MAX).await.unwrap().unwrap()).await;
        assert!(bytes == file_bytes(0));
        assert_eq!(print, whole);
        assert_eq!(*asked.lock().unwrap(), [0, 2_000_000]);
        gone().await;
    })
    .await;
}

/// §3.18: a file kept in parts is read by the worker in slices, whatever falls
/// at their edges; an archive gives its entries as one object; a wrong line
/// keeps its number in the file; nothing is left in the store.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_worker_reads_a_file_in_slices_and_unpacks_an_archive() {
    use pnex_backend::services::pipeline_engine::raw::{self, Budget, Collector, Zone};
    use pnex_backend::services::pipeline_engine::sql::{SqlRunner, WorkerSql};
    use pnex_backend::services::pipeline_engine::{records, Row, Table};
    with_app(|server, ctx, token| async move {
        let org = first_org(&server, &token).await;
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        // Other runs of the suites may have left files of this org.
        let kept = async |org: i64| {
            let mut keys = std::collections::BTreeSet::new();
            for prefix in ["pipeline-steps/", "datasets/_raw/"] {
                let found = store
                    .list_prefix(&format!("org_{org}/{prefix}"))
                    .await
                    .unwrap();
                keys.extend(found.into_iter().map(|(key, ..)| key));
            }
            keys
        };
        let before = kept(org).await;
        let budget = Budget::new(u64::MAX);
        let zone = Zone {
            db: ctx.db.clone(),
            store: store.clone(),
            org,
            pipeline: "test/slices".into(),
            part_bytes: 1_000_003,
            budget: budget.clone(),
            run: None,
        };
        let keep = |bytes: Vec<u8>, name: &str| {
            let (zone, url) = (zone.clone(), format!("https://data.example.io/{name}"));
            async move {
                let mut c = Collector::new(Some(&zone), &url, u64::MAX);
                c.push(&bytes).await.unwrap();
                let file = c.finish().await.unwrap();
                assert!(matches!(file, Blob::Raw(_)), "{file:?}");
                let mut row = Row::default();
                row.cols.insert("url".into(), url.into());
                row.file = Some(std::sync::Arc::new(file));
                row
            }
        };
        let mut sql = WorkerSql::new(&ctx.db, &store, org, &budget);
        sql.slice_bytes = 700_001;
        // An archive in several objects, an entry across them.
        sql.output_bytes = 1_000_000;
        let step = serde_json::from_value(json!({
            "as": "t", "from": "f", "format": "csv",
            "columns": [{"name": "id", "type": "integer"}, {"name": "note"}]
        }))
        .unwrap();
        // Line breaks inside quotes, and what looks like a row after them.
        let rows = 60_000;
        let mut csv = String::from("id,note\n");
        for i in 0..rows {
            csv.push_str(&match i % 3 {
                0 => format!("{i},\"first {i}\n7,seven\n{}\"\n", "x".repeat(200)),
                _ => format!("{i},plain {i}\n"),
            });
        }
        assert!(csv.len() > 5_000_000);
        let check = |table: Table| async move {
            let got = records(&table).await.unwrap();
            assert_eq!(got.len(), rows);
            for (i, r) in got.iter().enumerate() {
                assert_eq!(r["id"], i.to_string());
                let note = r["note"].as_str().unwrap();
                match i % 3 {
                    0 => assert!(note.starts_with(&format!("first {i}\n7,seven\nxxx"))),
                    _ => assert_eq!(note, format!("plain {i}")),
                }
            }
        };

        let row = keep(csv.clone().into_bytes(), "a.csv").await;
        let read = sql.read(&step, vec![row.clone()]).await.unwrap();
        assert!(read.len() >= 8, "in slices: {}", read.len());
        check(Table::Batches(read.clone())).await;

        // A server killed halfway deletes nothing: the next run takes what its
        // steps wrote, and reads no slice again.
        let keys = |b: &[std::sync::Arc<pnex_backend::services::pipeline_engine::blob::Batches>]| -> Vec<String> {
            b.iter().map(|f| f.key().unwrap().to_string()).collect()
        };
        let (lost, next) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        for id in [lost, next] {
            ctx.db
                .execute_unprepared(&format!(
                    "INSERT INTO pipeline_runs (id, org_id, pipeline, version, state, started_at, \
                     heartbeat_at) VALUES ('{id}', {org}, 'test/slices', '1', 'running', now(), now())"
                ))
                .await
                .unwrap();
        }
        sql.run = Some(lost);
        let first = sql.read(&step, vec![row.clone()]).await.unwrap();
        sql.run = Some(next);
        let alive = sql.read(&step, vec![row.clone()]).await.unwrap();
        assert!(keys(&alive).iter().all(|k| !keys(&first).contains(k)), "a live run keeps its own");
        drop(alive);
        let wrote = keys(&first);
        std::mem::forget(first);
        ctx.db
            .execute_unprepared(&format!("UPDATE pipeline_runs SET state = 'lost' WHERE id = '{lost}'"))
            .await
            .unwrap();
        let taken = sql.read(&step, vec![row.clone()]).await.unwrap();
        assert_eq!(keys(&taken), wrote);
        check(Table::Batches(taken)).await;
        ctx.db
            .execute_unprepared(&format!("DELETE FROM pipeline_runs WHERE org_id = {org}"))
            .await
            .unwrap();
        sql.run = None;

        // Written by the worker, a file for each slice, in order, without the
        // person erased.
        let table = datasets::create(&ctx.db, org, "slices").await.unwrap().id;
        let person = pnex_core::datasets::fingerprint("plain 1").unwrap();
        ctx.db
            .execute_unprepared(&format!(
                "INSERT INTO dataset_erasures (org_id, dataset_id, column_name, value, type_key, \
                 property, done_at) VALUES ({org}, '{table}', 'note', '{person}', 'person', \
                 '$title', now())"
            ))
            .await
            .unwrap();
        let mut sink = DatasetSink {
            db: &ctx.db,
            store: &store,
            org,
            ctx: None,
            pipeline: "test/slices",
            own: None,
            user: None,
            asked: Vec::new(),
            cursors: Vec::new(),
            unmoved: Vec::new(),
            turn: None,
            counts: None,
            run: None,
            pack_version: None,
            budget: budget.clone(),
        };
        let target = serde_json::from_value(json!({ "name": "slices", "replace": true })).unwrap();
        let slices = read.len();
        let written = sink.append(&target, read, &Default::default(), &[]).await;
        assert_eq!(written.unwrap(), rows as u64 - 1);
        let table = table.parse().unwrap();
        let files = datasets::current_files(&ctx.db, &store, org, table)
            .await
            .unwrap();
        assert_eq!(files.len(), slices);
        let mut ids = Vec::new();
        for f in &files {
            let (_, got) = datasets::parquet::sample(&store, &f.key, f.bytes, rows)
                .await
                .unwrap();
            ids.extend(got.into_iter().map(|r| r[0].clone().unwrap()));
        }
        let want = (0..rows).filter(|i| *i != 1).map(|i| i.to_string());
        assert!(ids.into_iter().eq(want), "every other row, in order");

        // The archive's own bytes do not shrink: it is large enough for parts.
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, body) in [("note.txt", "no"), ("a.csv", csv.as_str())] {
            zip.start_file(name, stored).unwrap();
            std::io::Write::write_all(&mut zip, body.as_bytes()).unwrap();
        }
        let archive = keep(zip.finish().unwrap().into_inner(), "a.zip").await;
        let unpack = serde_json::from_value(json!({
            "as": "f", "from": "z", "entries": ["*.csv"]
        }))
        .unwrap();
        let entries = sql.unpack(&unpack, vec![archive.clone()]).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].cols["entry"], "a.csv");
        check(Table::Batches(sql.read(&step, entries).await.unwrap())).await;
        // The budget of the run, said before the bytes are kept.
        sql.budget = Budget::new(1_000);
        let refused = sql.unpack(&unpack, vec![archive]).await.unwrap_err();
        assert_eq!(refused.code, "too_large");
        sql.budget = budget.clone();

        // Pages and documents: their rows drawn by the worker, values kept as they
        // are, and one row for all the files when only the latest is asked.
        let mut pages = Vec::new();
        for (name, day) in [("1", "2026-01-01"), ("2", "2026-03-01"), ("3", "2026-02-01")] {
            let pad = " ".repeat(1_100_000);
            let body = json!({ "items": [{ "day": day, "of": { "n": name } }, { "day": "0" }] });
            pages.push(keep(format!("{body}{pad}").into_bytes(), name).await);
        }
        pages.push(Row::default());
        let draw = |latest: Value| {
            serde_json::from_value(json!({
                "as": "x", "from": "p", "json": "/items", "where": { "day": "2026*" },
                "latest_by": latest
            }))
            .unwrap()
        };
        let all = sql.extract(&draw(Value::Null), pages.clone()).await.unwrap();
        assert_eq!(all.len(), 3, "{all:?}");
        assert_eq!(all[0].cols["url"], "https://data.example.io/1");
        assert_eq!(all[0].cols["of"]["n"], "1", "an object stays one");
        let last = sql.extract(&draw(json!("day")), pages).await.unwrap();
        assert_eq!(last.len(), 1, "{last:?}");
        assert_eq!(last[0].cols["of"]["n"], "2");
        let bad = keep("no json ".repeat(150_000).into_bytes(), "bad").await;
        let refused = sql.extract(&draw(Value::Null), vec![bad]).await.unwrap_err();
        assert_eq!((refused.code, &refused.args["what"]), ("unreadable", &json!("json")));

        // The last line is wrong: its number is the file's, not its slice's.
        let lines: String = (0..400_000).map(|i| format!("{i},n\n")).collect();
        let bad = keep(format!("id,note\n{lines}oops,n\n").into_bytes(), "b.csv").await;
        let refused = sql.read(&step, vec![bad]).await.unwrap_err();
        assert_eq!(
            (refused.code, refused.args["line"].as_u64()),
            ("unreadable", Some(400_002))
        );

        drop(row);
        let mut left = kept(org).await;
        for _ in 0..50 {
            if left.is_subset(&before) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            left = kept(org).await;
        }
        assert!(left.is_subset(&before), "left in the store: {left:?}");

        // A killed server deletes nothing: the sweep does, unless a run is alive.
        let lost = format!("org_{org}/pipeline-steps/lost/out");
        store
            .put_bytes(&lost, bytes::Bytes::from_static(b"x"))
            .await
            .unwrap();
        let day = chrono::Duration::days(1);
        raw::sweep_steps(&ctx.db, &store, day).await.unwrap();
        assert!(kept(org).await.contains(&lost), "too recent");
        // SEC-113: spared by its own run, not by any run of the org.
        let (run, job) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        ctx.db
            .execute_unprepared(&format!(
                "INSERT INTO pipeline_runs (id, org_id, pipeline, version, state, started_at, \
                   heartbeat_at) VALUES ('{run}', {org}, 'test/held', '1', 'running', now(), now()); \
                 INSERT INTO pipeline_step_jobs (id, org_id, sql, staged, tables, output_key, kind, \
                   settings, run_id, state) \
                 VALUES ('{job}', {org}, '', '{{}}', '{{}}', 'x', 'read', '{{}}', '{run}', 'done')"
            ))
            .await
            .unwrap();
        let held = format!("org_{org}/pipeline-steps/{job}/out");
        store
            .put_bytes(&held, bytes::Bytes::from_static(b"x"))
            .await
            .unwrap();
        raw::sweep_steps(&ctx.db, &store, -day).await.unwrap();
        let left = kept(org).await;
        assert!(!left.contains(&lost) && left.contains(&held), "{left:?}");
        ctx.db
            .execute_unprepared(&format!(
                "UPDATE pipeline_runs SET state = 'done' WHERE id = '{run}'"
            ))
            .await
            .unwrap();
        raw::sweep_steps(&ctx.db, &store, -day).await.unwrap();
        assert!(!kept(org).await.contains(&held));
    })
    .await;
}
