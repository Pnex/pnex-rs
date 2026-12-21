//! Page `/charts` (viz.md D1179): the charts of the org and of its packs, and the editor
//! of one (`?id=`): what it draws, or its YAML.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::chart::{parse, starter, Chart, ChartViolation, Starter};
use pnex_core::err_codes;
use pnex_core::ontology::PropertyKind;

use crate::api;
use crate::api::error_i18n::{localize, localize_code, localize_field};
use crate::app::Route;
use crate::components::chart_widget::ChartBody;
use crate::components::code_editing::CodeLang;
use crate::components::code_highlight::FunctionCodeEditor;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{page_slice, ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::editor_shell::{EditorShell, EditorStatus, StatusTone};
use crate::components::icons;
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::ontology::{short_time, tr};
use crate::components::ui::{
    BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT, MODE,
    MODE_ACTIVE,
};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access::can;
use crate::state::toasts;

fn open(id: String) {
    navigator().push(Route::Charts { id });
}

#[component]
pub fn Charts(id: String) -> Element {
    if id.is_empty() {
        rsx! {
            ChartList {}
        }
    } else {
        rsx! {
            ChartEditor { key: "{id}", id: id.clone() }
        }
    }
}

#[component]
fn ChartList() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let mut removing = use_signal(|| None::<Chart>);
    let mut page = use_signal(|| 0i64);
    let filter_label = use_signal(String::new);
    let search = use_signal(String::new);
    let list = use_resource(move || {
        let (label, term) = (filter_label(), search());
        async move {
            let _ = reload();
            api::charts::list(&label, &term).await
        }
    });
    let row_labels = use_row_labels(pnex_core::resources::KIND_CHART, move || {
        match &*list.read() {
            Some(Ok(all)) => {
                let own = all.iter().filter(|c| c.pack.is_none());
                own.map(|c| c.id.clone()).collect()
            }
            _ => Vec::new(),
        }
    });
    let (state, all) = match &*list.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let count = all.len() as i64;
    let rows = page_slice(&all, page().clamp(0, (count - 1).max(0) / PAGE_SIZE));
    let can_write = can("viz:write");
    let can_delete = can("viz:delete");
    let columns = vec![
        Column::new(t!("pipe-col-name").to_string(), move |c: &Chart| {
            let labels = row_labels.get(&c.id).cloned().unwrap_or_default();
            let name = tr(&c.name, &c.names);
            rsx! {
                span { class: "font-medium text-ink break-words", "{name}" }
                if !c.description.is_empty() {
                    p { class: "text-sm text-slate break-words", "{c.description}" }
                }
                LabelChips { labels }
            }
        }),
        Column::new(t!("charts-col-key").to_string(), |c: &Chart| {
            rsx! {
                code { class: "text-sm break-all", "{c.key}" }
            }
        })
        .secondary(),
        Column::new(t!("nb-col-updated").to_string(), |c: &Chart| {
            let when = c.updated_at.as_deref().map(short_time);
            rsx! {
                span { class: "tabular-nums",
                    {when.unwrap_or_else(|| t!("charts-from-pack").to_string())}
                }
            }
        })
        .secondary(),
        Column::new(String::new(), move |c: &Chart| {
            let row = c.clone();
            let id = c.id.clone();
            // A pack's chart is read only.
            if c.pack.is_some() {
                return rsx! {};
            }
            rsx! {
                span { class: "inline-flex flex-col items-stretch gap-2 md:flex-row md:items-center",
                    span { onclick: move |e: MouseEvent| e.stop_propagation(),
                        LabelsButton {
                            kind: pnex_core::resources::KIND_CHART.to_string(),
                            id,
                            can_write,
                            on_changed: move |_| reload.with_mut(|r| *r += 1),
                        }
                    }
                    if can_delete {
                        button {
                            class: DANGER_BTN,
                            r#type: "button",
                            onclick: move |e: MouseEvent| {
                                e.stop_propagation();
                                removing.set(Some(row.clone()));
                            },
                            {t!("common-delete")}
                        }
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    rsx! {
        ListLayout {
            title: t!("charts-title").to_string(),
            subtitle: Some(t!("charts-subtitle").to_string()),
            can_write,
            add_label: Some(t!("charts-add").to_string()),
            on_add: move |_| adding.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            filters: rsx! {
                FilterBar {
                    SearchInput {
                        placeholder: t!("common-search-name").to_string(),
                        value: search,
                        on_submit: move |_| {},
                        page: Some(page),
                    }
                    LabelFilterInput {
                        placeholder: t!("resources-label-filter-placeholder").to_string(),
                        value: filter_label,
                        on_submit: move |_| {
                            page.set(0);
                            reload.with_mut(|r| *r += 1);
                        },
                    }
                }
            },
            ListStates {
                state,
                is_empty: all.is_empty(),
                empty_message: t!("charts-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|c: &Chart| c.id.clone()),
                        on_row_click: move |id: String| open(id),
                    }
                    ListPager { count, page }
                }
            }
        }
        if adding() {
            NewChart { on_close: move |_| adding.set(false) }
        }
        if let Some(c) = removing() {
            ConfirmDialog {
                title: t!("charts-delete-title").to_string(),
                message: t!("charts-delete-message", name : c.name.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(None),
                on_confirm: move |_| {
                    let id = c.id.clone();
                    removing.set(None);
                    spawn(async move {
                        match api::charts::delete(&id).await {
                            Ok(()) => reload.with_mut(|r| *r += 1),
                            Err(e) => toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Reads {
    Query,
    Series,
    Objects,
}

/// A name, and what the chart reads first; its document says the rest.
#[component]
fn NewChart(on_close: EventHandler<()>) -> Element {
    let mut name = use_signal(String::new);
    let mut reads = use_signal(|| Reads::Query);
    // A device then one of its series, or a type then one of its properties.
    let mut of = use_signal(String::new);
    let mut what = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let series = use_resource(|| async {
        let found = api::telemetry::catalog().await;
        found.map(|c| c.series).unwrap_or_default()
    });
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let (owners, choices): (Vec<(String, String)>, Vec<(String, String)>) = match reads() {
        Reads::Query => Default::default(),
        Reads::Series => {
            let all = series.read().clone().unwrap_or_default();
            let devices: std::collections::BTreeSet<String> = all
                .iter()
                .map(|s| s.device_id.clone())
                .filter(|d| !d.is_empty())
                .collect();
            let metrics = all.iter().filter(|s| s.device_id == of());
            (
                devices.into_iter().map(|d| (d.clone(), d)).collect(),
                metrics
                    .map(|s| (s.metric.clone(), s.metric.clone()))
                    .collect(),
            )
        }
        Reads::Objects => {
            let all = types.read().clone().unwrap_or_default();
            let picked = all.iter().find(|v| v.def.key == of());
            let values = picked.iter().flat_map(|v| &v.def.properties).filter(|p| {
                matches!(
                    p.kind,
                    PropertyKind::Enum { .. } | PropertyKind::Text { .. } | PropertyKind::Bool
                )
            });
            (
                all.iter()
                    .map(|v| (v.def.key.clone(), tr(&v.def.name, &v.def.names)))
                    .collect(),
                values
                    .map(|p| (p.key.clone(), tr(&p.name, &p.names)))
                    .collect(),
            )
        }
    };
    let submit = move |_| {
        let (of, what) = (of.peek().clone(), what.peek().clone());
        let first = match *reads.peek() {
            Reads::Query => Starter::Query,
            Reads::Series => Starter::Series {
                device: &of,
                metric: &what,
            },
            Reads::Objects => Starter::Objects {
                type_key: &of,
                property: &what,
            },
        };
        let document = starter(&name.peek(), first);
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::charts::create(document).await {
                Ok(c) => open(c.id),
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    let kinds = [
        ("query", Reads::Query, t!("charts-reads-query").to_string()),
        (
            "series",
            Reads::Series,
            t!("charts-reads-series").to_string(),
        ),
        (
            "objects",
            Reads::Objects,
            t!("charts-reads-objects").to_string(),
        ),
    ];
    let (of_label, what_label) = if reads() == Reads::Objects {
        (
            t!("charts-type").to_string(),
            t!("charts-property").to_string(),
        )
    } else {
        (
            t!("charts-device").to_string(),
            t!("charts-metric").to_string(),
        )
    };
    rsx! {
        FormDialog {
            title: t!("charts-add").to_string(),
            submit_label: t!("common-create").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: !name.read().trim().is_empty()
                && (reads() == Reads::Query || !what.read().is_empty()),
            div {
                label { class: FIELD_LABEL, r#for: "chart-name", {t!("pipe-col-name")} }
                input {
                    id: "chart-name",
                    class: INPUT,
                    maxlength: "255",
                    value: "{name}",
                    oninput: move |e| name.set(e.value()),
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "chart-reads", {t!("charts-reads")} }
                select {
                    id: "chart-reads",
                    class: INPUT,
                    onchange: move |e| {
                        let v = e.value();
                        reads
                            .set(
                                match v.as_str() {
                                    "series" => Reads::Series,
                                    "objects" => Reads::Objects,
                                    _ => Reads::Query,
                                },
                            );
                        of.set(String::new());
                        what.set(String::new());
                    },
                    for (key, kind, label) in kinds {
                        option {
                            key: "{key}",
                            value: "{key}",
                            selected: kind == reads(),
                            "{label}"
                        }
                    }
                }
                p { class: FIELD_HELP, {t!("charts-reads-help")} }
            }
            if reads() != Reads::Query {
                div {
                    label { class: FIELD_LABEL, r#for: "chart-of", "{of_label}" }
                    select {
                        id: "chart-of",
                        class: INPUT,
                        onchange: move |e| {
                            of.set(e.value());
                            what.set(String::new());
                        },
                        option { value: "", selected: of.read().is_empty(), {t!("charts-choose")} }
                        for (key, label) in owners {
                            option {
                                key: "{key}",
                                value: "{key}",
                                selected: key == of(),
                                "{label}"
                            }
                        }
                    }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "chart-what", "{what_label}" }
                    select {
                        id: "chart-what",
                        class: INPUT,
                        disabled: of.read().is_empty(),
                        onchange: move |e| what.set(e.value()),
                        option { value: "", selected: what.read().is_empty(), {t!("charts-choose")} }
                        for (key, label) in choices {
                            option {
                                key: "{key}",
                                value: "{key}",
                                selected: key == what(),
                                "{label}"
                            }
                        }
                    }
                }
            }
            if let Some(e) = error() {
                p { class: FIELD_ERROR, role: "alert", "{e}" }
            }
        }
    }
}

fn violation_text(v: &ChartViolation) -> String {
    let token = v.token.as_str();
    let rule = if err_codes::exists(token) {
        localize_code(token, None, token)
    } else {
        match token {
            "yaml" => return t!("charts-wrong-yaml").to_string(),
            "invalid" | "required" => localize_field(&v.path, token),
            _ => token.to_string(),
        }
    };
    t!("charts-wrong", path: v.path.clone(), rule: rule).to_string()
}

#[component]
fn ChartEditor(id: String) -> Element {
    let mut base = use_signal(|| None::<Chart>);
    let mut text = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut versions = use_signal(|| false);
    let mut as_yaml = use_signal(|| false);
    let load = id.clone();
    let loaded = use_resource(move || {
        let id = load.clone();
        async move {
            api::charts::get(&id).await.map(|c| {
                text.set(c.document.clone());
                base.set(Some(c));
            })
        }
    });
    let state = loaded.read().clone();
    let current = base.read().clone();
    let (Some(Ok(())), Some(chart)) = (&state, current) else {
        return rsx! {
            div { class: "p-6",
                ListStates {
                    state,
                    is_empty: false,
                    empty_message: String::new(),
                }
            }
        };
    };
    let can_write = can("viz:write") && chart.pack.is_none();
    let dirty = *text.read() != chart.document;
    let read = parse(&text.read());
    let wrong = read.as_ref().err().cloned().unwrap_or_default();
    let title = match &read {
        Ok(doc) => tr(&doc.spec.name, &doc.spec.names),
        Err(_) => tr(&chart.name, &chart.names),
    };
    let (key, version) = (chart.key.clone(), chart.current_version_number);
    let status = if dirty {
        EditorStatus::new(StatusTone::Amber, t!("functions-dirty").to_string())
    } else if chart.pack.is_some() {
        EditorStatus::new(StatusTone::Slate, t!("charts-from-pack").to_string())
    } else {
        EditorStatus::new(StatusTone::Slate, t!("eshell-status-saved").to_string())
    };
    let valid = wrong.is_empty();
    let save_id = chart.id.clone();
    let save = move |_| {
        let id = save_id.clone();
        let document = text.peek().clone();
        busy.set(true);
        spawn(async move {
            match api::charts::update(&id, version.unwrap_or_default(), document).await {
                Ok(c) => {
                    base.set(Some(c));
                    toasts::success("toast-chart-saved");
                }
                // The text stays on screen: the author chooses what to do with it.
                Err(e) => toasts::error(localize(&e)),
            }
            busy.set(false);
        });
    };
    // The last text that reads: the chart stays when the text no longer does.
    let mut drawn = use_signal(|| None::<String>);
    if valid && drawn.peek().as_ref() != Some(&*text.peek()) {
        drawn.set(Some(text.peek().clone()));
    }
    let views = [
        (false, t!("chart-label").to_string()),
        (true, t!("charts-view-yaml").to_string()),
    ];
    rsx! {
        EditorShell {
            on_back: move |_| open(String::new()),
            title,
            status,
            version: version.map(i64::from),
            actions: rsx! {
                div {
                    class: "inline-flex rounded-md border border-line",
                    role: "group",
                    aria_label: t!("charts-view").to_string(),
                    for (yaml, label) in views {
                        button {
                            key: "{yaml}",
                            class: if yaml == as_yaml() { MODE_ACTIVE } else { MODE },
                            r#type: "button",
                            aria_pressed: yaml == as_yaml(),
                            onclick: move |_| as_yaml.set(yaml),
                            "{label}"
                        }
                    }
                }
                if chart.pack.is_none() {
                    button {
                        class: BTN_SECONDARY_SM,
                        aria_pressed: versions(),
                        onclick: move |_| versions.toggle(),
                        icons::History { class: "h-4 w-4" }
                        {t!("functions-history")}
                    }
                }
                if can_write {
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: !dirty || !valid || busy(),
                        onclick: save,
                        icons::Save { class: "h-4 w-4" }
                        {t!("common-save")}
                    }
                }
            },
            canvas: rsx! {
                div { class: "flex h-full flex-col",
                    if as_yaml() {
                        div { class: "min-h-0 flex-1",
                            FunctionCodeEditor {
                                value: text(),
                                language: CodeLang::Yaml,
                                readonly: !can_write,
                                label: t!("charts-document").to_string(),
                                oninput: move |v| text.set(v),
                            }
                        }
                    } else {
                        section {
                            class: "flex min-h-0 min-w-0 flex-1 flex-col bg-surface p-4",
                            aria_label: t!("charts-preview").to_string(),
                            ChartBody { chart: key, draft: drawn().map(|d| (version, d)) }
                        }
                    }
                    if !valid {
                        ul {
                            class: "max-h-40 shrink-0 space-y-1 overflow-y-auto border-t border-line px-3 py-2 text-sm text-red-700",
                            role: "alert",
                            for (i, v) in wrong.iter().enumerate() {
                                li { key: "{i}", {violation_text(v)} }
                            }
                        }
                    }
                }
            },
        }
        if versions() {
            Versions {
                id,
                active: version.unwrap_or_default(),
                can_write,
                on_close: move |_| versions.set(false),
                on_open: move |document| {
                    text.set(document);
                    versions.set(false);
                },
            }
        }
    }
}

#[component]
fn Versions(
    id: String,
    active: i32,
    can_write: bool,
    on_close: EventHandler<()>,
    on_open: EventHandler<String>,
) -> Element {
    let list = use_resource(move || {
        let id = id.clone();
        async move { api::charts::versions(&id).await }
    });
    let rows = list.read().clone().map(|r| {
        r.map(|all| {
            all.into_iter()
                .map(|v| VersionRow {
                    version: v.version_number,
                    yaml: v.document,
                    created_at: v.created_at,
                    provenance: Some(v.provenance),
                    note: None,
                })
                .collect()
        })
    });
    rsx! {
        VersionsDrawer {
            rows,
            active_version: active,
            can_write,
            approve: None,
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| on_open.call(row.yaml),
        }
    }
}
