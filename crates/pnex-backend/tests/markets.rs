//! Primary market sources (markets-research.md D540-D542): imports of the
//! `markets` pack against a mock of SEC EDGAR and FRED, and the reading of a
//! value "as known at a date".
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.
//! The real sources: `markets_real_sources`, ignored by default.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde_json::{json, Value};
use serial_test::serial;

const CONTACT: &str = "Test Lab test@example.com";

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
            pnex_backend::services::pipelines::spawn(&ctx);
            f(server, ctx.clone(), token).await;
            worker.abort();
        },
    )
    .await;
}

struct Api<'a> {
    server: &'a axum_test::TestServer,
    token: String,
    org: i64,
}

impl Api<'_> {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let auth = format!("Bearer {}", self.token);
        let path = &common::fresh(&self.server, method, path, auth, self.org.to_string()).await;
        let req = match method {
            "GET" => self.server.get(path),
            "POST" => self.server.post(path),
            "PUT" => self.server.put(path),
            "DELETE" => self.server.delete(path),
            _ => self.server.patch(path),
        }
        .add_header("Authorization", format!("Bearer {}", self.token))
        .add_header("X-Org-Id", self.org.to_string());
        let res = match body {
            Some(b) => req.json(&b).await,
            None => req.await,
        };
        let (st, text) = (res.status_code().as_u16(), res.text());
        (
            st,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// The org pipeline a pack copied from its import `name` (D1050).
    async fn pipeline(&self, name: &str) -> String {
        let (st, list) = self.call("GET", "/api/v1/pipelines?limit=100", None).await;
        assert_eq!(st, 200, "{list}");
        list["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == name)
            .unwrap_or_else(|| panic!("{name}: {list}"))["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn run(&self, name: &str) -> Value {
        self.run_within(name, std::time::Duration::from_secs(120))
            .await
            .0
    }

    /// `run` with a long wait: a real download can take minutes.
    async fn run_long(&self, name: &str) -> (Value, std::time::Duration) {
        self.run_within(name, std::time::Duration::from_secs(3600))
            .await
    }

    async fn run_within(
        &self,
        name: &str,
        max: std::time::Duration,
    ) -> (Value, std::time::Duration) {
        let started = std::time::Instant::now();
        let id = self.pipeline(name).await;
        let runs = format!("/api/v1/pipelines/{id}/runs");
        let (st, r) = self.call("POST", &runs, None).await;
        assert_eq!(st, 202, "{r}");
        let path = format!("{runs}/{}", r["id"].as_str().unwrap());
        loop {
            let (_, r) = self.call("GET", &path, None).await;
            if r["state"] == "done" || r["state"] == "failed" {
                return (r, started.elapsed());
            }
            assert!(started.elapsed() < max, "{name} never settled: {r}");
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }

    async fn settings(&self, values: Value) {
        let (st, r) = self
            .call(
                "PATCH",
                "/api/v1/ontology/packs/markets/settings",
                Some(json!({ "values": values })),
            )
            .await;
        assert_eq!(st, 200, "{r}");
    }

    async fn observations(&self, id: &str, query: &str) -> Vec<Value> {
        let path = format!("/api/v1/ontology/objects/{id}/observations?limit=500&{query}");
        let (st, r) = self.call("GET", &path, None).await;
        assert_eq!(st, 200, "{r}");
        r["results"].as_array().unwrap().clone()
    }
}

async fn object_id(
    db: &DatabaseConnection,
    org: i64,
    type_key: &str,
    prop: &str,
    v: &str,
) -> Option<String> {
    db.query_one_raw(Statement::from_string(
        sea_orm::DatabaseBackend::Postgres,
        format!(
            "SELECT id::text AS id FROM objects WHERE org_id = {org} AND type_key = '{type_key}' \
             AND valid_to IS NULL AND properties ->> '{prop}' = '{v}'"
        ),
    ))
    .await
    .unwrap()
    .map(|r| r.try_get::<String>("", "id").unwrap())
}

/// EDGAR and FRED as they answer; the macro value is revised on the second
/// read. Records the `User-Agent` of each request.
async fn mock_sources(agents: Arc<Mutex<Vec<String>>>) -> String {
    use axum::http::HeaderMap;
    use axum::routing::get;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let reads = Arc::new(AtomicUsize::new(0));
    let seen = move |h: &HeaderMap, a: &Arc<Mutex<Vec<String>>>| {
        let ua = h
            .get("user-agent")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        a.lock().unwrap().push(ua.to_string());
    };
    let (a1, a2, a3, a4) = (agents.clone(), agents.clone(), agents.clone(), agents);
    let app = axum::Router::new()
        .route(
            "/files/company_tickers.json",
            get(move |h: HeaderMap| async move {
                seen(&h, &a1);
                axum::Json(json!({
                    "0": {"cik_str": 42, "ticker": "ACME", "title": "ACME CORP"},
                    "1": {"cik_str": 43, "ticker": "OTHER", "title": "OTHER CORP"}
                }))
            }),
        )
        .route(
            "/submissions/{file}",
            get(move |h: HeaderMap| async move {
                seen(&h, &a2);
                axum::Json(json!({
                    "cik": "0000000042",
                    "filings": {"recent": {
                        "accessionNumber": ["0000000042-26-000001", "0000000042-26-000002"],
                        "filingDate": ["2026-02-01", "2026-02-02"],
                        "reportDate": ["2025-12-31", ""],
                        "acceptanceDateTime": ["2026-02-01T21:00:00.000Z", ""],
                        "form": ["10-K", "4"],
                        "items": ["", ""],
                        "primaryDocument": ["acme-2025.htm", "x.xml"]
                    }}
                }))
            }),
        )
        .route(
            "/api/xbrl/companyfacts/{file}",
            get(move |h: HeaderMap| async move {
                seen(&h, &a3);
                axum::Json(
                    json!({"cik": 42, "facts": {"us-gaap": {"Assets": {"units": {"USD": [
                        {"end": "2025-12-31", "val": 100, "filed": "2026-02-01", "accn": "a1"},
                        {"end": "2025-12-31", "val": 100, "filed": "2026-05-01", "accn": "a2"},
                        {"end": "2025-12-31", "val": 120, "filed": "2026-08-01", "accn": "a3"}
                    ]}}}}}),
                )
            }),
        )
        .route(
            "/graph/fredgraph.csv",
            get(move |h: HeaderMap| {
                let reads = reads.clone();
                async move {
                    seen(&h, &a4);
                    let v = if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                        "2.5"
                    } else {
                        "2.7"
                    };
                    format!("observation_date,TESTCPI\n2026-01-01,{v}\n2026-02-01,.\n")
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

#[tokio::test]
#[serial]
async fn primary_sources_keep_what_was_known_when() {
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api {
            server: &server,
            token,
            org,
        };
        let (st, r) = api
            .call("POST", "/api/v1/ontology/packs/markets/install", None)
            .await;
        assert_eq!(st, 200, "{r}");

        // No declared contact: refused, nothing read.
        let r = api.run("Companies followed (SEC)").await;
        assert_eq!(r["state"], "failed", "{r}");
        assert_eq!(r["code"], "import-contact-required", "{r}");

        api.settings(json!({
            "source_contact": CONTACT, "covered_tickers": "acme", "macro_series": "TESTCPI"
        }))
        .await;
        let agents = Arc::new(Mutex::new(Vec::new()));
        let base = mock_sources(agents.clone()).await;
        for host in [
            "https://www.sec.gov",
            "https://data.sec.gov",
            "https://fred.stlouisfed.org",
        ] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(
                host.trim_start_matches("https://"),
                &base,
            );
        }

        // Only the followed ticker becomes a company.
        let r = api.run("Companies followed (SEC)").await;
        assert_eq!(r["state"], "done", "{r}");
        let acme = object_id(&db, org, "organization", "cik", "0000000042")
            .await
            .expect("followed");
        assert!(object_id(&db, org, "organization", "cik", "0000000043")
            .await
            .is_none());

        // Its result filing, with the document address; the insider form stays out.
        let r = api.run("Filings (SEC EDGAR)").await;
        assert_eq!(r["state"], "done", "{r}");
        let filing = object_id(&db, org, "filing", "accession", "0000000042-26-000001")
            .await
            .expect("10-K");
        assert!(
            object_id(&db, org, "filing", "accession", "0000000042-26-000002")
                .await
                .is_none()
        );
        let (_, links) = api
            .call(
                "GET",
                &format!("/api/v1/ontology/objects/{filing}/links"),
                None,
            )
            .await;
        assert!(links.to_string().contains("filed_by"), "{links}");

        // A figure restated in a later filing: each date reads its own truth.
        for _ in 0..2 {
            let r = api.run("Reported figures (SEC EDGAR)").await;
            assert_eq!(r["state"], "done", "{r}");
        }
        let value = |rows: Vec<Value>| rows[0]["value"].as_f64();
        assert_eq!(value(api.observations(&acme, "").await), Some(120.0));
        let before = api.observations(&acme, "as_of=2026-03-01T00:00:00Z").await;
        assert_eq!(before.len(), 1, "{before:?}");
        assert_eq!(value(before), Some(100.0));
        // Not yet known during the day it was filed.
        assert!(api
            .observations(&acme, "as_of=2026-02-01T20:00:00Z")
            .await
            .is_empty());
        let stored = db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT count(*) AS n FROM market_observations WHERE org_id = {org}"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "n")
            .unwrap();
        assert_eq!(stored, 2, "the repeat and the second run add nothing");

        // A macro series has no publication date: flagged on first sight,
        // kept out of a past-dated reading; its revision is a real one.
        let r = api.run("Macroeconomic series (FRED)").await;
        assert_eq!(r["state"], "done", "{r}");
        let series = object_id(&db, org, "macro_series", "code", "TESTCPI")
            .await
            .expect("created");
        let first = api.observations(&series, "").await;
        assert_eq!(first[0]["backfilled"], true, "{first:?}");
        let later = (chrono::Utc::now() + chrono::Duration::hours(1))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        assert!(api
            .observations(&series, &format!("as_of={later}"))
            .await
            .is_empty());
        api.run("Macroeconomic series (FRED)").await;
        let revised = api.observations(&series, &format!("as_of={later}")).await;
        assert_eq!(revised.len(), 1, "{revised:?}");
        assert_eq!(revised[0]["value"].as_f64(), Some(2.7));
        assert_eq!(revised[0]["backfilled"], false);

        // Every request declared the contact.
        let agents = agents.lock().unwrap().clone();
        assert!(
            !agents.is_empty() && agents.iter().all(|a| a.contains(CONTACT)),
            "{agents:?}"
        );

        // Unknown object: not found.
        let (st, _) = api
            .call(
                "GET",
                "/api/v1/ontology/objects/00000000-0000-0000-0000-000000000000/observations",
                None,
            )
            .await;
        assert_eq!(st, 404);
    })
    .await;
}

/// Day `i` of the mock's prices.
fn price_day(i: usize) -> chrono::NaiveDate {
    chrono::NaiveDate::from_ymd_opt(2025, 1, 1).unwrap() + chrono::Duration::days(i as i64)
}

/// A daily market return, the same for every call.
fn market_return(i: usize) -> f64 {
    0.01 * (i as f64 * 1.7).sin()
}

/// The prices of a ticker: ACME moves twice the benchmark and jumps 5% on
/// day 300. Records the `Authorization` and the `startDate` it receives.
fn mock_prices(ticker: &str) -> Value {
    let mut close = 100.0;
    let bars: Vec<Value> = (0..340)
        .map(|i| {
            let mut r = market_return(i);
            if ticker.eq_ignore_ascii_case("ACME") {
                r = 2.0 * r + if i == 300 { 0.05 } else { 0.0 };
            }
            close *= 1.0 + r;
            // ACME trades six times its usual volume on the day of its jump.
            let volume = if ticker.eq_ignore_ascii_case("ACME") && i == 300 { 6000 } else { 1000 + 40 * (i % 5) };
            json!({"date": format!("{}T00:00:00.000Z", price_day(i)), "close": close, "volume": volume,
                   "divCash": 0.0, "splitFactor": 1.0, "adjClose": close / 2.0})
        })
        .collect();
    Value::Array(bars)
}

async fn mock_keyed_sources(seen: Arc<Mutex<Vec<(String, String)>>>) -> String {
    use axum::extract::{Path, RawQuery};
    use axum::http::HeaderMap;
    use axum::routing::get;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let filed = price_day(300).to_string();
    let app = axum::Router::new()
        .route(
            "/tiingo/daily/{ticker}/prices",
            get(move |Path(t): Path<String>, h: HeaderMap, RawQuery(q): RawQuery| async move {
                let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                seen.lock().unwrap().push((auth.to_string(), q.unwrap_or_default()));
                axum::Json(mock_prices(&t))
            }),
        )
        .route(
            "/files/company_tickers.json",
            get(|| async { axum::Json(json!({"0": {"cik_str": 42, "ticker": "ACME", "title": "ACME CORP"}})) }),
        )
        .route(
            "/submissions/{file}",
            get(move || {
                let filed = filed.clone();
                async move {
                    axum::Json(json!({"cik": "42", "filings": {"recent": {
                        "accessionNumber": ["0000000042-25-000001", "0000000042-25-000002"],
                        "filingDate": [filed, "2025-01-05"],
                        "reportDate": ["", ""],
                        "acceptanceDateTime": ["", ""],
                        "form": ["8-K", "8-K"],
                        "items": ["2.02,9.01", "5.02"],
                        "primaryDocument": ["a.htm", "b.htm"]
                    }}}))
                }
            }),
        )
        .route(
            "/service/data/FM/{key}",
            get(|Path(key): Path<String>| async move {
                format!("KEY,TIME_PERIOD,OBS_VALUE\nFM.{key},2026-09,2.15\n")
            }),
        )
        .route(
            "/api/v1/data/WS_CBPOL/{key}/all",
            // 100 days at 0.75, then a 25 bp cut from day 80 (2026-08-20).
            get(|| async {
                let d0 = chrono::NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
                let mut csv = String::from("FREQ,REF_AREA,TITLE,TIME_PERIOD,OBS_VALUE\n");
                for i in 0..100 {
                    let rate = if i < 80 { 0.75 } else { 0.5 };
                    csv += &format!("D,JP, Policy rate - Japan,{},{rate}\n", d0 + chrono::Duration::days(i));
                }
                csv
            }),
        )
        .route(
            "/api/filings",
            get(|| async {
                axum::Json(json!({
                    "data": [{"attributes": {"fxo_id": "LEITEST-2025", "published": "2026-03-01 10:00:00",
                        "period_end": "2025-12-31", "report_url": "/x/report.xhtml"}}],
                    "included": [{"type": "entity", "attributes": {"name": "EURO SA"}}]
                }))
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

#[tokio::test]
#[serial]
async fn prices_with_a_vault_key_and_the_reaction_to_a_filing() {
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        pnex_backend::services::markets::init(&ctx);
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        api.settings(json!({
            "source_contact": CONTACT, "covered_tickers": "ACME", "benchmark_ticker": "SPY",
            "ecb_series": "FM.D.U2.EUR", "bis_series": "WS_CBPOL.D.JP", "covered_leis": "LEITEST",
            "move_series": "bis:WS_CBPOL.D.JP:diff:rates:1:0.05",
            "move_tickers": "ACME:volume:equity_index"
        }))
        .await;

        let seen = Arc::new(Mutex::new(Vec::new()));
        let base = mock_keyed_sources(seen.clone()).await;
        for host in ["https://www.sec.gov", "https://data.sec.gov", "https://api.tiingo.com",
                     "https://data-api.ecb.europa.eu", "https://filings.xbrl.org", "https://stats.bis.org"] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(host.trim_start_matches("https://"), &base);
        }
        // The key's host is the shipped pipeline's own (pipelines.md D942):
        // no address an org edits can carry it elsewhere.
        pnex_backend::services::pipeline_engine::store::route_for_tests("stats.bis.org", &base);

        // No key in the vault: refused, with a code the UI can explain.
        let r = api.run("Benchmark prices (Tiingo)").await;
        assert_eq!(r["code"], "import-key-required", "{r}");
        let (st, r) = api
            .call("POST", "/api/v1/secrets", Some(json!({"name": "markets_tiingo_key", "value": "k-123"})))
            .await;
        assert_eq!(st, 201, "{r}");

        for name in ["Companies followed (SEC)", "Filings (SEC EDGAR)", "Benchmark prices (Tiingo)", "Daily prices (Tiingo)"] {
            let r = api.run(name).await;
            assert_eq!(r["state"], "done", "{name}: {r}");
        }
        let calls = seen.lock().unwrap().clone();
        assert!(calls.iter().all(|(a, _)| a == "Token k-123"), "{calls:?}");
        // The benchmark is an instrument too: read in turn with the others. A
        // pipeline reads each history whole; the sync keeps what changed (D577).
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls.iter().all(|(_, q)| q == "startDate=1990-01-01"), "{calls:?}");
        let last = "ACME";
        let acme = object_id(&db, org, "instrument", "ticker", last).await.expect("instrument");
        // The watched tickers, then the search for abnormal sessions (D946).
        for name in ["Watched prices (Tiingo)", "Abnormal sessions"] {
            let r = api.run(name).await;
            assert_eq!(r["state"], "done", "{name}: {r}");
        }
        // D810: the volume spike is a move of measure `volume`, the only one.
        let spike = format!("move:ACME:{}:volume", price_day(300));
        let volume_moves = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'market_event' \
                 AND properties ->> 'mode' = 'volume'"
            ),
        )
        .await;
        assert_eq!(volume_moves, 1, "one volume move");
        assert!(object_id(&db, org, "market_event", "ref", &spike).await.is_some(), "{spike}");
        // D813: the chart of the instrument, its session and its issuer's filings.
        let (st, chart) = api
            .call("GET", &format!("/api/v1/markets/issuers/{acme}/chart?days=3650"), None)
            .await;
        assert_eq!(st, 200, "{chart}");
        assert_eq!(chart["ticker"], "ACME");
        assert_eq!(chart["closes"].as_array().unwrap().len(), 340);
        let kinds: Vec<&str> = chart["events"].as_array().unwrap().iter().filter_map(|e| e["kind"].as_str()).collect();
        assert!(kinds.contains(&"move"), "{chart}");
        assert!(kinds.contains(&"filing"), "the issuer's filings: {chart}");
        let (st, _) = api.call("GET", &format!("/api/v1/markets/issuers/{acme}/chart?days=0"), None).await;
        assert_eq!(st, 400);

        // A daily read asks for the whole history again (the table is replaced,
        // the sync keeps only what changed).
        api.run("Daily prices (Tiingo)").await;
        let (_, q) = seen.lock().unwrap().last().unwrap().clone();
        assert_eq!(q, "startDate=1990-01-01");

        // The raw close is stored, not the adjusted one.
        let (_, page) = api
            .call("GET", &format!("/api/v1/ontology/objects/{acme}/observations?metric=close"), None)
            .await;
        assert_eq!(page["count"], 340, "{page}");
        let closes = page["results"].as_array().unwrap();
        assert_eq!(closes[0]["known_at"], format!("{}T23:59:59Z", price_day(339)));

        // The known jump and beta come back, the day after the jump's return.
        let date = price_day(300);
        let (st, study) = api
            .call("GET", &format!("/api/v1/analysis/event-study?object={acme}&date={date}"), None)
            .await;
        assert_eq!(st, 200, "{study}");
        assert_eq!(study["results"][0]["date"], date.to_string(), "{study}");
        let study = &study["results"][0]["study"];
        assert!((study["beta"].as_f64().unwrap() - 2.0).abs() < 1e-6, "{study}");
        let window = study["windows"].as_array().unwrap().iter().find(|w| w["from"] == -1).unwrap();
        assert!((window["abnormal"].as_f64().unwrap() - 0.05).abs() < 1e-6, "{window}");

        // A rule: results filings, not the management change, against drawn dates.
        let (st, rule) = api.call("GET", "/api/v1/markets/rule-test?form=8-K&item=2.02", None).await;
        assert_eq!(st, 200, "{rule}");
        assert_eq!(rule["filings"], 1, "{rule}");
        assert_eq!(rule["instruments"], 1, "{rule}");
        let w = &rule["windows"][0];
        assert_eq!(w["events"]["count"], 1, "{rule}");
        assert!(w["baseline"]["count"].as_u64().unwrap() > 1, "{rule}");
        assert!(w["events"]["mean"].as_f64().unwrap() > 0.04, "{rule}");
        let (_, none) = api.call("GET", "/api/v1/markets/rule-test?form=8-K&item=1.01", None).await;
        assert_eq!(none["filings"], 0, "{none}");
        let (st, _) = api.call("GET", "/api/v1/markets/rule-test?form=8-K&from=soon", None).await;
        assert_eq!(st, 400);

        // A long first read stays flagged past the first write batch.
        let long: Vec<_> = (0..2500)
            .map(|i| pnex_core::markets::PlannedObservation {
                key: "FM.D.U2.EUR".into(),
                metric: "LONG".into(),
                unit: String::new(),
                period_start: (price_day(0) + chrono::Duration::days(i)).to_string(),
                period_end: (price_day(0) + chrono::Duration::days(i)).to_string(),
                known_on: None,
                value: 1.0,
                source: None,
            })
            .collect();
        api.run("European series (ECB)").await;
        let target = pnex_core::markets::ObservationTarget {
            type_key: "macro_series".into(),
            property: "code".into(),
        };
        pnex_backend::services::markets::store(&db, org, &target, &long, "test").await.unwrap();
        let flagged = db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT count(*) FILTER (WHERE backfilled) AS f, count(*) AS n FROM market_observations WHERE org_id = {org} AND metric = 'LONG'"),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(flagged.try_get::<i64>("", "n").unwrap(), 2500);
        assert_eq!(flagged.try_get::<i64>("", "f").unwrap(), 2500, "the whole first read");

        // A thesis: a fictitious position is measured on the closes.
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/investment_thesis/install", None).await;
        assert_eq!(st, 200, "{r}");
        let (st, pos) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({"type_key": "paper_position", "title": "ACME long",
                    "properties": {"side": "long", "quantity": 10, "entry_on": price_day(200).to_string()}})),
            )
            .await;
        assert_eq!(st, 201, "{pos}");
        let pid = pos["id"].as_str().unwrap();
        let (_, none) = api.call("GET", &format!("/api/v1/markets/positions/{pid}/result"), None).await;
        assert_eq!(none, Value::Null, "no instrument yet");
        let (st, l) = api
            .call(
                "POST",
                "/api/v1/ontology/links",
                Some(json!({"link_type": "position_on", "source_id": pid, "target_id": acme})),
            )
            .await;
        assert_eq!(st, 201, "{l}");
        let (st, res) = api.call("GET", &format!("/api/v1/markets/positions/{pid}/result"), None).await;
        assert_eq!(st, 200, "{res}");
        assert_eq!(res["entry_on"], price_day(200).to_string(), "{res}");
        assert_eq!(res["open"], true);
        let expected = res["last_close"].as_f64().unwrap() / res["entry_close"].as_f64().unwrap() - 1.0;
        assert!((res["total_return"].as_f64().unwrap() - expected).abs() < 1e-6, "{res}");
        let (st, _) = api.call("GET", &format!("/api/v1/markets/positions/{acme}/result"), None).await;
        assert_eq!(st, 404, "only a position");

        // European sources: the ECB code becomes a path, a report its filing.
        let r = api.run("European series (ECB)").await;
        assert_eq!(r["state"], "done", "{r}");
        let series = object_id(&db, org, "macro_series", "code", "FM.D.U2.EUR").await.expect("series");
        assert_eq!(api.observations(&series, "metric=FM.D.U2.EUR").await[0]["period_end"], "2026-09-01");
        // D880: a BIS answer names no series, the queried key is its metric.
        let r = api.run("Central bank series (BIS)").await;
        assert_eq!(r["state"], "done", "{r}");
        let rate = object_id(&db, org, "macro_series", "code", "WS_CBPOL.D.JP").await.expect("BIS series");
        let rates = api.observations(&rate, "metric=WS_CBPOL.D.JP").await;
        assert_eq!(rates.len(), 100, "{rates:?}");
        assert_eq!(rates[0]["period_end"], "2026-09-08");
        // D881, D888: the cut is a market move, the only one of the series.
        let r = api.run("Abnormal sessions").await;
        assert_eq!(r["state"], "done", "{r}");
        let cut = object_id(&db, org, "market_event", "ref", "move:WS_CBPOL.D.JP:2026-08-20:diff").await;
        assert!(cut.is_some(), "the policy rate cut is a move");
        let moves = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'market_event' \
                 AND properties ->> 'ref' LIKE 'move:WS_CBPOL.D.JP:%'"
            ),
        )
        .await;
        assert_eq!(moves, 1);
        let r = api.run("European reports (ESEF)").await;
        assert_eq!(r["state"], "done", "{r}");
        let f = object_id(&db, org, "filing", "accession", "LEITEST-2025").await;
        assert!(f.is_some(), "{r}");
        assert!(object_id(&db, org, "organization", "lei", "LEITEST").await.is_some());
    })
    .await;
}

