//! Editor of an environment (agents.md D702, D221, D222), full screen: its files on the
//! left, the open file in the middle, the log of a build at the bottom; its builds, its build
//! arguments, its settings and its history open in the right drawer (D223). A save makes a
//! new version on the latest one read. Building and activating stay human gestures.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;

use super::agent_editor::sections::KvList;
use super::builds::BuildsPanel;
use crate::api;
use crate::api::error::ApiError;
use crate::components::code_editing::CodeLang;
use crate::components::code_highlight::FunctionCodeEditor;
use crate::components::editor_shell::{
    ConflictDialog, EditorDock, EditorShell, EditorStatus, StatusTone,
};
use crate::components::icons;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{
    BTN_GHOST, BTN_PRIMARY_SM, BTN_SECONDARY, BTN_SECONDARY_SM, FIELD_LABEL, INPUT,
};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access;
use crate::state::toasts;
use pnex_core::environments::{
    Environment, EnvironmentBuild, EnvironmentBuildState, EnvironmentInput, EnvironmentScanState,
    EnvironmentSource, EnvironmentVersion, EnvironmentVersionInput, Isolation, IsolationInput,
};

/// The environment and its latest version, if any.
async fn load(id: &str) -> Result<(Environment, Option<EnvironmentVersion>), ApiError> {
    let env = api::hosted_agents::environment(id).await?;
    let version = match env.latest_version {
        Some(n) => Some(api::hosted_agents::version(id, n).await?),
        None => None,
    };
    Ok((env, version))
}

/// One text per version, for the diff of the history: the Dockerfile then each file.
fn source_text(s: &EnvironmentSource) -> String {
    let mut text = format!("# Dockerfile\n{}", s.dockerfile);
    for (path, content) in &s.files {
        text.push_str(&format!("\n# {path}\n{content}"));
    }
    text
}

