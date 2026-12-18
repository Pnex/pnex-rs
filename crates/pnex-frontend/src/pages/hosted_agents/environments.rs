//! Environments tab (agents.md D702, D704, D748, D763): the list, a new environment, the
//! scan policy of the org. A row opens in the right drawer (D223), then on its editor.

use dioxus::prelude::*;
use dioxus_i18n::t;

use super::env_editor::LifecycleStrip;
use super::Fact;
use crate::api;
use crate::api::error::ApiError;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use crate::state::access;
use crate::state::toasts;
use pnex_core::environments::{
    Environment, EnvironmentActivate, EnvironmentBuildState, EnvironmentInput, Isolation, ScanMode,
    ScanPolicy, ScanThreshold,
};

fn isolation_label(isolation: Isolation) -> String {
    match isolation {
        Isolation::Pod => t!("agents-isolation-pod").to_string(),
        Isolation::Vm => t!("agents-isolation-vm").to_string(),
    }
}

/// Environments of the org with their active image.
#[component]
pub(super) fn EnvironmentsTab(
    reload: Signal<u32>,
    editing: Signal<Option<String>>,
    adding: Signal<bool>,
) -> Element {
    let mut editing = editing;
    let mut open = use_signal(|| Option::<String>::None);
    // D218: label filter ("name" or "name:value"), applied server-side.
    let filter_label = use_signal(String::new);
    let search = use_signal(String::new);
    let list = use_resource(move || {
        let (label, term) = (filter_label(), search());
        async move {
            let _ = reload();
            api::hosted_agents::environments(&label, &term).await
        }
    });
    // D218: own labels of the loaded rows.
    let row_labels = use_row_labels(pnex_core::resources::KIND_ENVIRONMENT, move || match &*list
        .value()
        .read()
    {
        Some(Ok(p)) => p.iter().map(|e| e.id.clone()).collect(),
        _ => Vec::new(),
    });
    let can_write = access::can("environments:write");
    let (state, is_empty, rows) = match &*list.value().read() {
        None => (None, false, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.is_empty(), p.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), false, Vec::new()),
    };
    let columns = vec![
        Column::new(t!("agents-col-name").to_string(), move |e: &Environment| {
            let description = e.description.clone();
            let labels = row_labels.get(&e.id).cloned().unwrap_or_default();
            rsx! {
                div { class: "text-sm font-medium text-ink", {e.name.clone()} }
                LabelChips { labels }
                if !description.is_empty() {
                    div { class: "text-xs text-slate mt-0.5", {description} }
                }
            }
        }),
        Column::new(t!("agents-col-image").to_string(), |e: &Environment| {
            let image = e.active_image.clone();
            rsx! {
                if let Some(image) = image {
                    span { class: "font-mono text-xs text-slate break-all", {image} }
                } else {
                    span { class: "text-sm text-slate", {t!("agents-no-image")} }
                }
            }
        }),
        Column::new(t!("agents-col-isolation").to_string(), |e: &Environment| {
            // Changed in the editor's settings (D763).
            rsx! {
                span { class: "text-sm text-slate", {isolation_label(e.isolation)} }
            }
        }),
        Column::new(t!("common-actions").to_string(), move |e: &Environment| {
            let id = e.id.clone();
            let label_id = id.clone();
            rsx! {
                div { class: "flex items-center justify-end gap-2",
                    LabelsButton {
                        kind: pnex_core::resources::KIND_ENVIRONMENT.to_string(),
                        id: label_id,
                        can_write,
                        on_changed: move |_| reload.with_mut(|r| *r += 1),
                    }
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| open.set(Some(id.clone())),
                        {t!("agents-env-open")}
                    }
                }
            }
        })
        .actions(),
    ];
    let shown = open().and_then(|id| rows.iter().find(|e| e.id == id).cloned());
    rsx! {
        if adding() {
            NewEnvironment { adding, editing }
        }
        if let Some(env) = shown {
            EnvironmentDrawer {
                key: "{env.id}",
                env,
                reload,
                on_close: move |_| open.set(None),
                on_edit: move |id| editing.set(Some(id)),
            }
        }
        div { class: "mb-4", ScanPolicyCard {} }
        FilterBar {
            SearchInput {
                placeholder: t!("common-search-name").to_string(),
                value: search,
                on_submit: move |_| {},
            }
            LabelFilterInput {
                placeholder: t!("resources-label-filter-placeholder").to_string(),
                value: filter_label,
                on_submit: move |_| reload.with_mut(|r| *r += 1),
            }
        }
        ListStates {
            state,
            is_empty,
            empty_message: t!("agents-environments-empty").to_string(),
            empty_detail: rsx! {
                p { class: "text-sm text-slate mt-2", {t!("agents-env-empty-hint")} }
            },
            DataTable {
                columns,
                rows,
                row_key: RowKey::new(|e: &Environment| e.id.clone()),
                manifest: "Environment",
                active: open(),
                on_row_click: move |id: String| open.set(Some(id)),
            }
        }
    }
}