/// The real SEC and FRED, by hand: `MARKETS_CONTACT="Name mail" cargo test
/// -p pnex-backend --test markets -- --ignored`.
#[tokio::test]
#[serial]
#[ignore = "reaches the real SEC and FRED"]
async fn markets_real_sources() {
    let contact = std::env::var("MARKETS_CONTACT").expect("MARKETS_CONTACT");
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        api.settings(json!({
            "source_contact": contact, "covered_tickers": "NVDA", "macro_series": "GDPC1, DGS10",
            "covered_leis": std::env::var("MARKETS_LEI").unwrap_or_default(),
        }))
        .await;
        for name in [
            "Companies followed (SEC)",
            "Filings (SEC EDGAR)",
            "Reported figures (SEC EDGAR)",
            "Macroeconomic series (FRED)",
            "European series (ECB)",
            "Central bank series (BIS)",
            "European reports (ESEF)",
            "Press leads (GDELT)",
        ] {
            let started = std::time::Instant::now();
            let r = api.run(name).await;
            println!("{name}: {} in {:?}: {}", r["state"], started.elapsed(), r["args"]);
            assert_eq!(r["state"], "done", "{r}");
        }
        let nvda = object_id(&db, org, "organization", "ticker", "NVDA").await.expect("NVDA");
        let now = api.observations(&nvda, "metric=RevenueFromContractWithCustomerExcludingAssessedTax").await;
        println!("{} revenue values, latest {}", now.len(), now[0]);
        let past = api
            .observations(&nvda, "metric=RevenueFromContractWithCustomerExcludingAssessedTax&as_of=2024-01-01T00:00:00Z")
            .await;
        println!("as of 2024-01-01: {} values, latest {}", past.len(), past[0]);
        assert!(past.iter().all(|o| o["known_at"].as_str().unwrap() < "2024-01-01"), "no look-ahead");
        let gdp = object_id(&db, org, "macro_series", "code", "GDPC1").await.expect("GDP");
        let rows = api.observations(&gdp, "").await;
        println!("GDPC1: {} values, latest {}", rows.len(), rows[0]);
        // The documents pipeline: the text is kept, indexed and linked.
        {
            use pnex_backend::services::pipeline_engine::store;
            let sp = store::shipped().iter().find(|p| p.id() == "markets/sec_documents").unwrap();
            store::run_in(&ctx, org, sp, &store::HttpTransport, chrono::Utc::now()).await.unwrap();
        }
        let (st, media) = api.call("GET", "/api/v1/media?limit=50", None).await;
        println!("media {st}: {} documents", media["count"]);
        let linked = db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT count(*) AS n FROM resource_edges WHERE org_id = {org} \
                     AND relation = 'filing_document'"
                ),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "n")
            .unwrap();
        println!("{linked} filings linked to their document");
        assert!(linked > 0, "{media}");
        // Indexed by the document search: the job runs inline here.
        let version = db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT media_version_id AS v, status FROM media_text_index \
                     WHERE org_id = {org} LIMIT 1"
                ),
            ))
            .await
            .unwrap()
            .expect("queued for indexing");
        let id: uuid::Uuid = version.try_get("", "v").unwrap();
        println!("queued as {}", version.try_get::<String>("", "status").unwrap());
        pnex_backend::services::doc_search::index_version(&ctx, org, id).await.unwrap();
        let (status, chars) = {
            let r = db
                .query_one_raw(Statement::from_string(
                    sea_orm::DatabaseBackend::Postgres,
                    format!("SELECT status, (SELECT count(*) FROM text_chunks c WHERE c.media_version_id = '{id}') AS n FROM media_text_index WHERE media_version_id = '{id}'"),
                ))
                .await
                .unwrap()
                .unwrap();
            (r.try_get::<String>("", "status").unwrap(), r.try_get::<i64>("", "n").unwrap())
        };
        println!("indexed: {status}, {chars} chunks");
        assert_eq!(status, "indexed");
        assert!(chars > 0);
    })
    .await;
}