#[component]
pub(super) fn EnvironmentEditor(env_id: String, on_back: Callback<()>) -> Element {
    let can_write = access::can("environments:write");
    let can_build = access::can("environments:build");
    let mut generation = use_signal(|| 0u32);
    let load_id = env_id.clone();
    let detail = use_resource(move || {
        let id = load_id.clone();
        let gen = generation();
        async move { (gen, load(&id).await) }
    });

    let mut env = use_signal(|| Option::<Environment>::None);
    // Source the draft started from: the dirty check compares with it.
    let mut base = use_signal(|| Option::<EnvironmentSource>::None);
    let mut shown_version = use_signal(|| Option::<i32>::None);
    let mut dockerfile = use_signal(String::new);
    let mut files = use_signal(BTreeMap::<String, String>::new);
    let mut build_args = use_signal(BTreeMap::<String, String>::new);
    let mut init_done = use_signal(|| None::<u32>);
    use_effect(move || {
        let Some((gen, Ok((e, v)))) = &*detail.read() else {
            return;
        };
        let gen = *gen;
        if gen != generation() || init_done() == Some(gen) {
            return;
        }
        env.set(Some(e.clone()));
        let source = v.as_ref().map(|v| v.source.clone());
        dockerfile.set(
            source
                .as_ref()
                .map(|s| s.dockerfile.clone())
                .unwrap_or_default(),
        );
        files.set(source.as_ref().map(|s| s.files.clone()).unwrap_or_default());
        build_args.set(
            source
                .as_ref()
                .map(|s| s.build_args.clone())
                .unwrap_or_default(),
        );
        shown_version.set(v.as_ref().map(|v| v.summary.number));
        base.set(source);
        init_done.set(Some(gen));
    });
    let load_error = match &*detail.read() {
        Some((_, Err(e))) => Some(crate::api::error_i18n::localize(e)),
        _ => None,
    };

    // `None` = the Dockerfile tab.
    let mut tab = use_signal(|| Option::<String>::None);
    let new_file = use_signal(String::new);
    let mut renaming = use_signal(|| Option::<String>::None);
    let mut panel = use_signal(|| Option::<Panel>::None);
    let mut toggle = move |which: Panel| {
        panel.set(Some(which).filter(|w| *panel.peek() != Some(*w)));
    };
    let mut builds_reload = use_signal(|| 0u32);
    // The strip reads the latest and the active one, the dock the log of one.
    let strip_id = env_id.clone();
    let builds = use_resource(move || {
        let id = strip_id.clone();
        let _ = builds_reload();
        let _ = generation();
        async move { api::hosted_agents::builds(&id).await }
    });
    let build_list: Vec<EnvironmentBuild> = match &*builds.value().read() {
        Some(Ok(p)) => p.results.clone(),
        _ => Vec::new(),
    };
    // Read again while an image is built or scanned.
    let live = build_list.iter().any(|b| {
        b.state == EnvironmentBuildState::Building
            || b.scan_state == Some(EnvironmentScanState::Scanning)
    });
    let mut polling = use_signal(|| false);
    use_effect(use_reactive!(|live| polling.set(live)));
    use_future(move || async move {
        loop {
            crate::util::sleep(std::time::Duration::from_secs(super::POLL_SECS)).await;
            if *polling.peek() {
                builds_reload.with_mut(|r| *r += 1);
            }
        }
    });
    let mut output_open = use_signal(|| false);
    // The build whose log is at the bottom: the one picked, else the newest.
    let mut log_of = use_signal(|| Option::<String>::None);
    let logged = match log_of() {
        Some(id) => build_list.iter().find(|b| b.id == id).cloned(),
        None => build_list.iter().max_by_key(|b| b.number).cloned(),
    };
    let logged_id = logged.as_ref().map(|b| b.id.clone());
    let logs_env = env_id.clone();
    let log = use_resource(use_reactive!(|logged_id| {
        let env = logs_env.clone();
        let _ = builds_reload();
        async move {
            match logged_id {
                Some(build) => api::hosted_agents::build_logs(&env, &build).await,
                None => Ok(Vec::new()),
            }
        }
    }));
    let log = log.value().read().clone();

    let draft = move || EnvironmentSource {
        dockerfile: dockerfile(),
        files: files(),
        build_args: build_args(),
    };
    let dirty = match base() {
        Some(b) => b != draft(),
        None => !dockerfile().trim().is_empty() || !files().is_empty(),
    };

    let mut saving = use_signal(|| false);
    // The source a newer version refused, until the author reloads or overwrites.
    let mut conflict = use_signal(|| Option::<EnvironmentSource>::None);
    let mut save_source = move |source: EnvironmentSource, overwrite: bool| {
        let Some(e) = env() else { return };
        if saving() {
            return;
        }
        let sent = draft();
        saving.set(true);
        spawn(async move {
            let expected_latest = if overwrite {
                match api::hosted_agents::environment(&e.id).await {
                    Ok(now) => now.latest_version,
                    Err(err) => {
                        toasts::error(err);
                        saving.set(false);
                        return;
                    }
                }
            } else {
                e.latest_version
            };
            let input = EnvironmentVersionInput {
                source,
                expected_latest,
            };
            match api::hosted_agents::save_version(&e.id, &input).await {
                Ok(v) => {
                    toasts::info(t!("agents-env-saved", v : v.number).to_string());
                    // What was typed while it saved stays on screen, still to save.
                    if draft() == sent {
                        dockerfile.set(input.source.dockerfile.clone());
                        files.set(input.source.files.clone());
                        build_args.set(input.source.build_args.clone());
                    }
                    base.set(Some(input.source));
                    shown_version.set(Some(v.number));
                    env.with_mut(|e| {
                        if let Some(e) = e {
                            e.latest_version = Some(v.number);
                        }
                    });
                    panel.set(None);
                    builds_reload.with_mut(|r| *r += 1);
                }
                Err(err) if err.is_version_conflict() => {
                    panel.set(None);
                    conflict.set(Some(input.source));
                }
                Err(err) => toasts::error(err),
            }
            saving.set(false);
        });
    };

    // A build activated or a setting saved: the environment is read again, never the files,
    // so a draft not saved yet stays.
    let refresh_id = env_id.clone();
    let refresh_env = use_callback(move |()| {
        let id = refresh_id.clone();
        spawn(async move {
            match api::hosted_agents::environment(&id).await {
                Ok(mut e) => {
                    // Still the version the draft started from: a save made by someone else
                    // in between must be refused, not overwritten.
                    e.latest_version = env.peek().as_ref().and_then(|e| e.latest_version);
                    env.set(Some(e));
                }
                Err(e) => toasts::error(e),
            }
            builds_reload.with_mut(|r| *r += 1);
        });
    });

    let build_id = env_id.clone();
    let start_build = move |_| {
        let Some(number) = shown_version() else {
            return;
        };
        let id = build_id.clone();
        spawn(async move {
            match api::hosted_agents::start_build(&id, number).await {
                Ok(_) => {
                    toasts::info(t!("agents-env-build-started", v : number).to_string());
                    log_of.set(None);
                    output_open.set(true);
                    builds_reload.with_mut(|r| *r += 1);
                }
                Err(e) => toasts::error(e),
            }
        });
    };

    let history_id = env_id.clone();
    let history = use_resource(move || {
        let id = history_id.clone();
        let open = panel() == Some(Panel::History);
        let _ = generation();
        async move {
            if !open {
                return None;
            }
            // shortcut: one request per version, the 20 latest; a list with sources would do it in one.
            let list = async {
                let summaries = api::hosted_agents::versions(&id).await?;
                let mut out = Vec::new();
                for s in summaries.results {
                    out.push(api::hosted_agents::version(&id, s.number).await?);
                }
                Ok::<_, ApiError>(out)
            };
            Some(list.await)
        }
    });
    let history_versions: Vec<EnvironmentVersion> = match &*history.value().read() {
        Some(Some(Ok(v))) => v.clone(),
        _ => Vec::new(),
    };
    let rows = match &*history.value().read() {
        Some(Some(Ok(v))) => Some(Ok(v
            .iter()
            .map(|v| VersionRow {
                version: v.summary.number,
                yaml: source_text(&v.source),
                created_at: v.summary.created_at.clone(),
                provenance: Some(v.summary.provenance.clone()),
                note: None,
            })
            .collect())),
        Some(Some(Err(e))) => Some(Err(e.clone())),
        _ => None,
    };
    let find_version = move |n: i32, list: &[EnvironmentVersion]| {
        list.iter().find(|v| v.summary.number == n).cloned()
    };

    let Some(current) = env() else {
        return rsx! {
            div { class: "p-4 space-y-3",
                button {
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| on_back.call(()),
                    icons::ArrowLeft { class: "h-4 w-4" }
                    {t!("eshell-back")}
                }
                if let Some(e) = load_error {
                    p { class: "text-sm text-alarm", "{e}" }
                }
            }
        };
    };
    let latest = current.latest_version.unwrap_or(0);
    let open_list = history_versions.clone();
    let restore_list = history_versions;
    let selected = tab();
    let text = match &selected {
        None => dockerfile(),
        Some(path) => files().get(path).cloned().unwrap_or_default(),
    };
    let base_source = base();
    let changed = |path: Option<&str>| -> bool {
        let now = match path {
            None => Some(dockerfile()),
            Some(p) => files().get(p).cloned(),
        };
        let then = match (path, &base_source) {
            (None, Some(b)) => Some(b.dockerfile.clone()),
            (Some(p), Some(b)) => b.files.get(p).cloned(),
            (_, None) => None,
        };
        now != then
    };
    let file_rows: Vec<(String, bool)> = files()
        .keys()
        .map(|k| (k.clone(), changed(Some(k))))
        .collect();
    let dockerfile_changed = changed(None);
    let context_kb =
        (dockerfile().len() + files().values().map(String::len).sum::<usize>()).div_ceil(1024);
    let open_name = selected.clone().unwrap_or_else(|| "Dockerfile".to_string());
    let args_count = build_args().len();
    let log_empty = match &logged {
        Some(b) if b.state == EnvironmentBuildState::Failed => {
            t!("agents-env-log-none").to_string()
        }
        _ => t!("agents-env-log-empty").to_string(),
    };
    let dock_title = match &logged {
        Some(b) => t!("agents-env-log-of", v : b.number).to_string(),
        None => t!("agents-env-log").to_string(),
    };
    rsx! {
        EditorShell {
            on_back,
            title: current.name.clone(),
            status:
            if dirty {
                EditorStatus::new(
                        StatusTone::Amber,
                        t!("agents-env-stage-draft", v : latest + 1).to_string(),
                    )
            } else {
                EditorStatus::new(StatusTone::Slate, t!("eshell-status-saved").to_string())
            },
            actions: rsx! {
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::Settings),
                    onclick: move |_| toggle(Panel::Settings),
                    {t!("agents-env-settings")}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::History),
                    onclick: move |_| toggle(Panel::History),
                    icons::History { class: "h-4 w-4" }
                    {t!("agents-env-history")}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::Builds),
                    onclick: move |_| toggle(Panel::Builds),
                    {t!("agents-builds")}
                }
                // One filled action: save a draft, else build the version shown.
                if dirty && can_write {
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: saving(),
                        onclick: move |_| save_source(draft(), false),
                        icons::Save { class: "h-4 w-4" }
                        {t!("agents-env-save-next", v : latest + 1)}
                    }
                } else if can_build {
                    if let Some(v) = shown_version() {
                        button {
                            class: BTN_PRIMARY_SM,
                            title: t!("agents-env-build-hint").to_string(),
                            onclick: start_build,
                            {t!("agents-env-build-version", v : v)}
                        }
                    }
                }
            },
            canvas: rsx! {
                div { class: "flex h-full flex-col bg-surface",
                    div { class: "shrink-0 overflow-x-auto border-b border-line px-3 py-1.5",
                        LifecycleStrip {
                            env: current.clone(),
                            builds: build_list.clone(),
                            shown: shown_version(),
                            latest,
                            dirty,
                        }
                    }
                    div { class: "flex min-h-0 flex-1 flex-col md:flex-row",
                        section {
                            class: "flex max-h-40 shrink-0 flex-col overflow-y-auto border-b border-line md:max-h-none md:w-60 md:border-b-0 md:border-r",
                            aria_label: t!("agents-env-files").to_string(),
                            ul { class: "space-y-0.5 p-1.5",
                                FileItem {
                                    name: "Dockerfile".to_string(),
                                    selected: selected.is_none(),
                                    changed: dockerfile_changed,
                                    on_pick: move |_| {
                                        renaming.set(None);
                                        tab.set(None);
                                    },
                                }
                                for (name, is_changed) in file_rows {
                                    FileItem {
                                        key: "{name}",
                                        name: name.clone(),
                                        selected: selected.as_deref() == Some(name.as_str()),
                                        changed: is_changed,
                                        on_pick: move |_| {
                                            renaming.set(None);
                                            tab.set(Some(name.clone()));
                                        },
                                    }
                                }
                            }
                            if can_write {
                                NewFile {
                                    files,
                                    tab,
                                    new_file,
                                    renaming,
                                }
                            }
                            p { class: "px-3 py-2 text-xs text-slate",
                                {t!("agents-env-context-used", kb : context_kb)}
                                " "
                                {t!("agents-env-files-hint")}
                            }
                        }
                        div { class: "flex min-h-0 min-w-0 flex-1 flex-col",
                            div { class: "flex shrink-0 items-center gap-2 overflow-x-auto border-b border-line px-3 py-1.5 *:shrink-0 *:whitespace-nowrap",
                                span { class: "font-mono text-sm text-slate", {open_name.clone()} }
                                if can_write {
                                    if let Some(path) = selected.clone() {
                                        FileActions {
                                            path,
                                            files,
                                            tab,
                                            renaming,
                                        }
                                    }
                                }
                                button {
                                    class: BTN_SECONDARY_SM,
                                    aria_pressed: panel() == Some(Panel::Args),
                                    onclick: move |_| toggle(Panel::Args),
                                    {t!("agents-env-build-args")}
                                    if args_count > 0 {
                                        span { class: "text-slate", "{args_count}" }
                                    }
                                }
                            }
                            div { class: "min-h-0 flex-1",
                                {
                                    rsx! {
                                        FunctionCodeEditor {
                                            key: "{open_name}",
                                            value: text,
                                            language: CodeLang::of_path(&open_name),
                                            readonly: !can_write,
                                            label: open_name.clone(),
                                            oninput: move |value: String| {
                                                match tab() {
                                                    None => dockerfile.set(value),
                                                    Some(path) => {
                                                        files.write().insert(path, value);
                                                    }
                                                }
                                            },
                                        }
                                    }
                                }
                            }
                        }
                    }
                    EditorDock {
                        title: dock_title,
                        status: rsx! {
                            match &logged {
                                Some(b) => rsx! {
                                    BuildState { state: b.state }
                                },
                                None => rsx! {
                                    span { class: "truncate", {t!("agents-env-stage-no-build")} }
                                },
                            }
                        },
                        open: output_open,
                        super::JobLog { log, empty: log_empty }
                    }
                }
            },
        }
        if let Some(source) = conflict() {
            ConflictDialog {
                on_reload: move |_| {
                    conflict.set(None);
                    generation.with_mut(|g| *g += 1);
                },
                on_overwrite: move |_| {
                    conflict.set(None);
                    save_source(source.clone(), true);
                },
                on_close: move |_| conflict.set(None),
            }
        }
        match panel() {
            Some(Panel::Builds) => rsx! {
                SideDrawer {
                    title: t!("agents-builds").to_string(),
                    subtitle: t!("agents-env-builds-hint").to_string(),
                    on_close: move |_| panel.set(None),
                    BuildsPanel {
                        env: current.clone(),
                        rows: build_list,
                        on_log: move |id: String| {
                            log_of.set(Some(id));
                            output_open.set(true);
                        },
                        on_changed: refresh_env,
                    }
                }
            },
            Some(Panel::Args) => rsx! {
                SideDrawer {
                    title: t!("agents-env-build-args").to_string(),
                    subtitle: t!("agents-env-build-args-hint").to_string(),
                    on_close: move |_| panel.set(None),
                    div { class: "p-4",
                        BuildArgs { build_args, can_write }
                    }
                }
            },
            Some(Panel::Settings) => rsx! {
                SideDrawer {
                    title: t!("agents-env-settings").to_string(),
                    on_close: move |_| panel.set(None),
                    div { class: "p-4",
                        {
                            rsx! {
                                Settings {
                                    key: "{current.version}",
                                    env: current.clone(),
                                    on_saved: move |_| refresh_env.call(()),
                                }
                            }
                        }
                    }
                }
            },
            Some(Panel::History) => rsx! {
                VersionsDrawer {
                    rows,
                    active_version: latest,
                    can_write,
                    approve: Some(("environment", env_id.clone())),
                    on_close: move |_| panel.set(None),
                    on_open: move |row: VersionRow| {
                        if let Some(v) = find_version(row.version, &open_list) {
                            dockerfile.set(v.source.dockerfile.clone());
                            files.set(v.source.files.clone());
                            build_args.set(v.source.build_args.clone());
                            shown_version.set(Some(v.summary.number));
                            base.set(Some(v.source));
                            tab.set(None);
                            panel.set(None);
                        }
                    },
                    on_restore: move |n: i32| {
                        if let Some(v) = find_version(n, &restore_list) {
                            save_source(v.source, false);
                        }
                    },
                }
            },
            None => rsx! {},
        }
    }
}

