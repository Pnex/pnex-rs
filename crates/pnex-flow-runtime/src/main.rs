//! `pnex-flow-runtime` — headless binary of the PNEX ETL flow engine (D18).
//!
//! Our own `main` on top of `pnex-flow-core` (never the upstream `pnex-flow`,
//! whose web admin API must never be exposed):
//! - **one process per flow** (`flows.rs`): the process the supervisor
//!   starts runs no flow. It starts this binary again with `--flow` for each
//!   tab, forwards its events and restarts it when it dies, so a flow that
//!   crashes or eats its memory stops alone (SEC-114);
//! - **stdout = machine JSON-lines events** (`started`, `flow_started`,
//!   `flow_error`, `debug`, `redeployed`, `stopped`…) consumed by the
//!   Loco supervisor;
//! - **stderr = engine logs** as JSON-lines (+ panics via hook);
//! - **SIGUSR1 = hot reload**: re-reads `flows.json`, diff
//!   per tab — only the processes of modified tabs are swapped (no
//!   ingestion pause for the others). **File** failure (read/JSON) →
//!   `reload_failed` and the current flows are kept;
//! - **ctrl_c/SIGTERM via ctrl_c** = clean shutdown (stop of all flows).
//! - **`--check <flows.json>`** = deploy pre-flight: builds each
//!   engine without `start()`, per-tab report on stdout, exit 0/1.
//! - **`--check-function <request.json>`** = compile-only validation of a
//!   registry function (editor error bar) — one JSON line
//!   `FunctionValidateResponse`, exit 0/1.
//!
//! PNEX custom nodes register themselves at link time (`inventory`) — the
//! explicit `pnex_node_*::registered()` references are anti-stripping guards.
//!
//! Usage: `pnex-flow-runtime <flows.json> [--home <dir>]`
//!         `pnex-flow-runtime --check <flows.json>`
//!         `pnex-flow-runtime --test-function <request.json>`
//!         `pnex-flow-runtime --check-function <request.json>`
//!         `pnex-flow-runtime --notebook-cells <request.json>`
//!         `pnex-flow-runtime --mcp-script` (lines on stdin and stdout, `mcp_script.rs`)

mod attrib;
mod cells;
mod check_fn;
mod engines;
mod flows;
mod logger;
mod mcp_script;
mod state;
mod test_fn;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use pnex_flow_core::runtime::registry::RegistryBuilder;

fn main() -> ExitCode {
    // A Starlark child serves before the logger, the panic hook or any thread.
    pnex_core::starlark_isolated::serve_if_child();
    // Same for the sandbox of an MCP script.
    mcp_script::serve_if_asked();
    let logger = logger::JsonLogger::from_env();
    log::set_boxed_logger(Box::new(logger)).expect("logger unique");
    log::set_max_level(logger::max_level_from_env());

    // Panics → JSON stderr (supervisor log channel). A panic in a
    // node task does not kill the process (tokio boundary) but dies
    // silently on the vendor side — the hook at least makes it visible.
    std::panic::set_hook(Box::new(|info| {
        let line = serde_json::json!({
            "ts": logger::epoch_secs(),
            "level": "ERROR",
            "target": "panic",
            "message": format!("panic in a task: {info}"),
        });
        let _ = writeln!(std::io::stderr(), "{line}");
    }));

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime tokio");
    runtime.block_on(run())
}

fn usage() -> ExitCode {
    eprintln!("usage: pnex-flow-runtime <flows.json> [--home <dir>]");
    eprintln!("       pnex-flow-runtime --check <flows.json>");
    eprintln!("       pnex-flow-runtime --test-function <request.json>");
    eprintln!("       pnex-flow-runtime --check-function <request.json>");
    eprintln!("       pnex-flow-runtime --notebook-cells <request.json>");
    ExitCode::from(2)
}

