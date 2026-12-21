//! Page `/detection-rules/coverage` (detection-rules.md D1470): the ATT&CK techniques by
//! tactic, and how the rules of the org watch each.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::detection::{CoverageState, CoverageTechnique, DetectionCoverage};

use crate::api;
use crate::app::Route;
use crate::components::crud::filters::FilterBar;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::states::ListStates;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, PANEL};

const STATES: [CoverageState; 4] = [
    CoverageState::Covered,
    CoverageState::Blind,
    CoverageState::Available,
    CoverageState::None,
];

fn label(s: CoverageState) -> String {
    match s {
        CoverageState::Covered => t!("detect-coverage-covered"),
        CoverageState::Blind => t!("detect-coverage-blind"),
        CoverageState::Available => t!("detect-coverage-available"),
        CoverageState::None => t!("detect-coverage-none"),
    }
}

fn help(s: CoverageState) -> String {
    match s {
        CoverageState::Covered => t!("detect-coverage-covered-help"),
        CoverageState::Blind => t!("detect-coverage-blind-help"),
        CoverageState::Available => t!("detect-coverage-available-help"),
        CoverageState::None => t!("detect-coverage-none-help"),
    }
}

/// The mark of a state: a colour, never alone (its name is beside it or in the title).
fn mark(s: CoverageState) -> &'static str {
    match s {
        CoverageState::Covered => "bg-ok",
        CoverageState::Blind => "bg-warn",
        CoverageState::Available => "bg-signal",
        CoverageState::None => "bg-line-strong",
    }
}

/// A technique with its sub-techniques: the best state of them all, and their rules.
#[derive(Clone, PartialEq)]
struct Shown {
    id: String,
    name: String,
    state: CoverageState,
    on: u32,
    off: u32,
    /// The tags its rules may carry: its own and the ids ATT&CK withdrew.
    tags: Vec<String>,
}

/// Per tactic, the techniques that are not sub-techniques, each with its sub-techniques in.
fn by_tactic(c: &DetectionCoverage) -> BTreeMap<String, Vec<Shown>> {
    let mut parents: BTreeMap<String, Shown> = BTreeMap::new();
    let mut tactics_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut sorted: Vec<&CoverageTechnique> = c.techniques.iter().collect();
    // Parents first: `T1059` sorts before `T1059.001`.
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    for tech in sorted {
        let parent = tech.id.split('.').next().unwrap_or(&tech.id).to_string();
        let shown = parents.entry(parent.clone()).or_insert_with(|| Shown {
            id: parent.clone(),
            name: tech.name.clone(),
            state: CoverageState::None,
            on: 0,
            off: 0,
            tags: vec![format!("attack.{}", parent.to_lowercase())],
        });
        let formers = tech
            .former_ids
            .iter()
            .map(|f| format!("attack.{}", f.to_lowercase()));
        shown.tags.extend(formers);
        shown.state = shown.state.max(tech.state);
        shown.on += tech.rules_on;
        shown.off += tech.rules_off;
        if tech.id == parent {
            tactics_of.insert(parent, tech.tactics.clone());
        }
    }
    let mut out: BTreeMap<String, Vec<Shown>> = BTreeMap::new();
    for (id, shown) in parents {
        for tactic in tactics_of.get(&id).into_iter().flatten() {
            out.entry(tactic.clone()).or_default().push(shown.clone());
        }
    }
    for list in out.values_mut() {
        list.sort_by(|a, b| a.name.cmp(&b.name));
    }
    out
}