/// A watched index as FRED answers it: 150 quiet days with a crash on day
/// 120; from the second reading on, one more day, a second crash.
async fn mock_move_series() -> String {
    use axum::{routing::get, Router};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let reads = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/graph/fredgraph.csv",
        get(move || {
            let reads = reads.clone();
            async move {
                let days = if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                    150
                } else {
                    151
                };
                let mut csv = String::from("observation_date,TESTIDX\n");
                let mut p = 100.0f64;
                for i in 0..days {
                    if i > 0 {
                        p *= if i == 120 || i == 150 {
                            0.94
                        } else if i % 2 == 0 {
                            1.004
                        } else {
                            0.996
                        };
                    }
                    csv.push_str(&format!("{},{p:.4}\n", move_day(i)));
                }
                csv
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// Day `i` of the mock series: day 150 is yesterday, so its crash is news.
fn move_day(i: usize) -> chrono::NaiveDate {
    chrono::Utc::now().date_naive() - chrono::Duration::days(151 - i as i64)
}

async fn count(db: &DatabaseConnection, sql: String) -> i64 {
    db.query_one_raw(Statement::from_string(
        sea_orm::DatabaseBackend::Postgres,
        sql,
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<i64>("", "n")
    .unwrap()
}

/// D734-D743: a crash of a watched series becomes one market event, caught
/// up from history on the first reading and new on the next, never twice;
/// the session lists it with the world events of its window; an attribution
/// needs a case; a rule on world event dates measures one series.
#[tokio::test]
#[serial]
async fn abnormal_sessions_and_their_window() {
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api {
            server: &server,
            token,
            org,
        };
        for pack in ["markets", "world_events", "market_attribution"] {
            let (st, r) = api
                .call(
                    "POST",
                    &format!("/api/v1/ontology/packs/{pack}/install"),
                    None,
                )
                .await;
            assert_eq!(st, 200, "{pack}: {r}");
        }
        api.settings(json!({
            "source_contact": CONTACT, "move_series": "testidx:log_return:equity_index"
        }))
        .await;
        let base = mock_move_series().await;
        pnex_backend::services::pipeline_engine::store::route_for_tests(
            "fred.stlouisfed.org",
            &base,
        );
        let events = format!(
            "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'market_event'"
        );

        // The series, then the search for abnormal sessions (each day, the
        // second after the first: D946).
        let read = || async {
            for name in ["Watched series (FRED)", "Abnormal sessions"] {
                let r = api.run(name).await;
                assert_eq!(r["state"], "done", "{name}: {r}");
            }
        };
        // First reading: the old crash is found, caught up from history.
        read().await;
        assert_eq!(count(&db, events.clone()).await, 1);
        let old = object_id(
            &db,
            org,
            "market_event",
            "event_at",
            &move_day(120).to_string(),
        )
        .await
        .expect("crash of day 120");
        let (_, o) = api
            .call("GET", &format!("/api/v1/ontology/objects/{old}"), None)
            .await;
        let p = &o["properties"];
        assert_eq!(p["kind"], "market_move", "{o}");
        assert_eq!(p["move_direction"], "down");
        assert_eq!(p["asset_class"], "equity_index");
        assert_eq!(p["series_code"], "TESTIDX");
        assert_eq!(p["backfilled"], true);
        let (_, links) = api
            .call(
                "GET",
                &format!("/api/v1/ontology/objects/{old}/links"),
                None,
            )
            .await;
        assert!(links.to_string().contains("event_about"), "{links}");

        // Next reading: the new crash is news; a third adds nothing.
        read().await;
        read().await;
        assert_eq!(count(&db, events).await, 2);
        let day = move_day(150).to_string();
        let new = object_id(&db, org, "market_event", "event_at", &day)
            .await
            .expect("new crash");
        let (_, o) = api
            .call("GET", &format!("/api/v1/ontology/objects/{new}"), None)
            .await;
        assert_eq!(o["properties"]["backfilled"], false, "{o}");

        // A confirmed world event the same day, and a dismissed one: the
        // session shows the first only.
        for (status, title) in [("confirmed", "Strike"), ("dismissed", "Noise")] {
            let (st, r) = api
                .call(
                    "POST",
                    "/api/v1/ontology/objects",
                    Some(json!({
                        "type_key": "geo_event",
                        "title": title,
                        "properties": {
                            "ref": format!("manual:{title}"),
                            "kind": "attack",
                            "event_at": day,
                            "known_at": format!("{day}T12:00:00Z"),
                            "country": "UP",
                            "status": status,
                            "source_kind": "manual",
                        }
                    })),
                )
                .await;
            assert_eq!(st, 201, "{r}");
        }
        let (st, s) = api
            .call("GET", &format!("/api/v1/markets/sessions/{day}"), None)
            .await;
        assert_eq!(st, 200, "{s}");
        assert_eq!(s["moves"][0]["series_code"], "TESTIDX", "{s}");
        assert_eq!(s["moves"][0]["event_at"], day);
        let world = s["world_events"].as_array().unwrap();
        assert_eq!(world.len(), 1, "{s}");
        assert_eq!(world[0]["status"], "confirmed");
        let strike = world[0]["id"].as_str().unwrap().to_string();
        let (st, _) = api
            .call("GET", "/api/v1/markets/sessions/not-a-day", None)
            .await;
        assert_eq!(st, 400);

        // Outside a case, no attribution.
        let (st, r) = api
            .call(
                "POST",
                "/api/v1/ontology/links",
                Some(json!({
                    "link_type": "attributed_to",
                    "source_id": new,
                    "target_id": strike,
                    "attributes": { "justification": "Same day", "source": "https://example.com/a" }
                })),
            )
            .await;
        assert_eq!(
            (st, r["error"].as_str()),
            (409, Some("ontology-link-member-only")),
            "{r}"
        );
        // From a case holding the move, a member attributes it.
        let (st, case) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({"type_key": "case", "title": "Crash of day 150",
                            "properties": {"status": "open", "question": "Why?"}})),
            )
            .await;
        assert_eq!(st, 201, "{case}");
        let cid = case["id"].as_str().unwrap();
        let (st, w) = api
            .call(
                "POST",
                &format!("/api/v1/cases/{cid}/attach"),
                Some(json!({"object_id": new})),
            )
            .await;
        assert_eq!(st, 200, "{w}");
        // The member's AI client holds their token, not their judgement (SEC-128).
        let client = Api {
            server: &server,
            token: common::mint_token(&common::TokenSpec {
                sub: "00000000-0000-0000-0000-00000000000a".into(),
                issuer: format!("{}/auth/v1/", std::env::var("RAUTHY_URL").unwrap()),
                audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
                ..Default::default()
            }),
            org,
        };
        let (st, r) = client
            .call(
                "POST",
                "/api/v1/ontology/links",
                Some(json!({
                    "link_type": "attributed_to",
                    "source_id": new,
                    "target_id": strike,
                    "attributes": { "justification": "Same day", "source": "https://example.com/a" }
                })),
            )
            .await;
        assert_eq!(
            (st, r["error"].as_str()),
            (409, Some("ontology-link-member-only")),
            "{r}"
        );
        let (st, r) = api
            .call(
                "POST",
                "/api/v1/ontology/links",
                Some(json!({
                    "link_type": "attributed_to",
                    "source_id": new,
                    "target_id": strike,
                    "attributes": { "justification": "Same day", "source": "https://example.com/a" }
                })),
            )
            .await;
        assert_eq!(st, 201, "{r}");

        // The series after confirmed world events, against drawn dates.
        let (st, r) = api
            .call(
                "GET",
                "/api/v1/markets/rule-test?dates=geo_events&series=TESTIDX",
                None,
            )
            .await;
        assert_eq!(st, 200, "{r}");
        assert_eq!(r["filings"], 1, "{r}");
        assert_eq!(r["merged"], 0);
        let (st, _) = api
            .call("GET", "/api/v1/markets/rule-test?dates=geo_events", None)
            .await;
        assert_eq!(st, 400);
        let (st, _) = api
            .call(
                "GET",
                "/api/v1/markets/rule-test?dates=geo_events&series=NOPE",
                None,
            )
            .await;
        assert_eq!(st, 400);
    })
    .await;
}

/// UCDP and ACLED as they answer, with what each checks of the caller.
async fn mock_conflicts(seen: Arc<Mutex<Vec<String>>>) -> String {
    use axum::http::HeaderMap;
    use axum::{
        routing::{get, post},
        Router,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let day = (chrono::Utc::now().date_naive() - chrono::Duration::days(3)).to_string();
    let (d1, d2) = (day.clone(), day.clone());
    // GED as UCDP publishes it: a zipped CSV, a quoted field over two lines.
    let ged = {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.start_file(
            "GEDEvent_v26_1.csv",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        w.write_all(
            b"id,country_id,date_start,type_of_violence,where_coordinates,adm_1,side_a,side_b,source_headline,latitude,longitude,best,number_of_sources,source_date\n\
              9001,369,2015-02-01 00:00:00.000,3,Donetsk city,Donetsk oblast,DPR,Civilians,\"Shelling,\nDonetsk\",48.0,37.8,5,2,2015-02-03;2015-02-02\n\
              9002,365,2015-02-01 00:00:00.000,1,Moscow,,,,x,55.0,37.0,1,1,2015-02-01\n",
        )
        .unwrap();
        w.finish().unwrap().into_inner()
    };
    let (s1, s2, s3) = (seen.clone(), seen.clone(), seen);
    let app = Router::new()
        .route(
            "/downloads/ged/ged261-csv.zip",
            get(move || {
                let ged = ged.clone();
                async move { ged }
            }),
        )
        .route(
            "/api/gedevents/26.0.9",
            get(move |h: HeaderMap, q: axum::extract::RawQuery| {
                let d = d1.clone();
                let s = s1.clone();
                async move {
                    let token = h.get("x-ucdp-access-token").and_then(|v| v.to_str().ok());
                    s.lock().unwrap().push(format!("ucdp:{}", token.unwrap_or("")));
                    // UCDP's pages count from 0: any other page is out of range.
                    if !q.0.unwrap_or_default().contains("page=0") {
                        return axum::Json(json!({"TotalPages": 1, "Result": []}));
                    }
                    axum::Json(json!({"TotalPages": 1, "Result": [
                        {"id": 7001, "country_id": 369, "date_start": format!("{d} 00:00:00.000"),
                         "type_of_violence": 1, "where_coordinates": "Kharkiv city", "adm_1": "Kharkiv oblast",
                         "latitude": 49.99, "longitude": 36.23, "side_a": "Government of Russia (Soviet Union)",
                         "side_b": "Government of Ukraine", "number_of_sources": 3, "best": 4},
                        {"id": 7002, "country_id": 365, "date_start": format!("{d} 00:00:00.000"), "type_of_violence": 1}
                    ]}))
                }
            }),
        )
        .route(
            "/oauth/token",
            post(move |body: String| {
                let s = s2.clone();
                async move {
                    let ok = body.contains("username=ops%40example.com") && body.contains("password=pw");
                    s.lock().unwrap().push(format!("token:{ok}"));
                    axum::Json(json!({"access_token": if ok { "tk" } else { "" }, "expires_in": 86400}))
                }
            }),
        )
        .route(
            "/api/acled/read",
            get(move |h: HeaderMap| {
                let d = d2.clone();
                let s = s3.clone();
                async move {
                    let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    s.lock().unwrap().push(format!("acled:{auth}"));
                    axum::Json(json!({"status": 200, "data": [
                        {"event_id_cnty": "UKR9", "event_date": d, "event_type": "Explosions/Remote violence",
                         "sub_event_type": "Air/drone strike", "iso": 804, "admin1": "Kyiv", "location": "Kyiv",
                         "latitude": "50.45", "longitude": "30.52", "actor1": "Military Forces of Russia",
                         "fatalities": "2", "timestamp": "1762300800"}
                    ]}))
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// D740 through its pipeline: the 15-minute exports of the feed become one
/// unconfirmed lead per country, family and day, located; nothing is read
/// while the watch list is empty.
#[tokio::test]
#[serial]
async fn gdelt_leads_come_from_the_events_pipeline() {
    use axum::extract::Path;
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api {
            server: &server,
            token,
            org,
        };
        let (st, r) = api
            .call("POST", "/api/v1/ontology/packs/world_events/install", None)
            .await;
        assert_eq!(st, 200, "{r}");
        // The slice of a quarter of an hour ago, in the window read.
        let now = chrono::Utc::now();
        let slice = now - chrono::Duration::minutes(15);
        let stamp = format!(
            "{}{:02}00",
            slice.format("%Y%m%d%H"),
            chrono::Timelike::minute(&slice) / 15 * 15
        );
        let day = slice.format("%Y%m%d").to_string();
        let line = |id: &str, code: &str, src: &str, lat: &str| {
            let mut f = vec![""; 61];
            (f[0], f[1], f[6], f[26], f[30], f[32], f[33]) =
                (id, day.as_str(), "MILITARY", code, "-10", src, "2");
            (f[52], f[53], f[56], f[57], f[59]) =
                ("Kyiv, Ukraine", "UP", lat, "30.5", stamp.as_str());
            f.join("\t")
        };
        let text = [
            line("1", "190", "2", "50.4"),
            line("2", "193", "1", "50.6"),
            line("3", "042", "1", "50.6"),
        ]
        .join("\n");
        let zip = {
            use std::io::Write;
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            w.start_file(
                format!("{stamp}.export.CSV"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            w.write_all(text.as_bytes()).unwrap();
            w.finish().unwrap().into_inner()
        };
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        let wanted = format!("{stamp}.export.CSV.zip");
        let app = axum::Router::new().route(
            "/gdeltv2/{file}",
            axum::routing::get(move |Path(file): Path<String>| {
                counted.fetch_add(1, Ordering::SeqCst);
                let (zip, wanted) = (zip.clone(), wanted.clone());
                async move {
                    if file == wanted {
                        Ok(zip)
                    } else {
                        Err(axum::http::StatusCode::NOT_FOUND)
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests(
            "data.gdeltproject.org",
            &base,
        );

        // Nothing watched: nothing read.
        let r = api.run("World events (GDELT)").await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(
            asked.load(Ordering::SeqCst),
            0,
            "an empty watch list reads no file"
        );

        let (st, r) = api
            .call(
                "PATCH",
                "/api/v1/ontology/packs/world_events/settings",
                Some(json!({ "values": { "geo_watch": "ua", "gdelt_codes": "18,19" } })),
            )
            .await;
        assert_eq!(st, 200, "{r}");
        let r = api.run("World events (GDELT)").await;
        assert_eq!(r["state"], "done", "{r}");
        let iso = slice.format("%Y-%m-%d");
        let id = object_id(&db, org, "geo_event", "ref", &format!("gdelt:UA:19:{iso}"))
            .await
            .expect("one lead");
        let (_, o) = api
            .call("GET", &format!("/api/v1/ontology/objects/{id}"), None)
            .await;
        let p = &o["properties"];
        assert_eq!(
            (
                p["status"].as_str(),
                p["kind"].as_str(),
                p["source_count"].as_f64()
            ),
            (Some("unconfirmed"), Some("armed_conflict"), Some(3.0)),
            "{o}"
        );
        assert_eq!(p["location"], json!({"lat": 50.5, "lon": 30.5}), "{o}");
        assert_eq!(p["gdelt_ids"], "1,2", "{o}");
    })
    .await;
}

/// D739, D741: a GDELT lead is confirmed by a UCDP event of its country and
/// day; ACLED is read with the org's own account; both reach the map.
/// Without credentials, nothing is read.
#[tokio::test]
#[serial]
async fn verified_events_confirm_leads_and_reach_the_map() {
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api {
            server: &server,
            token,
            org,
        };
        let (st, r) = api
            .call("POST", "/api/v1/ontology/packs/world_events/install", None)
            .await;
        assert_eq!(st, 200, "{r}");
        let (st, r) = api
            .call(
                "PATCH",
                "/api/v1/ontology/packs/world_events/settings",
                Some(json!({ "values": { "geo_watch": "ua" } })),
            )
            .await;
        assert_eq!(st, 200, "{r}");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let base = mock_conflicts(seen.clone()).await;
        for host in [
            "https://ucdpapi.pcr.uu.se",
            "https://ucdp.uu.se",
            "https://acleddata.com",
        ] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(
                host.trim_start_matches("https://"),
                &base,
            );
        }

        // The GED download needs no token: the history of the watched
        // country, dated by its first report.
        let r = api.run("Verified events history (UCDP GED download)").await;
        assert_eq!(r["state"], "done", "{r}");
        let old = object_id(&db, org, "geo_event", "ref", "ucdp:UA:attack:2015-02-01")
            .await
            .expect("2015 history");
        assert!(object_id(
            &db,
            org,
            "geo_event",
            "ref",
            "ucdp:RU:armed_conflict:2015-02-01"
        )
        .await
        .is_none());
        let (_, o) = api
            .call("GET", &format!("/api/v1/ontology/objects/{old}"), None)
            .await;
        assert_eq!(o["properties"]["known_at"], "2015-02-02T23:59:59Z", "{o}");
        assert_eq!(o["properties"]["deaths"], 5.0);

        // No token in the vault: refused, nothing sent.
        let r = api.run("Verified events (UCDP)").await;
        assert_eq!(r["code"], "import-key-required", "{r}");
        assert!(seen.lock().unwrap().is_empty());

        // A GDELT lead of the day before, unconfirmed.
        let day = chrono::Utc::now().date_naive() - chrono::Duration::days(3);
        let (st, r) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({
                    "type_key": "geo_event",
                    "title": "Kharkiv lead",
                    "properties": {
                        "ref": "gdelt:UA:19:x", "kind": "attack", "country": "UA",
                        "event_at": (day - chrono::Duration::days(1)).to_string(),
                        "source_kind": "gdelt", "status": "unconfirmed"
                    }
                })),
            )
            .await;
        assert_eq!(st, 201, "{r}");
        let lead = r["id"].as_str().unwrap().to_string();

        for (name, value) in [
            ("world_events_ucdp_token", "u-123"),
            ("world_events_acled_email", "ops@example.com"),
            ("world_events_acled_password", "pw"),
        ] {
            let (st, r) = api
                .call(
                    "POST",
                    "/api/v1/secrets",
                    Some(json!({"name": name, "value": value})),
                )
                .await;
            assert!(st == 200 || st == 201, "{r}");
        }
        let r = api.run("Verified events (UCDP)").await;
        assert_eq!(r["state"], "done", "{r}");
        // Only the watched country, confirmed, and the lead with it.
        let ucdp_ref = format!("ucdp:UA:armed_conflict:{day}");
        let ucdp = object_id(&db, org, "geo_event", "ref", &ucdp_ref)
            .await
            .expect("UA event");
        assert!(object_id(
            &db,
            org,
            "geo_event",
            "ref",
            &format!("ucdp:RU:armed_conflict:{day}")
        )
        .await
        .is_none());
        let (_, o) = api
            .call("GET", &format!("/api/v1/ontology/objects/{ucdp}"), None)
            .await;
        assert_eq!(o["properties"]["status"], "confirmed", "{o}");
        assert_eq!(o["properties"]["country"], "UA");
        // The lead waits for the confirmation import (D946: it runs after
        // the GDELT leads, never inside another import).
        let (_, o) = api
            .call("GET", &format!("/api/v1/ontology/objects/{lead}"), None)
            .await;
        assert_eq!(o["properties"]["status"], "unconfirmed", "{o}");
        let r = api.run("World event confirmations").await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, o) = api
            .call("GET", &format!("/api/v1/ontology/objects/{lead}"), None)
            .await;
        assert_eq!(o["properties"]["status"], "confirmed", "{o}");
        assert_eq!(o["properties"]["confirmed_with"], ucdp_ref.as_str());
        assert_eq!(o["title"], "Kharkiv lead", "the title stays");
        assert_eq!(
            o["properties"]["kind"], "attack",
            "the other properties stay"
        );

        let r = api.run("Verified events (ACLED, your account)").await;
        assert_eq!(r["state"], "done", "{r}");
        assert!(object_id(
            &db,
            org,
            "geo_event",
            "ref",
            &format!("acled:UA:attack:{day}")
        )
        .await
        .is_some());
        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains(&"ucdp:u-123".to_string()), "{seen:?}");
        assert!(seen.contains(&"token:true".to_string()), "{seen:?}");
        assert!(seen.contains(&"acled:Bearer tk".to_string()), "{seen:?}");

        // The map: both verified events are in a box around Ukraine, the
        // lead has no location; a box elsewhere is empty.
        let (st, m) = api
            .call(
                "GET",
                "/api/v1/markets/world-events?west=22&south=44&east=41&north=53",
                None,
            )
            .await;
        assert_eq!(st, 200, "{m}");
        assert_eq!(m["count"], 2, "{m}");
        let (_, m) = api
            .call(
                "GET",
                "/api/v1/markets/world-events?west=0&south=0&east=1&north=1",
                None,
            )
            .await;
        assert_eq!(m["count"], 0, "{m}");
        let (st, _) = api
            .call(
                "GET",
                "/api/v1/markets/world-events?west=0&south=0&east=500&north=1",
                None,
            )
            .await;
        assert_eq!(st, 400);
    })
    .await;
}

/// The real sources of the market moves and world events (D734-D743), by
/// hand: `MARKETS_CONTACT="Name mail" WORLD_COUNTRIES="UA,IL" cargo test
/// --test markets world_events_real_sources -- --ignored --nocapture`.
/// Prints what was read and how long each step took.
#[tokio::test]
#[serial]
#[ignore = "reaches the real FRED, GDELT and UCDP"]
async fn world_events_real_sources() {
    let contact = std::env::var("MARKETS_CONTACT").expect("MARKETS_CONTACT");
    let countries =
        std::env::var("WORLD_COUNTRIES").unwrap_or_else(|_| "UA,IL,IR,RU,SY,IQ,YE,SD,CD,AF".into());
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        for pack in ["markets", "world_events"] {
            let (st, r) = api.call("POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
            assert_eq!(st, 200, "{pack}: {r}");
        }
        // The acceptance session of MK7 needs the indices: private test only.
        api.settings(json!({
            "source_contact": contact,
            "move_series": "NASDAQCOM:log_return:equity_index, SP500:log_return:equity_index, \
                VIXCLS:diff:volatility, DGS10:diff:rates, DCOILWTICO:log_return:commodity, \
                DCOILBRENTEU:log_return:commodity, DTWEXBGS:log_return:fx",
        }))
        .await;
        let (st, r) = api
            .call(
                "PATCH",
                "/api/v1/ontology/packs/world_events/settings",
                Some(json!({ "values": { "geo_watch": countries } })),
            )
            .await;
        assert_eq!(st, 200, "{r}");
        let count = |sql: String| {
            let db = db.clone();
            async move { super_count(&db, sql).await }
        };
        for name in [
            "Watched series (FRED)",
            "World events (GDELT)",
            "Verified events history (UCDP GED download)",
            "Verified events this year (UCDP Candidate download)",
        ] {
            let (r, took) = api.run_long(name).await;
            println!("{name}: {} in {took:?}: {}", r["state"], r["args"]);
            assert_eq!(r["state"], "done", "{r}");
        }
        let moves = count(format!(
            "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'market_event'"
        ))
        .await;
        let fresh = count(format!(
            "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'market_event' \
             AND properties ->> 'backfilled' = 'false'"
        ))
        .await;
        println!("market moves: {moves} ({fresh} not caught up from history)");
        for (label, filter) in [
            ("leads", "properties ->> 'source_kind' = 'gdelt'"),
            ("confirmed leads", "properties ->> 'source_kind' = 'gdelt' AND properties ->> 'status' = 'confirmed'"),
            ("UCDP days", "properties ->> 'source_kind' = 'ucdp'"),
            ("UCDP days with known_at", "properties ->> 'source_kind' = 'ucdp' AND properties ->> 'known_at' IS NOT NULL"),
        ] {
            let n = count(format!(
                "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'geo_event' AND {filter}"
            ))
            .await;
            println!("{label}: {n}");
        }
        for day in ["2026-11-05", "2026-11-04"] {
            let (st, s) = api.call("GET", &format!("/api/v1/markets/sessions/{day}"), None).await;
            assert_eq!(st, 200, "{s}");
            let moves: Vec<String> = s["moves"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| format!("{} {} {:.4} ({:.1} sigma)", m["event_at"], m["series_code"], m["measure"].as_f64().unwrap_or(0.0), m["score"].as_f64().unwrap_or(0.0)))
                .collect();
            println!("session {day}: {moves:?}; {} world events in the window", s["world_events"].as_array().unwrap().len());
        }
        let (st, m) = api
            .call("GET", "/api/v1/markets/world-events?west=-180&south=-90&east=180&north=90&limit=300", None)
            .await;
        assert_eq!(st, 200, "{m}");
        println!("map, 30 days, world: {} events", m["count"]);
        for q in [
            "dates=geo_events&series=DCOILWTICO",
            "dates=geo_events&series=DCOILWTICO&include_unconfirmed=true",
            "dates=geo_events&series=VIXCLS&kind=armed_conflict&country=UA",
            "dates=market_moves&series=DCOILBRENTEU&asset_class=equity_index&direction=down",
        ] {
            let started = std::time::Instant::now();
            let (st, r) = api.call("GET", &format!("/api/v1/markets/rule-test?{q}"), None).await;
            assert_eq!(st, 200, "{q}: {r}");
            let w = &r["windows"][1];
            println!(
                "rule {q}: {} dates, {} merged, unconfirmed {}, [0,5] events {} baseline {} in {:?}",
                r["filings"], r["merged"], r["unconfirmed_share"], w["events"], w["baseline"], started.elapsed()
            );
        }
    })
    .await;
}

async fn super_count(db: &DatabaseConnection, sql: String) -> i64 {
    count(db, sql).await
}

/// Volume run of the world events (D739-D743): every country (`*`), the whole
/// UCDP history, three months of GDELT, then the reads people make. By hand,
/// with an O2 of its own (never the shared one: its org names would collide):
/// `MARKETS_CONTACT=… PNEX_O2_URL=http://127.0.0.1:5091 PNEX_O2_ROOT_PASSWORD=…
/// cargo test --test markets world_events_volume -- --ignored --nocapture`.
#[tokio::test]
#[serial]
#[ignore = "downloads gigabytes and writes hundreds of thousands of objects"]
async fn world_events_volume() {
    let contact = std::env::var("MARKETS_CONTACT").expect("MARKETS_CONTACT");
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        println!("org {org}");
        let api = Api { server: &server, token, org };
        for pack in ["markets", "world_events"] {
            let (st, r) = api.call("POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
            assert_eq!(st, 200, "{pack}: {r}");
        }
        api.settings(json!({ "source_contact": contact })).await;
        let (st, r) = api
            .call(
                "PATCH",
                "/api/v1/ontology/packs/world_events/settings",
                Some(json!({ "values": { "geo_watch": "*", "gdelt_codes": "18, 19, 20, 163, 191, 17" } })),
            )
            .await;
        assert_eq!(st, 200, "{r}");
        let size = |what: &'static str| {
            let db = db.clone();
            async move {
                let sql = format!(
                    "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'geo_event' {what}"
                );
                count(&db, sql).await
            }
        };
        for name in [
            "Watched series (FRED)",
            "Verified events history (UCDP GED download)",
            "Verified events this year (UCDP Candidate download)",
            "World events history (GDELT, 3 months)",
            "World events (GDELT)",
        ] {
            let (r, took) = api.run_long(name).await;
            println!(
                "{name}: {} in {took:?}: {} — geo_event now {}",
                r["state"],
                r["args"],
                size("").await
            );
            assert_eq!(r["state"], "done", "{r}");
        }
        for (label, what) in [
            ("leads", "AND properties ->> 'source_kind' = 'gdelt'"),
            ("leads confirmed", "AND properties ->> 'source_kind' = 'gdelt' AND properties ->> 'status' = 'confirmed'"),
            ("leads Aug-Sep 2026", "AND properties ->> 'source_kind' = 'gdelt' AND properties ->> 'event_at' BETWEEN '2026-08-01' AND '2026-09-30'"),
            ("leads Aug-Sep 2026 confirmed", "AND properties ->> 'source_kind' = 'gdelt' AND properties ->> 'status' = 'confirmed' AND properties ->> 'event_at' BETWEEN '2026-08-01' AND '2026-09-30'"),
            ("UCDP days", "AND properties ->> 'source_kind' = 'ucdp'"),
        ] {
            println!("{label}: {}", size(what).await);
        }
        let started = std::time::Instant::now();
        let (r, _) = api.run_long("World event confirmations").await;
        assert_eq!(r["state"], "done", "{r}");
        println!("the confirmation import: {} in {:?}", r["args"], started.elapsed());
        let sizes = db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT pg_size_pretty(pg_total_relation_size('objects')) AS o, \
                 pg_size_pretty(pg_total_relation_size('market_observations')) AS m, \
                 pg_size_pretty(pg_database_size(current_database())) AS d"
                    .to_string(),
            ))
            .await
            .unwrap()
            .unwrap();
        println!(
            "postgres: objects {}, market_observations {}, database {}",
            sizes.try_get::<String>("", "o").unwrap(),
            sizes.try_get::<String>("", "m").unwrap(),
            sizes.try_get::<String>("", "d").unwrap()
        );
        for path in [
            "/api/v1/markets/sessions/2026-11-05".to_string(),
            "/api/v1/markets/world-events?west=-180&south=-90&east=180&north=90".to_string(),
            "/api/v1/markets/world-events?west=20&south=40&east=50&north=55".to_string(),
            "/api/v1/markets/rule-test?dates=geo_events&series=DCOILWTICO".to_string(),
            "/api/v1/markets/rule-test?dates=geo_events&series=DCOILWTICO&include_unconfirmed=true".to_string(),
            "/api/v1/markets/rule-test?dates=geo_events&series=DCOILBRENTEU&kind=armed_conflict&country=IR".to_string(),
            "/api/v1/ontology/objects?type_key=geo_event&limit=50".to_string(),
            "/api/v1/search?q=Kharkiv&limit=20".to_string(),
        ] {
            let started = std::time::Instant::now();
            let (st, r) = api.call("GET", &path, None).await;
            let took = started.elapsed();
            let brief = r
                .get("count")
                .or_else(|| r.get("filings"))
                .cloned()
                .unwrap_or_else(|| json!(r["moves"].as_array().map(|a| a.len())));
            println!("GET {path}: {st} in {took:?} ({brief})");
            assert!(st < 500, "{path}: {r}");
        }
    })
    .await;
}

/// F6: the subsidiaries a (fictitious) group declares in the Exhibit 21 of
/// its 10-K become organizations linked to it, read once per filing. A
/// link starts at the filing date and closes when a later report drops it.
#[tokio::test]
#[serial]
async fn exhibit_21_subsidiaries_become_organizations() {
    with_app(|server, ctx, token| async move {
        use axum::{routing::get, Router};
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        api.settings(json!({ "source_contact": CONTACT })).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let dir = "/Archives/edgar/data/42/000004226000001";
        let dir2 = "/Archives/edgar/data/42/000004227000001";
        let app = Router::new()
            .route(
                &format!("{dir}/0000042-26-000001-index.htm"),
                get(move || async move {
                    axum::response::Html(format!(
                        "<table><tr><td>1</td><td><a href=\"{dir}/acme-10k.htm\">acme-10k.htm</a></td><td>10-K</td></tr>\
                         <tr><td>5</td><td><a href=\"{dir}/ex21.htm\">ex21.htm</a></td><td>EX-21.1</td></tr></table>"
                    ))
                }),
            )
            .route(
                &format!("{dir}/ex21.htm"),
                get(|| async {
                    axum::response::Html(
                        "<table><tr><td>Name</td><td>Jurisdiction</td></tr>\
                         <tr><td>Acme Widgets LLC</td><td>Delaware</td></tr>\
                         <tr><td>Acme Widgets B.V.</td><td>Netherlands</td></tr>\
                         <tr><td>Acme Widgets (UK) Limited</td><td>England and Wales</td></tr></table>",
                    )
                }),
            )
            .route(
                &format!("{dir2}/0000042-27-000001-index.htm"),
                get(move || async move {
                    axum::response::Html(format!(
                        "<table><tr><td>5</td><td><a href=\"{dir2}/ex21.htm\">ex21.htm</a></td><td>EX-21</td></tr></table>"
                    ))
                }),
            )
            .route(
                &format!("{dir2}/ex21.htm"),
                get(|| async {
                    axum::response::Html(
                        "<table><tr><td>Acme Widgets LLC</td><td>Delaware</td></tr>\
                         <tr><td>Acme Widgets B.V.</td><td>Netherlands</td></tr></table>",
                    )
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let (st, parent) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({"type_key": "organization", "title": "Acme Holdings",
                            "properties": {"cik": "0000000042", "kind": "company"}})),
            )
            .await;
        assert_eq!(st, 201, "{parent}");
        let (st, filing) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({"type_key": "filing", "title": "10-K 2025-02-01",
                            "properties": {"accession": "0000042-26-000001", "form": "10-K", "filed_on": "2025-02-01",
                                           "url": format!("https://www.sec.gov{dir}/acme-10k.htm")}})),
            )
            .await;
        assert_eq!(st, 201, "{filing}");
        let (st, r) = api
            .call(
                "POST",
                "/api/v1/ontology/links",
                Some(json!({"link_type": "filed_by", "source_id": filing["id"], "target_id": parent["id"]})),
            )
            .await;
        assert_eq!(st, 201, "{r}");

        pnex_backend::services::pipeline_engine::store::route_for_tests("www.sec.gov", &base);
        for _ in 0..2 {
            let r = api.run("Declared subsidiaries (SEC Exhibit 21)").await;
            assert_eq!(r["state"], "done", "{r}");
        }
        let nl = object_id(&db, org, "organization", "declared_key", "NL|ACME WIDGETS B V")
            .await
            .expect("Dutch subsidiary");
        let (_, o) = api.call("GET", &format!("/api/v1/ontology/objects/{nl}"), None).await;
        assert_eq!(o["properties"]["country"], "NL", "{o}");
        assert_eq!(o["properties"]["incorporated_in"], "Netherlands");
        let links = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM resource_edges WHERE org_id = {org} AND relation = 'subsidiary_of' \
                 AND target_object_id = '{}' AND valid_to IS NULL AND attributes ->> 'nature' = 'declared' \
                 AND attributes ->> 'source' LIKE '%/ex21.htm'",
                parent["id"].as_str().unwrap()
            ),
        )
        .await;
        assert_eq!(links, 3, "one link per subsidiary, the second sweep adds none");
        let (_, f) = api
            .call("GET", &format!("/api/v1/ontology/objects/{}", filing["id"].as_str().unwrap()), None)
            .await;
        assert_eq!(f["title"], "10-K 2025-02-01", "{f}");
        let parent_id = parent["id"].as_str().unwrap();
        let from = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM resource_edges WHERE org_id = {org} AND relation = 'subsidiary_of' \
                 AND target_object_id = '{parent_id}' AND valid_from = '2025-02-01T00:00:00Z'"
            ),
        )
        .await;
        assert_eq!(from, 3, "each link starts at the filing date");

        // The next report drops the British subsidiary: its link closes then.
        let (st, next) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({"type_key": "filing", "title": "10-K 2026-02-01",
                            "properties": {"accession": "0000042-27-000001", "form": "10-K", "filed_on": "2026-02-01",
                                           "url": format!("https://www.sec.gov{dir2}/acme-10k.htm")}})),
            )
            .await;
        assert_eq!(st, 201, "{next}");
        let (st, r) = api
            .call(
                "POST",
                "/api/v1/ontology/links",
                Some(json!({"link_type": "filed_by", "source_id": next["id"], "target_id": parent["id"]})),
            )
            .await;
        assert_eq!(st, 201, "{r}");
        let r = api.run("Declared subsidiaries (SEC Exhibit 21)").await;
        assert_eq!(r["state"], "done", "{r}");
        let uk = object_id(&db, org, "organization", "declared_key", "GB|ACME WIDGETS UK LIMITED")
            .await
            .expect("British subsidiary");
        let closed = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM resource_edges WHERE org_id = {org} AND relation = 'subsidiary_of' \
                 AND source_object_id = '{uk}' AND valid_to IS NOT NULL"
            ),
        )
        .await;
        assert_eq!(closed, 1, "dropped from the later report");
        let open = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM resource_edges WHERE org_id = {org} AND relation = 'subsidiary_of' \
                 AND target_object_id = '{parent_id}' AND valid_to IS NULL AND valid_from = '2025-02-01T00:00:00Z'"
            ),
        )
        .await;
        assert_eq!(open, 2, "still declared, still dated from the first report");
    })
    .await;
}

/// D542: the readable text of a filing becomes a document of the org,
/// linked to the filing, by the pipeline `markets/sec_documents`.
#[tokio::test]
#[serial]
async fn filing_text_becomes_a_linked_document() {
    with_app(|server, ctx, token| async move {
        use axum::{routing::get, Router};
        use pnex_backend::services::pipeline_engine::store;
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        api.settings(json!({ "source_contact": CONTACT })).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/Archives/edgar/data/42/000004226000001/acme-10k.htm",
            get(|| async { axum::response::Html("<html><body><p>Revenue grew</p></body></html>") }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        store::route_for_tests("www.sec.gov", &base);
        let (st, filing) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({"type_key": "filing", "title": "10-K 2025-02-01",
                            "properties": {"accession": "0000042-26-000001", "form": "10-K",
                                           "url": "https://www.sec.gov/Archives/edgar/data/42/000004226000001/acme-10k.htm"}})),
            )
            .await;
        assert_eq!(st, 201, "{filing}");
        let sp = store::shipped().iter().find(|p| p.id() == "markets/sec_documents").unwrap();
        for _ in 0..2 {
            let out = store::run_in(&ctx, org, sp, &store::HttpTransport, chrono::Utc::now()).await.unwrap();
            assert!(out.failure.is_none() && out.items.iter().all(|i| i.1.is_none()), "{out:?}");
        }
        let linked = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM resource_edges WHERE org_id = {org} AND relation = 'filing_document' \
                 AND source_object_id = '{}' AND valid_to IS NULL",
                filing["id"].as_str().unwrap()
            ),
        )
        .await;
        assert_eq!(linked, 1, "one document, read once");
        let kept = count(&db, format!("SELECT count(*) AS n FROM media_assets WHERE org_id = {org} AND kind = 'document'")).await;
        assert_eq!(kept, 1);
    })
    .await;
}