/// An environment at a glance: where its image stands, who runs in it, its settings.
#[component]
fn EnvironmentDrawer(
    env: Environment,
    reload: Signal<u32>,
    on_close: EventHandler<()>,
    on_edit: EventHandler<String>,
) -> Element {
    let mut reload = reload;
    let of = env.id.clone();
    let builds = use_resource(move || {
        let id = of.clone();
        let _ = reload();
        async move { api::hosted_agents::builds(&id).await }
    });
    let agents = use_resource(|| async { api::hosted_agents::agents_all().await });
    let registries = use_resource(|| async { api::hosted_agents::registries().await });
    let builds = match &*builds.value().read() {
        Some(Ok(p)) => p.results.clone(),
        _ => Vec::new(),
    };
    let used_by: Option<Vec<String>> = match &*agents.value().read() {
        Some(Ok(list)) => Some(
            list.iter()
                .filter(|a| a.spec.environment_id.as_deref() == Some(env.id.as_str()))
                .map(|a| a.name.clone())
                .collect(),
        ),
        _ => None,
    };
    let registry = match &*registries.value().read() {
        Some(Ok(list)) => list
            .iter()
            .find(|r| r.id == env.registry_id)
            .map(|r| r.name.clone()),
        _ => None,
    };
    // The newest image built, when runs do not use it yet.
    let waiting = builds
        .iter()
        .filter(|b| b.state == EnvironmentBuildState::Ready && b.image.is_some())
        .max_by_key(|b| b.number)
        .filter(|b| env.active_build_id.as_deref() != Some(b.id.as_str()))
        .filter(|_| access::can("environments:build"))
        .map(|b| (b.id.clone(), b.number));
    let (env_id, edit_id, version) = (env.id.clone(), env.id.clone(), env.version);
    let activate = use_callback(move |build: String| {
        let id = env_id.clone();
        spawn(async move {
            let input = EnvironmentActivate {
                expected_version: version,
            };
            match api::hosted_agents::activate_build(&id, &build, &input).await {
                Ok(_) => toasts::info(t!("agents-env-activated").to_string()),
                Err(e) => toasts::error(e),
            }
            reload.with_mut(|r| *r += 1);
        });
    });
    let section = "space-y-2 border-b border-line px-4 py-4 last:border-b-0";
    let title = "text-sm font-semibold text-ink";
    let latest = env.latest_version;
    rsx! {
        SideDrawer {
            title: env.name.clone(),
            subtitle: (!env.description.is_empty()).then(|| env.description.clone()),
            on_close,
            footer: rsx! {
                button { class: BTN_PRIMARY_SM, onclick: move |_| on_edit.call(edit_id.clone()),
                    {t!("agents-env-edit")}
                }
                if let Some((build, number)) = waiting {
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| activate.call(build.clone()),
                        {t!("agents-ready-activate", v : number)}
                    }
                }
            },
            section { class: section,
                h4 { class: title, {t!("agents-env-stage-label")} }
                LifecycleStrip {
                    env: env.clone(),
                    builds,
                    shown: latest,
                    latest: latest.unwrap_or(0),
                    dirty: false,
                }
                if let Some(image) = env.active_image.clone() {
                    p { class: "break-all font-mono text-xs text-slate", {image} }
                }
            }
            section { class: section,
                h4 { class: title, {t!("agents-env-used-by")} }
                match used_by {
                    Some(list) if list.is_empty() => rsx! {
                        p { class: "text-sm text-slate", {t!("agents-env-used-none")} }
                    },
                    Some(list) => rsx! {
                        ul { class: "space-y-1 text-sm text-ink",
                            for name in list {
                                li { key: "{name}", {name.clone()} }
                            }
                        }
                    },
                    None => rsx! {},
                }
            }
            section { class: section,
                h4 { class: title, {t!("agents-env-settings")} }
                dl { class: "space-y-1.5",
                    Fact { label: t!("agents-col-isolation").to_string(),
                        {isolation_label(env.isolation)}
                    }
                    if let Some(name) = registry {
                        Fact { label: t!("agents-env-field-registry").to_string(), {name} }
                    }
                }
            }
        }
    }
}

