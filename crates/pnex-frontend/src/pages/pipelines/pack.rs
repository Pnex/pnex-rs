//! The page of a pack pipeline (pipelines.md §6.3, D1088): read-only. It
//! shows its progress, its runs and its document as the pack ships it; the
//! org may only lower its concurrency (D1086).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::pipeline::doc::Concurrency;
use pnex_core::pipelines::PackConcurrency;

use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::crud::layout::ListLayout;
use crate::components::labels_editor::LabelsButton;
use crate::components::ui::{
    BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT, PANEL, TAB,
    TAB_ACTIVE, TAB_BAR,
};
use crate::state::access::can;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tab {
    Progress,
    Runs,
    Code,
}

/// `pipeline`: its key in the pack.
#[component]
pub fn PackPipeline(pack: String, pipeline: String) -> Element {
    let pipeline_ref = use_signal(|| format!("{pack}/{pipeline}"));
    let mut reload = use_signal(|| 0u32);
    let can_observe = can("datasets:read");
    // Observing comes first, as in an org pipeline's page.
    let mut tab = use_signal(move || {
        if can_observe {
            Tab::Progress
        } else {
            Tab::Code
        }
    });
    let navigator = use_navigator();
    let shipped = use_resource(move || async move {
        let _ = reload();
        api::pipelines::pack(&pipeline_ref()).await
    });
    let runs = use_resource(move || async move {
        let _ = reload();
        api::pipelines::runs(&pipeline_ref(), 20).await
    });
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
    let subtitle = t!(
        "pipe-pack-subtitle", pack : p.pack.clone(), version : p.pack_version.clone()
    )
    .to_string();
    rsx! {
        ListLayout {
            title: p.name.clone(),
            subtitle: Some(subtitle),
            on_back: move |_| {
                navigator.push(Route::Pipelines {});
            },
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write: false,
            actions: rsx! {
                LabelsButton {
                    kind: pnex_core::resources::KIND_PIPELINE.to_string(),
                    id: pipeline_ref(),
                    can_write: can("pipelines:write"),
                    on_changed: move |_| {},
                }
            },
            tabs: rsx! {
                div { class: TAB_BAR,
                    if can_observe {
                        button {
                            class: if tab() == Tab::Progress { TAB_ACTIVE } else { TAB },
                            onclick: move |_| tab.set(Tab::Progress),
                            {t!("pipe-tab-progress")}
                        }
                    }
                    button {
                        class: if tab() == Tab::Runs { TAB_ACTIVE } else { TAB },
                        onclick: move |_| tab.set(Tab::Runs),
                        {t!("pipe-tab-runs")}
                    }
                    button {
                        class: if tab() == Tab::Code { TAB_ACTIVE } else { TAB },
                        onclick: move |_| tab.set(Tab::Code),
                        {t!("pipe-tab-code")}
                    }
                }
            },
            div { class: "max-w-3xl space-y-4",
                p { class: FIELD_HELP, {t!("pipe-pack-read-only")} }
                if tab() == Tab::Progress {
                    section { class: "{PANEL} p-3",
                        super::progress::ProgressPanel { pipeline_id: pipeline_ref(), schedule }
                    }
                    ConcurrencyCard { pipeline_ref: pipeline_ref() }
                }
                if tab() == Tab::Runs {
                    section { class: "{PANEL} px-3",
                        match &*runs.read() {
                            Some(Ok(page)) => rsx! {
                                super::studio::RunList { pipeline_id: pipeline_ref(), runs: page.results.clone() }
                            },
                            Some(Err(e)) => rsx! {
                                p { class: "py-3 {FIELD_ERROR}", "{localize(e)}" }
                            },
                            None => rsx! {},
                        }
                    }
                }
                if tab() == Tab::Code {
                    pre {
                        class: "{PANEL} overflow-auto p-3 font-mono text-xs leading-relaxed text-ink",
                        "data-testid": "pipe-pack-document",
                        "{p.document}"
                    }
                }
            }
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