/// D811: ALFRED gives each value as first published, with the org's FRED
/// key sent in the query only; an abnormal session found on these values is
/// dated by the release, not caught up from history.
#[tokio::test]
#[serial]
async fn fred_first_releases_date_the_moves() {
    with_app(|server, ctx, token| async move {
        use axum::extract::RawQuery;
        use axum::{routing::get, Router};
        let db = ctx.db.clone();
        pnex_backend::services::markets::init(&ctx);
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        api.settings(json!({ "source_contact": CONTACT, "move_series": "testidx:log_return:equity_index" }))
            .await;
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/fred/series/observations",
            get(move |RawQuery(q): RawQuery| {
                let log = log.clone();
                async move {
                    log.lock().unwrap().push(q.unwrap_or_default());
                    let mut p = 100.0f64;
                    let obs: Vec<Value> = (0..150)
                        .map(|i| {
                            if i > 0 {
                                p *= if i == 120 { 0.94 } else if i % 2 == 0 { 1.004 } else { 0.996 };
                            }
                            json!({"realtime_start": move_day(i + 1).to_string(), "realtime_end": "9999-12-31",
                                   "date": move_day(i).to_string(), "value": format!("{p:.4}")})
                        })
                        .collect();
                    axum::Json(json!({ "observations": obs }))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("api.stlouisfed.org", &base);
        let name = "Watched series first releases (ALFRED)";

        let r = api.run(name).await;
        assert_eq!(r["code"], "import-key-required", "{r}");
        assert!(seen.lock().unwrap().is_empty(), "nothing sent without a key");
        let (st, r) = api
            .call("POST", "/api/v1/secrets", Some(json!({"name": "markets_fred_key", "value": "k-fred"})))
            .await;
        assert_eq!(st, 201, "{r}");
        let r = api.run(name).await;
        assert_eq!(r["state"], "done", "{r}");
        let q = seen.lock().unwrap().last().cloned().unwrap();
        assert!(q.contains("series_id=TESTIDX") && q.ends_with("&api_key=k-fred"), "{q}");
        let stored: Value = db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT document AS u FROM pipelines WHERE org_id = {org} AND name = '{name}'"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<String>("", "u")
            .map(Value::String)
            .unwrap();
        assert!(!stored.to_string().contains("k-fred"), "the key is never stored with the URL");

        // The search reads the first releases' table: no FRED table yet.
        let r = api.run("Abnormal sessions").await;
        assert_eq!(r["state"], "done", "{r}");
        let day = move_day(120).to_string();
        let ev = object_id(&db, org, "market_event", "ref", &format!("move:TESTIDX:{day}:log_return"))
            .await
            .expect("the drop is a move");
        let (_, o) = api.call("GET", &format!("/api/v1/ontology/objects/{ev}"), None).await;
        assert_eq!(o["properties"]["backfilled"], false, "dated by the release: {o}");
        assert_eq!(o["properties"]["known_at"], format!("{}T23:59:59Z", move_day(121)), "{o}");
    })
    .await;
}

/// D812: a company created by its SEC number is looked up in GLEIF; a
/// single match is proposed, as a link to the organization that already
/// holds that LEI or as the LEI itself, and nothing is written before a
/// member accepts.
#[tokio::test]
#[serial]
async fn sec_companies_are_matched_to_their_lei_by_proposal() {
    with_app(|server, ctx, token| async move {
        use axum::extract::Query;
        use axum::{routing::get, Router};
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        let rec = |lei: &str, name: &str| json!({"attributes": {"lei": lei, "entity": {"legalName": {"name": name}}}});
        let (acme, beta) = ("5493000000000000ACME", "5493000000000000BETA");
        let answers = json!({
            "ACME CORP": [rec(acme, "Acme Corporation"), rec("5493000000000000AHLD", "Acme Holdings Inc.")],
            "BETA INC": [rec(beta, "Beta, Inc.")],
            "GAMMA CORP": [rec("5493000000000000GAM1", "Gamma Corp"), rec("5493000000000000GAM2", "Gamma Corporation")],
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/api/v1/lei-records",
            get(move |Query(q): Query<std::collections::HashMap<String, String>>| {
                let answers = answers.clone();
                async move {
                    assert_eq!(q.get("filter[entity.legalAddress.country]").map(String::as_str), Some("US"));
                    let name = q.get("filter[fulltext]").cloned().unwrap_or_default();
                    axum::Json(json!({ "data": answers.get(&name).cloned().unwrap_or(json!([])) }))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let api = &api;
        let create = |title: &str, props: Value| {
            let body = json!({"type_key": "organization", "title": title, "properties": props});
            async move {
                let (st, o) = api.call("POST", "/api/v1/ontology/objects", Some(body)).await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let known = create("Acme Corporation", json!({"lei": acme, "kind": "company"})).await;
        let sec_acme = create("ACME CORP", json!({"cik": "0000000042", "kind": "company"})).await;
        let sec_beta = create("BETA INC", json!({"cik": "0000000043", "kind": "company"})).await;
        let sec_gamma = create("GAMMA CORP", json!({"cik": "0000000044", "kind": "company"})).await;
        let sec_delta = create("DELTA INC", json!({"cik": "0000000045", "kind": "company"})).await;

        use pnex_backend::services::pipeline_engine::store;
        store::route_for_tests("api.gleif.org", &base);
        let sp = store::shipped().iter().find(|p| p.id() == "markets/gleif_identity").unwrap();
        let s3 = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        for _ in 0..2 {
            let out = store::run_for_org(&db, &s3, org, sp, &store::HttpTransport, chrono::Utc::now(), None)
                .await
                .unwrap();
            assert!(out.failure.is_none(), "{:?}", out.failure);
        }
        let items = count(
            &db,
            format!("SELECT count(*) AS n FROM pipeline_items WHERE org_id = {org} AND pipeline = 'markets/gleif_identity' AND item <> '' AND item <> '@enumerated'"),
        )
        .await;
        assert_eq!(items, 4, "each SEC company asked once");
        let _ = (sec_gamma, sec_delta);
        let state = |id: String| async move {
            let (_, o) = api.call("GET", &format!("/api/v1/ontology/objects/{id}"), None).await;
            o["properties"].clone()
        };
        assert!(state(sec_beta.clone()).await.get("lei").is_none(), "nothing written before a decision");

        let (st, page) = api.call("GET", "/api/v1/proposals?limit=50", None).await;
        assert_eq!(st, 200, "{page}");
        let list = page["results"].as_array().unwrap();
        assert_eq!(list.len(), 2, "one per single match, the second sweep adds none: {page}");
        let link = list.iter().find(|p| p["kind"] == "link_create").expect("link proposal");
        assert_eq!(link["type_key"], "same_company_as");
        let update = list.iter().find(|p| p["kind"] == "object_update").expect("lei proposal");
        assert_eq!(update["values"]["lei"], beta);

        for p in [link, update] {
            let (st, r) = api
                .call("POST", &format!("/api/v1/proposals/{}/decision", p["id"].as_str().unwrap()),
                      Some(json!({"decision": "accept"})))
                .await;
            assert_eq!(st, 200, "{r}");
        }
        assert_eq!(state(sec_beta).await["lei"], beta);
        let linked = count(
            &db,
            format!(
                "SELECT count(*) AS n FROM resource_edges WHERE org_id = {org} AND relation = 'same_company_as' \
                 AND source_object_id = '{sec_acme}' AND target_object_id = '{known}' AND valid_to IS NULL"
            ),
        )
        .await;
        assert_eq!(linked, 1);
    })
    .await;
}

/// D814: a summary rule gets one note per session from the org's own AI,
/// built from the session's moves it matches only, sent once however many
/// sweeps run.
#[tokio::test]
#[serial]
async fn the_session_summary_is_written_once_by_the_orgs_ai() {
    with_app(|server, ctx, token| async move {
        use axum::{routing::post, Router};
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 5).unwrap();
        let (st, ev) = api
            .call(
                "POST",
                "/api/v1/ontology/objects",
                Some(json!({"type_key": "market_event", "title": "TESTIDX -5.5 % · 2026-11-05",
                    "properties": {"ref": "move:TESTIDX:2026-11-05:log_return", "kind": "market_move",
                        "event_at": day.to_string(), "known_at": "2026-11-05T23:59:59Z", "backfilled": false,
                        "series_code": "TESTIDX", "asset_class": "equity_index", "move_direction": "down",
                        "mode": "log_return", "measure": -0.057, "sigma": 0.012, "score": 4.75}})),
            )
            .await;
        assert_eq!(st, 201, "{ev}");

        let asked = Arc::new(Mutex::new(Vec::<Value>::new()));
        let log = asked.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let llm = format!("http://{}/v1", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |axum::Json(body): axum::Json<Value>| {
                let log = log.clone();
                async move {
                    log.lock().unwrap().push(body);
                    axum::Json(json!({"choices": [{"message": {"content": "TESTIDX fell 4.75 sigmas.", "tool_calls": null},
                                                   "finish_reason": "stop"}]}))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let sweep = || pnex_backend::services::markets::summary::sweep(&ctx, day);
        sweep().await.unwrap();
        assert!(asked.lock().unwrap().is_empty(), "no summary rule: nothing");
        // A summary is the action of a rule on market events, nothing else.
        let rule = |series: &str| {
            json!({"name": "Session note", "action": "session_summary",
                   "condition": {"kind": "objects", "type_key": "market_event", "filters": [
                       {"key": "kind", "op": "eq", "value": "market_move"},
                       {"key": "series_code", "op": "eq", "value": series}]}})
        };
        let mut wrong = rule("TESTIDX");
        wrong["condition"]["type_key"] = json!("filing");
        let (st, e) = api.call("POST", "/api/v1/rules", Some(wrong)).await;
        assert_eq!((st, e["errors"]["fields"]["action"].as_str()), (400, Some("invalid")), "{e}");
        let (st, r) = api.call("POST", "/api/v1/rules", Some(rule("OTHERIDX"))).await;
        assert_eq!(st, 201, "{r}");
        let rule_id = r["id"].as_str().unwrap().to_string();
        sweep().await.unwrap();
        assert!(asked.lock().unwrap().is_empty(), "no provider: nothing");

        let (st, r) = api
            .call("POST", "/api/v1/ai/providers",
                  Some(json!({"name": "main", "kind": "openai_compat", "model": "m1", "base_url": llm,
                              "api_key": {"value": "k-llm"}})))
            .await;
        assert_eq!(st, 201, "{r}");
        sweep().await.unwrap();
        assert!(asked.lock().unwrap().is_empty(), "the rule matches no move of the session");
        let (_, cur) = api.call("GET", &format!("/api/v1/rules/{rule_id}"), None).await;
        let mut body = rule("TESTIDX");
        body["expected_version"] = cur["version"].clone();
        let (st, r) = api.call("PUT", &format!("/api/v1/rules/{rule_id}"), Some(body)).await;
        assert_eq!(st, 200, "{r}");
        sweep().await.unwrap();
        sweep().await.unwrap();
        let calls = asked.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "written once: {calls:?}");
        let sent = calls[0].to_string();
        assert!(sent.contains("TESTIDX") && sent.contains("4.75"), "{sent}");
        assert!(calls[0]["tools"].as_array().is_none_or(|t| t.is_empty()), "no tool: read only");
        let state = count(
            &db,
            format!("SELECT count(*) AS n FROM market_session_summaries WHERE rule_id = '{rule_id}' AND state = 'sent'"),
        )
        .await;
        assert_eq!(state, 1);
    })
    .await;
}

/// D847–D849: an MT5 terminal registered in the UI, its generated EA with
/// its own token, the catalogue it announces, the configuration it reads,
/// the calls it pushes; the markets sweep turns them into the tables.
#[tokio::test]
#[serial]
async fn mt5_terminals_push_into_tables() {
    with_app(|server, ctx, token| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token: token.clone(), org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        let (st, t) = api
            .call("POST", "/api/v1/mt5/terminals", Some(json!({ "name": "Demo gold", "account": "123456" })))
            .await;
        assert_eq!(st, 201, "{t}");
        assert_eq!(t["bars"], "*", "the whole catalogue by default (Q-MT3)");
        assert_eq!(t["ticks"], "", "no tick until chosen (Q-MT4)");
        assert_eq!(t["presence"], "never");
        assert_eq!(t["has_token"], false);
        let id = t["id"].as_str().unwrap().to_string();
        let (st, dup) = api.call("POST", "/api/v1/mt5/terminals", Some(json!({ "name": "Demo gold" }))).await;
        assert_eq!((st, dup["error"].as_str()), (409, Some("mt5-terminal-name-taken")), "{dup}");
        let (st, bad) = api
            .call("POST", "/api/v1/mt5/terminals", Some(json!({ "name": "x", "bars": "EUR USD" })))
            .await;
        assert_eq!(st, 400, "{bad}");

        // The generated EA carries the address and a token shown nowhere else.
        let ea = |server: &axum_test::TestServer| {
            server
                .post(&format!("/api/v1/mt5/terminals/{id}/ea"))
                .add_header("Authorization", format!("Bearer {token}"))
                .add_header("X-Org-Id", org.to_string())
                .add_header("x-forwarded-host", "pnex.test")
                .add_header("x-forwarded-proto", "https")
        };
        let res = ea(&server).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let source = res.text();
        assert!(source.contains("#define PNEX_BASE    \"https://pnex.test\""), "{}", &source[..600]);
        let mt5_token = source
            .split("#define PNEX_TOKEN   \"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap()
            .to_string();
        assert!(mt5_token.starts_with("pnex_mt5_"));
        let (_, read) = api.call("GET", &format!("/api/v1/mt5/terminals/{id}"), None).await;
        assert_eq!(read["has_token"], true);
        assert!(!read.to_string().contains(&mt5_token), "never read back");

        let machine = |method: &str, path: &str, token: &str, body: Option<Value>| {
            let req = match method {
                "GET" => server.get(path),
                _ => server.post(path),
            }
            .add_header("Authorization", format!("Bearer {token}"));
            match body {
                Some(b) => req.json(&b),
                None => req,
            }
        };
        let res = machine("GET", "/api/v1/mt5/config", "pnex_mt5_00", None).await;
        assert_eq!(res.status_code().as_u16(), 401);
        assert_eq!(res.json::<Value>()["error"], "mt5-token-invalid");
        let res = machine("GET", "/api/v1/mt5/config", &mt5_token, None).await;
        assert_eq!(res.status_code().as_u16(), 200);
        assert_eq!(res.json::<Value>()["bars"], json!([]), "nothing announced yet");

        // The catalogue, then a selection chosen in the UI.
        let res = machine(
            "POST",
            "/api/v1/mt5/announce",
            &mt5_token,
            Some(json!({"v": 1, "broker": "Demo Broker Ltd", "server": "Demo-Server", "symbols": [
                {"symbol": "XAUUSD", "description": "Gold vs US Dollar", "base": "XAU", "profit": "USD",
                 "digits": 2, "contract_size": 100.0, "first_m1": 1_104_537_600},
                {"symbol": "EURUSD", "description": "Euro vs US Dollar", "digits": 5, "contract_size": 100000.0}
            ]})),
        )
        .await;
        assert_eq!(res.status_code().as_u16(), 204, "{}", res.text());
        let cfg = machine("GET", "/api/v1/mt5/config", &mt5_token, None).await.json::<Value>();
        assert_eq!(cfg["bars"], json!(["EURUSD", "XAUUSD"]));
        assert_eq!(cfg["ticks"], json!([]));
        let (_, now) = api.call("GET", &format!("/api/v1/mt5/terminals/{id}"), None).await;
        assert_eq!(now["broker"], "Demo Broker Ltd", "an empty broker takes the announced one");
        assert_eq!(now["symbols"], 2);
        let (st, up) = api
            .call(
                "PUT",
                &format!("/api/v1/mt5/terminals/{id}"),
                Some(json!({"name": "Demo gold", "ticks": "XAU*", "expected_version": now["version"]})),
            )
            .await;
        assert_eq!(st, 200, "{up}");
        let (st, stale) = api
            .call(
                "PUT",
                &format!("/api/v1/mt5/terminals/{id}"),
                Some(json!({"name": "Demo gold", "expected_version": now["version"]})),
            )
            .await;
        assert_eq!((st, stale["error"].as_str()), (409, Some("mt5-terminal-version-conflict")));
        let cfg = machine("GET", "/api/v1/mt5/config", &mt5_token, None).await.json::<Value>();
        assert_eq!(cfg["ticks"], json!(["XAUUSD"]));
        let (_, sym) = api
            .call("GET", &format!("/api/v1/mt5/terminals/{id}/symbols?q=gold"), None)
            .await;
        assert_eq!(sym["count"], 1, "{sym}");
        assert_eq!(sym["results"][0]["ticks"], true);
        assert_eq!(sym["results"][0]["first_m1"], "2005-01-01T00:00:00+00:00");

        // Calls of bars and ticks, a heartbeat, a bad call.
        let call = json!({
            "v": 1, "broker": "Demo", "ea_version": "2.00", "build": 4755,
            "bars": [
                {"symbol": "EURUSD", "time": 1_735_689_600, "open": "1.03456", "high": "1.03470",
                 "low": "1.03400", "close": "1.03450", "volume": 120},
                {"symbol": "XAUUSD", "time": 1_735_689_600, "open": "2624.10", "high": "2625.00",
                 "low": "2623.90", "close": "2624.55", "volume": 80}
            ],
            "ticks": [{"symbol": "XAUUSD", "time_msc": 1_735_689_600_123_i64, "bid": "2624.50", "ask": "2624.80"}]
        });
        let res = machine("POST", "/api/v1/mt5/ingest", &mt5_token, Some(call)).await;
        assert_eq!(res.status_code().as_u16(), 202, "{}", res.text());
        let res = machine("POST", "/api/v1/mt5/ingest", &mt5_token, Some(json!({"v": 1, "bars": [{"symbol": "../x", "time": 1, "open": "1", "high": "1", "low": "1", "close": "1"}]}))).await;
        assert_eq!(res.status_code().as_u16(), 400);
        assert_eq!(res.json::<Value>()["errors"]["args"]["token"], "symbol");
        let res = machine("POST", "/api/v1/mt5/ingest", &mt5_token, Some(json!({"v": 1}))).await;
        assert_eq!(res.status_code().as_u16(), 202, "a heartbeat");
        let (_, seen) = api.call("GET", &format!("/api/v1/mt5/terminals/{id}"), None).await;
        assert_eq!(seen["presence"], "online");
        assert_eq!(seen["ea_version"], "2.00");
        assert_eq!(seen["terminal_build"], 4755);

        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap();
        pnex_backend::services::markets::history::sweep(&ctx, today).await.unwrap();
        let inbox = count(&ctx.db, format!("SELECT count(*) AS n FROM mt5_inbox WHERE org_id = {org}")).await;
        assert_eq!(inbox, 0, "read calls leave the inbox");
        let (st, list) = api.call("GET", "/api/v1/datasets?limit=50", None).await;
        assert_eq!(st, 200, "{list}");
        let table = |name: &str| {
            list["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["name"] == name)
                .unwrap_or_else(|| panic!("{name}: {list}"))
                .clone()
        };
        assert_eq!(table("mt5_ohlcv_1m")["rows"], 2);
        assert_eq!(table("mt5_ticks")["rows"], 1);
        let bars_id = table("mt5_ohlcv_1m")["id"].as_str().unwrap().to_string();
        let (_, sample) = api.call("GET", &format!("/api/v1/datasets/{bars_id}/sample"), None).await;
        assert!(sample.to_string().contains("mt5:Demo"), "{sample}");
        assert!(sample.to_string().contains("2624.55"), "{sample}");

        // A backfill moves the EA's cursors back; a new EA revokes the old one.
        let (st, bf) = api
            .call("POST", &format!("/api/v1/mt5/terminals/{id}/backfill"), Some(json!({"days": 30})))
            .await;
        assert_eq!(st, 200, "{bf}");
        let cfg = machine("GET", "/api/v1/mt5/config", &mt5_token, None).await.json::<Value>();
        let (bid, from) = (cfg["backfill_id"].as_i64().unwrap(), cfg["backfill_from"].as_i64().unwrap());
        assert!(bid > 0 && bid - from == 30 * 86_400, "{cfg}");
        let (st, _) = api
            .call("POST", &format!("/api/v1/mt5/terminals/{id}/backfill"), Some(json!({"days": 0})))
            .await;
        assert_eq!(st, 400);
        assert_eq!(ea(&server).await.status_code().as_u16(), 200);
        let res = machine("GET", "/api/v1/mt5/config", &mt5_token, None).await;
        assert_eq!(res.status_code().as_u16(), 401, "the previous EA stops at once");

        let (st, _) = api.call("DELETE", &format!("/api/v1/mt5/terminals/{id}"), None).await;
        assert_eq!(st, 204);
        let (st, gone) = api.call("GET", &format!("/api/v1/mt5/terminals/{id}"), None).await;
        assert_eq!((st, gone["error"].as_str()), (404, Some("mt5-terminal-not-found")));

        // Anyone who signs up owns an org: its terminals are bounded (SEC-84).
        for i in 0..pnex_core::mt5::TERMINALS_MAX {
            let (st, r) = api.call("POST", "/api/v1/mt5/terminals", Some(json!({ "name": format!("t{i}") }))).await;
            assert_eq!(st, 201, "{r}");
        }
        let (st, over) = api.call("POST", "/api/v1/mt5/terminals", Some(json!({ "name": "one more" }))).await;
        assert_eq!((st, over["error"].as_str()), (409, Some("mt5-terminals-limit")), "{over}");

        // R2: reading needs metatrader:read, changing needs metatrader:write.
        let key_with = |perms: Vec<&'static str>, name: &'static str| {
            let api = &api;
            async move {
                let (_, sa) = api.call("POST", "/api/v1/iam/service-accounts", Some(json!({ "name": name }))).await;
                let (_, role) = api
                    .call("POST", "/api/v1/iam/roles", Some(json!({
                        "key": name, "name": name, "statements": [{ "effect": "allow", "permissions": perms }]
                    })))
                    .await;
                api.call("POST", "/api/v1/iam/assignments", Some(json!({ "service_account_id": sa["id"], "role_id": role["id"] }))).await;
                let exp = (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339();
                let (_, key) = api
                    .call("POST", &format!("/api/v1/iam/service-accounts/{}/keys", sa["id"].as_str().unwrap()), Some(json!({ "expires_at": exp })))
                    .await;
                key["secret"].as_str().unwrap().to_string()
            }
        };
        let none = key_with(vec!["datasets:read"], "no-mt5").await;
        let res = server.get("/api/v1/mt5/terminals").add_header("Authorization", format!("Bearer {none}")).await;
        assert_eq!(res.status_code().as_u16(), 403, "{}", res.text());
        assert!(res.text().contains("metatrader:read"), "{}", res.text());
        let reader = key_with(vec!["metatrader:read"], "mt5-reader").await;
        let res = server.get("/api/v1/mt5/terminals").add_header("Authorization", format!("Bearer {reader}")).await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let res = server
            .post("/api/v1/mt5/terminals")
            .add_header("Authorization", format!("Bearer {reader}"))
            .json(&json!({ "name": "not allowed" }))
            .await;
        assert_eq!(res.status_code().as_u16(), 403, "{}", res.text());
        assert!(res.text().contains("metatrader:write"), "{}", res.text());
    })
    .await;
}

/// MK17, MK18–MK20 (D882–D885): the calendars become time ranges of the org,
/// Eurostat and PortWatch become dated series.
#[tokio::test]
#[serial]
async fn calendars_eurostat_and_chokepoints() {
    use axum::extract::RawQuery;
    use axum::http::HeaderMap;
    use axum::routing::get;
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        pnex_backend::services::markets::init(&ctx);
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");
        api.settings(json!({
            "source_contact": CONTACT, "calendars": "bls, fomc, ecb",
            "eurostat_series": "prc_hicp_manr.M.RCH_A.NRG.EA", "chokepoints": "chokepoint6",
            "cot_markets": "088691", "eia_series": "PET.WCESTUS1.W"
        }))
        .await;
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new()
            .route(
                "/schedule/news_release/bls.ics",
                get(|h: HeaderMap| async move {
                    // The BLS refuses a client without a declared contact.
                    let ua = h.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
                    if !ua.contains("test@example.com") {
                        return (axum::http::StatusCode::FORBIDDEN, String::new());
                    }
                    (axum::http::StatusCode::OK, "BEGIN:VCALENDAR\r\nX-WR-CALNAME:BLS\r\n\
BEGIN:VEVENT\r\nUID:cpi-dec\r\nDTSTART;TZID=US-Eastern:20261210T083000\r\nDURATION:PT0M\r\nSUMMARY:Consumer Price Index\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:jobs-dec\r\nDTSTART;TZID=US-Eastern:20261204T083000\r\nDURATION:PT0M\r\nSUMMARY:Employment Situation\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n".to_string())
                }),
            )
            .route(
                "/monetarypolicy/fomccalendars.htm",
                get(|| async {
                    "<h4>2026 FOMC Meetings</h4><div class=\"fomc-meeting__month\"><strong>December</strong></div>\
                     <div class=\"fomc-meeting__date\">8-9*</div>"
                }),
            )
            .route(
                "/press/calendars/mgcgc/html/index.en.html",
                get(|| async {
                    "<p>Governing Council</p><dt>17/12/2026</dt><dd>Governing Council of the ECB: monetary policy meeting in Frankfurt (Day 2), followed by press conference</dd>"
                }),
            )
            .route(
                "/eurostat/api/dissemination/sdmx/2.1/data/PRC_HICP_MANR/M.RCH_A.NRG.EA",
                get(|| async {
                    "DATAFLOW,LAST UPDATE,freq,unit,coicop,geo,TIME_PERIOD,OBS_VALUE,OBS_FLAG\n\
                     ESTAT:PRC_HICP_MANR(1.0),06/02/26 23:00:00,M,RCH_A,NRG,EA,2026-08,-1.9,\n\
                     ESTAT:PRC_HICP_MANR(1.0),06/02/26 23:00:00,M,RCH_A,NRG,EA,2026-09,-0.4,\n"
                }),
            )
            .route(
                "/v2/seriesid/{id}",
                get(|axum::extract::Path(id): axum::extract::Path<String>, RawQuery(q): RawQuery| async move {
                    let q = q.unwrap_or_default();
                    if id != "PET.WCESTUS1.W" || q != "api_key=k-eia" {
                        return (axum::http::StatusCode::FORBIDDEN, axum::Json(json!({})));
                    }
                    (axum::http::StatusCode::OK, axum::Json(json!({"response": {"frequency": "weekly",
                        "data": [{"period": "2026-10-30", "value": "421345", "units": "MBBL"}]}})))
                }),
            )
            .route(
                "/resource/6dca-aqww.json",
                get(|| async {
                    axum::Json(json!([{"report_date_as_yyyy_mm_dd": "2026-11-03T00:00:00.000",
                        "market_and_exchange_names": "GOLD - COMMODITY EXCHANGE INC.",
                        "open_interest_all": "399169", "noncomm_positions_long_all": "220530",
                        "noncomm_positions_short_all": "40982"}]))
                }),
            )
            .route(
                "/weJ1QsnbMYJlCHdG/arcgis/rest/services/Daily_Chokepoints_Data/FeatureServer/0/query",
                get(move |RawQuery(q): RawQuery| {
                    let log = log.clone();
                    async move {
                        log.lock().unwrap().push(q.unwrap_or_default());
                        axum::Json(json!({"features": [
                            {"attributes": {"date": "2026-10-31", "portname": "Strait of Hormuz", "n_total": 80, "n_tanker": 40, "capacity": 9000000}},
                            {"attributes": {"date": "2026-11-01", "portname": "Strait of Hormuz", "n_total": 20, "n_tanker": 5, "capacity": 2000000}}
                        ]}))
                    }
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // Calendars: one range per release and decision, in the org's calendar.
        for host in ["www.bls.gov", "www.federalreserve.gov", "www.ecb.europa.eu"] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(host, &base);
        }
        let calendars = || run_calendars(&ctx, org);
        calendars().await;
        let ranges = |sql: &str| count(&db, format!("SELECT count(*) AS n FROM time_ranges WHERE org_id = {org} AND scope_kind = 'org' {sql}"));
        assert_eq!(ranges("").await, 104);
        assert_eq!(ranges("AND external_id = 'bls:cpi-dec' AND category = 'economic_release'").await, 1);
        assert_eq!(ranges("AND external_id = 'fomc:2026-12-09' AND category = 'central_bank_meeting'").await, 1);
        assert_eq!(ranges("AND external_id = 'ecb:2026-12-17'").await, 1);
        assert_eq!(ranges("AND planned_start = '2026-12-10T13:30:00Z'").await, 1, "08:30 New York");
        let (st, list) = api.call("GET", "/api/v1/time-ranges?scope_kind=org&limit=50", None).await;
        assert_eq!(st, 200, "{list}");
        assert_eq!(list["count"], 104, "on the calendar: {list}");
        // Read again the same day: nothing asked, nothing doubled.
        calendars().await;
        assert_eq!(ranges("").await, 104);
        // A meeting moved: the range follows, still one.
        db.execute_raw(Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!("UPDATE time_ranges SET updated_at = now() - interval '2 days' WHERE org_id = {org}"),
        ))
        .await
        .unwrap();
        calendars().await;
        assert_eq!(ranges("").await, 104);

        // Eurostat and PortWatch: dated series.
        pnex_backend::services::pipeline_engine::store::route_for_tests("publicreporting.cftc.gov", &base);
        for host in ["https://ec.europa.eu", "https://services9.arcgis.com", "https://publicreporting.cftc.gov", "https://api.eia.gov"] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(host.trim_start_matches("https://"), &base);
        }
        let r = api.run("European statistics (Eurostat)").await;
        assert_eq!(r["state"], "done", "{r}");
        let energy = object_id(&db, org, "macro_series", "code", "PRC_HICP_MANR.M.RCH_A.NRG.EA").await.expect("series");
        let v = api.observations(&energy, "metric=PRC_HICP_MANR.M.RCH_A.NRG.EA").await;
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0]["period_end"], "2026-09-01");

        // EIA: with the org's key, sent at request time only.
        let r = api.run("Oil and gas statistics (EIA)").await;
        assert_eq!(r["code"], "import-key-required", "{r}");
        let (st, r) = api
            .call("POST", "/api/v1/secrets", Some(json!({"name": "markets_eia_key", "value": "k-eia"})))
            .await;
        assert_eq!(st, 201, "{r}");
        let r = api.run("Oil and gas statistics (EIA)").await;
        assert_eq!(r["state"], "done", "{r}");
        let crude = object_id(&db, org, "macro_series", "code", "PET.WCESTUS1.W").await.expect("EIA series");
        let stocks = api.observations(&crude, "metric=PET.WCESTUS1.W").await;
        assert_eq!(stocks[0]["value"], 421345.0, "{stocks:?}");
        assert!(stocks[0]["known_at"].as_str().unwrap().starts_with("2026-11-04"), "{stocks:?}");
        let stored = count(
            &db,
            format!("SELECT count(*) AS n FROM pipelines WHERE org_id = {org} AND document LIKE '%k-eia%'"),
        )
        .await;
        assert_eq!(stored, 0, "the key is never stored with the URL");

        // CFTC COT: positions of Tuesday, known on Friday (no look-ahead).
        let r = api.run("Positions of traders (CFTC COT)").await;
        assert_eq!(r["state"], "done", "{r}");
        // The run history shows the pipeline's steps (pipelines.md D944).
        let steps: Vec<&str> = r["steps"].as_array().unwrap().iter().filter_map(|s| s["step"].as_str()).collect();
        assert_eq!(steps, ["enumerate", "fetch", "read", "sql", "write", "write"], "{r}");
        let gold = object_id(&db, org, "macro_series", "code", "088691").await.expect("COT series");
        let net = api.observations(&gold, "metric=noncommercial_net").await;
        assert_eq!(net[0]["value"], 179548.0, "{net:?}");
        assert!(net[0]["known_at"].as_str().unwrap().starts_with("2026-11-06"), "{net:?}");
        let before = api.observations(&gold, "metric=noncommercial_net&as_of=2026-11-05T00:00:00Z").await;
        assert!(before.is_empty(), "not known before its release: {before:?}");

        let r = api.run("Shipping chokepoints (IMF PortWatch)").await;
        assert_eq!(r["state"], "done", "{r}");
        let q = asked.lock().unwrap().clone();
        assert!(q[0].contains("chokepoint6"), "PortWatch ids are lower-case: {q:?}");
        assert!(q[0].contains("orderByFields=date+DESC"), "the latest days first: {q:?}");
        let hormuz = object_id(&db, org, "macro_series", "code", "CHOKEPOINT6").await.expect("chokepoint");
        let tankers = api.observations(&hormuz, "metric=n_tanker").await;
        assert_eq!(tankers.len(), 2);
        let (_, obj) = api.call("GET", &format!("/api/v1/ontology/objects/{hormuz}"), None).await;
        assert_eq!(obj["title"], "Strait of Hormuz", "{obj}");
    })
    .await;
}

/// MK21 (D883, D887): a followed product gets one price series per shop.
#[tokio::test]
#[serial]
async fn open_prices_give_one_series_per_shop() {
    use axum::extract::RawQuery;
    use axum::http::HeaderMap;
    use axum::routing::get;
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        pnex_backend::services::markets::init(&ctx);
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/consumer_prices/install", None).await;
        assert_eq!(st, 200, "{r}");
        let (st, r) = api
            .call(
                "PATCH",
                "/api/v1/ontology/packs/consumer_prices/settings",
                Some(json!({"values": {"source_contact": CONTACT, "tracked_products": "3017620422003"}})),
            )
            .await;
        assert_eq!(st, 200, "{r}");
        let asked = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let log = asked.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().route(
            "/api/v1/prices",
            get(move |RawQuery(q): RawQuery, h: HeaderMap| {
                let log = log.clone();
                async move {
                    let ua = h.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                    log.lock().unwrap().push((q.unwrap_or_default(), ua));
                    axum::Json(json!({"items": [
                        {"price": 4.45, "currency": "EUR", "date": "2026-10-06", "location_osm_id": 7, "price_is_discounted": false,
                         "product": {"product_name": "Nutella"}, "location": {"osm_name": "Shop A", "osm_address_city": "Nancy", "osm_address_country_code": "FR"}},
                        {"price": 4.05, "currency": "EUR", "date": "2026-11-05", "location_osm_id": 7, "price_is_discounted": false,
                         "product": {"product_name": "Nutella"}, "location": {"osm_name": "Shop A", "osm_address_city": "Nancy", "osm_address_country_code": "FR"}},
                        {"price": 4.68, "currency": "EUR", "date": "2026-09-13", "location_osm_id": 9, "price_is_discounted": false,
                         "product": {"product_name": "Nutella"}, "location": {"osm_name": "Shop B", "osm_address_city": "La Tronche", "osm_address_country_code": "FR"}}
                    ]}))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("prices.openfoodfacts.org", &base);
        let r = api.run("Product prices (Open Prices)").await;
        assert_eq!(r["state"], "done", "{r}");
        let (q, ua) = asked.lock().unwrap()[0].clone();
        assert!(q.contains("product_code=3017620422003") && q.contains("order_by=-date"), "{q}");
        assert!(ua.contains("test@example.com"), "the declared contact: {ua}");
        let product = object_id(&db, org, "consumer_product", "ean", "3017620422003").await.expect("product");
        let (_, obj) = api.call("GET", &format!("/api/v1/ontology/objects/{product}"), None).await;
        assert_eq!(obj["title"], "Nutella", "{obj}");
        let enc = |m: &str| format!("metric={}", m.replace(' ', "%20").replace(',', "%2C").replace('(', "%28").replace(')', "%29"));
        let a = api.observations(&product, &enc("Shop A, Nancy FR (7)")).await;
        assert_eq!(a.len(), 2, "{a:?}");
        assert_eq!(a[0]["unit"], "EUR");
        assert_eq!(a[0]["value"], 4.05);
        let b = api.observations(&product, &enc("Shop B, La Tronche FR (9)")).await;
        assert_eq!(b.len(), 1);
    })
    .await;
}

/// The three calendar pipelines of the markets pack, run now for `org`.
async fn run_calendars(ctx: &loco_rs::app::AppContext, org: i64) {
    use pnex_backend::services::pipeline_engine::store;
    let s3 = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
    for id in [
        "markets/bls_calendar",
        "markets/fomc_calendar",
        "markets/ecb_calendar",
    ] {
        let sp = store::shipped().iter().find(|p| p.id() == id).unwrap();
        let out = store::run_for_org(
            &ctx.db,
            &s3,
            org,
            sp,
            &store::HttpTransport,
            chrono::Utc::now(),
            None,
        )
        .await
        .unwrap();
        assert!(out.failure.is_none(), "{id}: {:?}", out.failure);
    }
}

fn gz_of(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

/// MK24 (D889, Q-F8): an ADS-B day split in parts, its first part
/// redirected to a storage host, read by its pipeline as one stream into a
/// table. AIS and DVF are covered by their packs' own tests.
#[tokio::test]
#[serial]
async fn bulk_files_become_tables() {
    use axum::extract::Path;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use pnex_backend::services::pipeline_engine::store;
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/trade_flows/install", None).await;
        assert_eq!(st, 200, "{r}");
        let values = json!({"source_contact": CONTACT, "adsb_from": "2026-11-01"});
        let (st, r) = api
            .call("PATCH", "/api/v1/ontology/packs/trade_flows/settings", Some(json!({ "values": values })))
            .await;
        assert_eq!(st, 200, "{r}");
        let mut tar = tar::Builder::new(Vec::new());
        for (path, data) in [
            ("./heatmap/41.bin.ttf", b"binary".to_vec()),
            (
                "./traces/ab/trace_full_ab32ab.json",
                gz_of(br#"{"icao":"ab32ab","r":"N820UP","t":"B350","timestamp":1793491200.0,"trace":[[1.0,31.2,-81.3,3775,144.2,356.8,5,3008,null,"adsb_icao"],[2.0,31.21,-81.31,"ground",3.0,10.0,0,null,null,"mlat"]]}"#),
            ),
            ("./traces/cd/trace_full_0d11cd.json", br#"{"icao":"0d11cd","timestamp":1793491200.0,"trace":[[5.0,19.4,-99.0,6950,67.2,135.6,5,320,null,"adsb_icao"]]}"#.to_vec()),
        ] {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            tar.append_data(&mut h, path, &data[..]).unwrap();
        }
        let whole = tar.into_inner().unwrap();
        let (aa, ab) = whole.split_at(whole.len() / 3);
        let (aa, ab) = (aa.to_vec(), ab.to_vec());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new()
            .route(
                "/adsblol/globe_history_2026/releases/download/{tag}/{file}",
                get(move |Path((_, file)): Path<(String, String)>| async move {
                    match file.rsplit('.').next() {
                        // GitHub sends a release file from its storage host.
                        Some("aa") => (
                            axum::http::StatusCode::FOUND,
                            [(axum::http::header::LOCATION, "https://release-assets.githubusercontent.com/files/aa")],
                        )
                            .into_response(),
                        Some("ab") => (axum::http::StatusCode::OK, ab.clone()).into_response(),
                        _ => axum::http::StatusCode::NOT_FOUND.into_response(),
                    }
                }),
            )
            .route("/files/aa", get(move || async move { aa.clone() }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        store::route_for_tests("github.com", &base);
        store::route_for_tests("release-assets.githubusercontent.com", &base);
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-02T12:00:00Z").unwrap().to_utc();
        let item = || {
            let db = db.clone();
            async move {
                db.query_all_raw(Statement::from_string(
                    sea_orm::DatabaseBackend::Postgres,
                    format!(
                        "SELECT item || ':' || state || ':' || rows AS s FROM pipeline_items \
                         WHERE org_id = {org} AND pipeline = 'trade_flows/adsb_lol' AND item <> '' AND item <> '@enumerated'"
                    ),
                ))
                .await
                .unwrap()
                .iter()
                .map(|r| r.try_get::<String>("", "s").unwrap())
                .collect::<Vec<_>>()
            }
        };
        // Every scheduled pipeline of the pack is due in one pass: past the
        // default cap of the org, which ones start would depend on timing (D1086).
        db.execute_raw(Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!(
                "INSERT INTO system_settings (key, value, created_at, updated_at) \
                 VALUES ('pipeline_concurrency:{org}', '{{\"runs\": 64, \"items\": 4}}', now(), now()) \
                 ON CONFLICT (key) DO NOTHING"
            ),
        ))
        .await
        .unwrap();
        let mut runs = store::Runs::default();
        store::sweep(&ctx, &mut runs, now).await.unwrap();
        while runs.tasks.join_next().await.is_some() {}
        assert!(item().await.is_empty(), "no quota set: nothing asked");
        db.execute_raw(Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!(
                "INSERT INTO system_settings (key, value, created_at, updated_at) \
                 VALUES ('dataset_quota_bytes:{org}', '30000000000', now(), now()) ON CONFLICT (key) DO NOTHING"
            ),
        ))
        .await
        .unwrap();
        store::sweep(&ctx, &mut runs, now).await.unwrap();
        while runs.tasks.join_next().await.is_some() {}
        assert_eq!(item().await, ["2026-11-01:done:3"], "two parts read as one tar");
        let tables = count(
            &db,
            format!("SELECT count(*) AS n FROM datasets WHERE org_id = {org} AND name = 'adsb_lol_positions'"),
        )
        .await;
        assert_eq!(tables, 1);
    })
    .await;
}

/// The real files, by hand: `BULK_REAL=dvf|ais_dk|ais_noaa|adsb cargo test
/// -p pnex-backend --test markets bulk_real -- --ignored --nocapture`: each
/// runs its pipeline.
#[tokio::test]
#[serial]
#[ignore = "downloads hundreds of MB to several GB"]
async fn bulk_real_files() {
    let which = std::env::var("BULK_REAL").unwrap_or_else(|_| "dvf".into());
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        let today = chrono::Utc::now().date_naive();
        let yesterday = std::env::var("BULK_FROM").unwrap_or_else(|_| (today - chrono::Duration::days(2)).to_string());
        let (pack, values) = match which.as_str() {
            "dvf" => ("real_estate", json!({"dvf_from": (chrono::Datelike::year(&today) - 1).to_string()})),
            "ais_dk" => ("trade_flows", json!({"ais_dk_from": yesterday})),
            "ais_noaa" => ("trade_flows", json!({"ais_noaa_from": "2024-01-01"})),
            _ => ("trade_flows", json!({"adsb_from": "2025-12-30"})),
        };
        api.call("POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
        let (st, r) = api
            .call("PATCH", &format!("/api/v1/ontology/packs/{pack}/settings"), Some(json!({ "values": values })))
            .await;
        assert_eq!(st, 200, "{r}");
        db.execute_raw(Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!(
                "INSERT INTO system_settings (key, value, created_at, updated_at) \
                 VALUES ('dataset_quota_bytes:{org}', '30000000000', now(), now()) ON CONFLICT (key) DO NOTHING"
            ),
        ))
        .await
        .unwrap();
        let started = std::time::Instant::now();
        {
            use pnex_backend::services::pipeline_engine::store;
            let key = if which == "adsb" { "adsb_lol" } else { which.as_str() };
            let sp = store::shipped().iter().find(|p| p.doc.key == key).unwrap();
            let net = store::HttpTransport;
            let store_ = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
            let out = store::run_for_org(&db, &store_, org, sp, &net, chrono::Utc::now(), None).await.unwrap();
            for (item, failure, rows) in &out.items {
                println!("{which} {} {:?} rows={rows} {failure:?} in {:?}", item.key, item.state, started.elapsed());
            }
        }
    })
    .await;
}

/// The gold case on the real sources, by hand (markets-research.md §3.10):
/// `MARKETS_CONTACT="Name mail" cargo test -p pnex-backend --test markets
/// gold_real -- --ignored --nocapture`. Prints what each source gave.
#[tokio::test]
#[serial]
#[ignore = "reaches FRED, the BIS, the CFTC, Eurostat, the BLS, the Fed, the ECB and HistData"]
async fn gold_real_sources() {
    let contact = std::env::var("MARKETS_CONTACT").expect("MARKETS_CONTACT");
    with_app(|server, ctx, token| async move {
        let db = ctx.db.clone();
        pnex_backend::services::markets::init(&ctx);
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token, org };
        api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        api.settings(json!({
            "source_contact": contact, "covered_tickers": "",
            "macro_series": "DFII10, T10YIE, DTWEXBGS, FEDFUNDS",
            "bis_series": "WS_CBPOL.D.US, WS_CBPOL.D.XM, WS_CBPOL.D.JP",
            "cot_markets": "088691", "eurostat_series": "prc_hicp_minr.M.RCH_A.TOTAL.EA",
            "calendars": "bls, fomc, ecb", "histdata_pairs": "XAUUSD", "histdata_from": "2025",
        }))
        .await;
        for name in [
            "Macroeconomic series (FRED)",
            "Central bank series (BIS)",
            "Positions of traders (CFTC COT)",
            "European statistics (Eurostat)",
        ] {
            let started = std::time::Instant::now();
            let r = api.run(name).await;
            println!("{name}: {} in {:?}: {}", r["state"], started.elapsed(), r["args"]);
            assert_eq!(r["state"], "done", "{r}");
        }
        let per_metric = db
            .query_all_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT metric, count(*) AS n, min(period_end)::text AS a, max(period_end)::text AS b \
                     FROM market_observations WHERE org_id = {org} GROUP BY metric ORDER BY metric"
                ),
            ))
            .await
            .unwrap();
        for r in per_metric {
            println!(
                "  {:<40} {:>6} values {} .. {}",
                r.try_get::<String>("", "metric").unwrap(),
                r.try_get::<i64>("", "n").unwrap(),
                r.try_get::<String>("", "a").unwrap(),
                r.try_get::<String>("", "b").unwrap()
            );
        }
        let moves = count(&db, format!("SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'market_event'")).await;
        println!("market moves (rate decisions): {moves}");
        run_calendars(&ctx, org).await;
        let ranges = count(&db, format!("SELECT count(*) AS n FROM time_ranges WHERE org_id = {org} AND scope_kind = 'org'")).await;
        println!("calendar ranges: {ranges}");
        assert!(ranges > 0);
        // HistData minutes now come from the pipeline `markets/histdata_m1` (D939).
        let engine = pnex_backend::services::pipeline_engine::store::shipped()
            .iter()
            .find(|p| p.id() == "markets/histdata_m1")
            .unwrap();
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let out = pnex_backend::services::pipeline_engine::store::run_for_org(
            &db,
            &store,
            org,
            engine,
            &pnex_backend::services::pipeline_engine::store::HttpTransport,
            chrono::Utc::now(),
            None,
        )
        .await
        .unwrap();
        for (item, failure, rows) in &out.items {
            println!("XAUUSD {} {:?} rows={rows} {failure:?}", item.key, item.state);
        }
    })
    .await;
}

/// Minute bars of `instrument` from `start` (µs), one per minute, a close
/// rising by 0.01 a minute, as the `ohlcv` shape (D809).
/// Dukascopy minutes of XAUUSD from `start_us`: a bid at 2000 and an ask at
/// 2001 each minute, a float tick volume of 1.5.
fn dukascopy_rows(start_us: i64, n: i64) -> arrow_array::RecordBatch {
    use arrow_array::{Decimal128Array, Float64Array, StringArray, TimestampMicrosecondArray};
    use arrow_schema::{DataType, Field, Schema, TimeUnit};
    use std::sync::Arc;
    let u: i128 = 100_000_000;
    let n2 = (2 * n) as usize;
    let dec = || DataType::Decimal128(38, 8);
    let price = |side: &str| if side == "bid" { 2000 * u } else { 2001 * u };
    let sides: Vec<&str> = (0..n).flat_map(|_| ["bid", "ask"]).collect();
    let prices = || {
        Decimal128Array::from(sides.iter().map(|s| price(s)).collect::<Vec<_>>())
            .with_precision_and_scale(38, 8)
            .unwrap()
    };
    let schema = Arc::new(Schema::new(vec![
        Field::new("instrument", DataType::Utf8, false),
        Field::new("side", DataType::Utf8, false),
        Field::new(
            "ts",
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            false,
        ),
        Field::new("open", dec(), false),
        Field::new("high", dec(), false),
        Field::new("low", dec(), false),
        Field::new("close", dec(), false),
        Field::new("volume", DataType::Float64, false),
        Field::new("source", DataType::Utf8, false),
    ]));
    arrow_array::RecordBatch::try_new(
        schema,
        vec![
            Arc::new(StringArray::from(vec!["XAUUSD"; n2])),
            Arc::new(StringArray::from(sides.clone())),
            Arc::new(
                TimestampMicrosecondArray::from(
                    (0..n)
                        .flat_map(|i| [start_us + i * 60_000_000; 2])
                        .collect::<Vec<_>>(),
                )
                .with_timezone("UTC"),
            ),
            Arc::new(prices()),
            Arc::new(prices()),
            Arc::new(prices()),
            Arc::new(prices()),
            Arc::new(Float64Array::from(vec![1.5; n2])),
            Arc::new(StringArray::from(vec!["dukascopy_public"; n2])),
        ],
    )
    .unwrap()
}

fn minute_rows(instrument: &str, source: &str, start_us: i64, n: i64) -> arrow_array::RecordBatch {
    use pnex_core::markets::history::Kline;
    let u: i128 = 100_000_000;
    let rows: Vec<Kline> = (0..n)
        .map(|i| {
            let c = 2000 * u + i128::from(i) * u / 100;
            Kline {
                open_us: start_us + i * 60_000_000,
                open: c,
                high: c + u,
                low: c - u,
                close: c,
                volume: u,
                quote_volume: None,
                trades: None,
            }
        })
        .collect();
    let names = vec![instrument; rows.len()];
    pnex_backend::services::markets::history::ohlcv_batch("1m", source, &names, &rows).unwrap()
}

/// Appendix G (MK27–MK29): a service account reads bars as known at a date
/// and posts decisions, its only write; PNeX checks, stores and measures them,
/// and draws them on the instrument's chart.
#[tokio::test]
#[serial]
async fn an_external_model_reads_bars_and_posts_decisions() {
    with_app(|server, ctx, token| async move {
        use pnex_backend::services::datasets;
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token: token.clone(), org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/markets/install", None).await;
        assert_eq!(st, 200, "{r}");

        // 100 days of XAUUSD minutes from 2026-01-05 (HistData), and 3 days
        // up to now; plus an MT5 hour written twice (a backfill).
        let store = datasets::store_of(&ctx.config).unwrap();
        let hist = datasets::create(&ctx.db, org, "histdata_m1").await.unwrap();
        let hist_id: uuid::Uuid = hist.id.parse().unwrap();
        let start = chrono::DateTime::parse_from_rfc3339("2026-01-05T00:00:00Z").unwrap().timestamp_micros();
        let min = 60_000_000i64;
        datasets::append_batch(&ctx.db, &store, org, hist_id, &minute_rows("XAUUSD", "histdata", start, 100 * 1440))
            .await
            .unwrap();
        datasets::append_batch(&ctx.db, &store, org, hist_id, &minute_rows("EURUSD", "histdata", start, 1440))
            .await
            .unwrap();
        let now = chrono::Utc::now().timestamp_micros();
        let recent = now - now.rem_euclid(min) - 3 * 1440 * min;
        datasets::append_batch(&ctx.db, &store, org, hist_id, &minute_rows("XAUUSD", "histdata", recent, 3 * 1440))
            .await
            .unwrap();
        let mt5 = datasets::create(&ctx.db, org, "mt5_ohlcv_1m").await.unwrap();
        let mt5_id: uuid::Uuid = mt5.id.parse().unwrap();
        for _ in 0..2 {
            datasets::append_batch(&ctx.db, &store, org, mt5_id, &minute_rows("XAUUSD", "mt5:Demo", start, 60))
                .await
                .unwrap();
        }
        ctx.db
            .execute_unprepared(&format!(
                "INSERT INTO pipeline_items (org_id, pipeline, item, state) \
                 VALUES ({org}, 'markets.histdata_m1', 'XAUUSD/2026', 'done')"
            ))
            .await
            .unwrap();

        // The runner: a service account with a role that reads and decides.
        let (st, sa) = api.call("POST", "/api/v1/iam/service-accounts", Some(json!({ "name": "gold-runner" }))).await;
        assert_eq!(st, 201, "{sa}");
        let sa_id = sa["id"].as_str().unwrap().to_string();
        let (st, role) = api
            .call("POST", "/api/v1/iam/roles", Some(json!({
                "key": "decision-runner", "name": "Decision runner",
                "statements": [{ "effect": "allow", "permissions": [
                    "datasets:read", "ontology:read", "time-ranges:read",
                    "market-decisions:read", "market-decisions:write", "taxonomies:write"
                ] }]
            })))
            .await;
        assert_eq!(st, 201, "{role}");
        let (st, a) = api
            .call("POST", "/api/v1/iam/assignments", Some(json!({ "service_account_id": sa_id, "role_id": role["id"] })))
            .await;
        assert_eq!(st, 201, "{a}");
        let expires = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();
        let (st, key) = api
            .call("POST", &format!("/api/v1/iam/service-accounts/{sa_id}/keys"), Some(json!({ "expires_at": expires })))
            .await;
        assert_eq!(st, 201, "{key}");
        let secret = key["secret"].as_str().unwrap().to_string();
        let runner = |method: &str, path: &str, body: Option<Value>| {
            let req = match method {
                "GET" => server.get(path),
                _ => server.post(path),
            }
            .add_header("Authorization", format!("Bearer {secret}"));
            async move {
                let res = match body {
                    Some(b) => req.json(&b).await,
                    None => req.await,
                };
                (res.status_code().as_u16(), serde_json::from_str::<Value>(&res.text()).unwrap_or(Value::Null))
            }
        };

        // 500 H4 bars as known at a date; the bar in progress never shows.
        let close_of = |h: i64| chrono::DateTime::from_timestamp_micros(start + h * 3_600 * 1_000_000).unwrap();
        let as_of = close_of(4 * 520).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let path = format!("/api/v1/markets/bars?instrument=XAUUSD&source=histdata&interval=4h&limit=500&as_of={as_of}");
        let (st, page) = runner("GET", &path, None).await;
        assert_eq!(st, 200, "{page}");
        let bars = page["results"].as_array().unwrap();
        assert_eq!(bars.len(), 500);
        assert_eq!(bars[499]["ts"], close_of(4 * 519).to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        // First bar: open of minute 4h·20, close 4 hours of minutes later.
        let first_min = 4 * 20 * 60;
        assert_eq!(bars[0]["open"], format!("{}", 2000.0 + first_min as f64 / 100.0));
        assert_eq!(bars[0]["volume"], "240");
        let minute_before = (close_of(4 * 520) - chrono::Duration::minutes(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let path = format!("/api/v1/markets/bars?instrument=XAUUSD&source=histdata&interval=4h&limit=500&as_of={minute_before}");
        let (_, page) = runner("GET", &path, None).await;
        let last = page["results"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["ts"], close_of(4 * 518).to_rfc3339_opts(chrono::SecondsFormat::Secs, true), "one minute short: not closed");
        // A range, and the MT5 hour written twice counted once.
        let from = close_of(0).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let (st, page) = runner("GET", &format!("/api/v1/markets/bars?instrument=XAUUSD&source=mt5:Demo&interval=1h&from={from}"), None).await;
        assert_eq!(st, 200, "{page}");
        assert_eq!(page["count"], 1);
        assert_eq!(page["results"][0]["volume"], "60");
        let (_, page) = runner("GET", &format!("/api/v1/markets/bars?instrument=XAUUSD&source=mt5:Demo&interval=1m&from={from}"), None).await;
        assert_eq!(page["count"], 60);
        // Dukascopy keeps both quotes and a float tick volume: the bid side is read.
        let duka = datasets::create(&ctx.db, org, "dukascopy_ohlcv_1m").await.unwrap();
        let duka_id: uuid::Uuid = duka.id.parse().unwrap();
        datasets::append_batch(&ctx.db, &store, org, duka_id, &dukascopy_rows(start, 60))
            .await
            .unwrap();
        let (st, page) = runner("GET", &format!("/api/v1/markets/bars?instrument=XAUUSD&source=dukascopy_public&interval=1h&from={from}"), None).await;
        assert_eq!(st, 200, "{page}");
        assert_eq!(page["count"], 1, "{page}");
        assert_eq!(page["results"][0]["close"], "2000", "the bid, not the ask: {page}");
        assert_eq!(page["results"][0]["volume"], "90", "60 minutes of 1.5: {page}");
        // O101: a compacted file keeps its text as views, and still gives the bid.
        datasets::append_batch(&ctx.db, &store, org, duka_id, &dukascopy_rows(start, 60))
            .await
            .unwrap();
        let (st, t) = api.call("POST", &format!("/api/v1/datasets/{duka_id}/compactions"), None).await;
        assert_eq!(st, 202, "{t}");
        let worker = common::spawn_pipeline_worker();
        for _ in 0..240 {
            datasets::compaction::tick(&ctx.db, &store).await.unwrap();
            if datasets::current_files(&ctx.db, &store, org, duka_id).await.unwrap().len() == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        worker.abort();
        assert_eq!(datasets::current_files(&ctx.db, &store, org, duka_id).await.unwrap().len(), 1);
        let (st, page) = runner("GET", &format!("/api/v1/markets/bars?instrument=XAUUSD&source=dukascopy_public&interval=1h&from={from}"), None).await;
        assert_eq!(st, 200, "{page}");
        assert_eq!(page["count"], 1, "{page}");
        assert_eq!(page["results"][0]["close"], "2000", "the bid, not the ask: {page}");
        assert_eq!(page["results"][0]["volume"], "90", "each minute once: {page}");
        // O96: a file gives only the rows asked for, and says no before it
        // reads more than its budget.
        {
            use datasets::parquet::{read_time_range, RangeError, RowsWanted};
            use std::sync::atomic::AtomicU64;
            let file = datasets::current_files(&ctx.db, &store, org, duka_id).await.unwrap().remove(0);
            let read = |equals: &'static [(&'static str, &'static str)], budget: u64| {
                let (store, key, bytes) = (store.clone(), file.key.clone(), file.bytes);
                async move {
                    let wanted = RowsWanted {
                        equals,
                        time_column: "ts",
                        from_us: start + 10 * min,
                        to_us: start + 20 * min,
                    };
                    read_time_range(&store, &key, bytes, &["close"], &wanted, &AtomicU64::new(budget))
                        .await
                        .map(|b| b.iter().map(|b| b.num_rows()).sum::<usize>())
                }
            };
            let bid: &[(&str, &str)] = &[("instrument", "XAUUSD"), ("side", "bid")];
            assert_eq!(read(bid, u64::MAX).await.unwrap(), 20, "10 minutes, written twice");
            assert!(matches!(read(bid, 0).await, Err(RangeError::TooLarge)));
            // Another instrument: the statistics skip the group, nothing is read.
            assert_eq!(read(&[("instrument", "EURUSD")], 0).await.unwrap(), 0);
        }
        let (st, e) = runner("GET", "/api/v1/markets/bars?instrument=XAUUSD&source=elsewhere&interval=4h", None).await;
        assert_eq!((st, e["errors"]["fields"]["source"].as_str()), (400, Some("invalid")), "{e}");
        let (st, e) = runner("GET", "/api/v1/markets/bars?instrument=XAUUSD&source=histdata&interval=3h", None).await;
        assert_eq!(st, 400, "{e}");

        // Decisions: 100 by one runner, each its own version.
        let bar_now = now - now.rem_euclid(4 * 3_600 * 1_000_000);
        let as_of_now = chrono::DateTime::from_timestamp_micros(bar_now).unwrap().to_rfc3339();
        let decision = |version: &str, p: [f64; 3]| {
            json!({
                "model": "gold", "model_version": version, "instrument": "XAUUSD", "source": "histdata",
                "interval": "4h", "horizon_bars": 6, "as_of": as_of_now,
                "options": ["buy", "neutral", "sell"], "probabilities": p,
                "barriers": { "take_profit_atr": 1.5, "stop_atr": 1.0, "atr_period": 14 },
                "inputs": { "last_bar": "x" }
            })
        };
        for i in 0..100 {
            let (st, d) = runner("POST", "/api/v1/markets/decisions", Some(decision(&format!("v{i}"), [0.7, 0.2, 0.1]))).await;
            assert_eq!(st, 201, "{d}");
            assert_eq!(d["best"], "buy");
            assert!(d["confidence"].as_f64().unwrap() > 0.0);
        }
        let (st, _) = runner("POST", "/api/v1/markets/decisions", Some(decision("v0", [0.7, 0.2, 0.1]))).await;
        assert_eq!(st, 200, "the same again");
        let (st, e) = runner("POST", "/api/v1/markets/decisions", Some(decision("v0", [0.1, 0.2, 0.7]))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("market-decision-conflict")));
        let (st, e) = runner("POST", "/api/v1/markets/decisions", Some(decision("bad", [0.5, 0.5, 0.5]))).await;
        assert_eq!((st, e["errors"]["fields"]["probabilities"].as_str()), (400, Some("sum:1")), "{e}");
        let mut stale = decision("old", [0.7, 0.2, 0.1]);
        stale["as_of"] = json!(chrono::DateTime::from_timestamp_micros(bar_now - 9 * 3_600 * 1_000_000).unwrap().to_rfc3339());
        let (st, e) = runner("POST", "/api/v1/markets/decisions", Some(stale)).await;
        assert_eq!((st, e["error"].as_str()), (400, Some("market-decision-stale")), "{e}");
        let mut unknown = decision("x", [0.7, 0.2, 0.1]);
        unknown["instrument"] = json!("NOPE");
        let (st, e) = runner("POST", "/api/v1/markets/decisions", Some(unknown)).await;
        assert_eq!((st, e["errors"]["fields"]["instrument"].as_str()), (400, Some("unknown")), "{e}");

        // Never another write, whatever the role says (D891).
        let (st, _) = runner("POST", "/api/v1/taxonomies", Some(json!({ "name": "nope" }))).await;
        assert_eq!(st, 403);
        let (st, list) = runner("GET", "/api/v1/markets/decisions?model=gold&limit=5", None).await;
        assert_eq!((st, list["count"].as_i64()), (200, Some(100)), "{list}");

        // Scores: past decisions with known outcomes, on the histdata bars
        // (the close rises 2.4 a 4h bar, whose range is about 4.4: the ATR).
        for (i, p) in [[0.8, 0.1, 0.1], [0.1, 0.1, 0.8]].iter().enumerate() {
            let at = close_of(4 * (100 + i as i64)).to_rfc3339();
            ctx.db
                .execute_unprepared(&format!(
                    "INSERT INTO market_decisions (id, org_id, model, model_version, instrument, source, interval, \
                       horizon_bars, as_of, probabilities, best, confidence, barriers) VALUES \
                     ('{}', {org}, 'past', '1', 'XAUUSD', 'histdata', '4h', 6, '{at}', ARRAY[{},{},{}]::float8[], \
                       '{}', 0.5, '{{\"take_profit_atr\": 1.0, \"stop_atr\": 1.0, \"atr_period\": 14}}')",
                    uuid::Uuid::new_v4(), p[0], p[1], p[2], if i == 0 { "buy" } else { "sell" }
                ))
                .await
                .unwrap();
        }
        let (st, s) = api.call("GET", "/api/v1/markets/decisions/scores?model=past", None).await;
        assert_eq!(st, 200, "{s}");
        let s = &s["results"][0]["scores"];
        assert_eq!((s["decisions"].as_i64(), s["measured"].as_i64()), (Some(2), Some(2)), "{s}");
        assert_eq!(s["hit_rate"].as_f64(), Some(0.5), "a steady rise hits the upper barrier: buy");
        let (_, s) = api.call("GET", "/api/v1/markets/decisions/scores?model=gold", None).await;
        assert_eq!(s["count"], 100);
        assert_eq!(s["results"][0]["scores"]["measured"], 0, "the horizon has not passed");

        // The chart of the instrument: daily closes from the bars, decisions as markers.
        let (st, inst) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({
                "type_key": "instrument", "title": "Gold", "properties": { "ticker": "XAUUSD" }
            })))
            .await;
        assert_eq!(st, 201, "{inst}");
        let (st, chart) = api
            .call("GET", &format!("/api/v1/markets/issuers/{}/chart?days=3650", inst["id"].as_str().unwrap()), None)
            .await;
        assert_eq!(st, 200, "{chart}");
        assert!(chart["closes"].as_array().unwrap().len() >= 100, "{}", chart["closes"]);
        let marks: Vec<&Value> = chart["events"].as_array().unwrap().iter().filter(|e| e["kind"] == "decision").collect();
        assert!(marks.len() >= 3, "{chart}");
        assert!(marks.iter().any(|m| m["model"] == "past 1" && m["probability"] == 0.8), "{marks:?}");
    })
    .await;
}

/// Appendix H (D900, D901): canaries written after T0 never show in a
/// point-in-time read at T0, on every `point_in_time` route of the
/// inventory; a status changed after T0 reads as it was. A route added to
/// the inventory without its canary fails here.
#[tokio::test]
#[serial]
async fn point_in_time_reads_never_show_a_canary() {
    with_app(|server, ctx, token| async move {
        use pnex_api_contract::as_of::{AsOf, SEMANTICS};
        use pnex_backend::services::datasets;
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token: token.clone(), org };
        for pack in ["markets", "world_events", "prediction_markets", "trading_accounts"] {
            let (st, r) = api.call("POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
            assert_eq!(st, 200, "{r}");
        }

        // Before T0: a day of minutes, a reported event, a macro series and
        // its first value.
        let min = 60_000_000i64;
        let now_us = chrono::Utc::now().timestamp_micros();
        let day_start = now_us - now_us.rem_euclid(min) - 2 * 1440 * min;
        let store = datasets::store_of(&ctx.config).unwrap();
        let hist = datasets::create(&ctx.db, org, "histdata_m1").await.unwrap();
        let hist_id: uuid::Uuid = hist.id.parse().unwrap();
        datasets::append_batch(&ctx.db, &store, org, hist_id, &minute_rows("XAUUSD", "histdata", day_start, 1440))
            .await
            .unwrap();
        ctx.db
            .execute_unprepared(&format!(
                "INSERT INTO pipeline_items (org_id, pipeline, item, state) \
                 VALUES ({org}, 'markets.histdata_m1', 'XAUUSD/2026', 'done'), \
                        ({org}, 'markets.histdata_m1', 'CANARY/2026', 'done')"
            ))
            .await
            .unwrap();
        let old = (chrono::Utc::now() - chrono::Duration::days(3)).to_rfc3339();
        let (st, event) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({
                "type_key": "geo_event", "title": "Border clash",
                "properties": { "ref": "pit-1", "status": "unconfirmed", "known_at": old }
            })))
            .await;
        assert_eq!(st, 201, "{event}");
        let event_id = event["id"].as_str().unwrap().to_string();
        let (st, gold) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({
                "type_key": "instrument", "title": "Gold", "properties": { "ticker": "XAUUSD" }
            })))
            .await;
        assert_eq!(st, 201, "{gold}");
        let gold_id = gold["id"].as_str().unwrap().to_string();
        let create = |body: Value| {
            let api = &api;
            async move {
                let (st, r) = api.call("POST", "/api/v1/ontology/objects", Some(body)).await;
                assert_eq!(st, 201, "{r}");
                r["id"].as_str().unwrap().to_string()
            }
        };
        let link = |kind: &'static str, from: String, to: String| {
            let api = &api;
            async move {
                let (st, r) = api
                    .call("POST", "/api/v1/ontology/links", Some(json!({
                        "link_type": kind, "source_id": from, "target_id": to,
                        "valid_from": "2025-01-01T00:00:00Z"
                    })))
                    .await;
                assert_eq!(st, 201, "{r}");
                r["id"].as_i64().unwrap()
            }
        };
        // Links known before T0: an exposure and an ownership (D916).
        let iran = create(json!({ "type_key": "nation", "title": "Iran", "properties": { "code": "IR" } })).await;
        let exposure = link("exposed_to", iran.clone(), gold_id.clone()).await;
        let holding = create(json!({ "type_key": "organization", "title": "Holding" })).await;
        let sub = create(json!({ "type_key": "organization", "title": "Subsidiary" })).await;
        let owns = link("owns", holding.clone(), sub.clone()).await;
        // A prediction market bearing on gold, its price 0.4 before T0 (J).
        let pm_market = |cid: &str, title: &str, known: &str| {
            json!({ "type_key": "prediction_market", "title": title, "properties": {
                "condition_id": cid, "outcomes": "Yes,No", "tokens": format!("{}1,{}2", &cid[2..6], &cid[2..6]),
                "known_at": known } })
        };
        let fed_cid = format!("0x{}", "b".repeat(64));
        let fed = create(pm_market(&fed_cid, "Fed cut", &old)).await;
        link("bears_on", fed.clone(), gold_id.clone()).await;
        let price = |cid: &str, token: &str, at: String, p: f64| {
            let (ctx, cid, token) = (ctx.clone(), cid.to_string(), token.to_string());
            async move {
                let ts = chrono::DateTime::parse_from_rfc3339(&at).unwrap().timestamp();
                seed_prediction_prices(&ctx, org, &[(&cid, &token, ts, p)]).await;
            }
        };
        price(&fed_cid, "bbbb1", (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339(), 0.4).await;
        let (st, series) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({
                "type_key": "macro_series", "title": "CPI", "properties": { "code": "CPI" }
            })))
            .await;
        assert_eq!(st, 201, "{series}");
        let series_id = series["id"].as_str().unwrap().to_string();
        let observe = |known: String, value: f64| {
            let (db, sid) = (ctx.db.clone(), series_id.clone());
            async move {
                db.execute_unprepared(&format!(
                    "INSERT INTO market_observations (org_id, object_id, metric, period_start, period_end, known_at, value, source_ref) \
                     VALUES ({org}, '{sid}', 'value', '2026-01-01', '2026-01-31', '{known}', {value}, 'test')"
                ))
                .await
                .unwrap();
            }
        };
        observe(old.clone(), 1.0).await;
        // A public account's trade, imported before T0 (D928).
        let import_trade = |comment: &'static str, known: chrono::DateTime<chrono::Utc>| {
            let db = ctx.db.clone();
            async move {
                let trade = pnex_core::markets::accounts::Trade {
                    trade_key: format!("ticket:{comment}"),
                    // No instrument object: no link to change the other reads.
                    symbol: "EURUSD".into(),
                    buy: false,
                    lots: Some(0.1),
                    open_at: known.timestamp() - 3_600,
                    close_at: None,
                    open_price: 2_000.0,
                    close_price: None,
                    sl: None,
                    tp: None,
                    profit: None,
                    pips: None,
                    commission: None,
                    swap: None,
                    gain_pct: None,
                    magic: None,
                    comment: Some(comment.into()),
                };
                let actor = pnex_backend::services::ontology::Actor::manual(1, pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole::Owner);
                pnex_backend::services::markets::accounts::import(&db, org, &actor, "myfxbook", "777", Some("Pseudo"), None, &[trade], "test.csv", known)
                    .await
                    .unwrap();
            }
        };
        import_trade("early", chrono::Utc::now() - chrono::Duration::days(3)).await;

        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let t0 = chrono::Utc::now();
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let canary_at = (t0 + chrono::Duration::minutes(1)).to_rfc3339();

        // After T0: one canary per source.
        import_trade("CANARY", t0 + chrono::Duration::minutes(1)).await;
        datasets::append_batch(&ctx.db, &store, org, hist_id, &minute_rows("CANARY", "histdata", day_start, 30))
            .await
            .unwrap();
        datasets::append_batch(&ctx.db, &store, org, hist_id, &minute_rows("XAUUSD", "histdata", t0.timestamp_micros() - t0.timestamp_micros().rem_euclid(min), 1))
            .await
            .unwrap();
        let (st, r) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({
                "type_key": "geo_event", "title": "CANARY event",
                "properties": { "ref": "pit-2", "status": "unconfirmed", "known_at": canary_at }
            })))
            .await;
        assert_eq!(st, 201, "{r}");
        let (st, r) = api
            .call("PUT", &format!("/api/v1/ontology/objects/{event_id}"), Some(json!({
                "type_key": "geo_event", "title": "Border clash",
                "properties": { "ref": "pit-1", "status": "confirmed", "known_at": old },
                "expected_version": event["version"]
            })))
            .await;
        assert_eq!(st, 200, "{r}");
        observe(canary_at.clone(), 31415.9).await;
        // Links: closed after T0 back to 2025 (still open as known at T0),
        // written after T0 since 2025 (unknown at T0), an end renamed.
        for id in [exposure, owns] {
            let (st, r) = api
                .call("POST", &format!("/api/v1/ontology/links/{id}/close"), Some(json!({ "valid_to": "2025-06-01T00:00:00Z" })))
                .await;
            assert_eq!(st, 200, "{r}");
        }
        let canary_land = create(json!({ "type_key": "nation", "title": "CANARY land", "properties": { "code": "ZZ" } })).await;
        link("exposed_to", canary_land, gold_id.clone()).await;
        // A later price, and a market read after T0 linked "since 2025".
        price(&fed_cid, "bbbb1", canary_at.clone(), 0.31415).await;
        let canary_cid = format!("0x{}", "c".repeat(64));
        let canary_market = create(pm_market(&canary_cid, "CANARY market", &canary_at)).await;
        link("bears_on", canary_market, gold_id.clone()).await;
        let canary_co = create(json!({ "type_key": "organization", "title": "CANARY Co" })).await;
        link("owns", holding.clone(), canary_co).await;
        let (st, r) = api
            .call("PUT", &format!("/api/v1/ontology/objects/{gold_id}"), Some(json!({
                "type_key": "instrument", "title": "Gold CANARY", "properties": { "ticker": "XAUUSD" },
                "expected_version": gold["version"]
            })))
            .await;
        assert_eq!(st, 200, "{r}");

        let at = t0.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let enc = |s: &str| s.replace('+', "%2B");
        let ds = hist.id.clone();
        let (_, files_before) = api.call("GET", &format!("/api/v1/datasets/{ds}/files?as_of={}", enc(&at)), None).await;
        let n_before = files_before["count"].as_i64().unwrap();
        let (_, files_now) = api.call("GET", &format!("/api/v1/datasets/{ds}/files"), None).await;
        assert_eq!(files_now["count"].as_i64().unwrap(), n_before + 2, "both canary files are there now");

        // Every point-in-time route, read at T0.
        let reads: Vec<(&str, String, Option<Value>)> = vec![
            ("datasets_files_list", format!("/api/v1/datasets/{ds}/files?limit=500&as_of={}", enc(&at)), None),
            ("datasets_files_get", format!("/api/v1/datasets/{ds}/files/{n_before}?as_of={}", enc(&at)), None),
            ("datasets_sample", format!("/api/v1/datasets/{ds}/sample?limit=1000&as_of={}", enc(&at)), None),
            (
                "markets_bars",
                format!("/api/v1/markets/bars?instrument=XAUUSD&source=histdata&interval=1m&limit=5000&as_of={}", enc(&at)),
                None,
            ),
            ("ontology_objects_get", format!("/api/v1/ontology/objects/{event_id}?as_of={}", enc(&at)), None),
            ("ontology_objects_links", format!("/api/v1/ontology/objects/{gold_id}/links?as_of={}", enc(&at)), None),
            (
                "ontology_objects_hierarchy",
                format!("/api/v1/ontology/objects/{holding}/hierarchy?key=group&at={}", enc(&at)),
                None,
            ),
            ("ontology_objects_observations", format!("/api/v1/ontology/objects/{series_id}/observations?as_of={}", enc(&at)), None),
            (
                "ontology_query",
                "/api/v1/ontology/query".into(),
                Some(json!({ "type_key": "geo_event", "as_of": at, "limit": 500 })),
            ),
            (
                "ontology_query",
                "/api/v1/ontology/query".into(),
                Some(json!({ "ids": [gold_id], "traverse": [{ "link_type": "exposed_to", "direction": "in" }], "as_of": at })),
            ),
            (
                "analysis_chains",
                format!("/api/v1/analysis/chains?table={ds}&key=XAUUSD&source=histdata&as_of={}", enc(&at)),
                None,
            ),
            (
                "markets_prediction_features",
                format!("/api/v1/markets/prediction-features?instrument=XAUUSD&as_of={}", enc(&at)),
                None,
            ),
            ("markets_account_trades", format!("/api/v1/markets/account-trades?as_of={}", enc(&at)), None),
        ];
        let (_, t_then) = api.call("GET", &format!("/api/v1/markets/account-trades?as_of={}", enc(&at)), None).await;
        assert_eq!(t_then["count"], 1, "the trade imported before T0 is there: {t_then}");
        let later = (t0 + chrono::Duration::minutes(2)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let (_, t_now) = api.call("GET", &format!("/api/v1/markets/account-trades?platform=myfxbook&account_id=777&as_of={}", enc(&later)), None).await;
        assert_eq!(t_now["count"], 2, "both trades once the canary is known: {t_now}");
        let covered: std::collections::BTreeSet<&str> = reads.iter().map(|(id, ..)| *id).collect();
        let inventory: std::collections::BTreeSet<&str> = SEMANTICS
            .iter()
            .filter(|(_, s)| matches!(s, AsOf::PointInTime(_)))
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(covered, inventory, "every point_in_time route has its canary read");

        let t0_minute = t0.timestamp() - t0.timestamp().rem_euclid(60);
        for (id, path, body) in &reads {
            let (st, r) = api.call(if body.is_some() { "POST" } else { "GET" }, path, body.clone()).await;
            let text = r.to_string();
            match *id {
                "datasets_files_get" => assert_eq!(st, 404, "{id}: the canary file is not in the view at T0: {text}"),
                _ => assert_eq!(st, 200, "{id}: {text}"),
            }
            assert!(!text.contains("CANARY"), "{id} leaks a canary: {text}");
            assert!(!text.contains("31415.9"), "{id} leaks the canary value: {text}");
            assert!(!text.contains("\"confirmed\""), "{id} leaks the later status: {text}");
            assert!(!text.contains("0.31415"), "{id} leaks the later price: {text}");
            if *id == "markets_bars" {
                let last = r["results"].as_array().unwrap().last().unwrap()["ts"].as_str().unwrap().to_string();
                let last = chrono::DateTime::parse_from_rfc3339(&last).unwrap().timestamp();
                assert!(last < t0_minute, "{id}: the bar of T0's minute shows");
            }
        }
        let (_, obj) = api.call("GET", &format!("/api/v1/ontology/objects/{event_id}?as_of={}", enc(&at)), None).await;
        assert_eq!(obj["properties"]["status"], "unconfirmed");
        assert_eq!(obj["properties_as_of"], "exact");
        let (_, q) = api
            .call("POST", "/api/v1/ontology/query", Some(json!({ "type_key": "geo_event", "as_of": at })))
            .await;
        assert_eq!(q["count"], 1, "{q}");
        assert_eq!(q["rows"][0]["object"]["properties"]["status"], "unconfirmed");
        let (_, f) = api.call("GET", &format!("/api/v1/markets/prediction-features?instrument=XAUUSD&as_of={}", enc(&at)), None).await;
        assert_eq!(f["count"], 1, "{f}");
        assert!((f["results"][0]["features"]["probability"].as_f64().unwrap() - 0.4).abs() < 1e-9, "{f}");
        // The retro-closed links were still believed open at T0.
        let (_, l) = api.call("GET", &format!("/api/v1/ontology/objects/{gold_id}/links?as_of={}", enc(&at)), None).await;
        assert_eq!(l["count"], 2, "the exposure and the market's link: {l}");
        let only = l["results"].as_array().unwrap().iter().find(|x| x["link_type"] == "exposed_to").unwrap();
        assert_eq!(only["source"]["id"], iran.as_str(), "{l}");
        assert!(only["valid_to"].is_null(), "{l}");
        assert_eq!(only["target"]["title"], "Gold", "{l}");
        let (_, h) = api.call("GET", &format!("/api/v1/ontology/objects/{holding}/hierarchy?key=group&at={}", enc(&at)), None).await;
        assert!(h["nodes"].as_array().unwrap().iter().any(|n| n["id"] == sub.as_str()), "{h}");
        // Today's knowledge of T0 (valid_at alone): the closing and the late link count.
        let (_, l) = api.call("GET", &format!("/api/v1/ontology/objects/{gold_id}/links?valid_at={}", enc(&at)), None).await;
        let exposures: Vec<&Value> = l["results"].as_array().unwrap().iter().filter(|x| x["link_type"] == "exposed_to").collect();
        assert_eq!(exposures.len(), 1, "{l}");
        assert!(l.to_string().contains("CANARY land"), "{l}");
        // Same reading through a traversal and a hierarchy (valid_at alone).
        let (_, t) = api
            .call(
                "POST",
                "/api/v1/ontology/query",
                Some(json!({ "ids": [gold_id], "traverse": [{ "link_type": "exposed_to", "direction": "in" }], "valid_at": at })),
            )
            .await;
        assert!(t.to_string().contains("CANARY land"), "{t}");
        let (st, h) = api.call("GET", &format!("/api/v1/ontology/objects/{holding}/hierarchy?key=group&valid_at={}", enc(&at)), None).await;
        assert_eq!(st, 200, "{h}");
        assert!(h.to_string().contains("CANARY Co"), "today's knowledge holds the late link: {h}");

        // Two minutes later, every canary is there.
        let later = (t0 + chrono::Duration::minutes(2)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let (_, q) = api
            .call("POST", "/api/v1/ontology/query", Some(json!({ "type_key": "geo_event", "as_of": later })))
            .await;
        assert_eq!(q["count"], 2, "{q}");
        assert!(q.to_string().contains("\"confirmed\""), "{q}");
        let (_, o) = api.call("GET", &format!("/api/v1/ontology/objects/{series_id}/observations?as_of={}", enc(&later)), None).await;
        assert!(o.to_string().contains("31415.9"), "{o}");

        // D902: an assistant frozen at T0 reads as of T0 whatever the model
        // asks, and has no tool that reads the present or writes.
        {
            use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
            use pnex_backend::services::ai::tools::{execute, ToolDeps};
            let deps = ToolDeps {
                db: &ctx.db,
                org_id: org,
                grants: pnex_backend::services::iam::Grants::managed(&OrgMemberRole::Owner),
                prov: Default::default(),
                o2: None,
                config: None,
                app: None,
                actor: Some(pnex_backend::services::ontology::Actor::manual(1, OrgMemberRole::Owner)),
                frozen_at: Some(t0.fixed_offset()),
                caller: None,
                scope: None,
                headers: None,
            };
            let q = execute(&deps, "query_ontology", &json!({ "query": { "type_key": "geo_event", "as_of": later } }))
                .await
                .unwrap()
                .value;
            let text = q.to_string();
            assert!(!text.contains("CANARY") && !text.contains("\"confirmed\""), "{text}");
            assert!(q["as_of_note"].as_str().is_some_and(|n| n.contains("frozen")), "{q}");
            let o = execute(&deps, "get_object", &json!({ "object_id": event_id })).await.unwrap().value;
            assert_eq!(o["object"]["properties"]["status"], "unconfirmed", "{o}");
            for (tool, args) in [
                ("create_object", json!({ "type_key": "nation", "title": "X", "properties": { "code": "XX" } })),
                ("list_devices", json!({})),
            ] {
                let e = execute(&deps, tool, &args).await.unwrap_err();
                assert_eq!(e.code, Some("ai-frozen-tool"), "{tool}: {}", e.message);
            }
        }
    })
    .await;
}

