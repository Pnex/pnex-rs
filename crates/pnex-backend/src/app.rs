use async_trait::async_trait;
use loco_rs::{
    app::{AppContext, Hooks},
    bgworker::{BackgroundWorker, Queue},
    boot::{create_app, BootResult, StartMode},
    config::Config,
    controller::AppRoutes,
    environment::Environment,
    task::Tasks,
    Result,
};

use pnex_migration::Migrator;
use std::path::Path;

use crate::controllers;

pub struct App;

/// Composite server version (semver + build sha) — single source of
/// truth: the `Hooks::app_version` hook delegates here and the meta controller
/// exposes it over HTTP (`GET /api/v1/meta/version`).
pub fn app_version() -> String {
    format!(
        "{} ({})",
        env!("CARGO_PKG_VERSION"),
        option_env!("BUILD_SHA")
            .or(option_env!("GITHUB_SHA"))
            .unwrap_or("dev")
    )
}

/// Production server host imposed by the deployment (`PNEX_PROD_HOST`, bare
/// host such as `iot.example.com` or `iot.example.com:8443`). When set,
/// firmware builds always target it and users can no longer pick or register
/// another PNeX server host. `None` when unset or blank (dev, self-hosted).
pub fn prod_host() -> Option<String> {
    parse_prod_host(std::env::var("PNEX_PROD_HOST").ok().as_deref())
}

/// Blank means unset; a pasted scheme or trailing slash is tolerated since
/// devices and builds expect a bare host.
fn parse_prod_host(raw: Option<&str>) -> Option<String> {
    let host = raw?.trim();
    let host = host
        .strip_prefix("https://")
        .or_else(|| host.strip_prefix("wss://"))
        .unwrap_or(host)
        .trim_end_matches('/');
    (!host.is_empty()).then(|| host.to_string())
}

/// Idempotent catalog seed at API boot (models, boards, conversions…), so a
/// fresh container deployment has a usable device catalog without a manual
/// `task seed`. On by default in production, opt-in elsewhere; override with
/// `PNEX_AUTO_SEED=true|false`. Tiers are only seeded in SaaS mode.
/// Non-fatal: a failure is logged and the server still starts.
async fn seed_catalog_at_boot(ctx: &AppContext) {
    let enabled = match std::env::var("PNEX_AUTO_SEED") {
        Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        Err(_) => ctx.environment == Environment::Production,
    };
    if !enabled {
        return;
    }
    let base = std::env::var("PNEX_FIXTURES_DIR").unwrap_or_else(|_| "fixtures".to_string());
    let with_tiers = crate::services::retention::DeploymentMode::from_env()
        == crate::services::retention::DeploymentMode::Saas;
    match crate::tasks::seed::seed_catalog(&ctx.db, std::path::Path::new(&base), with_tiers).await {
        Ok(()) => tracing::info!(%base, with_tiers, "catalog seed done"),
        Err(e) => tracing::error!(%base, error = %e, "catalog seed failed"),
    }
}