async fn run() -> ExitCode {
    let mut flows_path: Option<String> = None;
    let mut home = PathBuf::from("./flow-state");
    let mut check = false;
    let mut single = false;
    let mut test_fn_path: Option<String> = None;
    let mut check_fn_path: Option<String> = None;
    let mut cells_path: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            // Internal: the process of one flow, started by `flows.rs`.
            "--flow" => single = true,
            "--test-function" => match args.next() {
                Some(p) => test_fn_path = Some(p),
                None => return usage(),
            },
            "--check-function" => match args.next() {
                Some(p) => check_fn_path = Some(p),
                None => return usage(),
            },
            "--notebook-cells" => match args.next() {
                Some(p) => cells_path = Some(p),
                None => return usage(),
            },
            "--home" => match args.next() {
                Some(h) => home = PathBuf::from(h),
                None => return usage(),
            },
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}");
                return usage();
            }
            other => flows_path = Some(other.to_string()),
        }
    }
    // "Live test" mode: bypasses the registry/engine — the
    // function runs sandboxed and one JSON line is printed.
    if let Some(path) = test_fn_path {
        return test_fn::run(&path).await;
    }
    // "Compile-only validation" mode: same bypass, without running
    // the code — structured diagnostics in one JSON line.
    if let Some(path) = check_fn_path {
        return check_fn::run(&path).await;
    }
    if let Some(path) = cells_path {
        return cells::run(&path).await;
    }
    let Some(flows_path) = flows_path else {
        return usage();
    };
    // The parent needs no node: the registry belongs to the flow processes.
    if !check && !single {
        return run_serve(flows_path, home).await;
    }

    // Link-time guard: PNEX nodes register through inventory; these
    // references guarantee their inclusion in the binary.
    // Phase 6 nodes (device/calc/metric) — same anti-pruning guard.
    pnex_node_device::registered();
    // Probe (debug panel + editor badge) — same guard.
    pnex_node_display::registered();
    // Fixed or random payload (pnex-value) — same anti-stripping guard.
    pnex_node_value::registered();
    // Mixed control cards (TT heat/cool, PID) — without this crate linked,
    // the unknown type would fall into the `unknown` fallback (silent no-op).
    pnex_node_control::registered();
    // In-process thermophysical properties (pnex-coolprop) — same guard.
    pnex_node_coolprop::registered();
    // Multi-channel notifications (D49–D54) — same guard.
    pnex_node_notify::registered();
    // Camera frame source + video recorder (vision.md D78).
    pnex_node_camera::registered();
    // JSON event log → OpenObserve logs (D84).
    pnex_node_events::registered();
    // Object detection on camera frames (D83).
    pnex_node_vision::registered();
    // Org shared memory (Valkey): memory-write / memory-read.
    pnex_node_memory::registered();
    // Anomaly scoring + forecasting on telemetry series (augurs).
    pnex_node_predict::registered();
    // Org controls written from the surfaces (D127): control-source.
    pnex_node_ui_control::registered();
    pnex_node_weather::registered();
    // Starlark functions of the "Functions" registry — same guard.
    pnex_node_starlark::registered();

    let reg = match allowlisted_registry() {
        Ok(r) => r,
        Err(e) => {
            log::error!("Node registry unavailable: {e}");
            return ExitCode::FAILURE;
        }
    };

    if check {
        return run_check(&reg, &flows_path).await;
    }
    run_flow(reg, &flows_path).await
}

/// Node registry restricted to `pnex_core::runtime_type_allowed` (SEC-1,
/// docs/architecture/security.md R5): every compiled-in builtin with a host
/// effect (`exec`, `template`, …) is dropped, so an artifact naming one fails
/// to load instead of running it.
fn allowlisted_registry(
) -> pnex_flow_core::Result<pnex_flow_core::runtime::registry::RegistryHandle> {
    let all = RegistryBuilder::default().build()?;
    let mut builder = RegistryBuilder::new();
    for (type_name, meta) in all.all() {
        if pnex_core::runtime_type_allowed(type_name) {
            builder = builder.register(meta);
        } else {
            log::debug!("[REGISTRY] builtin '{type_name}' not allowlisted, dropped");
        }
    }
    builder.build()
}

