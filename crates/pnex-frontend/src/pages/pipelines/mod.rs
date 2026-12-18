//! Data pipelines (pipelines.md §6.3, lot OP1.5): `/pipelines` lists pipelines,
//! tables, chained runs and connectors; `/pipelines/:id` is the studio of a pipeline,
//! `/pipelines/tables/:id` the page of a table.

mod board;
pub(crate) mod connector_form;
pub(crate) mod connectors;
mod graph;
mod lineage;
mod modes;
mod pack;
mod pivot;
mod progress;
mod query;
mod steps;
mod studio;
mod table;

pub use pack::PackPipeline;
pub use studio::PipelineStudio;
pub use table::PipelineTable;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::datasets::Dataset;
use pnex_core::pipelines::{
    Build, BuildState, BuildStep, BuildStepState, PipelineBoardRow, PipelineState,
};

use crate::api;
use crate::api::error_i18n::{localize, localize_code};
use crate::app::Route;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::ontology::short_time;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{
    FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT, TAB, TAB_ACTIVE, TAB_BAR,
};
use crate::state::access::can;

pub(super) const BADGE: &str = "rounded-md border px-1.5 py-0.5 text-xs";
const GOOD: &str = "bg-green-50 text-green-800 border-green-200";
const BAD: &str = "bg-red-50 text-alarm border-red-200";
const WAITING: &str = "bg-gray-50 text-slate border-line";
const CHIP: &str = "rounded-full border border-line bg-surface px-2.5 py-1 text-xs text-slate hover:bg-gray-50 active:scale-[0.97] transition-transform duration-150 ease-out";
const CHIP_ON: &str = "rounded-full border border-signal bg-signal-soft px-2.5 py-1 text-xs text-signal-800 active:scale-[0.97] transition-transform duration-150 ease-out";

pub(super) fn tone(good: bool, bad: bool) -> &'static str {
    match (good, bad) {
        (_, true) => BAD,
        (true, _) => GOOD,
        _ => WAITING,
    }
}

/// Schedules offered, as a `recurrence` from today.
pub(super) const SCHEDULES: [&str; 4] = ["", "day", "week", "month"];

pub(super) fn schedule_of(v: &Option<serde_json::Value>) -> String {
    v.as_ref()
        .and_then(|r| r.get("unit"))
        .and_then(|u| u.as_str())
        .unwrap_or_default()
        .to_string()
}

pub(super) fn schedule_label(unit: &str) -> String {
    match unit {
        "day" => t!("onto-imp-schedule-day").to_string(),
        "week" => t!("onto-imp-schedule-week").to_string(),
        "month" => t!("onto-imp-schedule-month").to_string(),
        _ => t!("onto-imp-schedule-none").to_string(),
    }
}

pub(super) fn build_state_label(s: BuildState) -> String {
    match s {
        BuildState::Running => t!("pipe-build-running").to_string(),
        BuildState::Done => t!("pipe-build-done").to_string(),
        BuildState::Failed => t!("pipe-build-failed").to_string(),
    }
}

fn step_label(s: BuildStepState) -> String {
    match s {
        BuildStepState::Pending => t!("pipe-step-pending").to_string(),
        BuildStepState::Running => t!("pipe-step-running").to_string(),
        BuildStepState::Done => t!("pipe-step-done").to_string(),
        BuildStepState::Failed => t!("pipe-step-failed").to_string(),
        BuildStepState::Blocked => t!("pipe-step-blocked").to_string(),
        BuildStepState::Skipped => t!("pipe-step-skipped").to_string(),
    }
}

/// A machine code of a run or a step, in words.
pub(super) fn code_label(code: &str, args: Option<&serde_json::Value>) -> String {
    localize_code(code, args, code)
}