/// What the right drawer shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Builds,
    Args,
    Settings,
    History,
}

pub(super) fn build_state(state: EnvironmentBuildState) -> String {
    match state {
        EnvironmentBuildState::Building => t!("agents-build-building").to_string(),
        EnvironmentBuildState::Ready => t!("agents-build-ready").to_string(),
        EnvironmentBuildState::Failed => t!("agents-build-failed").to_string(),
    }
}

/// State of a build in the dock, coloured.
#[component]
fn BuildState(state: EnvironmentBuildState) -> Element {
    let class = match state {
        EnvironmentBuildState::Building => "truncate text-ink",
        EnvironmentBuildState::Ready => "truncate text-green-800",
        EnvironmentBuildState::Failed => "truncate font-semibold text-red-700",
    };
    rsx! {
        span { class, {build_state(state)} }
    }
}

/// Where the source, the latest build and the active build stand: what runs execute.
#[component]
pub(super) fn LifecycleStrip(
    env: Environment,
    builds: Vec<EnvironmentBuild>,
    shown: Option<i32>,
    latest: i32,
    dirty: bool,
) -> Element {
    let source = match (dirty, shown) {
        (true, _) => t!("agents-env-stage-draft", v : latest + 1).to_string(),
        (false, Some(v)) => t!("agents-env-stage-source", v : v).to_string(),
        (false, None) => t!("agents-env-no-version").to_string(),
    };
    let newest = builds.iter().max_by_key(|b| b.number);
    let build = match newest {
        Some(b) => {
            t!("agents-env-stage-build", v : b.number, state : build_state(b.state)).to_string()
        }
        None => t!("agents-env-stage-no-build").to_string(),
    };
    let active = env
        .active_build_id
        .as_ref()
        .and_then(|id| builds.iter().find(|b| &b.id == id));
    let chip = "inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-sm";
    rsx! {
        div {
            class: "flex flex-wrap items-center gap-2",
            aria_label: t!("agents-env-stage-label").to_string(),
            span { class: "{chip} border-line-strong bg-surface text-ink",
                if dirty {
                    span {
                        class: "h-2 w-2 rotate-45 bg-warn",
                        aria_hidden: "true",
                    }
                }
                {source}
                if !dirty && shown.is_some_and(|v| v != latest) {
                    span { class: "text-xs text-warn-text",
                        {t!("agents-env-old-version", latest : latest)}
                    }
                }
            }
            icons::ChevronRight { class: "h-4 w-4 text-gray-400" }
            span { class: "{chip} border-line bg-surface text-slate", {build} }
            icons::ChevronRight { class: "h-4 w-4 text-gray-400" }
            if let Some(b) = active {
                span { class: "{chip} border-signal-300 bg-signal-50 text-signal-900",
                    span {
                        class: "h-2 w-2 rounded-full bg-signal",
                        aria_hidden: "true",
                    }
                    {t!("agents-env-stage-active", v : b.number)}
                }
            } else {
                span { class: "{chip} border-line bg-surface text-warn-text",
                    span {
                        class: "h-2 w-2 rotate-45 bg-warn",
                        aria_hidden: "true",
                    }
                    {t!("agents-env-stage-no-active")}
                }
            }
        }
    }
}