/// Minute rows whose close is `price(i)` (in units of 10⁻⁸).
fn minute_rows_at(
    instrument: &str,
    start_us: i64,
    n: i64,
    price: impl Fn(i64) -> i128,
) -> arrow_array::RecordBatch {
    use pnex_core::markets::history::Kline;
    let rows: Vec<Kline> = (0..n)
        .map(|i| {
            let c = price(i);
            Kline {
                open_us: start_us + i * 60_000_000,
                open: c,
                high: c,
                low: c,
                close: c,
                volume: 100_000_000,
                quote_volume: None,
                trades: None,
            }
        })
        .collect();
    let names = vec![instrument; rows.len()];
    pnex_backend::services::markets::history::ohlcv_batch("1m", "histdata", &names, &rows).unwrap()
}

/// markets-research.md §3.14: a world event in a country a member declared exposing gold explains
/// the next 3.5 % hourly move, with its lift; nothing before the event is
/// known, nothing through a link opened later, nothing without the link.
#[tokio::test]
#[serial]
async fn price_moves_get_candidate_causal_chains() {
    with_app(|server, ctx, token| async move {
        use pnex_backend::services::datasets;
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token: token.clone(), org };
        for pack in ["markets", "world_events"] {
            let (st, r) = api.call("POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
            assert_eq!(st, 200, "{r}");
        }
        // Two days of gold minutes from 2026-01-05; +3.5 % at 2026-01-06 10:30.
        let start = chrono::DateTime::parse_from_rfc3339("2026-01-05T00:00:00Z").unwrap();
        let jump = 24 * 60 + 10 * 60 + 30;
        let u: i128 = 100_000_000;
        let store = datasets::store_of(&ctx.config).unwrap();
        let hist = datasets::create(&ctx.db, org, "histdata_m1").await.unwrap();
        let hist_id: uuid::Uuid = hist.id.parse().unwrap();
        let rows = minute_rows_at("XAUUSD", start.timestamp_micros(), 2 * 1440, |i| if i < jump { 2000 * u } else { 2070 * u });
        datasets::append_batch(&ctx.db, &store, org, hist_id, &rows).await.unwrap();

        let create = |body: Value| {
            let api = &api;
            async move {
                let (st, r) = api.call("POST", "/api/v1/ontology/objects", Some(body)).await;
                assert_eq!(st, 201, "{r}");
                r["id"].as_str().unwrap().to_string()
            }
        };
        let gold = create(json!({ "type_key": "instrument", "title": "Gold", "properties": { "ticker": "XAUUSD" } })).await;
        let iran = create(json!({ "type_key": "nation", "title": "Iran", "properties": { "code": "IR" } })).await;
        let event = create(json!({
            "type_key": "geo_event", "title": "Strike",
            "properties": { "ref": "ch-1", "kind": "attack", "country": "IR", "status": "confirmed",
                            "known_at": "2026-01-06T08:00:00Z" }
        }))
        .await;
        let chains = |as_of: &str| {
            let api = &api;
            let path = format!("/api/v1/analysis/chains?table={hist_id}&key=XAUUSD&as_of={as_of}&from=2026-01-05T00:00:00Z");
            async move {
                let (st, r) = api.call("GET", &path, None).await;
                assert_eq!(st, 200, "{r}");
                r
            }
        };
        // Without the exposure link: no path, no chain.
        assert_eq!(chains("2026-01-07T00:00:00Z").await["count"], 0);

        // A member declares that Iran exposes gold since 2025.
        let (st, r) = api
            .call("POST", "/api/v1/ontology/links", Some(json!({
                "link_type": "exposed_to", "source_id": iran, "target_id": gold,
                "valid_from": "2025-01-01T00:00:00Z"
            })))
            .await;
        assert_eq!(st, 201, "{r}");
        let link = r["id"].as_i64().unwrap();
        // Declared today "since 2025": nobody knew it in January (D913).
        assert_eq!(chains("2026-01-07T00:00:00Z").await["count"], 0, "a link declared today is unknown in January");
        // As if it had been recorded on 2025-12-01.
        ctx.db
            .execute_unprepared(&format!("UPDATE link_versions SET at = '2025-12-01T00:00:00Z' WHERE edge_id = {link}"))
            .await
            .unwrap();
        let r = chains("2026-01-07T00:00:00Z").await;
        assert_eq!(r["count"], 1, "{r}");
        let c = &r["results"][0];
        let hop = &c["hops"][0];
        assert_eq!(hop["cause"]["id"], format!("world.event:{event}"));
        assert_eq!(hop["cause"]["kind"], "world.event");
        assert_eq!(hop["cause"]["on"], iran);
        assert_eq!(hop["effect"]["kind"], "price.move");
        assert_eq!(hop["effect"]["on"], gold);
        assert_eq!(hop["distance"], 1);
        // The move is known at the close of its hour (11:00): 3 h after the event.
        assert_eq!(hop["gap"], 3 * 3_600);
        assert!(c["confidence"].as_f64().unwrap() > 0.0);
        assert!(c["lift"].as_f64().unwrap() >= 2.0, "{c}");

        // Before the move closed: nothing to explain.
        assert_eq!(chains("2026-01-06T10:59:00Z").await["count"], 0);
        // Closed today back to 2025-06: in January it was still believed open.
        let (st, r) = api
            .call("POST", &format!("/api/v1/ontology/links/{link}/close"), Some(json!({ "valid_to": "2025-06-01T00:00:00Z" })))
            .await;
        assert_eq!(st, 200, "{r}");
        assert_eq!(chains("2026-01-07T00:00:00Z").await["count"], 1, "a closing recorded later is not seen");
        // A measured disruption: transits of a strait fall 75 % below their
        // 7-day mean, known 5 h before the move, the series exposing gold.
        let strait = create(json!({
            "type_key": "macro_series", "title": "Strait transits",
            "properties": { "code": "CHOKEPOINT6", "disruption_drop_pct": 30 }
        }))
        .await;
        for d in 0..9 {
            let day = chrono::NaiveDate::from_ymd_opt(2025, 12, 29).unwrap() + chrono::Duration::days(d);
            let (value, known) = if d == 8 { (10.0, "2026-01-06T06:00:00Z".to_string()) } else { (40.0, format!("{day}T23:00:00Z")) };
            ctx.db
                .execute_unprepared(&format!(
                    "INSERT INTO market_observations (org_id, object_id, metric, period_start, period_end, known_at, value, source_ref) \
                     VALUES ({org}, '{strait}', 'n_tanker', '{day}', '{day}', '{known}', {value}, 'test')"
                ))
                .await
                .unwrap();
        }
        let (st, r) = api
            .call("POST", "/api/v1/ontology/links", Some(json!({
                "link_type": "exposed_to", "source_id": strait, "target_id": gold,
                "valid_from": "2025-01-01T00:00:00Z"
            })))
            .await;
        assert_eq!(st, 201, "{r}");
        ctx.db
            .execute_unprepared(&format!("UPDATE link_versions SET at = '2025-12-01T00:00:00Z' WHERE edge_id = {}", r["id"]))
            .await
            .unwrap();
        let r = chains("2026-01-07T00:00:00Z").await;
        let disruption = r["results"].as_array().unwrap().iter().find(|c| c["hops"][0]["cause"]["kind"] == "supply.disruption");
        let disruption = disruption.unwrap_or_else(|| panic!("a measured disruption is a cause: {r}"));
        assert_eq!(disruption["hops"][0]["cause"]["on"], strait.as_str());
        assert_eq!(disruption["hops"][0]["gap"], 5 * 3_600);
        // Before the drop was known: none.
        assert!(!chains("2026-01-06T05:00:00Z").await.to_string().contains("supply.disruption"));
        // A threshold above the move: no effect.
        let (_, obj) = api.call("GET", &format!("/api/v1/ontology/objects/{gold}"), None).await;
        let (st, r) = api
            .call("PUT", &format!("/api/v1/ontology/objects/{gold}"), Some(json!({
                "type_key": "instrument", "title": "Gold",
                "properties": { "ticker": "XAUUSD", "move_threshold_pct": 5 },
                "expected_version": obj["version"]
            })))
            .await;
        assert_eq!(st, 200, "{r}");
        assert_eq!(chains("2026-01-07T00:00:00Z").await["count"], 0, "a setting: the current threshold applies");
        // The caller's threshold comes first.
        let (_, r) = api
            .call("GET", &format!("/api/v1/analysis/chains?table={hist_id}&key=XAUUSD&as_of=2026-01-07T00:00:00Z&from=2026-01-05T00:00:00Z&threshold_pct=1.5"), None)
            .await;
        assert!(r["count"].as_i64().unwrap() > 0, "{r}");
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let (_, r) = api
            .call("GET", &format!("/api/v1/analysis/chains?table={hist_id}&key=XAUUSD&as_of={now}"), None)
            .await;
        assert_eq!(r["count"], 0, "no bars in the last 7 days");

        // R2: datasets:read alone is not enough, the chains read the ontology.
        let (_, sa) = api.call("POST", "/api/v1/iam/service-accounts", Some(json!({ "name": "bars-only" }))).await;
        let (_, role) = api
            .call("POST", "/api/v1/iam/roles", Some(json!({
                "key": "bars-only", "name": "Bars only",
                "statements": [{ "effect": "allow", "permissions": ["datasets:read"] }]
            })))
            .await;
        api.call("POST", "/api/v1/iam/assignments", Some(json!({ "service_account_id": sa["id"], "role_id": role["id"] }))).await;
        let exp = (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339();
        let (_, key) = api.call("POST", &format!("/api/v1/iam/service-accounts/{}/keys", sa["id"].as_str().unwrap()), Some(json!({ "expires_at": exp }))).await;
        let res = server
            .get(&format!("/api/v1/analysis/chains?table={hist_id}&key=XAUUSD&as_of=2026-01-07T00:00:00Z&from=2026-01-05T00:00:00Z"))
            .add_header("Authorization", format!("Bearer {}", key["secret"].as_str().unwrap()))
            .await;
        assert_eq!(res.status_code().as_u16(), 403, "{}", res.text());
        assert!(res.text().contains("ontology:read"), "{}", res.text());

        // Unknown ticker, window too wide.
        let (st, e) = api.call("GET", &format!("/api/v1/analysis/chains?table={hist_id}&key=NOPE&as_of=2026-01-07T00:00:00Z"), None).await;
        assert_eq!((st, e["errors"]["fields"]["key"].as_str()), (400, Some("unknown")), "{e}");
        let (st, e) = api
            .call("GET", &format!("/api/v1/analysis/chains?table={hist_id}&key=XAUUSD&as_of=2026-03-01T00:00:00Z&from=2026-01-01T00:00:00Z"), None)
            .await;
        assert_eq!((st, e["errors"]["fields"]["from"].as_str()), (400, Some("range:31d")), "{e}");
    })
    .await;
}

/// Appendix J (D918–D925): a followed market read from the platform's
/// public APIs (mocked), its resolution kept as dated states (proposed,
/// disputed, final), its probability an input of the model only while
/// unresolved and only as known at the instant, a model's forecast scored
/// against the market, and an early bet proposed in a case, then retained
/// as a wallet object linked to the market.
#[tokio::test]
#[serial]
async fn prediction_markets_collect_resolve_and_feed_the_model() {
    with_app(|server, ctx, token| async move {
        use axum::extract::Query;
        use pnex_backend::services::pipeline_engine::store::{run_for_org, shipped, route_for_tests, HttpTransport};
        use std::collections::HashMap;
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token: token.clone(), org };
        for pack in ["markets", "prediction_markets"] {
            let (st, r) = api.call("POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
            assert_eq!(st, 200, "{r}");
        }
        const C: &str = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        const W: &str = "0x2222222222222222222222222222222222222222";
        let now = chrono::Utc::now().timestamp();
        let hour = now - now.rem_euclid(3_600);
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let app = axum::Router::new()
            .route(
                "/markets",
                axum::routing::get(move || {
                    let n = c.fetch_add(1, Ordering::SeqCst);
                    async move {
                        let (status, closed, prices) = match n {
                            0 => ("proposed", false, ["0.6", "0.4"]),
                            1 => ("disputed", false, ["0.6", "0.4"]),
                            _ => ("resolved", true, ["0", "1"]),
                        };
                        axum::Json(json!([{
                            "conditionId": C, "slug": "fed-cut", "question": "Fed cut in December?",
                            "description": "Resolves Yes if the Fed cuts.", "resolutionSource": "federalreserve.gov",
                            "endDate": "2027-01-01T00:00:00Z", "outcomes": "[\"Yes\",\"No\"]",
                            "outcomePrices": serde_json::to_string(&prices).unwrap(),
                            "clobTokenIds": "[\"111\",\"222\"]", "volumeNum": 50000, "closed": closed,
                            "umaResolutionStatus": status
                        }]))
                    }
                }),
            )
            .route(
                "/prices-history",
                axum::routing::get(move |Query(q): Query<HashMap<String, String>>| async move {
                    let n = |k: &str| q.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
                    let (start, end) = (n("startTs"), n("endTs"));
                    // 0.30 for three days, 0.60 from ten hours ago.
                    let history: Vec<Value> = (0..=72)
                        .map(|i| hour - 72 * 3_600 + i * 3_600)
                        .filter(|t| *t >= start && *t <= end)
                        .map(|t| json!({ "t": t, "p": if t < hour - 10 * 3_600 { 0.3 } else { 0.6 } }))
                        .collect();
                    axum::Json(json!({ "history": history }))
                }),
            )
            .route(
                "/trades",
                axum::routing::get(move |Query(q): Query<HashMap<String, String>>| async move {
                    if q.get("offset").map(String::as_str) != Some("0") {
                        return axum::Json(json!([]));
                    }
                    axum::Json(json!([
                        { "proxyWallet": W, "side": "BUY", "asset": "111", "conditionId": C, "outcome": "Yes",
                          "size": 24000, "price": 0.5, "timestamp": hour - 20 * 3_600, "transactionHash": "0x01" },
                        { "proxyWallet": "0x3333333333333333333333333333333333333333", "side": "BUY", "asset": "111",
                          "conditionId": C, "outcome": "Yes", "size": 10, "price": 0.3, "timestamp": hour - 30 * 3_600,
                          "transactionHash": "0x02" }
                    ]))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for host in ["gamma-api.polymarket.com", "clob.polymarket.com", "data-api.polymarket.com"] {
            route_for_tests(host, &base);
        }
        let first_day = (chrono::Utc::now() - chrono::Duration::days(4)).date_naive().to_string();
        let (st, r) = api
            .call("PATCH", "/api/v1/ontology/packs/prediction_markets/settings",
                  Some(json!({ "values": { "market_ids": format!("{C}, not a market"), "history_from": first_day } })))
            .await;
        assert_eq!(st, 200, "{r}");
        // The daily import, run by hand; a second apart, so that each state
        // reached has its own instant.
        let import = || async {
            tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
            let r = api.run("Prediction markets").await;
            assert_eq!(r["state"], "done", "{r}");
        };
        import().await;
        let market = object_id(&ctx.db, org, "prediction_market", "condition_id", C).await.expect("market recorded");
        let store = pnex_backend::services::datasets::store_of(&ctx.config).unwrap();
        let pipeline = |key: &str| shipped().iter().find(|p| p.id() == format!("prediction_markets/{key}")).unwrap();
        // Prices are read by closed day: run as if two days later, every
        // point of the mock is in a closed day.
        let later = chrono::Utc::now() + chrono::Duration::days(2);
        let out = run_for_org(&ctx.db, &store, org, pipeline("prices"), &HttpTransport, later, None).await.unwrap();
        assert!(out.failure.is_none(), "{:?}", out.failure);
        assert!(out.written >= 70, "hourly points of both outcomes: {}", out.written);
        // Trades: the same page twice, kept once (the write's key).
        let out = run_for_org(&ctx.db, &store, org, pipeline("trades"), &HttpTransport, chrono::Utc::now(), None).await.unwrap();
        assert_eq!((out.failure.is_none(), out.written), (true, 2), "{:?}", out.failure);
        let out = run_for_org(&ctx.db, &store, org, pipeline("trades"), &HttpTransport, chrono::Utc::now(), None).await.unwrap();
        assert_eq!((out.failure.is_none(), out.written), (true, 0), "{:?}", out.failure);

        // The model's input: linked by a member, unresolved, as known now.
        let (st, gold) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({ "type_key": "instrument", "title": "Gold", "properties": { "ticker": "XAUUSD" } })))
            .await;
        assert_eq!(st, 201, "{gold}");
        let (st, r) = api
            .call("POST", "/api/v1/ontology/links", Some(json!({
                "link_type": "bears_on", "source_id": market, "target_id": gold["id"],
                "attributes": { "direction": "down" }
            })))
            .await;
        assert_eq!(st, 201, "{r}");
        let features = |as_of: String| {
            let api = &api;
            async move {
                let (st, r) = api.call("GET", &format!("/api/v1/markets/prediction-features?instrument=XAUUSD&as_of={as_of}"), None).await;
                assert_eq!(st, 200, "{r}");
                r
            }
        };
        let iso = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        // A second ahead: an instant in whole seconds may fall before the link.
        let t = || chrono::Utc::now().timestamp() + 1;
        let f = features(iso(t())).await;
        assert_eq!(f["count"], 1, "{f}");
        let x = &f["results"][0];
        assert_eq!((x["direction"].as_str(), x["outcome"].as_str()), (Some("down"), Some("Yes")), "{x}");
        assert!((x["features"]["probability"].as_f64().unwrap() - 0.6).abs() < 1e-9, "{x}");
        assert!((x["features"]["change_24h"].as_f64().unwrap() - 0.3).abs() < 1e-9, "{x}");
        assert_eq!(features(iso(now - 2 * 86_400)).await["count"], 0, "neither the market nor the link were known then");
        let (st, e) = api.call("GET", "/api/v1/markets/prediction-features?instrument=NOPE", None).await;
        assert_eq!((st, e["errors"]["fields"]["instrument"].as_str()), (400, Some("unknown")), "{e}");

        // Disputed, then final « No »: dated states, never resolved ahead of time.
        import().await;
        let disputed = t() - 1;
        assert_eq!(features(iso(disputed)).await["count"], 1, "a dispute is no resolution");
        import().await;
        let states = count(&ctx.db, format!(
            "SELECT count(*) AS n FROM objects WHERE org_id = {org} AND type_key = 'prediction_resolution' \
               AND valid_to IS NULL AND properties ->> 'condition_id' = '{C}'"
        ))
        .await;
        assert_eq!(states, 3);
        assert_eq!(features(iso(t())).await["count"], 0, "resolved: no longer an input");
        assert_eq!(features(iso(disputed)).await["count"], 1, "as known before the final state");

        // A model's forecast against the market at the decision's instant.
        ctx.db
            .execute_unprepared(&format!(
                "INSERT INTO market_decisions (id, org_id, model, model_version, instrument, source, interval, horizon_bars, \
                   as_of, probabilities, best, confidence, forecasts) VALUES ('{}', {org}, 'm', '1', 'XAUUSD', 'histdata', '1h', 4, \
                   to_timestamp({}), ARRAY[0.2, 0.5, 0.3], 'neutral', 0.5, '[{{\"market\": \"{C}\", \"outcome\": \"No\", \"probability\": 0.8}}]')",
                uuid::Uuid::new_v4(),
                hour - 3_600
            ))
            .await
            .unwrap();
        let (st, s) = api.call("GET", "/api/v1/markets/decisions/forecast-scores", None).await;
        assert_eq!(st, 200, "{s}");
        let g = &s["results"][0];
        assert_eq!((g["forecasts"].as_u64(), g["scored"].as_u64()), (Some(1), Some(1)), "{s}");
        assert!((g["brier_model"].as_f64().unwrap() - 0.04).abs() < 1e-9, "{s}");
        assert!((g["brier_market"].as_f64().unwrap() - 0.16).abs() < 1e-9, "{s}");

        // Early bet: a fresh wallet put 12 000 USDC on the market ten hours
        // before the jump. Proposed in a case, never an accusation.
        let (st, case) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({ "type_key": "case", "title": "Fed leak", "properties": { "status": "open" } })))
            .await;
        assert_eq!(st, 201, "{case}");
        let cid = case["id"].as_str().unwrap();
        let (st, r) = api.call("POST", &format!("/api/v1/cases/{cid}/attach"), Some(json!({ "object_id": market }))).await;
        assert_eq!(st, 200, "{r}");
        let window = json!({ "from": iso(hour - 2 * 86_400), "to": iso(t() + 10) });
        let (st, d) = api.call("POST", &format!("/api/v1/cases/{cid}/detect"), Some(window)).await;
        assert_eq!(st, 200, "{d}");
        assert_eq!(d["inserted"], 1, "{d}");
        let (_, list) = api.call("GET", &format!("/api/v1/cases/{cid}/proposals"), None).await;
        let p = list["results"].as_array().unwrap().iter().find(|p| p["kind"] == "early_bet").cloned().expect("early bet proposed");
        let (st, w) = api
            .call("POST", &format!("/api/v1/cases/{cid}/proposals/{}/retain", p["id"].as_str().unwrap()), Some(json!({ "title": "Early bet" })))
            .await;
        assert_eq!(st, 200, "{w}");
        let wallet = object_id(&ctx.db, org, "wallet", "address", W).await.expect("wallet object on retain");
        let (_, l) = api.call("GET", &format!("/api/v1/ontology/objects/{wallet}/links"), None).await;
        assert!(l["results"].as_array().unwrap().iter().any(|x| x["link_type"] == "traded"), "{l}");
        assert!(object_id(&ctx.db, org, "wallet", "address", "0x3333333333333333333333333333333333333333").await.is_none(), "no object per wallet");

        // Blocked hosts (France): the org's proxy, from its vault, carries
        // the calls; the host's own address is closed here.
        let (st, r) = api.call("POST", "/api/v1/secrets", Some(json!({ "name": "polymarket_proxy", "value": base }))).await;
        assert_eq!(st, 201, "{r}");
        route_for_tests("gamma-api.polymarket.com", "http://127.0.0.1:1");
        let before = calls.load(Ordering::SeqCst);
        let r = api.run("Prediction markets").await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(calls.load(Ordering::SeqCst), before + 1, "the market was read through the proxy");
    })
    .await;
}