/// Name, description and registry; the new environment opens on its editor.
#[component]
fn NewEnvironment(adding: Signal<bool>, editing: Signal<Option<String>>) -> Element {
    let mut name = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut registry = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut form_error = use_signal(|| Option::<ApiError>::None);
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
    let no_registry = matches!(&*registries.value().read(), Some(Ok(p)) if p.is_empty())
        || matches!(&*registries.value().read(), Some(Err(_)));
    let valid = !name().trim().is_empty() && !registry().is_empty();
    rsx! {
        FormDialog {
            title: t!("agents-env-new").to_string(),
            submit_label: t!("common-create").to_string(),
            on_close: move |_| adding.set(false),
            busy: busy(),
            valid,
            on_submit: move |_| {
                let input = EnvironmentInput {
                    name: name().trim().to_string(),
                    description: description().trim().to_string(),
                    registry_id: registry(),
                    expected_version: None,
                };
                busy.set(true);
                spawn(async move {
                    let result = api::hosted_agents::create_environment(&input).await;
                    busy.set(false);
                    match result {
                        Ok(env) => {
                            adding.set(false);
                            editing.set(Some(env.id));
                        }
                        Err(e) => form_error.set(Some(e)),
                    }
                });
            },
            div { class: "space-y-4",
                div {
                    label { r#for: "env-name", class: FIELD_LABEL, {t!("agents-field-name")} }
                    input {
                        id: "env-name",
                        class: "{INPUT} w-full",
                        value: "{name}",
                        oninput: move |e| name.set(e.value()),
                    }
                }
                div {
                    label { r#for: "env-description", class: FIELD_LABEL,
                        {t!("agents-env-field-description")}
                    }
                    input {
                        id: "env-description",
                        class: "{INPUT} w-full",
                        value: "{description}",
                        oninput: move |e| description.set(e.value()),
                    }
                }
                div {
                    label { r#for: "env-registry", class: FIELD_LABEL,
                        {t!("agents-env-field-registry")}
                    }
                    select {
                        id: "env-registry",
                        class: "{INPUT} w-full",
                        onchange: move |e| registry.set(e.value()),
                        option { value: "", {t!("agents-env-field-registry-pick")} }
                        for (id, label) in options {
                            option { key: "{id}", value: "{id}", {label} }
                        }
                    }
                    if no_registry {
                        p { class: "text-xs text-slate mt-1", {t!("agents-env-no-registry")} }
                    }
                }
                if let Some(err) = form_error() {
                    div { class: "bg-red-50 border border-red-200 rounded-lg p-3 text-sm text-red-700",
                        {crate::api::error_i18n::localize(&err)}
                    }
                }
            }
        }
    }
}

/// The scan policy of the org (D748): read by all, changed with `environments:build`.
#[component]
fn ScanPolicyCard() -> Element {
    let mut generation = use_signal(|| 0u32);
    let policy = use_resource(move || async move {
        let _ = generation();
        api::hosted_agents::scan_policy().await
    });
    let Some(Ok(current)) = policy.value().read().clone() else {
        return rsx! {};
    };
    let can_edit = access::can("environments:build");
    let save = move |next: ScanPolicy| {
        spawn(async move {
            match api::hosted_agents::set_scan_policy(&next).await {
                Ok(_) => toasts::info(t!("agents-env-policy-saved").to_string()),
                Err(e) => toasts::error(e),
            }
            generation.with_mut(|g| *g += 1);
        });
    };
    let thresholds = [
        (
            ScanThreshold::Critical,
            "critical",
            t!("agents-env-threshold-critical"),
        ),
        (ScanThreshold::High, "high", t!("agents-env-threshold-high")),
        (ScanThreshold::None, "none", t!("agents-env-threshold-none")),
    ];
    let modes = [
        (ScanMode::Signal, "signal", t!("agents-env-mode-signal")),
        (ScanMode::Refuse, "refuse", t!("agents-env-mode-refuse")),
    ];
    rsx! {
        div { class: "flex flex-wrap items-end gap-3",
            div {
                label { r#for: "scan-threshold", class: FIELD_LABEL,
                    {t!("agents-env-policy-threshold")}
                }
                select {
                    id: "scan-threshold",
                    class: "{INPUT}",
                    disabled: !can_edit,
                    onchange: move |e| {
                        let threshold = match e.value().as_str() {
                            "high" => ScanThreshold::High,
                            "none" => ScanThreshold::None,
                            _ => ScanThreshold::Critical,
                        };
                        save(ScanPolicy { threshold, ..current });
                    },
                    for (value, key, label) in thresholds {
                        option {
                            key: "{key}",
                            value: key,
                            selected: value == current.threshold,
                            {label}
                        }
                    }
                }
            }
            div {
                label { r#for: "scan-mode", class: FIELD_LABEL, {t!("agents-env-policy-mode")} }
                select {
                    id: "scan-mode",
                    class: "{INPUT}",
                    disabled: !can_edit,
                    onchange: move |e| {
                        let mode = if e.value() == "refuse" {
                            ScanMode::Refuse
                        } else {
                            ScanMode::Signal
                        };
                        save(ScanPolicy { mode, ..current });
                    },
                    for (value, key, label) in modes {
                        option {
                            key: "{key}",
                            value: key,
                            selected: value == current.mode,
                            {label}
                        }
                    }
                }
            }
        }
    }
}
