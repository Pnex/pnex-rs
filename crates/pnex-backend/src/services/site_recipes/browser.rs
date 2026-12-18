//! Server browser executor (agents.md D325): plays a recipe in a
//! `chrome-headless-shell` reached over CDP (`PNEX_BROWSER_URL`, its own
//! container), one fresh browser context per run, one screenshot per step
//! with the target outlined.
//!
//! Each `open` is checked first by the guarded HTTP client (egress policy
//! R8, `robots.txt`, 2 s floor per page, redirects kept on the site, HTTP
//! status), and every navigation must stay on the site. On engines that
//! support it (Chrome), CDP `Fetch` interception also judges every request
//! of the page; Obscura ignores it and refuses internal addresses itself.
//! PDFs are fetched by the guarded HTTP client, from the site or an
//! `allow_hosts` host.
//!
//! Strict: a target not found or a false assertion stops the run at that
//! step; only `optional` steps may be missing.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use loco_rs::app::AppContext;
use pnex_core::site_recipe::{
    between, contains_loose, fill, page_call, reason, site_base, site_host, AssertSpec,
    ExtractKind, ExtractSpec, ForEachSpec, PdfSpec, Recipe, RunExtract, RunStatus, RunStep, Step,
    StepStatus, Target, TypeSpec, WaitSpec,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::cdp::Tab;
use crate::services::crawl::robots::Robots;

/// Longest step.
const STEP_TIMEOUT: Duration = Duration::from_secs(90);
/// Longest page load after an action.
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// Time a target may take to appear before it counts as missing.
const FIND_GRACE: Duration = Duration::from_secs(3);
/// Longest run.
const RUN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Pages of the site fetched at most every…
const HOST_DELAY: Duration = Duration::from_secs(2);
/// Largest PDF fetched, bytes.
const PDF_MAX: usize = 20 * 1024 * 1024;
/// Text kept per extract, chars.
const EXTRACT_MAX: usize = 200_000;
/// Viewport of the screenshots.
const VIEW_W: i64 = 1280;
const VIEW_H: i64 = 900;

fn instance() -> String {
    crate::app::prod_host()
        .map(|h| format!("https://{h}"))
        .unwrap_or_else(|| "https://pnex.io".into())
}

fn user_agent_suffix() -> String {
    format!(
        "PNEX-Crawler/{} (+{})",
        env!("CARGO_PKG_VERSION"),
        instance()
    )
}

fn http() -> &'static reqwest::Client {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    HTTP.get_or_init(|| {
        pnex_core::egress::guarded(reqwest::Client::builder())
            .redirect(pnex_core::egress::redirect_policy(5))
            .timeout(Duration::from_secs(60))
            .user_agent(user_agent_suffix())
            .build()
            .expect("reqwest client")
    })
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Same site: the recipe's host, with or without `www.`.
pub(super) fn on_site(site: &str, url: &str) -> bool {
    site_host(url).as_deref() == Some(site)
}

