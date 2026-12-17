//! Builds of an environment (agents.md D703, D720, D748): state, digest, scan
//! and its findings, activation on the version of the environment read, and the journal.

use dioxus::prelude::*;
use dioxus_i18n::t;

use super::env_editor::build_state;
use super::short_date;
use crate::api;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::BTN_SECONDARY_SM;
use crate::state::access;
use crate::state::toasts;
use pnex_core::environments::{
    Environment, EnvironmentActivate, EnvironmentBuild, EnvironmentBuildState,
    EnvironmentScanState, ScanCounts, ScanMode, ScanPolicy, ScanThreshold,
};

/// `host/repo@sha256:abcdef…` → `sha256:abcdef012345`.
fn short_digest(image: &str) -> String {
    let digest = image.rsplit_once('@').map(|(_, d)| d).unwrap_or(image);
    digest.chars().take(19).collect()
}

/// Whether the counts may be over the threshold. The counts do not say which findings are
/// fixable, so this is a hint; the findings drawer counts exactly (`ScanPolicy::breaches`).
fn may_breach(policy: &ScanPolicy, c: &ScanCounts) -> bool {
    let at_threshold = match policy.threshold {
        ScanThreshold::Critical => c.critical,
        ScanThreshold::High => c.critical + c.high,
        ScanThreshold::None => 0,
    };
    at_threshold > 0 && c.fixable > 0
}

/// Builds of the environment, newest first; `on_log` shows the log of one in the dock.
#[component]
pub(super) fn BuildsPanel(
    env: Environment,
    rows: Vec<EnvironmentBuild>,
    on_log: EventHandler<String>,
    on_changed: Callback<()>,
) -> Element {
    let findings_of = use_signal(|| Option::<EnvironmentBuild>::None);
    let policy = use_resource(|| async { api::hosted_agents::scan_policy().await });
    let policy = policy
        .value()
        .read()
        .clone()
        .and_then(Result::ok)
        .unwrap_or_default();
    let can_build = access::can("environments:build");
    rsx! {
        if let Some(build) = findings_of() {
            FindingsDrawer {
                env_id: env.id.clone(),
                item: build,
                policy,
                findings_of,
            }
        }
        div { class: "divide-y divide-line px-4",
            if rows.is_empty() {
                p { class: "py-4 text-sm text-slate", {t!("agents-no-builds")} }
            }
            for b in rows {
                BuildRow {
                    key: "{b.id}",
                    item: b.clone(),
                    env: env.clone(),
                    policy,
                    can_build,
                    on_log,
                    findings_of,
                    on_changed,
                }
            }
        }
    }
}