#[component]
fn FileItem(name: String, selected: bool, changed: bool, on_pick: EventHandler<()>) -> Element {
    let class = if selected {
        "flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left font-mono text-xs bg-signal-50 text-signal-900"
    } else {
        "flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left font-mono text-xs text-gray-700 hover:bg-gray-50"
    };
    rsx! {
        li {
            button {
                class,
                r#type: "button",
                aria_current: if selected { "true" } else { "false" },
                onclick: move |_| on_pick.call(()),
                span { class: "min-w-0 break-all", {name.clone()} }
                if changed {
                    span {
                        class: "h-2 w-2 shrink-0 rotate-45 bg-warn",
                        role: "img",
                        aria_label: t!("agents-env-file-changed").to_string(),
                    }
                }
            }
        }
    }
}

/// A new file, named first. Paths are checked by the server.
#[component]
fn NewFile(
    files: Signal<BTreeMap<String, String>>,
    tab: Signal<Option<String>>,
    new_file: Signal<String>,
    renaming: Signal<Option<String>>,
) -> Element {
    let mut files = files;
    let mut tab = tab;
    let mut new_file = new_file;
    let mut renaming = renaming;
    let name = new_file().trim().to_string();
    let can_add = !name.is_empty() && name != "Dockerfile" && !files().contains_key(&name);
    let mut add = move || {
        let name = new_file().trim().to_string();
        files.write().insert(name.clone(), String::new());
        renaming.set(None);
        tab.set(Some(name));
        new_file.set(String::new());
    };
    rsx! {
        div { class: "flex items-center gap-1 px-1.5 pb-1.5",
            input {
                class: "{INPUT} min-w-0 flex-1 font-mono text-xs",
                placeholder: t!("agents-env-file-placeholder").to_string(),
                aria_label: t!("agents-env-file-new").to_string(),
                value: "{new_file}",
                oninput: move |e| new_file.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Named(NamedKey::Enter) && can_add {
                        add();
                    }
                },
            }
            button {
                class: BTN_GHOST,
                r#type: "button",
                disabled: !can_add,
                aria_label: t!("agents-env-file-add").to_string(),
                title: t!("agents-env-file-add").to_string(),
                onclick: move |_| add(),
                icons::Plus { class: "h-4 w-4" }
            }
        }
    }
}