/// Is `host` allowed by the egress policy, its resolved addresses included.
pub(super) async fn egress_ok(host: &str) -> bool {
    let policy = pnex_core::egress::policy();
    if pnex_core::egress::check_host(host, policy).is_some() {
        return false;
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<std::net::IpAddr>().is_ok() || policy == pnex_core::egress::EgressPolicy::Open {
        return true;
    }
    match tokio::net::lookup_host((bare, 443)).await {
        // shortcut: Chrome resolves again on its own (rebinding window); the
        // browser container's network policy is the hard guard in production.
        Ok(addrs) => !pnex_core::egress::filter_addrs(addrs, policy).is_empty(),
        Err(_) => true,
    }
}

/// Shared between the request interceptor and the steps.
#[derive(Default)]
struct Guard {
    /// Last top-level page refused: (reason token, address).
    blocked: Option<(&'static str, String)>,
    /// Hosts already judged.
    hosts: HashMap<String, bool>,
    last_page: Option<Instant>,
    /// HTTP status of the last top-level page received.
    status: Option<i64>,
}

/// A failed step: reason token and diagnostic as is.
struct Fail(&'static str, Option<String>);

impl Fail {
    fn of(token: &'static str) -> Self {
        Fail(token, None)
    }
}

type StepResult = Result<StepOk, Fail>;

#[derive(Default)]
struct StepOk {
    /// Optional step whose target was missing.
    skipped: bool,
}

struct Run {
    ctx: AppContext,
    org_id: i64,
    run_id: Uuid,
    recipe: Recipe,
    params: BTreeMap<String, String>,
    site: String,
    base: String,
    allow: Vec<String>,
    page: Tab,
    guard: Arc<Mutex<Guard>>,
    robots: Arc<Robots>,
    store: Option<crate::services::artifact_store::S3Store>,
    steps: Vec<RunStep>,
    extracts: Vec<RunExtract>,
    keys: BTreeMap<String, String>,
    /// Capture taken by the step itself (click: before acting).
    pre_shot: Option<String>,
    /// Start point of a resumed run (studio).
    resume: Option<super::Resume>,
}

/// Plays a run in the background; the journal row is updated after each
/// step and at the end.
pub fn spawn(
    ctx: AppContext,
    org_id: i64,
    run_id: Uuid,
    recipe: Recipe,
    params: BTreeMap<String, String>,
    resume: Option<super::Resume>,
    fallback: bool,
) {
    tokio::spawn(play_to_end(
        ctx, org_id, run_id, recipe, params, resume, true, fallback,
    ));
}

/// Plays a run and journals its outcome (flow nodes wait for it). With
/// `fallback`, a run the site blocked (429, 403) goes on to a browser agent
/// of the org instead (D782): `Running` is answered then.
#[allow(clippy::too_many_arguments)]
pub async fn play_to_end(
    ctx: AppContext,
    org_id: i64,
    run_id: Uuid,
    recipe: Recipe,
    params: BTreeMap<String, String>,
    resume: Option<super::Resume>,
    live: bool,
    fallback: bool,
) -> RunStatus {
    let db = ctx.db.clone();
    let journal_ctx = ctx.clone();
    let outcome = tokio::time::timeout(
        RUN_TIMEOUT,
        play(ctx, org_id, run_id, recipe, params, resume, live),
    )
    .await
    .unwrap_or(Err((None, reason::TIMEOUT)));
    let (status, step, why) = match outcome {
        Ok(()) => (RunStatus::Ok, None, None),
        Err((step, why)) => (RunStatus::Failed, step, Some(why)),
    };
    if fallback
        && blocked(&db, run_id, why).await
        && super::hand_to_extension(&db, org_id, run_id).await
    {
        return RunStatus::Running;
    }
    if let Err(e) = super::finish(&db, run_id, status, step, why).await {
        tracing::error!(error = %e, run = %run_id, "site recipe run not finished");
    }
    super::journal(&journal_ctx, org_id, run_id).await;
    super::purpose::on_finished(&journal_ctx, org_id, run_id).await;
    status
}

/// The site refused the server browser: a 429, or a 403 on the failed step.
async fn blocked(db: &sea_orm::DatabaseConnection, run_id: Uuid, why: Option<&str>) -> bool {
    use sea_orm::ConnectionTrait as _;
    match why {
        Some(reason::RATE_LIMITED) => true,
        Some(reason::HTTP_STATUS) => {
            let steps: Vec<RunStep> = db
                .query_one_raw(sea_orm::Statement::from_sql_and_values(
                    sea_orm::DatabaseBackend::Postgres,
                    "SELECT steps FROM agent_runs WHERE id = $1",
                    vec![run_id.into()],
                ))
                .await
                .ok()
                .flatten()
                .and_then(|r| r.try_get::<serde_json::Value>("", "steps").ok())
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            steps
                .last()
                .and_then(|s| s.detail.as_deref())
                .is_some_and(|d| d.contains("403"))
        }
        _ => false,
    }
}

/// Longest setup call to the browser (context, page, interception).
const SETUP_TIMEOUT: Duration = Duration::from_secs(20);

/// A setup call, bounded and logged: a browser that stops answering fails
/// the run instead of holding it `running`.
async fn setup<T, E: std::fmt::Display>(
    stage: &'static str,
    call: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, (Option<u32>, &'static str)> {
    match tokio::time::timeout(SETUP_TIMEOUT, call).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => {
            tracing::warn!(stage, error = %e, "site recipe browser setup failed");
            Err((None, reason::BROWSER))
        }
        Err(_) => {
            tracing::warn!(stage, "site recipe browser setup timed out");
            Err((None, reason::BROWSER))
        }
    }
}

/// `Err((failed step, reason))`.
async fn play(
    ctx: AppContext,
    org_id: i64,
    run_id: Uuid,
    recipe: Recipe,
    params: BTreeMap<String, String>,
    resume: Option<super::Resume>,
    live: bool,
) -> Result<(), (Option<u32>, &'static str)> {
    let site = site_host(&recipe.site).unwrap_or_default();
    let base = site_base(&recipe.site).unwrap_or_default();
    let ring = crate::services::secrets::Keyring::from_config(&ctx.config).ok();
    let target =
        super::endpoints::resolve(&ctx.db, ring.as_ref(), org_id, recipe.browser.as_deref())
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "browser endpoint not resolved");
                (None, reason::BROWSER)
            })?;
    let _slot = super::endpoints::slot(&target).await;
    let (cdp, _) = super::endpoints::connect(&target).await.map_err(|e| {
        tracing::warn!(error = %e, "browser endpoint unreachable");
        (None, reason::BROWSER)
    })?;
    let page = setup("tab", Tab::open(cdp.clone())).await?;
    let result = async {
        let robots = Arc::new(fetch_robots(&base).await);
        let guard = Arc::new(Mutex::new(Guard::default()));
        setup(
            "interception",
            intercept(&page, &site, guard.clone(), robots.clone()),
        )
        .await?;
        setup(
            "viewport",
            page.call(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": VIEW_W, "height": VIEW_H, "deviceScaleFactor": 1, "mobile": false }),
            ),
        )
        .await?;
        let version = setup("user agent", cdp.call(None, "Browser.getVersion", json!({}))).await?;
        let ua = version["userAgent"].as_str().unwrap_or_default();
        setup(
            "user agent",
            page.call(
                "Emulation.setUserAgentOverride",
                json!({ "userAgent": format!(
                    "{} {}",
                    ua.replace("HeadlessChrome", "Chrome"),
                    user_agent_suffix()
                ) }),
            ),
        )
        .await?;
        Ok::<_, (Option<u32>, &'static str)>((robots, guard))
    }
    .await;
    let (robots, guard) = match result {
        Ok(v) => v,
        Err(e) => {
            page.close().await;
            return Err(e);
        }
    };
    let allow = recipe
        .allow_hosts
        .iter()
        .filter_map(|h| site_host(h))
        .collect();
    let mut run = Run {
        store: crate::services::artifact_store::S3Config::from_config(&ctx.config)
            .store()
            .ok(),
        ctx,
        org_id,
        run_id,
        recipe,
        params,
        site,
        base,
        allow,
        page,
        guard,
        robots,
        steps: Vec::new(),
        extracts: Vec::new(),
        keys: BTreeMap::new(),
        pre_shot: None,
        resume,
    };
    let frames = live.then(|| {
        tokio::spawn(live_frames(
            run.ctx.config.clone(),
            run.page.cdp.clone(),
            run.page.session.clone(),
            run_id,
        ))
    });
    let result = run.all_steps().await;
    if let Some(f) = frames {
        f.abort();
    }
    run.page.close().await;
    result
}

/// Interval of the live view frames.
const LIVE_EVERY: Duration = Duration::from_millis(1500);

/// Live view of a studio run: the viewport every [`LIVE_EVERY`] in Valkey
/// (shared by the pods, expires on its own), read by the studio while the
/// run plays. No Valkey: no live view, the step screenshots remain.
async fn live_frames(
    config: loco_rs::config::Config,
    cdp: Arc<super::cdp::Cdp>,
    session: String,
    run_id: Uuid,
) {
    use base64::Engine as _;
    use redis::AsyncCommands as _;
    let Some(mut conn) = crate::services::shared_valkey::conn(&config).await else {
        return;
    };
    let key = super::live_key(run_id);
    loop {
        tokio::time::sleep(LIVE_EVERY).await;
        // A busy engine (Obscura while it loads) just skips a frame.
        let Ok(shot) = cdp
            .call_within(
                Some(&session),
                "Page.captureScreenshot",
                json!({ "format": "jpeg", "quality": 50 }),
                Duration::from_secs(5),
            )
            .await
        else {
            continue;
        };
        let Some(bytes) = shot["data"]
            .as_str()
            .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
        else {
            continue;
        };
        let _: redis::RedisResult<()> = conn.set_ex(&key, bytes, super::LIVE_TTL_SECS).await;
    }
}

async fn fetch_robots(base: &str) -> Robots {
    let Ok(res) = http().get(format!("{base}/robots.txt")).send().await else {
        return Robots::default();
    };
    if !res.status().is_success() {
        return Robots::default();
    }
    Robots::parse(&res.text().await.unwrap_or_default())
}

/// Request guard of a page outside a run (endpoint test): egress policy,
/// pages of `site` only.
pub(super) async fn guard_page(page: &Tab, site: &str) -> Result<(), String> {
    intercept(
        page,
        site,
        Arc::new(Mutex::new(Guard::default())),
        Arc::new(Robots::default()),
    )
    .await
}

/// Judges every request of the page (see the module doc). Engines that
/// ignore `Fetch.enable` (Obscura) simply never pause a request.
async fn intercept(
    page: &Tab,
    site: &str,
    guard: Arc<Mutex<Guard>>,
    robots: Arc<Robots>,
) -> Result<(), String> {
    let mut events = page.cdp.subscribe();
    page.call(
        "Fetch.enable",
        json!({ "patterns": [
            { "urlPattern": "*" },
            // Pages paused again on their answer: their HTTP status.
            { "urlPattern": "*", "resourceType": "Document", "requestStage": "Response" }
        ] }),
    )
    .await?;
    // Weak: a strong Arc here kept the connection alive after the run, so
    // its close frame was never sent and Obscura ran out of connections.
    let weak = Arc::downgrade(&page.cdp);
    let session = page.session.clone();
    let site = site.to_string();
    let main_frame = page.target.clone();
    tokio::spawn(async move {
        loop {
            let ev = match events.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            if ev.method != "Fetch.requestPaused" || ev.session.as_deref() != Some(session.as_str())
            {
                continue;
            }
            let Some(cdp) = weak.upgrade() else { break };
            let id = ev.params["requestId"].clone();
            // Only the tab's own page is a navigation: embedded frames
            // (videos, maps, widgets) pass the egress policy alone.
            let top = ev.params["resourceType"].as_str() == Some("Document")
                && ev.params["frameId"].as_str() == Some(main_frame.as_str());
            if let Some(code) = ev.params["responseStatusCode"].as_i64() {
                if top {
                    guard.lock().expect("guard").status = Some(code);
                }
                let _ = cdp
                    .call(
                        Some(&session),
                        "Fetch.continueRequest",
                        json!({ "requestId": id }),
                    )
                    .await;
                continue;
            }
            let url = ev.params["request"]["url"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let refused = judge(&url, top, &site, &guard, &robots).await;
            let sent = match refused {
                None => {
                    cdp.call(
                        Some(&session),
                        "Fetch.continueRequest",
                        json!({ "requestId": id }),
                    )
                    .await
                }
                Some(_) => {
                    cdp.call(
                        Some(&session),
                        "Fetch.failRequest",
                        json!({ "requestId": id, "errorReason": "BlockedByClient" }),
                    )
                    .await
                }
            };
            if sent.is_err() {
                break;
            }
        }
    });
    Ok(())
}

/// `Some(reason)` when the request must not leave. `document`: the tab's
/// own page (main frame), the only request held to the site and robots.
async fn judge(
    url: &str,
    document: bool,
    site: &str,
    guard: &Mutex<Guard>,
    robots: &Robots,
) -> Option<&'static str> {
    let Ok(u) = reqwest::Url::parse(url) else {
        return Some(reason::EGRESS);
    };
    if !matches!(u.scheme(), "http" | "https") {
        return (!matches!(u.scheme(), "data" | "blob" | "about")).then_some(reason::EGRESS);
    }
    let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    let known = guard.lock().expect("guard").hosts.get(&host).copied();
    let allowed = match known {
        Some(ok) => ok,
        None => {
            let ok = egress_ok(&host).await;
            guard.lock().expect("guard").hosts.insert(host.clone(), ok);
            ok
        }
    };
    let refuse = |why: &'static str| {
        if document {
            guard.lock().expect("guard").blocked = Some((why, url.to_string()));
        }
        Some(why)
    };
    if !allowed {
        return refuse(reason::EGRESS);
    }
    if !document {
        return None;
    }
    if !on_site(site, url) {
        return refuse(reason::OFF_SITE);
    }
    if !robots.allows(u.path()) {
        return refuse(reason::ROBOTS);
    }
    // Pages of the site 2 s apart at least (D307 floor).
    let wait = {
        let mut g = guard.lock().expect("guard");
        let now = Instant::now();
        let at = g.last_page.map_or(now, |t| (t + HOST_DELAY).max(now));
        g.last_page = Some(at);
        at - now
    };
    tokio::time::sleep(wait).await;
    None
}

