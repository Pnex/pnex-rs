//! Editor of an environment (agents.md D702, D221, D222): its files on the left, the
//! open file and the build arguments in the middle, its builds and settings on the right,
//! and where the source, the latest build and the active build stand above. A save makes
//! a new version on the latest one read. Building and activating stay human gestures.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;

use super::agent_editor::sections::KvList;
use super::builds::BuildsPanel;
use crate::api;
use crate::api::error::ApiError;
use crate::components::icons;
use crate::components::ui::{
    BTN_GHOST, BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM, FIELD_LABEL, INPUT, TAB, TAB_ACTIVE,
    TAB_BAR,
};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access;
use crate::state::toasts;
use pnex_core::environments::{
    Environment, EnvironmentBuild, EnvironmentBuildState, EnvironmentInput, EnvironmentSource,
    EnvironmentVersion, EnvironmentVersionInput, Isolation, IsolationInput,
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
    let mut versions_open = use_signal(|| false);
    let mut builds_reload = use_signal(|| 0u32);
    let mut inspector = use_signal(|| Inspector::Builds);
    // The same list as the builds panel: the strip reads the latest and the active one.
    let strip_id = env_id.clone();
    let builds = use_resource(move || {
        let id = strip_id.clone();
        let _ = builds_reload();
        let _ = generation();
        async move { api::hosted_agents::builds(&id).await }
    });

    let draft = move || EnvironmentSource {
        dockerfile: dockerfile(),
        files: files(),
        build_args: build_args(),
    };
    let dirty = match base() {
        Some(b) => b != draft(),
        None => !dockerfile().trim().is_empty() || !files().is_empty(),
    };

    let save_source = move |source: EnvironmentSource| {
        let Some(e) = env() else { return };
        spawn(async move {
            let input = EnvironmentVersionInput {
                source,
                expected_latest: e.latest_version,
            };
            match api::hosted_agents::save_version(&e.id, &input).await {
                Ok(v) => toasts::info(t!("agents-env-saved", v : v.number).to_string()),
                Err(err) if err.status == Some(409) => {
                    toasts::error(t!("agents-env-save-conflict").to_string());
                }
                Err(err) => {
                    toasts::error(err);
                    return;
                }
            }
            versions_open.set(false);
            generation.with_mut(|g| *g += 1);
        });
    };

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
                    builds_reload.with_mut(|r| *r += 1);
                }
                Err(e) => toasts::error(e),
            }
        });
    };

    let history_id = env_id.clone();
    let history = use_resource(move || {
        let id = history_id.clone();
        let open = versions_open();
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
            div { class: "space-y-3",
                button {
                    class: BTN_SECONDARY_SM,
                    aria_label: t!("agents-env-back").to_string(),
                    onclick: move |_| on_back.call(()),
                    icons::ArrowLeft { class: "h-4 w-4" }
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
    let build_list: Vec<EnvironmentBuild> = match &*builds.value().read() {
        Some(Ok(p)) => p.results.clone(),
        _ => Vec::new(),
    };
    rsx! {
        div { class: "space-y-4",
            div { class: "flex items-start justify-between flex-wrap gap-3",
                div { class: "flex items-start gap-3 min-w-0",
                    button {
                        class: "{BTN_SECONDARY_SM} shrink-0",
                        aria_label: t!("agents-env-back").to_string(),
                        onclick: move |_| on_back.call(()),
                        icons::ArrowLeft { class: "h-4 w-4" }
                    }
                    div { class: "min-w-0",
                        h2 { class: "text-xl font-semibold text-ink break-words",
                            {current.name.clone()}
                        }
                        if !current.description.is_empty() {
                            p { class: "text-sm text-slate mt-0.5 break-words",
                                {current.description.clone()}
                            }
                        }
                    }
                }
                div { class: "flex items-center gap-2 shrink-0",
                    button {
                        class: BTN_SECONDARY,
                        onclick: move |_| versions_open.set(true),
                        icons::History { class: "h-4 w-4" }
                        {t!("agents-env-history")}
                    }
                    // One filled action: save a draft, else build the version shown.
                    if dirty && can_write {
                        button {
                            class: BTN_PRIMARY,
                            onclick: move |_| save_source(draft()),
                            icons::Save { class: "h-4 w-4" }
                            {t!("agents-env-save-next", v : latest + 1)}
                        }
                    } else if can_build {
                        if let Some(v) = shown_version() {
                            button {
                                class: BTN_PRIMARY,
                                title: t!("agents-env-build-hint").to_string(),
                                onclick: start_build,
                                {t!("agents-env-build-version", v : v)}
                            }
                        }
                    }
                }
            }
            LifecycleStrip {
                env: current.clone(),
                builds: build_list,
                shown: shown_version(),
                latest,
                dirty,
            }
            div { class: "grid grid-cols-1 lg:grid-cols-[13rem_minmax(0,1fr)] 2xl:grid-cols-[13rem_minmax(0,1fr)_24rem] gap-4 items-start",
                section {
                    class: "rounded-lg border border-line bg-surface",
                    aria_label: t!("agents-env-files").to_string(),
                    div { class: "flex items-center justify-between pl-3 pr-1 py-1.5 border-b border-line",
                        h3 { class: "text-sm font-semibold text-ink", {t!("agents-env-files")} }
                    }
                    ul { class: "p-1.5 space-y-0.5",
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
                    p { class: "px-3 py-2 border-t border-line text-xs text-slate",
                        {t!("agents-env-context-used", kb : context_kb)}
                        " "
                        {t!("agents-env-files-hint")}
                    }
                }
                div { class: "space-y-3 min-w-0",
                    div { class: "flex flex-wrap items-center justify-between gap-2 min-h-9",
                        span { class: "font-mono text-sm font-medium text-ink break-all",
                            {selected.clone().unwrap_or_else(|| "Dockerfile".to_string())}
                        }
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
                    }
                    textarea {
                        class: "{INPUT} w-full h-[28rem] font-mono text-xs leading-5",
                        spellcheck: "false",
                        aria_label: selected.clone().unwrap_or_else(|| "Dockerfile".to_string()),
                        readonly: !can_write,
                        value: "{text}",
                        oninput: move |e| {
                            let value = e.value();
                            match tab() {
                                None => dockerfile.set(value),
                                Some(path) => {
                                    files.write().insert(path, value);
                                }
                            }
                        },
                    }
                    BuildArgs { build_args, can_write }
                }
                div { class: "space-y-3 min-w-0 lg:col-span-2 2xl:col-span-1",
                    div { class: TAB_BAR, role: "tablist",
                        for (which, key) in [(Inspector::Builds, "agents-builds"), (Inspector::Settings, "agents-env-settings")] {
                            button {
                                key: "{key}",
                                class: if inspector() == which { TAB_ACTIVE } else { TAB },
                                r#type: "button",
                                role: "tab",
                                aria_selected: inspector() == which,
                                onclick: move |_| inspector.set(which),
                                {t!(key)}
                            }
                        }
                    }
                    if inspector() == Inspector::Builds {
                        BuildsPanel {
                            env: current.clone(),
                            reload: builds_reload,
                            on_changed: move |_| generation.with_mut(|g| *g += 1),
                        }
                    } else {
                        Settings {
                            key: "{current.version}",
                            env: current.clone(),
                            on_saved: move |_| generation.with_mut(|g| *g += 1),
                        }
                    }
                }
            }
            if versions_open() {
                VersionsDrawer {
                    rows,
                    active_version: latest,
                    can_write,
                    approve: Some(("environment", env_id.clone())),
                    on_close: move |_| versions_open.set(false),
                    on_open: move |row: VersionRow| {
                        if let Some(v) = find_version(row.version, &open_list) {
                            dockerfile.set(v.source.dockerfile.clone());
                            files.set(v.source.files.clone());
                            build_args.set(v.source.build_args.clone());
                            shown_version.set(Some(v.summary.number));
                            base.set(Some(v.source));
                            tab.set(None);
                            versions_open.set(false);
                        }
                    },
                    on_restore: move |n: i32| {
                        if let Some(v) = find_version(n, &restore_list) {
                            save_source(v.source);
                        }
                    },
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Inspector {
    Builds,
    Settings,
}

fn build_state(state: EnvironmentBuildState) -> String {
    match state {
        EnvironmentBuildState::Building => t!("agents-build-building").to_string(),
        EnvironmentBuildState::Ready => t!("agents-build-ready").to_string(),
        EnvironmentBuildState::Failed => t!("agents-build-failed").to_string(),
    }
}

/// Where the source, the latest build and the active build stand: what runs execute.
#[component]
fn LifecycleStrip(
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
    let chip = "inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md border text-sm";
    rsx! {
        div {
            class: "flex flex-wrap items-center gap-2 rounded-lg border border-line bg-gray-50 px-3 py-2",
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
        div { class: "rounded-lg border border-line bg-surface p-3 space-y-2",
            h3 { class: "text-sm font-semibold text-ink", {t!("agents-env-build-args")} }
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
            p { class: "text-xs text-slate", {t!("agents-env-build-args-hint")} }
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
            .results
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
    let save = move |_| {
        let input = EnvironmentInput {
            name: name().trim().to_string(),
            description: description().trim().to_string(),
            registry_id: registry(),
            expected_version: Some(version),
        };
        let id = id.clone();
        busy.set(true);
        spawn(async move {
            let result = api::hosted_agents::update_environment(&id, &input).await;
            busy.set(false);
            match result {
                Ok(_) => {
                    toasts::info(t!("agents-env-settings-saved").to_string());
                    on_saved.call(());
                }
                Err(e) if e.status == Some(409) => {
                    toasts::error(t!("agents-env-save-conflict").to_string());
                    on_saved.call(());
                }
                Err(e) => toasts::error(e),
            }
        });
    };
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
        div { class: "rounded-lg border border-line bg-surface p-3 space-y-4",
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
                    onclick: save,
                    {t!("common-save")}
                }
            }
            fieldset { class: "border-t border-line pt-3 space-y-2",
                legend { class: "{FIELD_LABEL} pt-3", {t!("agents-col-isolation")} }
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