/// The steps of a chained run, or of one about to start.
#[component]
pub(super) fn BuildSteps(steps: Vec<BuildStep>) -> Element {
    rsx! {
        ol { class: "space-y-1", "data-testid": "build-steps",
            for (i, s) in steps.iter().enumerate() {
                li {
                    key: "{i}",
                    class: "flex flex-wrap items-center gap-2 text-sm",
                    span { class: "text-slate", "{i + 1}." }
                    span { class: "font-medium text-ink", "{s.name}" }
                    span { class: "{BADGE} {tone(s.state == BuildStepState::Done, matches!(s.state, BuildStepState::Failed | BuildStepState::Blocked))}",
                        "{step_label(s.state)}"
                    }
                    if let Some(code) = s.code.clone() {
                        span { class: "text-xs text-alarm", "{code_label(&code, None)}" }
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tab {
    Pipelines,
    Tables,
    Builds,
    Connectors,
    Query,
    Pivot,
}

#[component]
pub fn Pipelines() -> Element {
    let mut tab = use_signal(|| Tab::Pipelines);
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let (can_write, add_label) = match tab() {
        Tab::Pipelines => (can("pipelines:write"), Some(t!("pipe-add").to_string())),
        Tab::Tables => (
            can("datasets:write"),
            Some(t!("pipe-table-add").to_string()),
        ),
        Tab::Builds | Tab::Query | Tab::Pivot => (false, None),
        Tab::Connectors => (
            can("connectors:write"),
            Some(t!("pipe-connector-add").to_string()),
        ),
    };
    let mut open = move |to: Tab| {
        adding.set(false);
        tab.set(to);
    };
    rsx! {
        ListLayout {
            title: t!("pipe-title").to_string(),
            subtitle: Some(t!("pipe-subtitle").to_string()),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write,
            add_label,
            on_add: move |_| adding.set(true),
            tabs: rsx! {
                div { class: TAB_BAR,
                    button {
                        class: if tab() == Tab::Pipelines { TAB_ACTIVE } else { TAB },
                        onclick: move |_| open(Tab::Pipelines),
                        {t!("pipe-tab-pipelines")}
                    }
                    button {
                        class: if tab() == Tab::Tables { TAB_ACTIVE } else { TAB },
                        onclick: move |_| open(Tab::Tables),
                        {t!("pipe-tab-tables")}
                    }
                    button {
                        class: if tab() == Tab::Builds { TAB_ACTIVE } else { TAB },
                        onclick: move |_| open(Tab::Builds),
                        {t!("pipe-tab-builds")}
                    }
                    if can("analysis:run") {
                        button {
                            class: if tab() == Tab::Query { TAB_ACTIVE } else { TAB },
                            onclick: move |_| open(Tab::Query),
                            {t!("pipe-tab-query")}
                        }
                    }
                    if can("ontology:read") {
                        button {
                            class: if tab() == Tab::Pivot { TAB_ACTIVE } else { TAB },
                            onclick: move |_| open(Tab::Pivot),
                            {t!("pipe-tab-pivot")}
                        }
                    }
                    if can("connectors:read") {
                        button {
                            class: if tab() == Tab::Connectors { TAB_ACTIVE } else { TAB },
                            onclick: move |_| open(Tab::Connectors),
                            {t!("pipe-tab-connectors")}
                        }
                    }
                }
            },
            match tab() {
                Tab::Pipelines => rsx! {
                    PipelineList { reload, adding }
                },
                Tab::Tables => rsx! {
                    TableList { reload, adding }
                },
                Tab::Builds => rsx! {
                    BuildList { reload }
                },
                Tab::Connectors => rsx! {
                    connectors::ConnectorList { reload, adding }
                },
                Tab::Query => rsx! {
                    query::QueryPanel {}
                },
                Tab::Pivot => rsx! {
                    pivot::PivotPanel {}
                },
            }
        }
    }
}

/// The page of a pipeline: an org pipeline's studio by its id, a pack
/// pipeline's page by its ref `<pack>/<key>`.
pub fn pipeline_route(pipeline_ref: &str) -> Route {
    match pipeline_ref.split_once('/') {
        Some((pack, key)) => Route::PackPipeline {
            pack: pack.to_string(),
            pipeline: key.to_string(),
        },
        None => Route::PipelineStudio {
            id: pipeline_ref.to_string(),
        },
    }
}

/// The whole list, filtered by name and paged here.
fn page_of<T: Clone>(
    all: Vec<T>,
    name: impl Fn(&T) -> &str,
    query: &str,
    page: i64,
) -> (i64, Vec<T>) {
    let query = query.trim().to_lowercase();
    let kept: Vec<T> = all
        .into_iter()
        .filter(|x| query.is_empty() || name(x).to_lowercase().contains(&query))
        .collect();
    (kept.len() as i64, page_slice(&kept, page))
}

#[component]
fn PipelineList(reload: Signal<u32>, adding: Signal<bool>) -> Element {
    let search = use_signal(String::new);
    let mut page = use_signal(|| 0i64);
    let mut picked = use_signal(|| None::<PipelineState>);
    let mut name = use_signal(String::new);
    let mut source = use_signal(String::new);
    let mut output = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let navigator = use_navigator();
    // D218: label filter ("name" or "name:value"), applied server-side.
    let filter_label = use_signal(String::new);
    // §6.3: org and pack pipelines with their state, paged server-side.
    let list = use_resource(move || {
        let (state, q, label, offset) = (picked(), search(), filter_label(), page() * PAGE_SIZE);
        async move {
            let _ = reload();
            api::pipelines::board(state, &q, None, &label, PAGE_SIZE, offset).await
        }
    });
    // D218: own labels of the org pipelines shown; a pack pipeline has none.
    let row_labels = use_row_labels(pnex_core::resources::KIND_PIPELINE, move || {
        match &*list.read() {
            Some(Ok(b)) => b.results.iter().map(|r| r.pipeline_ref.clone()).collect(),
            _ => Vec::new(),
        }
    });
    let can_write = can("pipelines:write");
    let tables = use_resource(move || async move {
        let _ = reload();
        api::pipelines::tables("").await
    });
    let (state, count, rows, counts, pauses) = match &*list.read() {
        None => (None, 0, Vec::new(), Vec::new(), Vec::new()),
        Some(Ok(b)) => (
            Some(Ok(())),
            b.count,
            b.results.clone(),
            b.counts.clone(),
            b.pauses.clone(),
        ),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new(), Vec::new(), Vec::new()),
    };
    let all: i64 = counts.iter().map(|c| c.count).sum();
    let state_group = t!("pipe-col-state").to_string();
    let columns = vec![
        Column::new(
            t!("pipe-col-pipeline").to_string(),
            move |r: &PipelineBoardRow| {
                let labels = row_labels.get(&r.pipeline_ref).cloned().unwrap_or_default();
                let origin = board::origin_label(r);
                rsx! {
                    div { class: "min-w-0",
                        p { class: "font-medium text-ink [overflow-wrap:anywhere]", "{r.name}" }
                        p { class: "text-xs text-slate", "{origin}" }
                        LabelChips { labels }
                    }
                }
            },
        ),
        Column::new(t!("pipe-col-state").to_string(), |r: &PipelineBoardRow| {
            let good = r.state == PipelineState::UpToDate;
            let bad = r.state == PipelineState::Failed;
            let why = r
                .reason
                .as_ref()
                .map(|w| code_label(&w.code, Some(&w.args)));
            rsx! {
                div { class: "min-w-0 space-y-1",
                    span { class: "{BADGE} whitespace-nowrap {tone(good, bad)}",
                        "{progress::state_label(r.state)}"
                    }
                    if let Some(why) = why {
                        p { class: "text-xs text-slate [overflow-wrap:anywhere]", "{why}" }
                    }
                }
            }
        }),
        Column::new(t!("pipe-col-runs").to_string(), |r: &PipelineBoardRow| {
            rsx! {
                board::Ticks { row: r.clone() }
            }
        }),
        Column::new(
            t!("pipe-col-progress").to_string(),
            |r: &PipelineBoardRow| {
                rsx! {
                    board::PositionCell { position: r.position.clone() }
                }
            },
        ),
        Column::new(t!("pipe-col-next").to_string(), |r: &PipelineBoardRow| {
            let next = r
                .next_run_at
                .as_deref()
                .map(short_time)
                .unwrap_or_else(|| "—".into());
            rsx! {
                span { class: "whitespace-nowrap tabular-nums", "{next}" }
            }
        }),
        Column::new(t!("pipe-col-writes").to_string(), |r: &PipelineBoardRow| {
            let writes = r.writes.join(", ");
            rsx! {
                span { class: "text-sm [overflow-wrap:anywhere]", "{writes}" }
            }
        }),
        Column::new(String::new(), move |r: &PipelineBoardRow| {
            let id = r.pipeline_ref.clone();
            rsx! {
                // The row opens the pipeline's page: a click here (or in the modal) stays here.
                span { onclick: move |e: MouseEvent| e.stop_propagation(),
                    LabelsButton {
                        kind: pnex_core::resources::KIND_PIPELINE.to_string(),
                        id,
                        can_write,
                        on_changed: move |_| reload.with_mut(|r| *r += 1),
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    let table_names: Vec<String> = match &*tables.read() {
        Some(Ok(v)) => v.iter().map(|t: &Dataset| t.name.clone()).collect(),
        _ => Vec::new(),
    };
    let submit = move |_| {
        let document = starter(&source(), output().trim());
        let title = name().trim().to_string();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::pipelines::create(&title, &document).await {
                Ok(p) => {
                    adding.set(false);
                    navigator.push(Route::PipelineStudio { id: p.id });
                }
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    let valid = !name().trim().is_empty() && !source().is_empty() && !output().trim().is_empty();
    rsx! {
        div { class: "space-y-0",
            board::PauseBanner { pauses }
            FilterBar {
                SearchInput {
                    placeholder: t!("pipe-search").to_string(),
                    value: search,
                    on_submit: move |_| page.set(0),
                    page: Some(page),
                }
                LabelFilterInput {
                    placeholder: t!("resources-label-filter-placeholder").to_string(),
                    value: filter_label,
                    on_submit: move |_| page.set(0),
                }
            }
            div {
                class: "flex flex-wrap gap-1.5 pb-3",
                role: "group",
                "aria-label": "{state_group}",
                button {
                    class: if picked().is_none() { CHIP_ON } else { CHIP },
                    "aria-pressed": "{picked().is_none()}",
                    onclick: move |_| {
                        picked.set(None);
                        page.set(0);
                    },
                    {t!("pipe-board-all")}
                    span { class: "tabular-nums", " {all}" }
                }
                for c in counts {
                    button {
                        key: "{progress::state_label(c.state)}",
                        class: if picked() == Some(c.state) { CHIP_ON } else { CHIP },
                        "aria-pressed": "{picked() == Some(c.state)}",
                        onclick: move |_| {
                            picked.set(Some(c.state));
                            page.set(0);
                        },
                        "{progress::state_label(c.state)}"
                        span { class: "tabular-nums", " {c.count}" }
                    }
                }
            }
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("pipe-empty").to_string(),
                div { class: "relative",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|r: &PipelineBoardRow| r.pipeline_ref.clone()),
                        on_row_click: move |id: String| {
                            navigator.push(pipeline_route(&id));
                        },
                    }
                    ListPager { count, page }
                }
            }
        }
        if adding() {
            FormDialog {
                title: t!("pipe-add").to_string(),
                submit_label: t!("pipe-create").to_string(),
                on_close: move |_| adding.set(false),
                on_submit: submit,
                busy: busy(),
                valid,
                div { class: "space-y-3",
                    if table_names.is_empty() {
                        p { class: FIELD_HELP, {t!("pipe-needs-table")} }
                    }
                    div {
                        label { class: FIELD_LABEL, r#for: "pipe-name", {t!("pipe-col-name")} }
                        input {
                            id: "pipe-name",
                            class: INPUT,
                            value: "{name}",
                            oninput: move |e| name.set(e.value()),
                        }
                    }
                    div {
                        label { class: FIELD_LABEL, r#for: "pipe-source", {t!("pipe-source")} }
                        select {
                            id: "pipe-source",
                            class: INPUT,
                            value: "{source}",
                            onchange: move |e| source.set(e.value()),
                            option { value: "", {t!("pipe-pick-table")} }
                            for t in table_names.clone() {
                                option {
                                    key: "{t}",
                                    value: "{t}",
                                    selected: source() == t,
                                    "{t}"
                                }
                            }
                        }
                    }
                    div {
                        label { class: FIELD_LABEL, r#for: "pipe-output", {t!("pipe-output")} }
                        input {
                            id: "pipe-output",
                            class: INPUT,
                            value: "{output}",
                            oninput: move |e| output.set(e.value()),
                        }
                        p { class: FIELD_HELP, {t!("pipe-output-help")} }
                    }
                    if let Some(e) = error() {
                        p { class: FIELD_ERROR, "{e}" }
                    }
                }
            }
        }
    }
}

#[component]
fn TableList(mut reload: Signal<u32>, adding: Signal<bool>) -> Element {
    let search = use_signal(String::new);
    let mut page = use_signal(|| 0i64);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let navigator = use_navigator();
    // D218: label filter ("name" or "name:value"), applied server-side.
    let filter_label = use_signal(String::new);
    let list = use_resource(move || {
        let label = filter_label();
        async move {
            let _ = reload();
            api::pipelines::tables(&label).await
        }
    });
    // D218: own labels of the loaded rows (whole list, paged here).
    let row_labels = use_row_labels(pnex_core::resources::KIND_DATASET, move || {
        match &*list.read() {
            Some(Ok(all)) => all.iter().map(|d| d.id.clone()).collect(),
            _ => Vec::new(),
        }
    });
    let can_write = can("datasets:write");
    let (state, all) = match &*list.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let (count, rows) = page_of(all, |d: &Dataset| &d.name, &search(), page());
    let columns = vec![
        Column::new(t!("pipe-col-name").to_string(), move |d: &Dataset| {
            let labels = row_labels.get(&d.id).cloned().unwrap_or_default();
            rsx! {
                "{d.name}"
                LabelChips { labels }
            }
        })
        .with_td_class("font-medium text-gray-900"),
        Column::new(t!("pipe-col-rows").to_string(), |d: &Dataset| {
            rsx! { "{d.rows}" }
        }),
        Column::new(t!("pipe-col-size").to_string(), |d: &Dataset| {
            rsx! { "{crate::pages::system::format_bytes(d.bytes as f64)}" }
        }),
        Column::new(t!("pipe-col-committed").to_string(), |d: &Dataset| {
            let at = d
                .committed_at
                .as_deref()
                .map(short_time)
                .unwrap_or_else(|| "—".into());
            rsx! {
                span { class: "inline-flex items-center gap-2",
                    "{at}"
                    if d.stale {
                        span { class: "{BADGE} {tone(false, true)}", {t!("pipe-table-stale")} }
                    }
                }
            }
        }),
        Column::new(String::new(), move |d: &Dataset| {
            let id = d.id.clone();
            rsx! {
                // The row opens the Table: a click here (or in the modal) stays here.
                span { onclick: move |e: MouseEvent| e.stop_propagation(),
                    LabelsButton {
                        kind: pnex_core::resources::KIND_DATASET.to_string(),
                        id,
                        can_write,
                        on_changed: move |_| reload.with_mut(|r| *r += 1),
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    let submit = move |_| {
        let title = name().trim().to_string();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::pipelines::create_table(&title).await {
                Ok(d) => {
                    adding.set(false);
                    navigator.push(Route::PipelineTable { id: d.id });
                }
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    rsx! {
        div { class: "space-y-0",
            FilterBar {
                SearchInput {
                    placeholder: t!("pipe-table-search").to_string(),
                    value: search,
                    on_submit: move |_| page.set(0),
                    page: Some(page),
                }
                LabelFilterInput {
                    placeholder: t!("resources-label-filter-placeholder").to_string(),
                    value: filter_label,
                    on_submit: move |_| page.set(0),
                }
            }
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("pipe-table-empty").to_string(),
                div { class: "relative",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|d: &Dataset| d.id.clone()),
                        on_row_click: move |id: String| {
                            navigator.push(Route::PipelineTable { id });
                        },
                    }
                    ListPager { count, page }
                }
            }
        }
        if adding() {
            FormDialog {
                title: t!("pipe-table-add").to_string(),
                submit_label: t!("pipe-create").to_string(),
                on_close: move |_| adding.set(false),
                on_submit: submit,
                busy: busy(),
                valid: !name().trim().is_empty(),
                div { class: "space-y-3",
                    label { class: FIELD_LABEL, r#for: "pipe-table-name", {t!("pipe-col-name")} }
                    input {
                        id: "pipe-table-name",
                        class: INPUT,
                        value: "{name}",
                        oninput: move |e| name.set(e.value()),
                    }
                    if let Some(e) = error() {
                        p { class: FIELD_ERROR, "{e}" }
                    }
                }
            }
        }
    }
}

#[component]
fn BuildList(reload: Signal<u32>) -> Element {
    let page = use_signal(|| 0i64);
    let mut open = use_signal(|| None::<Build>);
    let list = use_resource(move || async move {
        let _ = reload();
        api::pipelines::builds(PAGE_SIZE, page() * PAGE_SIZE).await
    });
    let (state, count, rows) = match &*list.read() {
        None => (None, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new()),
    };
    let found = rows.clone();
    let columns = vec![
        Column::new(t!("pipe-col-target").to_string(), |b: &Build| {
            rsx! { "{b.target_name}" }
        })
        .with_td_class("font-medium text-gray-900"),
        Column::new(t!("pipe-col-state").to_string(), |b: &Build| {
            rsx! {
                span {
                    class: "{BADGE} {tone(b.state == BuildState::Done, b.state == BuildState::Failed)}",
                    "{build_state_label(b.state)}"
                }
            }
        }),
        Column::new(t!("pipe-col-steps").to_string(), |b: &Build| {
            let done = b
                .steps
                .iter()
                .filter(|s| s.state == BuildStepState::Done)
                .count();
            rsx! { "{done} / {b.steps.len()}" }
        }),
        Column::new(t!("pipe-col-trigger").to_string(), |b: &Build| {
            let label = if b.trigger == "schedule" {
                t!("pipe-trigger-schedule")
            } else {
                t!("pipe-trigger-manual")
            };
            rsx! { "{label}" }
        }),
        Column::new(t!("pipe-col-started").to_string(), |b: &Build| {
            rsx! { "{short_time(&b.created_at)}" }
        }),
    ];
    rsx! {
        ListStates {
            state,
            is_empty: count == 0,
            empty_message: t!("pipe-build-empty").to_string(),
            div { class: "relative",
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|b: &Build| b.id.clone()),
                    on_row_click: move |id: String| {
                        open.set(found.iter().find(|b| b.id == id).cloned());
                    },
                    active: open().map(|b| b.id),
                }
                ListPager { count, page }
            }
        }
        if let Some(b) = open() {
            SideDrawer {
                title: b.target_name.clone(),
                subtitle: format!("{} · {}", build_state_label(b.state), short_time(&b.created_at)),
                on_close: move |_| open.set(None),
                div { class: "space-y-3 p-4",
                    if let Some(code) = b.code.clone() {
                        p { class: "text-sm text-alarm", "{code_label(&code, b.args.as_ref())}" }
                    }
                    BuildSteps { steps: b.steps.clone() }
                }
            }
        }
    }
}
/// The first version of a pipeline made on a screen (D934): a copy of one
/// table into another. A name goes as a JSON string, which is valid YAML.
fn starter(input: &str, output: &str) -> String {
    let q = |v: &str| serde_json::Value::String(v.to_string()).to_string();
    format!(
        "key: copy\nsteps:\n  - sql:\n      as: rows\n      tables: {{source: {}}}\n      sql: SELECT * FROM source\n  - write:\n      from: rows\n      table: {{name: {}, replace: true}}\n",
        q(input),
        q(output)
    )
}