// ───────────────────────────── page helpers ─────────────────────────────

/// Finds the target, outlines it and brings it into view. Text matches
/// ignore case, accents and spacing; the innermost visible match wins.
impl Run {
    async fn eval<T: serde::de::DeserializeOwned>(&self, js: String) -> Option<T> {
        self.eval_within(js, Duration::from_secs(10)).await
    }

    /// An evaluation sent while some engines (Obscura) load a page gets no
    /// answer: never wait for it longer than `limit`.
    async fn eval_within<T: serde::de::DeserializeOwned>(
        &self,
        js: String,
        limit: Duration,
    ) -> Option<T> {
        let v = self.page.eval(&js, limit).await.ok()?;
        serde_json::from_value(v).ok()
    }

    /// Finds a target, giving late elements (cookie banners, scripts that
    /// render after load) up to [`FIND_GRACE`] to appear.
    async fn find(&self, spec: serde_json::Value) -> (u64, Option<String>) {
        let until = Instant::now() + FIND_GRACE;
        loop {
            let out: serde_json::Value = self
                .eval(page_call("pnexFind", std::slice::from_ref(&spec)))
                .await
                .unwrap_or_default();
            let found = out["found"].as_u64().unwrap_or(0);
            if found > 0 || Instant::now() >= until {
                return (found, out["href"].as_str().map(str::to_string));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn text(&self) -> String {
        self.eval("document.body ? document.body.innerText : ''".into())
            .await
            .unwrap_or_default()
    }

    async fn url(&self) -> String {
        self.page.url().await
    }

    /// Waits for the page after an action that may navigate: it is ready
    /// once it answers with a `readyState` past `loading`. Some engines
    /// (Obscura) do not answer at all while they load a page: silence means
    /// loading, and a click that does not navigate answers at once.
    async fn wait_loaded(&self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let until = Instant::now() + LOAD_TIMEOUT;
        while Instant::now() < until {
            let state: Option<String> = self
                .eval_within("document.readyState".into(), Duration::from_secs(2))
                .await;
            if state.is_some_and(|s| s != "loading") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    /// A page refused by the interceptor, or an HTTP error of the page.
    async fn page_failure(&self) -> Option<Fail> {
        let (blocked, status) = {
            let mut g = self.guard.lock().expect("guard");
            (g.blocked.take(), g.status.take())
        };
        if let Some((why, url)) = blocked {
            return Some(Fail(why, Some(url)));
        }
        match status.unwrap_or(0) {
            429 => Some(Fail(reason::RATE_LIMITED, Some("HTTP 429".into()))),
            s if s >= 400 => Some(Fail(reason::HTTP_STATUS, Some(format!("HTTP {s}")))),
            _ => None,
        }
    }

    fn fill(&self, s: &str) -> String {
        fill(s, &self.params)
    }

    fn target_spec(&self, t: &Target) -> serde_json::Value {
        let f = |o: &Option<String>| o.as_deref().map(|s| self.fill(s));
        json!({
            "text": f(&t.text),
            "text_contains": f(&t.text_contains),
            "selector": f(&t.selector),
            "role": f(&t.role),
            "name": f(&t.name),
        })
    }

    async fn screenshot(&mut self, index: usize) -> Option<String> {
        let shot = self.page.screenshot().await.ok()?;
        let file = format!("step-{index}.jpg");
        self.put(&file, shot).await.then_some(file)
    }

    async fn put(&mut self, file: &str, bytes: Vec<u8>) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        // Pruned with the rule's `captures` retention (D268, prune_files).
        let key = format!("org_{}/site_recipes/{}/{file}", self.org_id, self.run_id);
        match store.put_bytes(&key, Bytes::from(bytes)).await {
            Ok(()) => {
                self.keys.insert(file.to_string(), key);
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "site recipe file not stored");
                false
            }
        }
    }

    async fn all_steps(&mut self) -> Result<(), (Option<u32>, &'static str)> {
        for p in &self.recipe.params {
            if !self.params.contains_key(p) {
                return Err((None, reason::PARAM_MISSING));
            }
        }
        let steps = self.recipe.steps.clone();
        let mut first = 0;
        if let Some(r) = self.resume.take() {
            first = r.step;
            self.steps = r.steps;
            self.extracts = r.extracts;
            let started = Instant::now();
            let outcome = tokio::time::timeout(STEP_TIMEOUT, self.open(&r.url))
                .await
                .unwrap_or(Err(Fail::of(reason::TIMEOUT)));
            if let Err(Fail(w, detail)) = outcome {
                // The way back to the resume page failed: shown as an open.
                let shot = self.screenshot(first).await;
                self.steps.push(RunStep {
                    index: first as u32,
                    action: "open".into(),
                    label: r.url,
                    status: StepStatus::Failed,
                    reason: Some(w.to_string()),
                    detail,
                    url: self.url().await,
                    ms: started.elapsed().as_millis() as u64,
                    screenshot: shot,
                });
                self.save().await;
                return Err((Some(first as u32), w));
            }
            self.save().await;
        }
        for (i, step) in steps.iter().enumerate().skip(first) {
            let started = Instant::now();
            // A loop bounds each of its own steps; the run bounds the loop.
            let limit = match step {
                Step::ForEach(_) => RUN_TIMEOUT,
                _ => STEP_TIMEOUT,
            };
            let outcome = tokio::time::timeout(limit, self.step(i, step))
                .await
                .unwrap_or(Err(Fail::of(reason::TIMEOUT)));
            let shot = match self.pre_shot.take() {
                Some(s) => Some(s),
                None => self.screenshot(i).await,
            };
            let (status, why, detail) = match &outcome {
                Ok(o) if o.skipped => (StepStatus::Skipped, Some(reason::TARGET_NOT_FOUND), None),
                Ok(_) => (StepStatus::Ok, None, None),
                Err(Fail(w, d)) => (StepStatus::Failed, Some(*w), d.clone()),
            };
            self.steps.push(RunStep {
                index: i as u32,
                action: step.action().into(),
                label: self.fill(&step.label()),
                status,
                reason: why.map(str::to_string),
                detail,
                url: self.url().await,
                ms: started.elapsed().as_millis() as u64,
                screenshot: shot,
            });
            self.save().await;
            if let Err(Fail(w, _)) = outcome {
                return Err((Some(i as u32), w));
            }
        }
        Ok(())
    }

    async fn save(&self) {
        if let Err(e) = super::save_progress(
            &self.ctx.db,
            self.run_id,
            &self.steps,
            &self.extracts,
            &self.keys,
        )
        .await
        {
            tracing::warn!(error = %e, "site recipe progress not saved");
        }
    }

    async fn step(&mut self, i: usize, step: &Step) -> StepResult {
        match step {
            Step::Open(path) => self.open(path).await,
            Step::Click(t) => self.click(t).await,
            Step::Scroll(to) => self.scroll(to).await,
            Step::Wait(w) => self.wait(w).await,
            Step::FollowPdf(p) => self.follow_pdf(i, p).await,
            Step::Extract(e) => self.extract(i, e).await,
            Step::Assert(a) => self.assert(a).await,
            Step::Type(t) => self.type_text(t).await,
            Step::Press(k) => self.press(k).await,
            // Boxed: a loop plays steps, and an inline future would carry
            // a whole step inside every step.
            Step::ForEach(f) => Box::pin(self.for_each(i, f)).await,
        }
    }

    /// Types into a search field (D789); anything else is refused by the
    /// page side.
    async fn type_text(&mut self, t: &TypeSpec) -> StepResult {
        let f = |o: &Option<String>| o.as_deref().map(|s| self.fill(s));
        let spec =
            json!({ "text": self.fill(&t.text), "selector": f(&t.selector), "role": f(&t.role) });
        let out: serde_json::Value = self
            .eval(page_call("pnexType", &[spec]))
            .await
            .unwrap_or_default();
        if out["ok"].as_bool() == Some(true) {
            return Ok(StepOk::default());
        }
        match out["reason"].as_str() {
            Some(reason::NOT_A_SEARCH_FIELD) => Err(Fail::of(reason::NOT_A_SEARCH_FIELD)),
            _ if t.optional => Ok(StepOk { skipped: true }),
            _ => Err(Fail::of(reason::TARGET_NOT_FOUND)),
        }
    }

    /// One key on the focused field; Enter may navigate.
    async fn press(&mut self, key: &str) -> StepResult {
        self.guard.lock().expect("guard").status = None;
        let _: Option<bool> = self.eval(page_call("pnexPress", &[json!(key)])).await;
        self.wait_loaded().await;
        if let Some(f) = self.page_failure().await {
            return Err(f);
        }
        self.still_on_site().await
    }

    /// Opens each link of a cards extract and plays the sub-steps on it
    /// (D790); their extracts are named `<as>.<n>`. Each sub-step is a row
    /// of the journal, labelled with its link number.
    async fn for_each(&mut self, i: usize, f: &ForEachSpec) -> StepResult {
        let links: Vec<String> = self
            .extracts
            .iter()
            .find(|e| e.name == f.from)
            .map(|e| {
                e.cards
                    .iter()
                    .filter_map(|c| c.get(&f.link).filter(|l| !l.is_empty()).cloned())
                    .collect()
            })
            .unwrap_or_default();
        let max = f.max.unwrap_or(pnex_core::site_recipe::FOR_EACH_MAX) as usize;
        for (n, link) in links.into_iter().take(max).enumerate() {
            let n = n + 1;
            if !on_site(&self.site, &link) {
                return Err(Fail(reason::OFF_SITE, Some(link)));
            }
            let opened = tokio::time::timeout(STEP_TIMEOUT, self.open(&link))
                .await
                .unwrap_or(Err(Fail::of(reason::TIMEOUT)));
            opened?;
            for (j, sub) in f.steps.iter().enumerate() {
                let sub = sub.numbered(j, n);
                let started = Instant::now();
                let outcome = tokio::time::timeout(STEP_TIMEOUT, Box::pin(self.step(j, &sub)))
                    .await
                    .unwrap_or(Err(Fail::of(reason::TIMEOUT)));
                let (status, why, detail) = match &outcome {
                    Ok(o) if o.skipped => {
                        (StepStatus::Skipped, Some(reason::TARGET_NOT_FOUND), None)
                    }
                    Ok(_) => (StepStatus::Ok, None, None),
                    Err(Fail(w, d)) => (StepStatus::Failed, Some(*w), d.clone()),
                };
                self.steps.push(RunStep {
                    index: i as u32,
                    action: sub.action().into(),
                    label: format!("{n} · {}", self.fill(&sub.label())),
                    status,
                    reason: why.map(str::to_string),
                    detail,
                    url: self.url().await,
                    ms: started.elapsed().as_millis() as u64,
                    screenshot: None,
                });
                self.save().await;
                outcome?;
            }
        }
        Ok(StepOk::default())
    }

    async fn open(&mut self, path: &str) -> StepResult {
        let path = self.fill(path);
        let Ok(url) = reqwest::Url::parse(&self.base).and_then(|b| b.join(&path)) else {
            return Err(Fail(reason::OFF_SITE, Some(path)));
        };
        if !on_site(&self.site, url.as_str()) {
            return Err(Fail(reason::OFF_SITE, Some(url.to_string())));
        }
        self.preflight(&url).await?;
        self.guard.lock().expect("guard").status = None;
        // Navigation through the page, not `Page.navigate`: some engines
        // waits for a load event some engines (Obscura) never send.
        let target = serde_json::to_string(url.as_str()).unwrap_or_default();
        let _: Option<bool> = self
            .eval(format!(
                "(setTimeout(() => {{ location.href = {target}; }}, 0), true)"
            ))
            .await;
        self.wait_loaded().await;
        if let Some(f) = self.page_failure().await {
            return Err(f);
        }
        self.still_on_site().await
    }

    /// Checks a page before the browser opens it, with the guarded client:
    /// egress policy, `robots.txt`, the 2 s floor, redirects kept on the
    /// site, and its HTTP status. Engines that do not report statuses nor
    /// let requests be intercepted over CDP (Obscura) rely on this.
    async fn preflight(&self, url: &reqwest::Url) -> Result<(), Fail> {
        if !self.robots.allows(url.path()) {
            return Err(Fail(reason::ROBOTS, Some(url.to_string())));
        }
        let wait = {
            let mut g = self.guard.lock().expect("guard");
            let now = Instant::now();
            let at = g.last_page.map_or(now, |t| (t + HOST_DELAY).max(now));
            g.last_page = Some(at);
            at - now
        };
        tokio::time::sleep(wait).await;
        let res = http()
            .get(url.clone())
            .send()
            .await
            .map_err(|e| Fail(reason::EGRESS, Some(e.to_string())))?;
        if !on_site(&self.site, res.url().as_str()) {
            return Err(Fail(reason::OFF_SITE, Some(res.url().to_string())));
        }
        match res.status().as_u16() {
            429 => Err(Fail(reason::RATE_LIMITED, Some("HTTP 429".into()))),
            s if s >= 400 => Err(Fail(reason::HTTP_STATUS, Some(format!("HTTP {s}")))),
            _ => Ok(()),
        }
    }

    /// A navigation that left the site stops the run.
    async fn still_on_site(&self) -> StepResult {
        let now = self.url().await;
        if now.is_empty() || now.starts_with("about:") || on_site(&self.site, &now) {
            Ok(StepOk::default())
        } else {
            Err(Fail(reason::OFF_SITE, Some(now)))
        }
    }

    async fn click(&mut self, t: &Target) -> StepResult {
        let (found, _) = self.find(self.target_spec(t)).await;
        if found == 0 {
            return if t.optional {
                Ok(StepOk { skipped: true })
            } else {
                Err(Fail::of(reason::TARGET_NOT_FOUND))
            };
        }
        // The step keeps the capture of the outlined target: where it clicks.
        self.pre_shot = self.screenshot(self.steps.len()).await;
        self.guard.lock().expect("guard").status = None;
        let _: Option<bool> = self.eval(page_call("pnexClick", &[])).await;
        self.wait_loaded().await;
        if let Some(f) = self.page_failure().await {
            return Err(f);
        }
        // shortcut: the status of a page reached by a click is unknown on
        // engines without CDP interception (Obscura); the next check fails
        // instead. Preflight the new address if that proves too vague.
        self.still_on_site().await?;
        if let Ok(u) = reqwest::Url::parse(&self.url().await) {
            if !self.robots.allows(u.path()) {
                return Err(Fail(reason::ROBOTS, Some(u.to_string())));
            }
        }
        Ok(StepOk::default())
    }

    async fn scroll(&mut self, to: &str) -> StepResult {
        let to = self.fill(to);
        if to.trim() == "bottom" {
            let _: Option<bool> = self
                .eval("(window.scrollTo(0, document.body.scrollHeight), true)".into())
                .await;
        } else if self.find(json!({ "selector": to })).await.0 == 0 {
            return Err(Fail::of(reason::TARGET_NOT_FOUND));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        Ok(StepOk::default())
    }

    async fn wait(&mut self, w: &WaitSpec) -> StepResult {
        if let Some(ms) = w.ms {
            tokio::time::sleep(Duration::from_millis(ms.into())).await;
            return Ok(StepOk::default());
        }
        let want = self.fill(w.text.as_deref().unwrap_or_default());
        let until = Instant::now() + Duration::from_millis(w.timeout_ms.unwrap_or(10_000).into());
        while Instant::now() < until {
            if contains_loose(&self.text().await, &want) {
                return Ok(StepOk::default());
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        if w.optional {
            Ok(StepOk { skipped: true })
        } else {
            Err(Fail::of(reason::TIMEOUT))
        }
    }

    async fn follow_pdf(&mut self, i: usize, p: &PdfSpec) -> StepResult {
        let spec = json!({
            "link_text_contains": p.link_text_contains.as_deref().map(|s| self.fill(s)),
            "href_contains": p.href_contains.as_deref().map(|s| self.fill(s)),
        });
        let (found, href) = self.find(spec).await;
        let Some(href) = href.filter(|_| found > 0) else {
            return if p.optional {
                Ok(StepOk { skipped: true })
            } else {
                Err(Fail::of(reason::TARGET_NOT_FOUND))
            };
        };
        let host = site_host(&href).unwrap_or_default();
        if host != self.site && !self.allow.contains(&host) {
            return Err(Fail(reason::OFF_SITE, Some(href)));
        }
        let Ok(u) = reqwest::Url::parse(&href) else {
            return Err(Fail(reason::OFF_SITE, Some(href)));
        };
        if host == self.site && !self.robots.allows(u.path()) {
            return Err(Fail(reason::ROBOTS, Some(href)));
        }
        let res = http()
            .get(u.clone())
            .send()
            .await
            .map_err(|e| Fail(reason::EGRESS, Some(e.to_string())))?;
        let status = res.status().as_u16();
        if status == 429 {
            return Err(Fail(reason::RATE_LIMITED, Some("HTTP 429".into())));
        }
        if status >= 400 {
            return Err(Fail(reason::HTTP_STATUS, Some(format!("HTTP {status}"))));
        }
        let final_host = site_host(res.url().as_str()).unwrap_or_default();
        if final_host != self.site && !self.allow.contains(&final_host) {
            return Err(Fail(reason::OFF_SITE, Some(res.url().to_string())));
        }
        if res.content_length().is_some_and(|n| n as usize > PDF_MAX) {
            return Err(Fail::of(reason::TOO_LARGE));
        }
        let mut res = res;
        let mut body = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| Fail(reason::HTTP_STATUS, Some(e.to_string())))?
        {
            if body.len() + chunk.len() > PDF_MAX {
                return Err(Fail::of(reason::TOO_LARGE));
            }
            body.extend_from_slice(&chunk);
        }
        if !body.starts_with(b"%PDF") {
            return Err(Fail(reason::NOT_A_PDF, Some(href)));
        }
        let sha = sha256_hex(&body);
        let bytes = body.len() as u64;
        let text = pdf_text(body.clone()).await;
        let file = format!("pdf-{i}.pdf");
        let stored = self.put(&file, body).await;
        let name = p.name.clone().unwrap_or_else(|| format!("pdf-{i}"));
        self.push_extract(RunExtract {
            name,
            kind: ExtractKind::Pdf,
            chars: text.chars().count() as u64,
            text: text.chars().take(EXTRACT_MAX).collect(),
            sha256: sha,
            from: Some(href),
            title: self.title().await,
            file: stored.then_some(file),
            bytes: Some(bytes),
            cards: Vec::new(),
        });
        Ok(StepOk::default())
    }

    async fn title(&self) -> Option<String> {
        self.eval::<String>("document.title || ''".into())
            .await
            .filter(|t| !t.trim().is_empty())
    }

    fn push_extract(&mut self, e: RunExtract) {
        self.extracts.retain(|o| o.name != e.name);
        self.extracts.push(e);
    }

    async fn extract(&mut self, i: usize, e: &ExtractSpec) -> StepResult {
        if let Some(c) = &e.cards {
            let spec = json!({
                "selector": self.fill(&c.selector),
                "fields": c.fields,
                "max": c.max.unwrap_or(pnex_core::site_recipe::CARDS_MAX),
            });
            let out: serde_json::Value = self
                .eval(page_call("pnexCards", &[spec]))
                .await
                .unwrap_or_default();
            let cards: Vec<BTreeMap<String, String>> =
                serde_json::from_value(out["cards"].clone()).unwrap_or_default();
            if cards.is_empty() {
                return if e.optional {
                    Ok(StepOk { skipped: true })
                } else {
                    Err(Fail::of(reason::TARGET_NOT_FOUND))
                };
            }
            let text = serde_json::to_string(&cards).unwrap_or_default();
            self.push_extract(RunExtract {
                name: e.name.clone().unwrap_or_else(|| format!("extract-{i}")),
                kind: ExtractKind::Cards,
                chars: text.chars().count() as u64,
                sha256: sha256_hex(text.as_bytes()),
                text: text.chars().take(EXTRACT_MAX).collect(),
                from: Some(self.url().await),
                title: self.title().await,
                file: None,
                bytes: None,
                cards,
            });
            return Ok(StepOk::default());
        }
        let text = if let Some(sel) = &e.selector {
            let (found, _) = self.find(json!({ "selector": self.fill(sel) })).await;
            if found == 0 {
                return if e.optional {
                    Ok(StepOk { skipped: true })
                } else {
                    Err(Fail::of(reason::TARGET_NOT_FOUND))
                };
            }
            self.eval::<String>(page_call("pnexSelectorText", &[json!(self.fill(sel))]))
                .await
                .unwrap_or_default()
        } else if let Some([a, b]) = &e.between {
            match between(&self.text().await, &self.fill(a), &self.fill(b)) {
                Some(t) => t,
                None if e.optional => return Ok(StepOk { skipped: true }),
                None => return Err(Fail::of(reason::TARGET_NOT_FOUND)),
            }
        } else {
            self.text().await
        };
        let name = e.name.clone().unwrap_or_else(|| format!("extract-{i}"));
        self.push_extract(RunExtract {
            name,
            kind: ExtractKind::Text,
            chars: text.chars().count() as u64,
            sha256: sha256_hex(text.as_bytes()),
            text: text.chars().take(EXTRACT_MAX).collect(),
            from: Some(self.url().await),
            title: self.title().await,
            file: None,
            bytes: None,
            cards: Vec::new(),
        });
        Ok(StepOk::default())
    }

    async fn assert(&mut self, a: &AssertSpec) -> StepResult {
        let ok = if let Some(t) = &a.page_contains {
            contains_loose(&self.text().await, &self.fill(t))
        } else if let Some(n) = &a.not_empty {
            self.extracts
                .iter()
                .any(|e| &e.name == n && !e.text.trim().is_empty())
        } else if let Some(c) = &a.count_min {
            let n: u64 = self
                .eval(page_call("pnexCount", &[json!(self.fill(&c.selector))]))
                .await
                .unwrap_or(0);
            n >= u64::from(c.min)
        } else if let Some(u) = &a.url_contains {
            self.url().await.contains(&self.fill(u))
        } else {
            false
        };
        if ok {
            Ok(StepOk::default())
        } else {
            Err(Fail::of(reason::ASSERT_FAILED))
        }
    }
}

/// Text of a PDF (empty when unreadable or scanned).
async fn pdf_text(bytes: Vec<u8>) -> String {
    use pnex_core::doc_extract::{self, DocFormat, Limits};
    let job = tokio::task::spawn_blocking(move || {
        doc_extract::extract(DocFormat::Pdf, &bytes, &Limits::default())
    });
    match tokio::time::timeout(Duration::from_secs(60), job).await {
        Ok(Ok(Ok(doc))) => doc
            .sections
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The interception task must not keep the connection open once the
    /// run drops its tab: Obscura counts every open one against
    /// `--max-connections` (all 16 taken after 16 runs, 2026-12-06).
    #[tokio::test]
    async fn a_dropped_tab_closes_its_connection_despite_interception() {
        use super::super::cdp::Cdp;
        use futures_util::{SinkExt, StreamExt};
        use serde_json::Value;
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let browser = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                let Message::Text(text) = msg else {
                    return Some(msg);
                };
                let id = serde_json::from_str::<Value>(&text).unwrap()["id"].clone();
                let answer = json!({ "id": id, "result": {
                    "browserContextId": "c", "targetId": "t", "sessionId": "s" } });
                ws.send(Message::Text(answer.to_string().into()))
                    .await
                    .unwrap();
            }
            None
        });
        let cdp = Cdp::connect(&format!("ws://{addr}/devtools/browser/x"), None)
            .await
            .unwrap();
        let tab = Tab::open(cdp).await.unwrap();
        intercept(
            &tab,
            "example.com",
            Arc::default(),
            Arc::new(Robots::default()),
        )
        .await
        .unwrap();
        tab.close().await;
        drop(tab);
        let got = tokio::time::timeout(Duration::from_secs(5), browser)
            .await
            .expect("connection left open")
            .unwrap();
        assert!(matches!(got, Some(Message::Close(_))), "{got:?}");
    }

    /// Live probe of a CDP endpoint: `PNEX_BROWSER_URL=http://127.0.0.1:9222
    /// cargo test -p pnex-backend browser_probe -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "needs a running browser"]
    async fn browser_probe() {
        let target = super::super::endpoints::resolve_platform_for_tests();
        let report = super::super::endpoints::test(&target).await;
        eprintln!("probe: {report:?}");
        assert!(report.ok, "endpoint test failed");
        let (cdp, _) = super::super::endpoints::connect(&target)
            .await
            .expect("connect");
        let tab = Tab::open(cdp).await.expect("tab");
        let guard = Arc::new(Mutex::new(Guard::default()));
        intercept(
            &tab,
            "example.com",
            guard.clone(),
            Arc::new(Robots::default()),
        )
        .await
        .expect("interception");
        tab.eval(
            "(location.href = 'https://example.com/missing-404', true)",
            Duration::from_secs(5),
        )
        .await
        .expect("eval");
        tokio::time::sleep(Duration::from_secs(3)).await;
        eprintln!(
            "probe: url {} status {:?}",
            tab.url().await,
            guard.lock().unwrap().status
        );
        let text = tab
            .eval("document.body.innerText", Duration::from_secs(5))
            .await
            .expect("text");
        eprintln!(
            "probe: text {:?}",
            text.as_str()
                .map(|t| t.chars().take(50).collect::<String>())
        );
        assert!(!tab.screenshot().await.expect("screenshot").is_empty());
        tab.close().await;
    }

    /// The page side of a rule (D789, D790) in a real browser: typed into a
    /// search field only, submitted by Enter, the result cards read.
    /// `PNEX_RULE_HOST` is the address the browser reaches this machine at
    /// (the Docker network gateway for the compose browser):
    /// `PNEX_RULE_HOST=172.18.0.1 cargo test -p pnex-backend --lib page_side -- --ignored`.
    #[tokio::test]
    #[ignore = "needs a running browser"]
    async fn page_side_types_a_search_and_reads_its_cards() {
        use axum::{extract::Query, response::Html, routing::get, Router};
        let home = Html(
            "<form role=search action=/results><input name=q aria-label=Search></form>\
             <form><input id=user><input type=password id=pw></form>",
        );
        let results = |Query(q): Query<HashMap<String, String>>| async move {
            let q = q.get("q").cloned().unwrap_or_default();
            Html(format!(
                "<h1>{q}</h1><ul><li class=result><span class=name>Jane Doe</span>\
                 <a href=/in/jane>profile</a></li><li class=result><span class=name>John Roe</span>\
                 <a href=/in/john>profile</a></li><li class=other>ad</li></ul>"
            ))
        };
        let app = Router::new()
            .route("/", get(move || async move { home }))
            .route("/results", get(results));
        let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let host = std::env::var("PNEX_RULE_HOST").unwrap_or_else(|_| "127.0.0.1".into());
        let base = format!("http://{host}:{port}");

        let target = super::super::endpoints::resolve_platform_for_tests();
        let (cdp, _) = super::super::endpoints::connect(&target)
            .await
            .expect("connect");
        let tab = Tab::open(cdp).await.expect("tab");
        let t = Duration::from_secs(5);
        let go = format!("(location.href = {}, true)", json!(format!("{base}/")));
        tab.eval(&go, t).await.expect("open");
        tokio::time::sleep(Duration::from_millis(800)).await;

        let typed = tab
            .eval(
                &page_call("pnexType", &[json!({"selector": "#user", "text": "x"})]),
                t,
            )
            .await
            .unwrap();
        assert_eq!(
            typed["reason"], "not-a-search-field",
            "a login form is never filled"
        );
        let typed = tab
            .eval(&page_call("pnexType", &[json!({"text": "jane doe"})]), t)
            .await
            .unwrap();
        assert_eq!(typed["ok"], true, "{typed}");
        tab.eval(&page_call("pnexPress", &[json!("Enter")]), t)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(
            tab.url().await.contains("q=jane+doe"),
            "{}",
            tab.url().await
        );

        let spec = json!({"selector": "li.result", "max": 5, "fields": {
            "name": {"selector": ".name"}, "link": {"selector": "a", "attr": "href"}}});
        let out = tab.eval(&page_call("pnexCards", &[spec]), t).await.unwrap();
        let cards = out["cards"].as_array().cloned().unwrap_or_default();
        assert_eq!(cards.len(), 2, "{out}");
        assert_eq!(cards[0]["name"], "Jane Doe");
        assert_eq!(cards[1]["link"], format!("{base}/in/john"));
        let n = tab
            .eval(&page_call("pnexCount", &[json!("li")]), t)
            .await
            .unwrap();
        assert_eq!(n, 3);
        tab.close().await;
    }

    #[test]
    fn only_the_recipe_site_is_on_site() {
        assert!(on_site("la-strat.fr", "https://www.la-strat.fr/formations"));
        assert!(!on_site("la-strat.fr", "https://evil.example/la-strat.fr"));
    }
}
