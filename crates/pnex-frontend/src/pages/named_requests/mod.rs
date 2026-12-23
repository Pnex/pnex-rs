//! Page `/named-requests` (connectors.md D1160–D1239, D1290–D1293): the collections of
//! requests a flow, a pipeline or an agent plays on an outside system, the connectors that
//! serve them, and the journal of every call that left. The server checks each right; the
//! page hides what the caller may not do.

use std::collections::HashMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::named_query::{NamedRequestCollection, NamedRequestView};
use pnex_core::resources::{LabelSet, KIND_NAMED_REQUEST_COLLECTION};

use crate::api;
use crate::api::named_requests::CallFilter;
use crate::app::Route;
use crate::components::crud::filters::{FilterBar, SearchInput};
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::labels_editor::{use_row_labels, LabelChips};
use crate::components::named_request::{system, Verb};
use crate::components::ontology::tr;
use crate::components::ui::{INPUT, TAB, TAB_ACTIVE, TAB_BAR};
use crate::state::access::can;

mod calls;
mod catalogue;
mod collection;
mod collection_form;
mod connectors;
mod detail;
mod editor;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Collections,
    Catalogue,
    Connectors,
    Calls,
}

/// The name a person reads: a pack's in their language.
pub(super) fn collection_name(c: &NamedRequestCollection) -> String {
    tr(&c.name, &c.names)
}

/// The API a collection comes from, when it is one of the catalogue (D1324).
pub(super) fn api_key(collection: &str) -> Option<&str> {
    collection.strip_prefix("api.")
}

#[component]
pub fn NamedRequests(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut tab = use_signal(|| Tab::Collections);
    // The collection open, by id.
    let mut open = use_signal(|| None::<String>);
    let mut calls = use_signal(CallFilter::default);
    let mut adding = use_signal(|| false);
    let collections = use_resource(move || async move {
        let _ = reload();
        api::named_requests::collections().await
    });
    let labels = use_row_labels(KIND_NAMED_REQUEST_COLLECTION, move || {
        match &*collections.read() {
            Some(Ok(all)) => all
                .iter()
                .filter(|c| c.pack.is_none())
                .map(|c| c.id.clone())
                .collect(),
            _ => Vec::new(),
        }
    });
    // A link to a request opens its collection.
    let deep = id.clone();
    use_effect(use_reactive!(|deep| {
        if deep.is_empty() {
            return;
        }
        spawn(async move {
            // The link names a request, else a collection.
            let collection = match api::named_requests::get(&deep).await {
                Ok(r) => r.query.collection,
                Err(_) => deep,
            };
            open.set(Some(collection));
            tab.set(Tab::Collections);
        });
    }));
    let all: Vec<NamedRequestCollection> = match &*collections.read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    let state = collections.read().clone().map(|r| r.map(|_| ()));
    let shown = open().and_then(|c| all.iter().find(|x| x.id == c).cloned());
    let on_calls = move |f: CallFilter| {
        calls.set(f);
        open.set(None);
        tab.set(Tab::Calls);
    };
    let tabs = rsx! {
        div { class: TAB_BAR, role: "tablist",
            button {
                class: if tab() == Tab::Collections { TAB_ACTIVE } else { TAB },
                role: "tab",
                aria_selected: tab() == Tab::Collections,
                onclick: move |_| tab.set(Tab::Collections),
                {t!("nr-tab-collections")}
            }
            button {
                class: if tab() == Tab::Catalogue { TAB_ACTIVE } else { TAB },
                role: "tab",
                aria_selected: tab() == Tab::Catalogue,
                onclick: move |_| tab.set(Tab::Catalogue),
                {t!("nr-tab-catalogue")}
            }
            if can("connectors:read") {
                button {
                    class: if tab() == Tab::Connectors { TAB_ACTIVE } else { TAB },
                    role: "tab",
                    aria_selected: tab() == Tab::Connectors,
                    onclick: move |_| tab.set(Tab::Connectors),
                    {t!("nr-tab-connectors")}
                }
            }
            if can("external-calls:read") {
                button {
                    class: if tab() == Tab::Calls { TAB_ACTIVE } else { TAB },
                    role: "tab",
                    aria_selected: tab() == Tab::Calls,
                    onclick: move |_| tab.set(Tab::Calls),
                    {t!("nr-tab-calls")}
                }
            }
        }
    };
    if let (Tab::Collections, Some(c)) = (tab(), shown) {
        return rsx! {
            collection::Collection {
                key: "{c.id}",
                labels: labels.get(&c.id).cloned().unwrap_or_default(),
                collection: c,
                collections: all.clone(),
                selected: id.clone(),
                on_back: move |_| {
                    open.set(None);
                    navigator()
                        .replace(Route::NamedRequests {
                            id: String::new(),
                        });
                },
                on_calls,
                on_changed: move |_| reload.with_mut(|r| *r += 1),
            }
        };
    }
    let on_collections = tab() == Tab::Collections;
    rsx! {
        ListLayout {
            title: t!("nr-title").to_string(),
            subtitle: Some(t!("nr-subtitle").to_string()),
            can_write: can("named-requests:write") && on_collections,
            add_label: Some(t!("nr-collection-add").to_string()),
            on_add: move |_| adding.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            tabs,
            if tab() == Tab::Collections {
                Collections {
                    state,
                    all: all.clone(),
                    labels,
                    on_open: move |id: String| open.set(Some(id)),
                    on_request: move |r: NamedRequestView| {
                        open.set(Some(r.query.collection.clone()));
                        navigator().replace(Route::NamedRequests { id: r.id });
                    },
                }
            }
            if tab() == Tab::Catalogue {
                catalogue::Catalogue {
                    reload,
                    on_open: move |id: String| {
                        reload.with_mut(|r| *r += 1);
                        open.set(Some(id));
                        tab.set(Tab::Collections);
                    },
                }
            }
            if tab() == Tab::Connectors {
                connectors::Connectors {
                    collections: all.clone(),
                    on_calls,
                    on_changed: move |_| reload.with_mut(|r| *r += 1),
                }
            }
            if tab() == Tab::Calls {
                calls::Calls { filter: calls, collections: all.clone(), reload }
            }
        }
        if adding() {
            collection_form::CollectionForm {
                initial: None,
                on_close: move |_| adding.set(false),
                on_saved: move |c: NamedRequestCollection| {
                    adding.set(false);
                    reload.with_mut(|r| *r += 1);
                    open.set(Some(c.id));
                },
            }
        }
    }
}