/// Rows of the org table the prices pipeline writes (`prediction_prices`):
/// (condition id, token, instant in seconds, price), hourly.
async fn seed_prediction_prices(
    ctx: &loco_rs::app::AppContext,
    org: i64,
    rows: &[(&str, &str, i64, f64)],
) {
    use arrow_array::{
        Float64Array, Int64Array, RecordBatch, StringArray, TimestampMicrosecondArray,
    };
    use arrow_schema::{DataType, Field, Schema, TimeUnit};
    use pnex_backend::services::datasets;
    let text = |f: fn(&(&str, &str, i64, f64)) -> String| {
        Arc::new(StringArray::from(rows.iter().map(f).collect::<Vec<_>>())) as arrow_array::ArrayRef
    };
    let schema = Arc::new(Schema::new(vec![
        Field::new("condition_id", DataType::Utf8, true),
        Field::new("token", DataType::Utf8, true),
        Field::new("outcome", DataType::Utf8, true),
        Field::new("fidelity", DataType::Int64, true),
        Field::new(
            "ts",
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            true,
        ),
        Field::new("price", DataType::Float64, true),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            text(|r| r.0.to_string()),
            text(|r| r.1.to_string()),
            text(|_| "Yes".to_string()),
            Arc::new(Int64Array::from(vec![60; rows.len()])),
            Arc::new(
                TimestampMicrosecondArray::from(
                    rows.iter().map(|r| r.2 * 1_000_000).collect::<Vec<_>>(),
                )
                .with_timezone("UTC"),
            ),
            Arc::new(Float64Array::from(
                rows.iter().map(|r| r.3).collect::<Vec<_>>(),
            )),
        ],
    )
    .unwrap();
    let store = datasets::store_of(&ctx.config).unwrap();
    let id: uuid::Uuid = match datasets::create(&ctx.db, org, "prediction_prices").await {
        Ok(d) => d.id.parse().unwrap(),
        Err(_) => ctx
            .db
            .query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!(
                    "SELECT id FROM datasets WHERE org_id = {org} AND name = 'prediction_prices'"
                ),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "id")
            .unwrap(),
    };
    datasets::append_batch(&ctx.db, &store, org, id, &batch)
        .await
        .unwrap();
}