/// Rename or remove the open file.
#[component]
fn FileActions(
    path: String,
    files: Signal<BTreeMap<String, String>>,
    tab: Signal<Option<String>>,
    renaming: Signal<Option<String>>,
) -> Element {
    let mut files = files;
    let mut tab = tab;
    let mut renaming = renaming;
    let rename_to = renaming().unwrap_or_default().trim().to_string();
    let can_rename =
        !rename_to.is_empty() && rename_to != "Dockerfile" && !files().contains_key(&rename_to);
    if renaming().is_some() {
        let from = path.clone();
        return rsx! {
            div { class: "flex items-center gap-2",
                input {
                    class: "{INPUT} font-mono text-xs",
                    aria_label: t!("agents-env-file-rename").to_string(),
                    value: "{rename_to}",
                    oninput: move |e| renaming.set(Some(e.value())),
                }
                button {
                    class: BTN_SECONDARY_SM,
                    disabled: !can_rename,
                    onclick: move |_| {
                        let to = renaming().unwrap_or_default().trim().to_string();
                        let content = files.write().remove(&from);
                        if let Some(content) = content {
                            files.write().insert(to.clone(), content);
                        }
                        tab.set(Some(to));
                        renaming.set(None);
                    },
                    {t!("common-save")}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| renaming.set(None),
                    {t!("common-cancel")}
                }
            }
        };
    }
    let rename_from = path.clone();
    rsx! {
        div { class: "flex items-center gap-1",
            button {
                class: BTN_GHOST,
                onclick: move |_| renaming.set(Some(rename_from.clone())),
                {t!("agents-env-file-rename")}
            }
            button {
                class: BTN_GHOST,
                onclick: move |_| {
                    files.write().remove(&path);
                    tab.set(None);
                },
                {t!("agents-env-file-remove")}
            }
        }
    }
}