/// The list of the collections. A search also lists the requests it finds in all of them.
#[component]
fn Collections(
    state: Option<Result<(), api::error::ApiError>>,
    all: Vec<NamedRequestCollection>,
    labels: HashMap<String, LabelSet>,
    on_open: EventHandler<String>,
    on_request: EventHandler<NamedRequestView>,
) -> Element {
    let search = use_signal(String::new);
    let mut origin = use_signal(String::new);
    let mut served = use_signal(String::new);
    let mut page = use_signal(|| 0i64);
    let found = use_resource(move || {
        let term = search();
        async move {
            // One letter finds everything: no list of requests for it.
            if term.trim().chars().count() < 2 {
                return Ok(Vec::new());
            }
            api::named_requests::list("", "", &term).await
        }
    });
    let folded = pnex_core::fold::fold(search().trim());
    let kept: Vec<NamedRequestCollection> = all
        .iter()
        .filter(|c| match origin().as_str() {
            "org" => c.pack.is_none(),
            "pack" => c.pack.is_some() && api_key(&c.id).is_none(),
            "api" => api_key(&c.id).is_some(),
            _ => true,
        })
        .filter(|c| match served().as_str() {
            "yes" => !c.connectors.is_empty(),
            "no" => c.connectors.is_empty(),
            _ => true,
        })
        .filter(|c| pnex_core::fold::fold(&collection_name(c)).contains(&folded))
        .cloned()
        .collect();
    let count = kept.len() as i64;
    let rows = page_slice(&kept, page());
    let columns = vec![
        Column::new(
            t!("nr-collection").to_string(),
            move |c: &NamedRequestCollection| {
                let chips = labels.get(&c.id).cloned().unwrap_or_default();
                rsx! {
                    span { class: "font-medium text-ink wrap-anywhere", {collection_name(c)} }
                    if !c.description.is_empty() {
                        span { class: "block text-xs text-slate line-clamp-1 wrap-anywhere",
                            "{c.description}"
                        }
                    }
                    LabelChips { labels: chips }
                }
            },
        ),
        Column::new(
            t!("nr-col-requests").to_string(),
            |c: &NamedRequestCollection| {
                rsx! {
                    span { class: "tabular-nums", "{c.requests}" }
                }
            },
        ),
        Column::new(
            t!("nr-col-connectors").to_string(),
            |c: &NamedRequestCollection| {
                let names = c.connectors.join(", ");
                rsx! {
                    if c.connectors.is_empty() {
                        span { class: "text-slate", {t!("nr-collection-no-connector")} }
                    } else {
                        span { class: "wrap-anywhere", "{names}" }
                    }
                }
            },
        )
        .secondary(),
        Column::new(
            t!("nr-col-origin").to_string(),
            |c: &NamedRequestCollection| {
                rsx! {
                    if api_key(&c.id).is_some() {
                        span { {t!("nr-origin-api")} }
                    } else if c.pack.is_some() {
                        span { {t!("nr-origin-pack")} }
                    } else {
                        span { {t!("nr-origin-org")} }
                    }
                }
            },
        )
        .secondary(),
        Column::new(
            t!("nr-col-used-by").to_string(),
            |c: &NamedRequestCollection| {
                rsx! {
                    span { class: "whitespace-nowrap tabular-nums", {t!("nr-flows", n : c.flows)} }
                }
            },
        )
        .secondary(),
    ];
    let hits: Vec<NamedRequestView> = match &*found.read() {
        Some(Ok(v)) => v.iter().take(20).cloned().collect(),
        _ => Vec::new(),
    };
    let names: HashMap<String, String> = all
        .iter()
        .map(|c| (c.id.clone(), collection_name(c)))
        .collect();
    let empty = if all.is_empty() {
        t!("nr-collections-empty").to_string()
    } else {
        t!("nr-none-found").to_string()
    };
    rsx! {
        FilterBar {
            SearchInput {
                placeholder: t!("nr-search").to_string(),
                value: search,
                page,
                on_submit: move |_| {},
            }
            select {
                aria_label: t!("nr-col-origin"),
                class: "{INPUT} sm:w-auto",
                onchange: move |e| {
                    page.set(0);
                    origin.set(e.value());
                },
                option { value: "", {t!("nr-origin-all")} }
                option { value: "org", {t!("nr-origin-org")} }
                option { value: "pack", {t!("nr-origin-pack")} }
                option { value: "api", {t!("nr-origin-api")} }
            }
            select {
                aria_label: t!("nr-col-connectors"),
                class: "{INPUT} sm:w-auto",
                onchange: move |e| {
                    page.set(0);
                    served.set(e.value());
                },
                option { value: "", {t!("nr-served-all")} }
                option { value: "yes", {t!("nr-served-yes")} }
                option { value: "no", {t!("nr-served-no")} }
            }
        }
        ListStates {
            state,
            is_empty: kept.is_empty() && hits.is_empty(),
            empty_message: empty,
            div { class: "space-y-6",
                if !kept.is_empty() {
                    div { class: "space-y-4",
                        DataTable {
                            columns,
                            rows,
                            row_key: RowKey::new(|c: &NamedRequestCollection| c.id.clone()),
                            manifest: "NamedRequestCollection",
                            on_row_click: move |id: String| on_open.call(id),
                        }
                        ListPager { count, page }
                    }
                }
                if !hits.is_empty() {
                    section { "aria-label": t!("nr-found-requests"),
                        h2 { class: "mb-2 text-sm font-semibold text-ink", {t!("nr-found-requests")} }
                        ul { class: "divide-y divide-line rounded-lg border border-line bg-surface",
                            for r in hits {
                                FoundRequest {
                                    key: "{r.id}",
                                    collection: names.get(&r.query.collection).cloned().unwrap_or_default(),
                                    request: r,
                                    on_pick: move |r| on_request.call(r),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One request a search found, with where it lives.
#[component]
fn FoundRequest(
    request: NamedRequestView,
    collection: String,
    on_pick: EventHandler<NamedRequestView>,
) -> Element {
    let q = request.query.clone();
    let place = [collection, system(&q), q.folder.clone()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    rsx! {
        li {
            button {
                class: "flex w-full items-center gap-3 px-3 py-2 text-left hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal",
                r#type: "button",
                onclick: move |_| on_pick.call(request.clone()),
                Verb { query: q.clone() }
                span { class: "min-w-0 flex-1",
                    span { class: "block truncate text-sm font-medium text-ink", "{q.name}" }
                    span { class: "block truncate text-xs text-slate", "{place}" }
                }
            }
        }
    }
}