/// Deploy pre-flight: builds each engine **without `start()`** — no
/// node task, no side effect; `--home` accepted but useless. Report
/// per tab on stdout, exit 0/1.
async fn run_check(
    reg: &pnex_flow_core::runtime::registry::RegistryHandle,
    flows_path: &str,
) -> ExitCode {
    let (tabs, _rev) = match engines::read_tabs(flows_path).await {
        Ok(t) => t,
        Err(e) => {
            // Unreadable file / invalid JSON / structure that can't be grouped.
            emit(
                "check_done",
                serde_json::json!({ "ok": false, "total": 0, "errors": 0, "error": e }),
            );
            return ExitCode::FAILURE;
        }
    };
    let mut errors = 0u32;
    for tab in &tabs {
        match engines::build_engine(reg, tab) {
            Ok(_) => emit(
                "check_flow",
                serde_json::json!({ "flow": tab.flow_id, "tab": tab.tab_id, "ok": true }),
            ),
            Err(e) => {
                errors += 1;
                emit(
                    "check_flow",
                    serde_json::json!({ "flow": tab.flow_id, "tab": tab.tab_id, "ok": false, "error": e }),
                );
            }
        }
    }
    emit(
        "check_done",
        serde_json::json!({ "ok": errors == 0, "total": tabs.len(), "errors": errors }),
    );
    if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Process of one flow: builds and starts its engine, then runs until
/// SIGINT. Exits with [`flows::REJECTED`] when the tab cannot run.
async fn run_flow(
    reg: pnex_flow_core::runtime::registry::RegistryHandle,
    flow_path: &str,
) -> ExitCode {
    // If the container runs out of memory, the kernel kills a flow first.
    let _ = std::fs::write("/proc/self/oom_score_adj", "500");
    let tab = match engines::read_tabs(flow_path).await {
        Ok((mut tabs, _)) if tabs.len() == 1 => tabs.remove(0),
        Ok((tabs, _)) => {
            log::error!("{flow_path}: one tab expected, {} found", tabs.len());
            return ExitCode::from(flows::REJECTED);
        }
        Err(e) => {
            log::error!("{flow_path} unreadable: {e}");
            return ExitCode::from(flows::REJECTED);
        }
    };
    let outcome = match engines::build_engine(&reg, &tab) {
        Ok(engine) => match engine.start().await {
            Ok(()) => Ok(engine),
            Err(e) => Err(format!("start: {e}")),
        },
        Err(e) => Err(e),
    };
    let engine = match outcome {
        Ok(engine) => engine,
        Err(e) => {
            emit_flow_error(tab.flow_id, &tab.tab_id, &e);
            return ExitCode::from(flows::REJECTED);
        }
    };
    emit_flow_started(tab.flow_id, &tab.tab_id, &tab.hash);

    let pump = tokio::spawn(pump_debug(
        engine.debug_channel().subscribe(),
        tab.flow_id,
        attrib::node_map(tab.array.as_array().unwrap_or(&Vec::new())),
    ));
    let mut usage_tick = tokio::time::interval(std::time::Duration::from_secs(usage_window_s()));
    usage_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    usage_tick.tick().await;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = usage_tick.tick() => emit_usage(tab.flow_id, &tab.tab_id),
        }
    }
    pump.abort();
    if let Err(e) = engine.stop().await {
        log::warn!("flow {}: stop: {e}", tab.flow_id);
    }
    ExitCode::SUCCESS
}

/// The process the supervisor starts: one child per flow, no user code here.
async fn run_serve(flows_path: String, home: PathBuf) -> ExitCode {
    // SIGUSR1 = diff reload (unix). Without it (non-unix), only ctrl_c
    // stops. Before any flow starts: a signal nobody listens to kills the process.
    #[cfg(unix)]
    let mut sigusr1 =
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1()) {
            Ok(s) => s,
            Err(e) => {
                log::error!("Cannot install SIGUSR1: {e}");
                return ExitCode::FAILURE;
            }
        };
    #[cfg(not(unix))]
    let mut sigusr1 = ();

    // **File** failure at boot: exit(1) — the supervisor restarts with
    // backoff.
    let (tabs, rev) = match engines::read_tabs(&flows_path).await {
        Ok(t) => t,
        Err(e) => {
            log::error!("flows.json unreadable: {flows_path}: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut flows = flows::Flows::new(&home);
    flows.apply(tabs).await;

    // No version meta here: the artifact is multi-flow and
    // runtime.json only carries process health — the deployed version
    // of a flow lives in the DB, kept by the acknowledged deploy.
    let mut redeploys: u64 = 0;
    let mut st = state::RuntimeState {
        pid: std::process::id(),
        running: true,
        started_at: logger::epoch_secs(),
        flow_rev: Some(rev),
        redeploys,
    };
    state::write(&home, &st);
    emit(
        "started",
        serde_json::json!({
            "pid": st.pid,
            "flow_rev": st.flow_rev,
        }),
    );

    while let Action::Reload = next_action(&mut sigusr1).await {
        match engines::read_tabs(&flows_path).await {
            // Unreadable file/invalid JSON: keep the current flows (never
            // exit for a faulty artifact — the supervisor will re-signal on
            // the next deploy).
            Err(e) => emit("reload_failed", serde_json::json!({ "error": e })),
            Ok((tabs, rev)) => {
                let changed = flows.apply(tabs).await;
                // Counter incremented per applied cycle (readable artifact),
                // even with no change — supervisor acknowledgement compat.
                redeploys += 1;
                st.redeploys = redeploys;
                st.flow_rev = Some(rev);
                state::write(&home, &st);
                emit(
                    "redeployed",
                    serde_json::json!({ "changed": changed, "flow_rev": st.flow_rev }),
                );
            }
        }
    }

    st.running = false;
    state::write(&home, &st);
    flows.stop_all().await;
    emit("stopped", serde_json::json!({ "redeploys": redeploys }));
    ExitCode::SUCCESS
}

/// Next scheduling event of the runtime. Since tokio's `select!`
/// does not accept `#[cfg]` on its branches, SIGUSR1 handling
/// (unix) is isolated here.
enum Action {
    Stop,
    Reload,
}

#[cfg(unix)]
async fn next_action(sigusr1: &mut tokio::signal::unix::Signal) -> Action {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => Action::Stop,
        _ = sigusr1.recv() => Action::Reload,
    }
}

#[cfg(not(unix))]
async fn next_action((): &mut ()) -> Action {
    let _ = tokio::signal::ctrl_c().await;
    Action::Stop
}

/// Window of a `flow_usage` event, in seconds: 60 (D1100). The tests shorten
/// it with `PNEX_FLOW_USAGE_WINDOW_S`.
fn usage_window_s() -> u64 {
    std::env::var("PNEX_FLOW_USAGE_WINDOW_S")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&s| s > 0)
        .unwrap_or(60)
}

