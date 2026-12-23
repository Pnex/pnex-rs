//! The page of a pack pipeline (pipelines.md §6.3, pipeline-observation.md D1088): read-only. Its
//! modes show its progress and runs, its document as the pack ships it, and
//! its lineage; the org may only lower its concurrency (D1086).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::pipeline::doc::Concurrency;
use pnex_core::pipelines::PackConcurrency;

use super::graph::TableGraph;
use super::modes::{state_status, Mode, ModeTabs};
use super::steps::{doc_steps, last_journal, node_id, step_graph, step_index, StepForm};
use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::editor_shell::{Chip, EditorShell, StatusTone};
use crate::components::labels_editor::LabelsButton;
use crate::components::ui::{
    BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT, PANEL, TAB,
    TAB_ACTIVE, TAB_BAR,
};

/// Side panel of the Read mode.
#[derive(Clone, Copy, PartialEq)]
enum ReadTab {
    Step,
    Code,
}
use crate::state::access::can;

/// `pipeline`: its key in the pack.
#[component]
pub fn PackPipeline(pack: String, pipeline: String) -> Element {
    let pipeline_ref = use_signal(|| format!("{pack}/{pipeline}"));
    // Observing comes first, as in an org pipeline's page.
    let mut mode = use_signal(|| Mode::Observe);
    let navigator = use_navigator();
    let shipped = use_resource(move || async move { api::pipelines::pack(&pipeline_ref()).await });
    let state_row =
        use_resource(move || async move { api::pipelines::board_row(&pipeline_ref()).await });
    let journal = use_resource(move || async move { last_journal(&pipeline_ref()).await });
    let mut step = use_signal(|| None::<usize>);
    let mut tab = use_signal(|| ReadTab::Code);
    let p = match &*shipped.read() {
        None => return rsx! {},
        Some(Err(e)) => {
            let e = localize(e);
            return rsx! {
                p { class: "p-6 {FIELD_ERROR}", "{e}" }
            };
        }
        Some(Ok(p)) => p.clone(),
    };
    let schedule = p
        .schedule
        .clone()
        .map(|every| t!("pipe-pack-every", every : every).to_string())
        .unwrap_or_else(|| t!("onto-imp-schedule-none").to_string());
    let steps = doc_steps(&p.document);
    let (nodes, edges) = step_graph(
        &steps,
        match &*journal.read() {
            Some(Some(j)) => j,
            _ => &[],
        },
    );
    let picked = step().and_then(|i| steps.get(i).cloned().map(|s| (i, s)));
    let shipped_by = t!(
        "pipe-pack-subtitle", pack : p.pack.clone(), version : p.pack_version.clone()
    )
    .to_string();
    rsx! {
        EditorShell {
            on_back: move |_| {
                navigator.push(Route::Pipelines {});
            },
            title: p.name.clone(),
            status: state_status(
                match &*state_row.read() {
                    Some(Ok(row)) => row.as_ref(),
                    _ => None,
                },
            ),
            extra_chips: rsx! {
                Chip { tone: StatusTone::Slate, label: shipped_by }
            },
            actions: rsx! {
                ModeTabs {
                    modes: vec![Mode::Observe, Mode::Read, Mode::Lineage],
                    current: mode(),
                    on_pick: move |m| mode.set(m),
                }
                LabelsButton {
                    kind: pnex_core::resources::KIND_PIPELINE.to_string(),
                    id: pipeline_ref(),
                    can_write: can("pipelines:write"),
                    on_changed: move |_| {},
                }
            },
            canvas: rsx! {
                div { class: "h-full w-full overflow-auto bg-canvas",
                    if mode() == Mode::Observe {
                        div { class: "mx-auto max-w-[1360px] space-y-3 p-5",
                            p { class: FIELD_HELP, {t!("pipe-pack-read-only")} }
                            super::progress::Observer {
                                pipeline_id: pipeline_ref(),
                                schedule,
                                extra: rsx! {
                                    ConcurrencyCard { pipeline_ref: pipeline_ref() }
                                },
                            }
                        }
                    }
                    if mode() == Mode::Read {
                        // The layout of an org pipeline's editor: the graph on the
                        // left, the step and the document on the right, read-only.
                        div { class: "flex h-full w-full flex-col md:flex-row",
                            div { class: "min-h-0 min-w-0 flex-1 overflow-auto",
                                TableGraph {
                                    nodes,
                                    edges,
                                    down: true,
                                    selected: picked.as_ref().map(|(i, s)| node_id(*i, &s.kind)),
                                    on_select: move |node: String| {
                                        step.set(step_index(&node));
                                        tab.set(ReadTab::Step);
                                    },
                                }
                            }
                            aside { class: "flex max-h-[55%] w-full shrink-0 flex-col border-t border-line bg-surface md:max-h-none md:w-[26rem] md:border-l md:border-t-0",
                                div { class: "{TAB_BAR} px-3 pt-2",
                                    button {
                                        class: if tab() == ReadTab::Step { TAB_ACTIVE } else { TAB },
                                        onclick: move |_| tab.set(ReadTab::Step),
                                        {t!("pipe-tab-step")}
                                    }
                                    button {
                                        class: if tab() == ReadTab::Code { TAB_ACTIVE } else { TAB },
                                        onclick: move |_| tab.set(ReadTab::Code),
                                        {t!("pipe-tab-code")}
                                    }
                                }
                                div { class: "min-h-0 flex-1 space-y-3 overflow-y-auto p-3",
                                    p { class: FIELD_HELP, {t!("pipe-pack-read-only")} }
                                    if tab() == ReadTab::Step {
                                        if let Some((i, s)) = picked {
                                            p { class: "text-sm font-medium text-ink", "{node_id(i, &s.kind)}" }
                                            StepForm {
                                                kind: s.kind.clone(),
                                                body: s.body.clone(),
                                                read_only: true,
                                                on_set: move |_| {},
                                            }
                                        } else {
                                            p { class: FIELD_HELP, {t!("pipe-step-pick-read")} }
                                        }
                                    }
                                    if tab() == ReadTab::Code {
                                        pre {
                                            class: "overflow-auto font-mono text-xs leading-relaxed text-ink",
                                            "data-testid": "pipe-pack-document",
                                            "{p.document}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if mode() == Mode::Lineage {
                        super::lineage::LineageView {
                            node: format!("pipeline:{}", pipeline_ref()),
                            steps: p.steps.clone(),
                        }
                    }
                }
            },
        }
    }
}

/// What runs of the pipeline use at once, and the lower value the org may
/// set: never above the document's (D1086).
#[component]
fn ConcurrencyCard(pipeline_ref: String) -> Element {
    let pipeline_ref = use_signal(|| pipeline_ref);
    let mut read =
        use_resource(
            move || async move { api::pipelines::pack_concurrency(&pipeline_ref()).await },
        );
    let mut runs = use_signal(String::new);
    let mut items = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let can_write = can("pipelines:write");
    let Some(Ok(c)) = read.read().clone() else {
        return rsx! {};
    };
    let c: PackConcurrency = c;
    let mut send = move |lowered: Option<Concurrency>| {
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::pipelines::lower_pack_concurrency(&pipeline_ref(), lowered).await {
                Ok(_) => {
                    runs.set(String::new());
                    items.set(String::new());
                    read.restart();
                }
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    let value = |s: &str, of: u32| s.trim().parse::<u32>().unwrap_or(of);
    let asked = Concurrency {
        runs: value(&runs(), c.effective.runs),
        items: value(&items(), c.effective.items),
    };
    rsx! {
        section { class: "{PANEL} space-y-2 p-3",
            p { class: "text-sm font-medium", {t!("pipe-pack-concurrency")} }
            p { class: FIELD_HELP,
                {
                    t!(
                        "pipe-pack-concurrency-help", runs : c.document.runs, items : c.document
                        .items
                    )
                }
            }
            if can_write {
                div { class: "flex flex-wrap items-end gap-3",
                    div {
                        label { class: FIELD_LABEL, r#for: "pack-runs",
                            {t!("pipe-progress-concurrency-runs")}
                        }
                        input {
                            id: "pack-runs",
                            class: "{INPUT} w-24",
                            r#type: "number",
                            min: "1",
                            max: "{c.document.runs}",
                            placeholder: "{c.effective.runs}",
                            value: "{runs}",
                            oninput: move |e| runs.set(e.value()),
                        }
                    }
                    div {
                        label { class: FIELD_LABEL, r#for: "pack-items",
                            {t!("pipe-progress-concurrency-items")}
                        }
                        input {
                            id: "pack-items",
                            class: "{INPUT} w-24",
                            r#type: "number",
                            min: "1",
                            max: "{c.document.items}",
                            placeholder: "{c.effective.items}",
                            value: "{items}",
                            oninput: move |e| items.set(e.value()),
                        }
                    }
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: busy() || (runs().trim().is_empty() && items().trim().is_empty()),
                        onclick: move |_| send(Some(asked)),
                        {t!("pipe-pack-concurrency-lower")}
                    }
                    if c.lowered.is_some() {
                        button {
                            class: BTN_SECONDARY_SM,
                            disabled: busy(),
                            onclick: move |_| send(None),
                            {t!("pipe-pack-concurrency-reset")}
                        }
                    }
                }
            }
            if let Some(e) = error() {
                p { class: FIELD_ERROR, "{e}" }
            }
        }
    }
}