/// Every HTTP route of the server; context-free so the OpenAPI coverage
/// test can list them without booting the app.
pub fn app_routes() -> AppRoutes {
    AppRoutes::with_default_routes()
        .add_route(controllers::health::routes())
        .add_route(controllers::meta::routes())
        .add_route(controllers::manifests::routes())
        .add_route(controllers::mcp::routes())
        .add_route(controllers::oauth2::routes())
        .add_route(controllers::user_info::routes())
        .add_route(controllers::orgs::routes())
        .add_route(controllers::iam::routes())
        .add_route(controllers::devices::routes())
        .add_route(controllers::devices::catalogue_routes())
        .add_route(controllers::builds::routes())
        // Edge references (device wizard: no more re-typing).
        .add_route(controllers::edge_refs::routes())
        // Org secrets vault (D110–D118): CRUD, never a value.
        .add_route(controllers::secrets::routes())
        // Edge agent (D95): keys, enrollment, public enroll + downloads.
        .add_route(controllers::edge_agents::routes())
        // "Functions" registry ("Automation" group) — versioned +
        // live test through the runtime binary.
        .add_route(controllers::functions::routes())
        .add_route(controllers::docs::routes())
        .add_route(controllers::doc_comments::routes())
        .add_route(controllers::firmware_projects::routes())
        .add_route(controllers::flows::routes())
        .add_route(controllers::flow_api::routes())
        .add_route(controllers::media::routes())
        .add_route(controllers::stitch_jobs::routes())
        // POI-first (D35): the sites controller is superseded.
        .add_route(controllers::pois::routes())
        // Cross-cutting organization layer (D42): labels/containment/edges.
        .add_route(controllers::resources::routes())
        // SCADA Studio (D40/D41): versioned dashboards + library.
        .add_route(controllers::dashboards::routes())
        .add_route(controllers::viz_widgets::routes())
        .add_route(controllers::charts::routes())
        .add_route(controllers::detection_rules::routes())
        .add_route(controllers::object_sets::routes())
        .add_route(controllers::processes::routes())
        .add_route(controllers::kits::routes())
        .add_route(controllers::scenarios::routes())
        .add_route(controllers::branches::routes())
        .add_route(controllers::row_policies::routes())
        .add_route(controllers::notebooks::routes())
        .add_route(controllers::controls::routes())
        // Custom fluid mixtures (in-process CoolProp).
        .add_route(controllers::fluid_mixtures::routes())
        // Thermodynamic diagrams (pnex-coolprop in-process).
        .add_route(controllers::thermo::routes())
        .add_route(controllers::tours::routes())
        .add_route(controllers::public_tours::routes())
        .add_route(controllers::annotation_layers::routes())
        .add_route(controllers::annotation_layers::media_routes())
        .add_route(controllers::dashboard::routes())
        .add_route(controllers::visualization::routes())
        // Org shared memory (flow memory-write) for dashboards.
        .add_route(controllers::memory::routes())
        .add_route(controllers::ai::routes())
        .add_route(controllers::geo::routes())
        // Notifications (D49–D54): channels/templates/log + WS bus +
        // internal delivery endpoint (flow node / Test loopback).
        .add_route(controllers::notify::routes())
        .add_route(controllers::ws_notify::routes())
        .add_route(controllers::ws_doc::routes())
        .add_route(controllers::ws_stations::routes())
        .add_route(controllers::ws_ticket::routes())
        .add_route(controllers::internal_notify::routes())
        // Device write from the runtime (pnex-device-write node) —
        // internal token settings.flow.runtime_token.
        .add_route(controllers::internal_flow::routes())
        .add_route(controllers::flow_cluster::routes())
        .add_route(controllers::ws_device::routes())
        // Camera & video (D73–D80): uplink + live WS, settings/segments API.
        .add_route(controllers::ws_camera::routes())
        // Capture boxes (media.md D160, lot 6b).
        .add_route(controllers::ws_media::routes())
        .add_route(controllers::cameras::routes())
        .add_route(controllers::camera_recordings::routes())
        .add_route(controllers::events::routes())
        .add_route(controllers::media_ingest::routes())
        .add_route(controllers::media_ingest::internal_routes())
        .add_route(controllers::voice_id::routes())
        .add_route(controllers::taxonomies::routes())
        .add_route(controllers::datasets::routes())
        .add_route(controllers::pipelines::routes())
        .add_route(controllers::lineage::routes())
        .add_route(controllers::connectors::routes())
        .add_route(controllers::named_requests::routes())
        .add_route(controllers::hooks::routes())
        .add_route(controllers::mt5::routes())
        .add_route(controllers::scim::routes())
        .add_route(controllers::qr_tags::routes())
        .add_route(controllers::governance::routes())
        .add_route(controllers::analysis::routes())
        .add_route(controllers::rules::routes())
        .add_route(controllers::image_registries::routes())
        .add_route(controllers::environments::routes())
        .add_route(controllers::agent_runs::routes())
        .add_route(controllers::agent_artifacts::routes())
        .add_route(controllers::agents::routes())
        .add_route(controllers::ai_instructions::routes())
        .add_route(controllers::revisions::routes())
        .add_route(controllers::extension::routes())
        .add_route(controllers::ws_extension::routes())
        .add_route(controllers::time_ranges::routes())
        .add_route(controllers::navigations::routes())
        .add_route(controllers::web_search::routes())
        .add_route(controllers::mailboxes::routes())
        .add_route(controllers::proposals::routes())
        .add_route(controllers::notices::routes())
        .add_route(controllers::system_mail::routes())
        .add_route(controllers::runners::routes())
        .add_route(controllers::stations::routes())
        .add_route(controllers::outposts::routes())
        .add_route(controllers::lab::routes())
        .add_route(controllers::ontology::routes())
        .add_route(controllers::external_ids::routes())
        .add_route(controllers::markets::routes())
        .add_route(controllers::market_decisions::routes())
        .add_route(controllers::ontology_feed::routes())
        .add_route(controllers::ontology_outbox::routes())
        .add_route(controllers::apps::routes())
        .add_route(controllers::cases::routes())
        .add_route(controllers::ml_models::routes())
        .add_route(controllers::ml_models::internal_routes())
        .add_route(controllers::pins::routes())
        .add_route(controllers::ota::routes())
        .add_route(controllers::boards::routes())
        // Global typeahead (D69) — additive endpoint, read-only.
        .add_route(controllers::global_search::routes())
        // System: O2 retention/cleanup + platform status (D72).
        .add_route(controllers::system::routes())
}