/// Public trading accounts (markets-research.md §3.16): trades stored
/// once (D927), read as known at a date (D928), an entry-timing proposal
/// around releases (D930) retained into the account object, never a link to
/// a person whatever the link type (D933), purged with the account (D932).
#[tokio::test]
#[serial]
async fn trading_accounts_import_detect_and_never_name_a_person() {
    with_app(|server, ctx, token| async move {
        use pnex_backend::services::markets::accounts;
        use pnex_backend::services::ontology::Actor;
        use pnex_core::markets::accounts::Trade;
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, token: token.clone(), org };
        for pack in ["markets", "trading_accounts", "investigation"] {
            let (st, r) = api.call("POST", &format!("/api/v1/ontology/packs/{pack}/install"), None).await;
            assert_eq!(st, 200, "{r}");
        }
        let iso = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc3339();
        let (st, gold) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({ "type_key": "instrument", "title": "Gold", "properties": { "ticker": "XAUUSD" } })))
            .await;
        assert_eq!(st, 201, "{gold}");
        let gold = gold["id"].as_str().unwrap().to_string();

        // A release, and twelve sells opened within 20 minutes of it.
        let now = chrono::Utc::now().timestamp();
        let release = now - 2 * 86_400;
        let (st, r) = api
            .call("POST", "/api/v1/time-ranges", Some(json!({
                "scope_kind": "org", "label": "Consumer Price Index", "category": "economic_release",
                "planned_start": iso(release), "planned_end": iso(release + 60)
            })))
            .await;
        assert_eq!(st, 201, "{r}");
        let trade = |i: i64| Trade {
            trade_key: format!("ticket:{i}"),
            symbol: "XAUUSD#".into(),
            buy: false,
            lots: Some(0.01),
            open_at: release - 600 + i * 60,
            close_at: Some(release + 3_600),
            open_price: 2_000.0,
            close_price: Some(1_990.0),
            sl: None,
            tp: None,
            profit: Some(10.0),
            pips: Some(100.0),
            commission: None,
            swap: None,
            gain_pct: None,
            magic: None,
            comment: None,
        };
        let trades: Vec<Trade> = (0..12).map(trade).collect();
        let actor = Actor::manual(1, pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole::Owner);
        let t_import = chrono::Utc::now();
        let r = accounts::import(&ctx.db, org, &actor, "myfxbook", "12305445", Some("Grid gold"), Some("USC"), &trades, "export.csv", t_import)
            .await
            .unwrap();
        assert_eq!((r.inserted, r.kept), (12, 0));
        // The same export again: nothing doubled, the first knowledge kept.
        let r2 = accounts::import(&ctx.db, org, &actor, "myfxbook", "12305445", None, None, &trades, "export.csv", t_import + chrono::Duration::days(1))
            .await
            .unwrap();
        assert_eq!((r2.inserted, r2.kept), (0, 12));
        assert_eq!(r2.object_id, r.object_id);
        let account = r.object_id.clone();
        let (_, acc_obj) = api.call("GET", &format!("/api/v1/ontology/objects/{account}"), None).await;
        assert_eq!(acc_obj["properties"]["currency"], "USC", "profits of a cent account: {acc_obj}");
        assert_eq!((acc_obj["properties"]["platform"].as_str(), acc_obj["properties"]["account_id"].as_str()), (Some("myfxbook"), Some("12305445")), "{acc_obj}");
        // The generic object API keeps one account per platform and id.
        let twin = json!({ "type_key": "trading_account", "title": "Twin", "properties": { "platform": "myfxbook", "account_id": "12305445" } });
        let (st, d) = api.call("POST", "/api/v1/ontology/objects", Some(twin)).await;
        assert_eq!((st, d["errors"]["fields"]["account_id"].as_str()), (400, Some("duplicate")), "{d}");

        // Point in time: absent before the import, there after, backfilled.
        let enc = |s: String| s.replace('+', "%2B");
        let (st, before) = api
            .call("GET", &format!("/api/v1/markets/account-trades?as_of={}", enc(iso(t_import.timestamp() - 60))), None)
            .await;
        assert_eq!(st, 200, "{before}");
        assert_eq!(before["count"], 0, "{before}");
        let (_, after) = api.call("GET", "/api/v1/markets/account-trades?platform=myfxbook&account_id=12305445&limit=5", None).await;
        assert_eq!(after["count"], 12, "{after}");
        assert_eq!(after["results"].as_array().unwrap().len(), 5);
        assert_eq!(after["results"][0]["backfilled"], true);
        let (st, bad) = api.call("GET", "/api/v1/markets/account-trades?platform=elsewhere&account_id=1", None).await;
        assert_eq!((st, bad["errors"]["fields"]["platform"].as_str()), (400, Some("invalid")), "{bad}");
        let (st, bad) = api.call("GET", "/api/v1/markets/account-trades?account_id=a:b", None).await;
        assert_eq!((st, bad["errors"]["fields"]["account_id"].as_str()), (400, Some("invalid")), "{bad}");

        // The route a client sends its CSV to: refused at the faulty cell,
        // stored once accepted.
        let post_csv = |csv: &'static str| {
            let req = server
                .post("/api/v1/markets/account-trades/import?platform=myfxbook&account_id=42&name=Second&source=s.csv")
                .add_header("Authorization", format!("Bearer {token}"))
                .add_header("X-Org-Id", org.to_string())
                .add_header("Content-Type", "text/csv")
                .bytes(csv.as_bytes().to_vec().into());
            async move {
                let res = req.await;
                (res.status_code().as_u16(), res.json::<Value>())
            }
        };
        let (st, e) = post_csv("symbol,side,lots,open_at,open_price\nXAUUSD,long,1,2024-01-01T00:00:00Z,2000\n").await;
        assert_eq!(st, 400, "{e}");
        assert_eq!(e["error"], "account-trades-csv-invalid", "{e}");
        assert_eq!((e["errors"]["args"]["line"].as_u64(), e["errors"]["args"]["column"].as_str()), (Some(1), Some("side")), "{e}");
        let (st, ok) = post_csv("ticket,symbol,side,lots,open_at,open_price\n9,XAUUSD,buy,1,2024-01-01T00:00:00Z,2000\n").await;
        assert_eq!(st, 200, "{ok}");
        assert_eq!(ok["inserted"], 1, "{ok}");
        // An owner who hides position sizes: no lots column at all.
        let (st, hidden) = post_csv("symbol,side,open_at,open_price,profit\nXAUUSD,sell,2024-01-02T00:00:00Z,2010,5\n").await;
        assert_eq!(st, 200, "{hidden}");
        assert_eq!(hidden["inserted"], 1, "{hidden}");

        // The import linked the account to the instrument it traded.
        let (_, l) = api.call("GET", &format!("/api/v1/ontology/objects/{account}/links"), None).await;
        let link = l["results"].as_array().unwrap().iter().find(|x| x["link_type"] == "trades").cloned().expect("trades link");
        assert_eq!(link["attributes"]["trade_count"], 12, "{link}");

        // Entry timing in a case holding the instrument: a proposal, figures only.
        let (st, case) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({ "type_key": "case", "title": "Gold entries", "properties": { "status": "open" } })))
            .await;
        assert_eq!(st, 201, "{case}");
        let cid = case["id"].as_str().unwrap();
        let (st, r) = api.call("POST", &format!("/api/v1/cases/{cid}/attach"), Some(json!({ "object_id": gold }))).await;
        assert_eq!(st, 200, "{r}");
        let window = json!({ "from": iso(release - 86_400), "to": iso(now) });
        let (st, d) = api.call("POST", &format!("/api/v1/cases/{cid}/detect"), Some(window)).await;
        assert_eq!(st, 200, "{d}");
        let (_, list) = api.call("GET", &format!("/api/v1/cases/{cid}/proposals"), None).await;
        let p = list["results"].as_array().unwrap().iter().find(|p| p["kind"] == "entry_timing").cloned().expect("entry timing proposed");
        assert_eq!(p["payload"]["figures"]["around_release"], 12, "{p}");
        let (st, w) = api
            .call("POST", &format!("/api/v1/cases/{cid}/proposals/{}/retain", p["id"].as_str().unwrap()), Some(json!({ "title": "Entries around CPI" })))
            .await;
        assert_eq!(st, 200, "{w}");
        let text = w.to_string();
        assert!(text.contains("no intention is attributed"), "{text}");

        // Never tied to a person: not by a link type a member writes, not
        // by a resource edge.
        let (st, r) = api
            .call("POST", "/api/v1/ontology/link-types", Some(json!({
                "key": "operated_by", "name": "operated by", "from_types": ["trading_account"], "to_types": ["person"]
            })))
            .await;
        assert_eq!(st, 201, "{r}");
        let (st, person) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({ "type_key": "person", "title": "Someone" })))
            .await;
        assert_eq!(st, 201, "{person}");
        let person = person["id"].as_str().unwrap();
        let (st, r) = api
            .call("POST", "/api/v1/ontology/links", Some(json!({ "link_type": "operated_by", "source_id": account, "target_id": person })))
            .await;
        assert_eq!(st, 400, "a trading account is never linked to a person: {r}");
        let (st, r) = api
            .call("POST", "/api/v1/resources/edges", Some(json!({
                "relation": "operated_by", "source_kind": "trading_account", "source_id": account,
                "target_kind": "person", "target_id": person
            })))
            .await;
        assert!(st == 400 || st == 422, "nor by a resource edge ({st}): {r}");

        // Erasing the account purges its trades (D932).
        let (st, r) = api.call("POST", &format!("/api/v1/ontology/objects/{account}/erase"), Some(json!({}))).await;
        assert_eq!(st, 200, "{r}");
        let (_, gone) = api.call("GET", "/api/v1/markets/account-trades?platform=myfxbook&account_id=12305445", None).await;
        assert_eq!(gone["count"], 0, "{gone}");
    })
    .await;
}