#[component]
pub fn DetectionCoveragePage() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut only = use_signal(|| None::<CoverageState>);
    let mut picked = use_signal(|| None::<(String, Vec<String>)>);
    let coverage = use_resource(move || async move {
        let _ = reload();
        api::detection_rules::coverage().await
    });
    let (state, data) = match &*coverage.read() {
        None => (None, DetectionCoverage::default()),
        Some(Ok(c)) => (Some(Ok(())), c.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), DetectionCoverage::default()),
    };
    let columns = by_tactic(&data);
    let counts = STATES.map(|s| {
        // A technique of two tactics counts once.
        let of_state = columns.values().flatten().filter(|t| t.state == s);
        let unique: std::collections::BTreeSet<&str> = of_state.map(|t| t.id.as_str()).collect();
        (s, unique.len())
    });
    rsx! {
        ListLayout {
            title: t!("detect-coverage").to_string(),
            subtitle: Some(t!("detect-coverage-subtitle").to_string()),
            can_write: false,
            on_back: move |_| {
                navigator()
                    .push(Route::DetectionRules {
                        id: String::new(),
                    });
            },
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            filters: rsx! {
                FilterBar {
                    for (s, n) in counts {
                        button {
                            key: "{s:?}",
                            class: BTN_SECONDARY_SM,
                            title: help(s),
                            aria_pressed: *only.read() == Some(s),
                            onclick: move |_| {
                                let now = *only.read();
                                only.set(if now == Some(s) { None } else { Some(s) });
                            },
                            span {
                                class: "h-2.5 w-2.5 rounded-full {mark(s)}",
                                aria_hidden: "true",
                            }
                            "{label(s)}"
                            span { class: "tabular-nums text-slate", "{n}" }
                        }
                    }
                }
            },
            ListStates {
                state,
                is_empty: data.techniques.is_empty(),
                empty_message: t!("detect-coverage-empty").to_string(),
                if !data.unknown.is_empty() {
                    p { class: "{FIELD_HELP} mb-3",
                        {t!("detect-coverage-unknown", ids : data.unknown.join(", "))}
                    }
                }
                if let Some((id, tags)) = picked() {
                    Picked {
                        key: "{id}",
                        id: id.clone(),
                        tags,
                        on_close: move |_| picked.set(None),
                    }
                }
                div {
                    class: "flex gap-3 overflow-x-auto pb-3",
                    "data-testid": "detection-coverage",
                    for tactic in data.tactics.iter().cloned() {
                        section {
                            key: "{tactic.id}",
                            class: "w-56 shrink-0",
                            aria_label: tactic.name.clone(),
                            h2 { class: "mb-2 text-sm font-semibold text-ink",
                                "{tactic.name}"
                                span { class: "ml-1.5 text-xs font-normal text-slate",
                                    "{tactic.id}"
                                }
                            }
                            ul { class: "space-y-1",
                                for tech in columns
                                    .get(&tactic.id)
                                    .cloned()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .filter(|t| only().is_none_or(|s| s == t.state))
                                {
                                    li { key: "{tech.id}",
                                        button {
                                            class: "flex w-full items-stretch gap-2 rounded-md border border-line bg-surface text-left text-sm hover:border-line-strong focus-visible:outline-2 focus-visible:outline-signal",
                                            title: "{label(tech.state)}: {help(tech.state)}",
                                            onclick: {
                                                let pick = (tech.id.clone(), tech.tags.clone());
                                                move |_| picked.set(Some(pick.clone()))
                                            },
                                            span { class: "w-1 shrink-0 rounded-l-md {mark(tech.state)}" }
                                            span { class: "min-w-0 py-1.5 pr-2",
                                                span { class: "block truncate text-ink",
                                                    "{tech.name}"
                                                }
                                                span { class: "flex gap-2 text-xs text-slate",
                                                    span { "{tech.id}" }
                                                    span { "{label(tech.state)}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The rules that name one technique, its sub-techniques' and its former ids included.
#[component]
fn Picked(id: String, tags: Vec<String>, on_close: EventHandler<()>) -> Element {
    let rules = use_resource(move || {
        let tags = tags.clone();
        async move {
            let mut all = Vec::new();
            for tag in &tags {
                let page = api::detection_rules::page(&[("tag", tag)], 0, 50).await?;
                all.extend(page.results);
            }
            all.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
            all.dedup_by(|a, b| a.id == b.id);
            Ok::<_, crate::api::error::ApiError>(all)
        }
    });
    rsx! {
        div {
            class: "{PANEL} mb-4 p-4",
            "data-testid": "detection-coverage-rules",
            div { class: "mb-2 flex items-center justify-between gap-2",
                h2 { class: "text-sm font-semibold text-ink",
                    {t!("detect-coverage-rules-of", id : id.clone())}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| on_close.call(()),
                    {t!("common-close")}
                }
            }
            match &*rules.read() {
                None => rsx! {},
                Some(Err(_)) => rsx! {
                    p { class: FIELD_HELP, {t!("detect-coverage-rules-failed")} }
                },
                Some(Ok(p)) if p.is_empty() => rsx! {
                    p { class: FIELD_HELP, {t!("detect-coverage-none-help")} }
                },
                Some(Ok(p)) => rsx! {
                    ul { class: "space-y-1 text-sm",
                        for r in p.iter().cloned() {
                            li { key: "{r.id}",
                                Link {
                                    class: "text-signal hover:underline",
                                    to: Route::DetectionRules {
                                        id: r.id.clone(),
                                    },
                                    "{r.name}"
                                }
                                span { class: "ml-2 text-xs text-slate",
                                    if r.enabled {
                                        {t!("detect-on")}
                                    } else {
                                        {t!("detect-off")}
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}