/// Several pods boot together with auto_migrate: on Postgres the migration
/// runs under a session advisory lock (pods serialize), then loco's own
/// unlocked auto-migrate is disabled. `dangerously_recreate` keeps the
/// framework path (tests only).
async fn migrate_locked(config: &mut Config) -> Result<()> {
    if config.database.auto_migrate && !config.database.dangerously_recreate {
        crate::services::db_lock::migrate_under_lock::<Migrator>(&config.database.uri)
            .await
            .map_err(|e| loco_rs::Error::Message(format!("boot migration failed: {e}")))?;
        config.database.auto_migrate = false;
    }
    Ok(())
}

#[async_trait]
impl Hooks for App {
    fn app_name() -> &'static str {
        // Loco's log filter only lets this target through: anything else silences the server.
        "pnex_backend"
    }

    fn app_version() -> String {
        // No prefix: resolves the free function above (no recursion
        // — module items are not shadowed by trait methods).
        app_version()
    }

    async fn boot(
        mode: StartMode,
        environment: &Environment,
        mut config: Config,
    ) -> Result<BootResult> {
        // Egress policy of outbound requests to user-chosen hosts (R8):
        // `settings.egress` (lan | public | open), env `PNEX_EGRESS` wins.
        let egress = std::env::var("PNEX_EGRESS").ok().or_else(|| {
            config
                .settings
                .as_ref()
                .and_then(|s| s.get("egress"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
        });
        pnex_core::egress::init(pnex_core::egress::EgressPolicy::parse(
            egress.as_deref().unwrap_or_default(),
        ));
        migrate_locked(&mut config).await?;
        create_app::<Self, Migrator>(mode, environment, config).await
    }

    /// `pnex-server start` builds the app through loco's CLI, which calls
    /// `create_app` without the `boot` hook: the locked migration runs here,
    /// the first hook of the CLI (server and worker containers raced on an
    /// unlocked migration, 2026-10-19).
    async fn load_config(env: &Environment) -> Result<Config> {
        let mut config = env.load()?;
        if std::env::args().skip(1).any(|a| a == "start") {
            migrate_locked(&mut config).await?;
        }
        Ok(config)
    }

    fn routes(_ctx: &AppContext) -> AppRoutes {
        app_routes()
    }

    async fn after_routes(router: axum::Router, ctx: &AppContext) -> Result<axum::Router> {
        // Profile addresses take their network's canonical form (D1056).
        crate::services::pipeline_engine::store::networks();
        // Valkey is mandatory (D108): device liveness leases live there.
        crate::services::device_liveness::init(&ctx.config).await?;
        crate::services::live_bus::require(&ctx.config)?;
        // The secrets keyring is mandatory too (D112).
        crate::services::secrets::boot_guard(&ctx.config)
            .await
            .map_err(|e| loco_rs::Error::string(&e))?;
        seed_catalog_at_boot(ctx).await;
        // D1089: pipelines written before the lineage index, or by a path that missed it.
        match crate::services::lineage::sweep(&ctx.db).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(pipelines = n, "lineage index refreshed"),
            Err(e) => tracing::error!(error = %e, "lineage index refresh failed"),
        }
        // Telemetry batcher → OpenObserve (no-op if not configured: the noop
        // sink stays in place — tests, deployments without telemetry).
        crate::services::openobserve::spawn_batcher(ctx).await;
        // Flow usage points from the runtime stdout → O2 (D1100).
        crate::services::flow_usage::spawn_flusher(ctx);
        // Liveness reaper: here and not in connect_workers — `loco start`
        // without a flag is ServerOnly (connect_workers never called).
        crate::services::device_liveness::spawn_reaper(ctx);
        // Notify delivery journal → O2 (D86): background writer.
        crate::services::notify_journal::spawn_writer(ctx);
        crate::services::ontology::changes::spawn_writer(ctx);
        // Versions outside the ontology join the journal (D1066). Tests drain it.
        if ctx.environment != Environment::Test {
            crate::services::ontology::changes::spawn_version_drain(ctx);
        }
        crate::services::ontology::cases::watch::init_journal(ctx);
        // Change feed compaction (external-apps.md D435).
        crate::services::ontology::feed::spawn_compactor(ctx);
        // Access audit → O2 (iam.md D294).
        crate::services::iam::audit::spawn_writer(ctx);
        crate::services::audit_export::spawn(ctx);
        crate::services::ontology::cases::spawn_reads_writer(ctx);
        crate::services::pois::position_log::spawn_writer(ctx);
        crate::services::notify::warn_missing_token(ctx);
        // Cross-pod fan-out of /ws/notify frames (no-op without a bus).
        crate::services::notify::spawn_bus(ctx);
        crate::services::ota::spawn_watchdog(ctx);
        // Camera frame bus (Valkey → flow camera nodes) + segment retention.
        crate::services::camera::spawn_bus(ctx).await;
        // Cross-pod device command bus (D107; no-op without a bus).
        crate::services::device_bus::spawn(ctx).await;
        // Host facts of this machine, for the platform status page.
        crate::services::system_status::spawn_host_publisher(ctx).await;
        crate::services::video::spawn_pruner(ctx);
        crate::services::media_ingest::capture::spawn_supervisor(ctx);
        crate::services::media_ingest::segments::spawn_pruner(ctx);
        // Run files of the navigation rules past their retention (D268).
        crate::services::site_recipes::spawn_pruner(ctx);
        // Captured profile texts past 30 days (D333).
        crate::services::profiles::spawn_pruner(ctx);
        crate::services::rules::spawn(ctx);
        // Mailboxes polled every two minutes (mail.md D460).
        crate::services::mail::poller::spawn(ctx);
        crate::services::media_ingest::health::spawn(ctx);
        // Hourly O2 retention reconcile (D72): new streams get the value.
        crate::services::retention::spawn_reconciler(ctx);
        // Erasure of inactive assistant conversations (D145).
        crate::services::ai::conversations::spawn_purger(ctx);
        // Recurrence occurrences roll forward (gmao.md annex B).
        crate::services::ontology::recurrence::spawn_sweeper(ctx);
        crate::services::runners::spawn_reaper(ctx);
        crate::services::outposts::spawn_sweeper(ctx);
        crate::services::pages::links::spawn_indexer(ctx);
        // Internal agent runs, played in the backend (D785).
        crate::services::internal_agents::spawn(ctx);
        crate::services::environments::spawn_rescans(ctx);
        crate::services::agent_artifacts::spawn_sweeper(ctx);
        // Imports become org pipelines, once (pipelines.md D1050). Tests call it.
        if ctx.environment != Environment::Test {
            let db = ctx.db.clone();
            let store = crate::services::datasets::store_of(&ctx.config).ok();
            tokio::spawn(async move {
                match crate::services::ontology::imports::migrate_to_pipelines(&db, store.as_ref())
                    .await
                {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(imports = n, "imports converted into pipelines"),
                    Err(e) => tracing::warn!(error = %e, "imports not converted into pipelines"),
                }
            });
        }
        // Chained runs, stale tables, dataset events (pipelines.md D575–D578).
        crate::services::data_builds::spawn(ctx);
        crate::services::webhook_series::spawn(ctx);
        // Server site crawls (partners.md D307).
        crate::services::crawl::spawn_scheduler(ctx);
        crate::services::markets::spawn_scheduler(ctx);
        // The pace of paced hosts, shared by every pod (pipeline-observation.md D1080).
        crate::services::pipeline_engine::pace::share(&ctx.config);
        crate::services::pipeline_engine::store::spawn(ctx);
        // Expiry and escalation of open proposals (proposals.md D1063).
        crate::services::ontology::proposal_routing::spawn(ctx);
        // Reminders of the objects late in a process (business-automation.md D1483).
        crate::services::ontology::processes::spawn(ctx);
        // Callbacks of exposed flow runs (business-automation.md D1425). Tests send them
        // with `flow_runs::send_callbacks`.
        if ctx.environment != Environment::Test {
            crate::services::flow_runs::spawn_callbacks(ctx);
        }
        // Write-backs of accepted proposals to outside tools (ontology.md D1069). Tests
        // send them with `write_back::drain`.
        if ctx.environment != Environment::Test {
            crate::services::ontology::write_back::spawn(ctx);
        }
        // Purge of old in-app notices (notifications.md D1067).
        crate::services::notices::spawn(ctx);
        // The same for the journal of outside calls (connectors.md D1238).
        crate::services::external_calls::spawn(ctx);
        crate::services::notice_sends::spawn(ctx);
        // Runs of the orgs' own pipelines (pipelines.md D934). Tests take
        // them one by one with `pipelines::run_next`.
        if ctx.environment != Environment::Test {
            crate::services::pipelines::spawn(ctx);
            crate::services::pipeline_stream::spawn(ctx);
        }
        crate::services::markets::summary::spawn_scheduler(ctx);
        crate::services::proofs::spawn_server_executor(ctx);
        // Site recipe runs cut by a restart never finish (D326).
        match crate::services::site_recipes::recover(&ctx.db).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(runs = n, "interrupted site recipe runs marked failed"),
            Err(e) => tracing::warn!(error = %e, "site recipe runs not recovered"),
        }
        // Dataset purge: dead transactions, retention (D569).
        crate::services::datasets::spawn_purge(ctx);
        // A file conversion holds row groups and parts in memory: a bulk load
        // must not take down the deployed flows of a flow-worker pod.
        if !crate::services::flow_supervisor::flow_only_pod() {
            crate::services::datasets::uploads::spawn(ctx);
            crate::services::datasets::erasure::spawn(ctx);
            crate::services::media_uploads::spawn(ctx);
        }
        // Flow execution cluster (D106): this process as a flow worker (one
        // supervised runtime for the orgs placed on it) and as a placement
        // controller candidate — here and not connect_workers (ServerOnly
        // too), gated on settings.flow.enabled.
        crate::services::flow_supervisor::warn_colocated_runtime(&ctx.config);
        crate::services::flow_cluster::boot(ctx).await;
        // An unknown API route answers a coded 404: the static fallback
        // would answer the application's HTML page with a 200.
        let router = router.route(
            "/api/{*rest}",
            axum::routing::any(crate::controllers::api_route_not_found),
        );
        // Cross-pod rate limit of unauthenticated / sensitive routes
        // (oauth2, agent enroll, device sockets, public links).
        let rate_limit = std::sync::Arc::new(
            crate::services::rate_limit::RateLimitState::from_config(&ctx.config).await,
        );
        let router = router.layer(axum::middleware::from_fn_with_state(
            rate_limit,
            crate::services::rate_limit::middleware,
        ));
        // Engine decision compared with the R2 guards (iam.md lot I1).
        let router = router.layer(axum::middleware::from_fn(
            crate::services::iam::observe::middleware,
        ));
        // Extractor rejections answer the contract's ErrorDetail (D239).
        let router = router.layer(axum::middleware::from_fn(
            crate::controllers::rejection_to_error_detail,
        ));
        // `/internal/*` is never served to requests that came through the
        // public edge (SEC-4).
        let router = router.layer(axum::middleware::from_fn(
            crate::auth::internal_guard::middleware,
        ));
        // MCP tool calls are replayed on this final router (D245). The requests carry it:
        // kept in `ctx`, it would close a cycle (the router holds `ctx`) and no context
        // would ever free its database pool.
        let replay = crate::services::mcp::AppRouter(std::sync::Arc::new(router.clone()));
        ctx.shared_store.insert(crate::services::mcp::WeakAppRouter(
            std::sync::Arc::downgrade(&replay.0),
        ));
        Ok(router.layer(axum::Extension(replay)))
    }

    async fn connect_workers(ctx: &AppContext, queue: &Queue) -> Result<()> {
        // Called only in BackgroundQueue mode — i.e. when the
        // process drives the queue (`loco start --server-and-worker` or
        // `--worker-only`). The liveness reaper lives in after_routes
        // (must run in ServerOnly too).
        queue
            .register(crate::workers::build_firmware::BuildFirmwareWorker::build(
                ctx,
            ))
            .await?;
        // Take 360 V2: server-side HD assembly of 360° takes (rare, same
        // queue as firmware builds — 1 shared worker, plan B3).
        queue
            .register(crate::workers::stitch_panorama::StitchPanoramaWorker::build(ctx))
            .await?;
        // Media ingest transcription (media.md D166): every process
        // that drives the queue registers it, whatever its tags, so no job
        // waits for the reaper.
        queue
            .register(crate::workers::transcribe_segment::TranscribeSegmentWorker::build(ctx))
            .await?;
        queue
            .register(crate::workers::check_asr_model::CheckAsrModelWorker::build(
                ctx,
            ))
            .await?;
        // Document search indexing (doc-search.md P1).
        queue
            .register(crate::workers::index_document::IndexDocumentWorker::build(
                ctx,
            ))
            .await?;
        // File analyses (media.md D213).
        queue
            .register(crate::workers::media_analysis::MediaAnalysisWorker::build(
                ctx,
            ))
            .await?;
        // Capture of `capture_on = worker` streams on a mesh worker (D160),
        // opt-in by PNEX_MEDIA_CAPTURE_WORKER.
        crate::services::media_ingest::capture::spawn_worker_supervisor(ctx);
        // Custom firmware compile-only checks (firmware.md D90):
        // must run where PlatformIO lives (pnex-builder in containers).
        queue
            .register(crate::workers::firmware_check::FirmwareCheckWorker::build(
                ctx,
            ))
            .await?;
        // Files and telemetry of a deleted org.
        queue
            .register(crate::workers::purge_org::PurgeOrgWorker::build(ctx))
            .await?;
        Ok(())
    }

    async fn on_shutdown(ctx: &AppContext) {
        // No new run starts (pipelines.md §3.13), then the orgs of the local
        // flow worker are handed over (D106).
        crate::services::stop::shutdown();
        crate::services::flow_cluster::shutdown().await;
        // Flush buffered writers (O2 telemetry batches, notify journal):
        // their senders live in statics, the channels never close by
        // themselves. Bounded: the pod's grace period is finite.
        crate::services::drain::shutdown(std::time::Duration::from_secs(10)).await;
        // Sweeps move to another pod at once instead of after the expiry.
        crate::services::singleton::release_all(&ctx.db).await;
    }

    fn register_tasks(tasks: &mut Tasks) {
        tasks.register(crate::tasks::seed::Seed);
        tasks.register(crate::tasks::seed_demo::SeedDemo);
        tasks.register(crate::tasks::secrets_rekey::SecretsRekey);
        tasks.register(crate::tasks::storage_reconcile::StorageReconcile);
    }

    async fn truncate(ctx: &AppContext) -> Result<()> {
        // Used by the tests (`dangerously_truncate` config): empties all
        // the application tables (migrations + loco queue excluded), ids
        // reset for deterministic tests.
        use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
        // Excluded internal tables: migration tracking + loco queue.
        let excluded = ["seaql_migrations", "pg_loco_queue"];
        let rows = ctx
            .db
            .query_all_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT tablename FROM pg_tables WHERE schemaname = 'public'",
            ))
            .await?;
        let tables: Vec<String> = rows
            .iter()
            .filter_map(|row| row.try_get::<String>("", "tablename").ok())
            .filter(|t| !excluded.contains(&t.as_str()))
            .collect();
        if tables.is_empty() {
            return Ok(());
        }
        ctx.db
            .execute_unprepared(&format!(
                "TRUNCATE {} RESTART IDENTITY CASCADE",
                tables.join(", ")
            ))
            .await?;
        // Ids restart: liveness leases of the previous test must go too.
        crate::services::device_liveness::init(&ctx.config).await?;
        crate::services::device_liveness::clear_all().await?;
        Ok(())
    }

    async fn seed(_ctx: &AppContext, _base: &Path) -> Result<()> {
        // The catalog is seeded from code (`pnex_core::catalog`, D121) by the
        // `seed` task and at boot — not through this generic hook.
        Ok(())
    }
}

#[cfg(test)]
mod prod_host_tests {
    use super::{parse_prod_host, App};
    use loco_rs::app::Hooks;

    #[test]
    fn unset_or_blank_is_none() {
        assert_eq!(parse_prod_host(None), None);
        assert_eq!(parse_prod_host(Some("  ")), None);
    }

    #[test]
    fn the_log_filter_lets_this_crate_through() {
        assert_eq!(Some(App::app_name()), module_path!().split("::").next());
    }

    #[test]
    fn bare_host_is_kept_and_scheme_stripped() {
        assert_eq!(
            parse_prod_host(Some(" iot.example.com ")).as_deref(),
            Some("iot.example.com")
        );
        assert_eq!(
            parse_prod_host(Some("https://iot.example.com:8443/")).as_deref(),
            Some("iot.example.com:8443")
        );
    }
}
