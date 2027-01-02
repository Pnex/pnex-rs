//! One collection open (connectors.md D1290): its requests in a table, the one picked in the
//! panel beside it.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::named_query::{NamedQuery, NamedRequestCollection, NamedRequestView, QueryMode};
use pnex_core::resources::{LabelSet, KIND_NAMED_REQUEST_COLLECTION};

use super::collection_form::CollectionForm;
use super::{api_key, collection_name, detail, editor};
use crate::api;
use crate::api::error_i18n::localize;
use crate::api::named_requests::CallFilter;
use crate::app::Route;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, SearchInput};
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::labels_editor::{LabelChips, LabelsButton};
use crate::components::named_request::Verb;
use crate::components::ui::{BTN_DANGER, BTN_PRIMARY_SM, BTN_SECONDARY_SM, INPUT, PANEL};
use crate::pages::pipelines::connector_form::ConnectorForm;
use crate::state::access::can;

/// What a request asks, in one line: its path, or the start of its SQL or document.
fn what(q: &NamedQuery) -> String {
    let text = match (&q.request, &q.graphql) {
        (Some(r), _) => r.path.clone(),
        (None, Some(g)) => g.query.clone(),
        _ => match (&q.mongodb, &q.elasticsearch) {
            (Some(m), _) => format!("{} {}", m.collection, m.pipeline),
            (None, Some(s)) => format!("{} {}", s.index, s.search),
            _ => q.sql.clone(),
        },
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[component]
pub(super) fn Collection(
    collection: NamedRequestCollection,
    collections: Vec<NamedRequestCollection>,
    labels: LabelSet,
    /// The request shown in the panel, by id.
    selected: String,
    on_back: EventHandler<()>,
    on_calls: EventHandler<CallFilter>,
    on_changed: EventHandler<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let search = use_signal(String::new);
    let mut folder = use_signal(String::new);
    let mut mode = use_signal(String::new);
    let mut page = use_signal(|| 0i64);
    let mut adding = use_signal(|| false);
    let mut connecting = use_signal(|| false);
    let mut renaming = use_signal(|| false);
    let mut removing = use_signal(|| false);
    let cid = use_signal(|| collection.id.clone());
    let list = use_resource(move || {
        let term = search();
        async move {
            let _ = reload();
            api::named_requests::list(&cid(), "", &term).await
        }
    });
    let all: Vec<NamedRequestView> = match &*list.read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    let state = list.read().clone().map(|r| r.map(|_| ()));
    let folders: Vec<String> = {
        let mut f: Vec<String> = all
            .iter()
            .map(|r| r.query.folder.clone())
            .filter(|f| !f.is_empty())
            .collect();
        f.sort();
        f.dedup();
        f
    };
    let kept: Vec<NamedRequestView> = all
        .iter()
        .filter(|r| {
            let f = folder();
            f.is_empty() || r.query.folder == f || r.query.folder.starts_with(&format!("{f}/"))
        })
        .filter(|r| match mode().as_str() {
            "read" => r.query.mode == QueryMode::Read,
            "write" => r.query.mode == QueryMode::Write,
            _ => true,
        })
        .cloned()
        .collect();
    let count = kept.len() as i64;
    let rows = page_slice(&kept, page());
    let shown = all.iter().find(|r| r.id == selected).cloned();
    let own = collection.pack.is_none();
    let from_api = api_key(&collection.id).is_some();
    let can_write = can("named-requests:write");
    let connectors = collection.connectors.clone();
    let summary = if connectors.is_empty() {
        t!("nr-collection-summary-none", n : collection.requests).to_string()
    } else {
        t!(
            "nr-collection-summary", n : collection.requests, names : connectors.join(", ")
        )
        .to_string()
    };
    let columns = vec![
        Column::new(t!("nr-method").to_string(), |r: &NamedRequestView| {
            rsx! {
                Verb { query: r.query.clone() }
            }
        }),
        Column::new(t!("nr-col-request").to_string(), |r: &NamedRequestView| {
            let path = what(&r.query);
            rsx! {
                span { class: "block font-medium text-ink wrap-anywhere", "{r.query.name}" }
                span { class: "block max-w-md truncate font-mono text-xs text-slate", "{path}" }
            }
        }),
        Column::new(t!("nr-folder").to_string(), |r: &NamedRequestView| {
            rsx! {
                span { class: "text-slate wrap-anywhere", "{r.query.folder}" }
            }
        })
        .secondary(),
        Column::new(t!("nr-col-used-by").to_string(), |r: &NamedRequestView| {
            rsx! {
                span { class: "whitespace-nowrap tabular-nums", {t!("nr-flows", n : r.flows)} }
            }
        })
        .secondary(),
    ];
    let pick = move |id: String| {
        navigator().replace(Route::NamedRequests { id });
    };
    let for_editor = collections.clone();
    let for_rename = collection.clone();
    rsx! {
        ListLayout {
            title: collection_name(&collection),
            subtitle: Some(summary),
            on_back: move |_| on_back.call(()),
            can_write: can_write && own,
            add_label: Some(t!("nr-add").to_string()),
            on_add: move |_| adding.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            title_aside: rsx! {
                LabelChips { labels }
            },
            actions: (own || from_api).then(|| rsx! {
                if own {
                    LabelsButton {
                        kind: KIND_NAMED_REQUEST_COLLECTION.to_string(),
                        id: collection.id.clone(),
                        can_write,
                        on_changed: move |_| on_changed.call(()),
                    }
                }
                if own && can_write {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| renaming.set(true),
                        {t!("nr-collection-rename")}
                    }
                }
                if can("named-requests:delete") {
                    button {
                        class: BTN_DANGER,
                        r#type: "button",
                        onclick: move |_| removing.set(true),
                        if own {
                            {t!("common-delete")}
                        } else {
                            {t!("nr-api-remove")}
                        }
                    }
                }
            }),
            FilterBar {
                SearchInput {
                    placeholder: t!("nr-search").to_string(),
                    value: search,
                    page,
                    on_submit: move |_| {},
                }
                if !folders.is_empty() {
                    select {
                        aria_label: t!("nr-folder"),
                        class: "{INPUT} sm:w-auto",
                        onchange: move |e| {
                            page.set(0);
                            folder.set(e.value());
                        },
                        option { value: "", {t!("nr-folder-all")} }
                        for f in folders.iter() {
                            option { key: "{f}", value: "{f}", "{f}" }
                        }
                    }
                }
                select {
                    aria_label: t!("nr-col-mode"),
                    class: "{INPUT} sm:w-auto",
                    onchange: move |e| {
                        page.set(0);
                        mode.set(e.value());
                    },
                    option { value: "", {t!("nr-mode-all")} }
                    option { value: "read", {t!("nr-mode-read")} }
                    option { value: "write", {t!("nr-mode-write")} }
                }
            }
            if connectors.is_empty() && !all.iter().all(|r| r.query.on_tables()) {
                div { class: "{PANEL} mb-4 flex flex-wrap items-center justify-between gap-3 px-4 py-3",
                    p { class: "text-sm text-ink", {t!("nr-collection-needs-connector")} }
                    if can("connectors:write") {
                        button {
                            class: BTN_PRIMARY_SM,
                            r#type: "button",
                            onclick: move |_| connecting.set(true),
                            {t!("nr-connector-add")}
                        }
                    }
                }
            }
            ListStates {
                state,
                is_empty: kept.is_empty(),
                empty_message:
                if all.is_empty() && search.read().is_empty() {
                    t!("nr-collection-empty").to_string()
                } else {
                    t!("nr-none-found").to_string()
                },
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|r: &NamedRequestView| r.id.clone()),
                        manifest: "NamedRequest",
                        on_row_click: pick,
                        active: shown.as_ref().map(|r| r.id.clone()),
                    }
                    ListPager { count, page }
                }
                if let Some(r) = shown {
                    detail::Detail {
                        key: "{r.id}",
                        request: r,
                        connectors: connectors.clone(),
                        collections: collections.clone(),
                        folders: folders.clone(),
                        on_close: move |_| pick(String::new()),
                        on_calls,
                        on_changed: move |next: Option<String>| {
                            if let Some(next) = next {
                                pick(next);
                            }
                            reload.with_mut(|r| *r += 1);
                            on_changed.call(());
                        },
                    }
                }
            }
        }
        if adding() {
            editor::Editor {
                initial: None,
                collections: for_editor,
                collection: cid(),
                folders: folders.clone(),
                on_close: move |_| adding.set(false),
                on_saved: move |id: String| {
                    adding.set(false);
                    pick(id);
                    reload.with_mut(|r| *r += 1);
                    on_changed.call(());
                },
            }
        }
        if connecting() {
            ConnectorForm {
                initial: None,
                collection: cid(),
                on_close: move |_| connecting.set(false),
                on_saved: move |_| {
                    connecting.set(false);
                    on_changed.call(());
                },
            }
        }
        if renaming() {
            CollectionForm {
                initial: Some(for_rename.clone()),
                on_close: move |_| renaming.set(false),
                on_saved: move |_| {
                    renaming.set(false);
                    on_changed.call(());
                },
            }
        }
        if removing() {
            ConfirmDialog {
                title:
                if own {
                    t!("nr-collection-delete-title").to_string()
                } else {
                    t!("nr-api-remove").to_string()
                },
                message:
                if own {
                    t!("nr-collection-delete-message", name : collection_name(& collection)).to_string()
                } else {
                    t!("nr-api-remove-confirm").to_string()
                },
                confirm_label:
                if own {
                    t!("common-delete").to_string()
                } else {
                    t!("nr-api-remove").to_string()
                },
                on_cancel: move |_| removing.set(false),
                on_confirm: move |_| {
                    removing.set(false);
                    spawn(async move {
                        let id = cid();
                        let done = match api_key(&id) {
                            Some(key) => api::named_requests::remove_service(key).await,
                            None => api::named_requests::delete_collection(&id).await,
                        };
                        match done {
                            Ok(()) => {
                                on_changed.call(());
                                on_back.call(());
                            }
                            Err(e) => crate::state::toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}
