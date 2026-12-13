//! Page `/named-requests` (pipelines.md D1160–D1239): the requests a flow, a pipeline or
//! an agent plays on an outside system, by folder, with a try in place, and the journal
//! of every call that left. The server checks each right; the page hides what the caller
//! may not do.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::resources::KIND_NAMED_REQUEST;

use crate::api;
use crate::app::Route;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::layout::ListLayout;
use crate::components::crud::states::ListStates;
use crate::components::labels_editor::use_row_labels;
use crate::components::named_request::RequestTree;
use crate::components::ui::{PANEL, TAB, TAB_ACTIVE, TAB_BAR};
use crate::state::access::can;

mod calls;
mod detail;
mod editor;

/// Below this many requests every folder starts open.
const OPEN_UNDER: usize = 12;

#[component]
pub fn NamedRequests(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let mut journal = use_signal(|| false);
    let label = use_signal(String::new);
    let search = use_signal(String::new);
    let list = use_resource(move || {
        let (label, term) = (label(), search());
        async move {
            let _ = reload();
            api::named_requests::list(&label, &term).await
        }
    });
    let labels = use_row_labels(KIND_NAMED_REQUEST, move || match &*list.read() {
        Some(Ok(all)) => all
            .iter()
            .filter(|r| r.pack.is_none())
            .map(|r| r.id.clone())
            .collect(),
        _ => Vec::new(),
    });
    let (state, all) = match &*list.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let filtered = !search.read().trim().is_empty() || !label.read().is_empty();
    let shown = all.iter().find(|r| r.id == id).cloned();
    let pick = move |id: String| {
        navigator().replace(Route::NamedRequests { id });
    };
    let on_calls = journal();
    let folders: Vec<String> = {
        let mut f: Vec<_> = all.iter().map(|r| r.query.folder.clone()).collect();
        f.sort();
        f.dedup();
        f.into_iter().filter(|f| !f.is_empty()).collect()
    };
    let for_new = folders.clone();
    rsx! {
        ListLayout {
            title: t!("nr-title").to_string(),
            subtitle: Some(t!("nr-subtitle").to_string()),
            can_write: can("named-requests:write") && !on_calls,
            add_label: Some(t!("nr-add").to_string()),
            on_add: move |_| adding.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            tabs: can("external-calls:read").then(|| rsx! {
                div { class: TAB_BAR, role: "tablist",
                    button {
                        class: if on_calls { TAB } else { TAB_ACTIVE },
                        role: "tab",
                        aria_selected: !on_calls,
                        onclick: move |_| journal.set(false),
                        {t!("nr-tab-requests")}
                    }
                    button {
                        class: if on_calls { TAB_ACTIVE } else { TAB },
                        role: "tab",
                        aria_selected: on_calls,
                        onclick: move |_| journal.set(true),
                        {t!("nr-tab-calls")}
                    }
                }
            }),
            if on_calls {
                calls::Calls { reload }
            } else {
                div {
                    FilterBar {
                        SearchInput {
                            placeholder: t!("common-search-name").to_string(),
                            value: search,
                            on_submit: move |_| {},
                        }
                        LabelFilterInput {
                            placeholder: t!("resources-label-filter-placeholder").to_string(),
                            value: label,
                            on_submit: move |_| {},
                        }
                    }
                    ListStates {
                        state,
                        is_empty: all.is_empty(),
                        empty_message:
                        if filtered {
                            t!("nr-none-found").to_string()
                        } else {
                            t!("nr-empty").to_string()
                        },
                        div { class: "grid items-start gap-4 lg:grid-cols-[20rem_minmax(0,1fr)]",
                            div { class: "{PANEL} max-h-[70vh] overflow-y-auto p-2",
                                // A filter opens every folder: a new tree.
                                {
                                    rsx! {
                                        RequestTree {
                                            key: "{filtered}",
                                            requests: all.clone(),
                                            selected: id.clone(),
                                            open: filtered || all.len() < OPEN_UNDER,
                                            on_pick: pick,
                                        }
                                    }
                                }
                            }
                            match shown {
                                Some(r) => rsx! {
                                    detail::Detail {
                                        key: "{r.id}-{r.version:?}",
                                        labels: labels.get(&r.id).cloned().unwrap_or_default(),
                                        request: r,
                                        folders,
                                        on_changed: move |next: Option<String>| {
                                            if let Some(next) = next {
                                                pick(next);
                                            }
                                            reload.with_mut(|r| *r += 1);
                                        },
                                    }
                                },
                                None => rsx! {
                                    p { class: "py-12 text-center text-sm text-slate", {t!("nr-pick")} }
                                },
                            }
                        }
                    }
                }
            }
        }
        if adding() {
            editor::Editor {
                initial: None,
                folders: for_new,
                on_close: move |_| adding.set(false),
                on_saved: move |id: String| {
                    adding.set(false);
                    pick(id);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
    }
}