#[component]
fn BuildRow(
    item: EnvironmentBuild,
    env: Environment,
    policy: ScanPolicy,
    can_build: bool,
    on_log: EventHandler<String>,
    findings_of: Signal<Option<EnvironmentBuild>>,
    on_changed: Callback<()>,
) -> Element {
    let build = item;
    let mut findings_of = findings_of;
    let active = env.active_build_id.as_deref() == Some(build.id.as_str());
    let activable = can_build
        && !active
        && build.state == EnvironmentBuildState::Ready
        && build.image.is_some();
    let scan = match build.scan_state {
        Some(EnvironmentScanState::Scanning) => Some(t!("agents-env-scan-scanning").to_string()),
        Some(EnvironmentScanState::Failed) => Some(t!("agents-env-scan-failed").to_string()),
        Some(EnvironmentScanState::Done) => None,
        None => None,
    };
    let counts = build.scan_counts.clone();
    let breach = counts.as_ref().is_some_and(|c| may_breach(&policy, c));
    let (env_id, build_id, version) = (env.id.clone(), build.id.clone(), env.version);
    let log_id = build.id.clone();
    let opened = build.clone();
    rsx! {
        div { class: "space-y-1 py-4 text-sm",
            div { class: "flex flex-wrap items-center gap-2",
                span { class: "font-semibold text-ink", "v{build.number}" }
                span { class: "text-slate", {build_state(build.state)} }
                if active {
                    span { class: "rounded-full border border-green-200 bg-green-50 px-2 text-xs text-green-800",
                        {t!("agents-env-active")}
                    }
                }
                span { class: "ml-auto text-xs text-slate", {short_date(&build.created_at)} }
            }
            if let Some(image) = build.image.clone() {
                div { class: "font-mono text-xs text-slate", title: "{image}",
                    {short_digest(&image)}
                }
            }
            if let Some(code) = build.outcome.clone().filter(|c| c != "succeeded") {
                div { class: "text-xs text-alarm",
                    {crate::api::error_i18n::localize_code(&code, None, &code)}
                }
            }
            if let Some(label) = scan {
                div { class: "text-xs text-slate", {label} }
            }
            if let Some(c) = counts {
                button {
                    class: "text-xs text-signal-700 hover:underline text-left",
                    onclick: move |_| findings_of.set(Some(opened.clone())),
                    {
                        t!(
                            "agents-env-scan-counts", critical : c.critical, high : c.high, fixable : c
                            .fixable
                        )
                    }
                }
            }
            if breach {
                div { class: "text-xs text-amber-700",
                    if policy.mode == ScanMode::Refuse {
                        {t!("agents-env-scan-over-refuse")}
                    } else {
                        {t!("agents-env-scan-over-signal")}
                    }
                }
            }
            div { class: "flex flex-wrap gap-2 pt-1",
                button {
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| on_log.call(log_id.clone()),
                    {t!("agents-log")}
                }
                if activable {
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| {
                            let (env_id, build_id) = (env_id.clone(), build_id.clone());
                            spawn(async move {
                                let input = EnvironmentActivate {
                                    expected_version: version,
                                };
                                match api::hosted_agents::activate_build(&env_id, &build_id, &input).await {
                                    Ok(_) => {
                                        toasts::info(t!("agents-env-activated").to_string());
                                        on_changed.call(());
                                    }
                                    Err(e) => toasts::error(e),
                                }
                            });
                        },
                        {t!("agents-env-activate")}
                    }
                }
            }
        }
    }
}

/// Findings of the latest scan of a build, with the version that fixes each.
#[component]
fn FindingsDrawer(
    env_id: String,
    item: EnvironmentBuild,
    policy: ScanPolicy,
    findings_of: Signal<Option<EnvironmentBuild>>,
) -> Element {
    let build = item;
    let mut findings_of = findings_of;
    let build_id = build.id.clone();
    let scan = use_resource(move || {
        let (env, build) = (env_id.clone(), build_id.clone());
        async move { api::hosted_agents::build_scan(&env, &build).await }
    });
    let report = match &*scan.value().read() {
        Some(Ok(s)) => s.report.clone(),
        _ => None,
    };
    let error = match &*scan.value().read() {
        Some(Err(e)) => Some(crate::api::error_i18n::localize(e)),
        _ => None,
    };
    let breaches = report.as_ref().map(|r| policy.breaches(r)).unwrap_or(0);
    let findings = report.map(|r| r.findings).unwrap_or_default();
    rsx! {
        SideDrawer {
            title: t!("agents-env-findings-title", v : build.number).to_string(),
            wide: true,
            on_close: move |_| findings_of.set(None),
            div { class: "space-y-3 p-4",
                if let Some(e) = error {
                    p { class: "text-sm text-alarm", "{e}" }
                }
                p { class: "text-sm text-ink",
                    {t!("agents-env-findings-breaches", count : breaches)}
                }
                if findings.is_empty() {
                    p { class: "text-sm text-slate", {t!("agents-env-findings-empty")} }
                } else {
                    table { class: "w-full text-xs",
                        thead {
                            tr { class: "text-left text-slate",
                                th { class: "py-1 pr-2", {t!("agents-env-finding-id")} }
                                th { class: "py-1 pr-2", {t!("agents-env-finding-severity")} }
                                th { class: "py-1 pr-2", {t!("agents-env-finding-package")} }
                                th { class: "py-1 pr-2", {t!("agents-env-finding-installed")} }
                                th { class: "py-1", {t!("agents-env-finding-fixed")} }
                            }
                        }
                        tbody {
                            for (i, f) in findings.into_iter().enumerate() {
                                tr { key: "{i}", class: "border-t border-line",
                                    td { class: "py-1 pr-2 font-mono", {f.id} }
                                    td { class: "py-1 pr-2", {f.severity} }
                                    td { class: "py-1 pr-2 font-mono", {f.package} }
                                    td { class: "py-1 pr-2 font-mono", {f.installed} }
                                    td { class: "py-1 font-mono", {f.fixed.unwrap_or_default()} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