/// `--build-arg` values of the version, part of its source.
#[component]
fn BuildArgs(build_args: Signal<BTreeMap<String, String>>, can_write: bool) -> Element {
    let mut build_args = build_args;
    let rows: Vec<(String, String)> = build_args()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    rsx! {
        div { class: "space-y-2",
            if can_write {
                KvList {
                    rows,
                    generated: false,
                    on_change: move |rows: Vec<(String, String)>| build_args.set(rows.into_iter().collect()),
                }
            } else if rows.is_empty() {
                p { class: "text-sm text-slate", {t!("agents-env-build-args-none")} }
            } else {
                dl { class: "grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 font-mono text-xs",
                    for (k, v) in rows {
                        dt { key: "{k}", class: "text-slate", {k.clone()} }
                        dd { class: "text-ink break-all", {v} }
                    }
                }
            }
        }
    }
}

/// Name, description and registry of the environment, then where its runs execute (D763).
#[component]
fn Settings(env: Environment, on_saved: EventHandler<()>) -> Element {
    let can_write = access::can("environments:write");
    let can_isolate = access::can("environments:build");
    let mut name = use_signal(|| env.name.clone());
    let mut description = use_signal(|| env.description.clone());
    let mut registry = use_signal(|| env.registry_id.clone());
    let mut busy = use_signal(|| false);
    let registries = use_resource(move || async move { api::hosted_agents::registries().await });
    let options: Vec<(String, String)> = match &*registries.value().read() {
        Some(Ok(p)) => p
            .iter()
            .map(|r| {
                (
                    r.id.clone(),
                    format!("{} · {}/{}", r.name, r.host, r.repository),
                )
            })
            .collect(),
        _ => Vec::new(),
    };
    let changed =
        name() != env.name || description() != env.description || registry() != env.registry_id;
    let (id, version) = (env.id.clone(), env.version);
    let mut conflict = use_signal(|| false);
    let save = use_callback(move |overwrite: bool| {
        let mut input = EnvironmentInput {
            name: name().trim().to_string(),
            description: description().trim().to_string(),
            registry_id: registry(),
            expected_version: Some(version),
        };
        let id = id.clone();
        busy.set(true);
        spawn(async move {
            if overwrite {
                match api::hosted_agents::environment(&id).await {
                    Ok(now) => input.expected_version = Some(now.version),
                    Err(e) => {
                        busy.set(false);
                        toasts::error(e);
                        return;
                    }
                }
            }
            let result = api::hosted_agents::update_environment(&id, &input).await;
            busy.set(false);
            match result {
                Ok(_) => {
                    toasts::info(t!("agents-env-settings-saved").to_string());
                    on_saved.call(());
                }
                Err(e) if e.is_version_conflict() => conflict.set(true),
                Err(e) => toasts::error(e),
            }
        });
    });
    let isolation_id = env.id.clone();
    let set_isolation = use_callback(move |isolation: Isolation| {
        let id = isolation_id.clone();
        spawn(async move {
            let input = IsolationInput {
                isolation,
                expected_version: version,
            };
            match api::hosted_agents::set_isolation(&id, &input).await {
                Ok(_) => {
                    toasts::info(t!("agents-isolation-saved").to_string());
                    on_saved.call(());
                }
                Err(e) => toasts::error(e),
            }
        });
    });
    rsx! {
        div { class: "space-y-4",
            div {
                label { r#for: "env-set-name", class: FIELD_LABEL, {t!("agents-field-name")} }
                input {
                    id: "env-set-name",
                    class: "{INPUT} w-full",
                    disabled: !can_write,
                    value: "{name}",
                    oninput: move |e| name.set(e.value()),
                }
            }
            div {
                label { r#for: "env-set-description", class: FIELD_LABEL,
                    {t!("agents-env-field-description")}
                }
                textarea {
                    id: "env-set-description",
                    class: "{INPUT} w-full",
                    rows: "2",
                    disabled: !can_write,
                    value: "{description}",
                    oninput: move |e| description.set(e.value()),
                }
            }
            div {
                label { r#for: "env-set-registry", class: FIELD_LABEL,
                    {t!("agents-env-field-registry")}
                }
                select {
                    id: "env-set-registry",
                    class: "{INPUT} w-full",
                    disabled: !can_write,
                    onchange: move |e| registry.set(e.value()),
                    for (rid, label) in options {
                        option {
                            key: "{rid}",
                            value: "{rid}",
                            selected: rid == registry(),
                            {label}
                        }
                    }
                }
            }
            if can_write {
                button {
                    class: BTN_SECONDARY,
                    disabled: !changed || busy() || name().trim().is_empty(),
                    onclick: move |_| save.call(false),
                    {t!("common-save")}
                }
            }
            if conflict() {
                ConflictDialog {
                    on_reload: move |_| {
                        conflict.set(false);
                        on_saved.call(());
                    },
                    on_overwrite: move |_| {
                        conflict.set(false);
                        save.call(true);
                    },
                    on_close: move |_| conflict.set(false),
                }
            }
            fieldset { class: "space-y-2",
                legend { class: FIELD_LABEL, {t!("agents-col-isolation")} }
                for (value, label, hint) in [
                    (Isolation::Pod, "agents-isolation-pod", "agents-isolation-pod-hint"),
                    (Isolation::Vm, "agents-isolation-vm", "agents-isolation-vm-hint"),
                ]
                {
                    label {
                        key: "{label}",
                        class: "flex items-start gap-2 text-sm",
                        input {
                            r#type: "radio",
                            name: "env-isolation",
                            class: "mt-1",
                            disabled: !can_isolate,
                            checked: env.isolation == value,
                            onchange: move |_| set_isolation.call(value),
                        }
                        span {
                            span { class: "block text-ink", {t!(label)} }
                            span { class: "block text-xs text-slate", {t!(hint)} }
                        }
                    }
                }
                if !can_isolate {
                    p { class: "text-xs text-slate", {t!("agents-ready-admin")} }
                }
            }
        }
    }
}