/// One `flow_usage` when the functions of the flow ran in the window (D1100).
fn emit_usage(flow_id: i64, tab_id: &str) {
    let usage = pnex_flow_core::runtime::usage::drain();
    let Some(tab) = pnex_flow_core::runtime::model::json::deser::parse_red_id_str(tab_id) else {
        return;
    };
    if let Some(u) = usage.get(&tab) {
        emit("flow_usage", usage_fields(flow_id, u));
    }
}

fn usage_fields(flow_id: i64, u: &pnex_flow_core::runtime::usage::Usage) -> serde_json::Value {
    let mut fields = serde_json::json!({
        "flow": flow_id,
        "cpu_ms": u.cpu_ns as f64 / 1e6,
        "calls": u.calls,
        "window_s": usage_window_s(),
    });
    if let Some(bytes) = u.mem_peak_bytes {
        fields["mem_peak_bytes"] = serde_json::json!(bytes);
    }
    fields
}

fn emit(event: &str, mut fields: serde_json::Value) {
    if let Some(obj) = fields.as_object_mut() {
        obj.insert("event".into(), serde_json::json!(event));
        obj.insert("ts".into(), serde_json::json!(logger::epoch_secs()));
    }
    println!("{fields}");
}

fn emit_flow_started(flow_id: i64, tab_id: &str, rev: &str) {
    emit(
        "flow_started",
        serde_json::json!({ "flow": flow_id, "tab": tab_id, "rev": rev }),
    );
}

fn emit_flow_error(flow_id: i64, tab_id: &str, error: &str) {
    emit(
        "flow_error",
        serde_json::json!({ "flow": flow_id, "tab": tab_id, "error": error }),
    );
}

async fn pump_debug(
    mut rx: tokio::sync::broadcast::Receiver<pnex_flow_core::runtime::debug_channel::DebugMessage>,
    flow_id: i64,
    node_by_hex: std::collections::HashMap<String, String>,
) {
    loop {
        match rx.recv().await {
            Ok(m) => {
                // Editor id when known (the fallback = raw m.id covers the
                // pnex-display nodes, which identify themselves).
                let node_red = node_by_hex
                    .get(&m.id)
                    .cloned()
                    .unwrap_or_else(|| m.id.clone());
                let fields = serde_json::json!({
                    "flow": flow_id,
                    "node": m.id,
                    "node_red": node_red,
                    "name": m.name,
                    "msg": m.msg,
                    "msgid": m.msgid,
                    // Source marker: the pnex-display probe identifies itself
                    // via `format`; builtin debug nodes carry a display
                    // format ("Number", "Object"…) → everything else
                    // stays "debug" (badge + cyan tag of the drawer).
                    "source": match m.format.as_deref() {
                        Some("pnex-display") => "pnex-display",
                        // Camera/vision node status (D103).
                        Some(pnex_core::vision::NODE_STATUS_FORMAT) => "pnex-status",
                        _ => "debug",
                    },
                });
                emit("debug", fields);
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                log::warn!("flow {flow_id}: debug channel saturated: {n} messages lost");
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }
}
