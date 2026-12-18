//! Page `/notebooks` (notebooks.md §3.2): the notebooks of the org, and the editor of
//! one (`?id=`).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::notebook::document::{blank, to_yaml, NotebookRow};

use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{page_slice, ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::ontology::short_time;
use crate::components::ui::{FIELD_ERROR, FIELD_LABEL, INPUT};
use crate::state::access::can;

mod cell;
mod editor;
mod explorer;
mod output;
mod queries;
mod state;

fn open(id: String) {
    navigator().push(Route::Notebooks { id });
}

#[component]
pub fn Notebooks(id: String) -> Element {
    if id.is_empty() {
        rsx! {
            NotebookList {}
        }
    } else {
        rsx! {
            editor::NotebookEditor { key: "{id}", id: id.clone() }
        }
    }
}

#[component]
fn NotebookList() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let mut removing = use_signal(|| None::<NotebookRow>);
    let mut page = use_signal(|| 0i64);
    let filter_label = use_signal(String::new);
    let search = use_signal(String::new);
    let list = use_resource(move || {
        let (label, term) = (filter_label(), search());
        async move {
            let _ = reload();
            api::notebooks::list(&label, &term).await
        }
    });
    let row_labels = use_row_labels(pnex_core::resources::KIND_NOTEBOOK, move || {
        match &*list.read() {
            Some(Ok(all)) => all.iter().map(|n| n.id.clone()).collect(),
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
    let can_write = can("notebooks:write");
    let can_delete = can("notebooks:delete");
    let columns = vec![
        Column::new(t!("pipe-col-name").to_string(), move |n: &NotebookRow| {
            let labels = row_labels.get(&n.id).cloned().unwrap_or_default();
            rsx! {
                span { class: "font-medium text-ink break-words", "{n.name}" }
                if !n.description.is_empty() {
                    p { class: "text-sm text-slate break-words", "{n.description}" }
                }
                LabelChips { labels }
            }
        }),
        Column::new(t!("nb-col-updated").to_string(), |n: &NotebookRow| {
            rsx! {
                span { class: "tabular-nums", {short_time(&n.updated_at)} }
            }
        })
        .secondary(),
        Column::new(String::new(), move |n: &NotebookRow| {
            let row = n.clone();
            let id = n.id.clone();
            rsx! {
                span { class: "inline-flex flex-col items-stretch gap-2 md:flex-row md:items-center",
                    span { onclick: move |e: MouseEvent| e.stop_propagation(),
                        LabelsButton {
                            kind: pnex_core::resources::KIND_NOTEBOOK.to_string(),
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
            title: t!("nb-title").to_string(),
            subtitle: Some(t!("nb-subtitle").to_string()),
            can_write,
            add_label: Some(t!("nb-add").to_string()),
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
                empty_message: t!("nb-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|n: &NotebookRow| n.id.clone()),
                        manifest: "Notebook",
                        on_row_click: move |id: String| open(id),
                    }
                    ListPager { count, page }
                }
            }
        }
        if adding() {
            NewNotebook { on_close: move |_| adding.set(false) }
        }
        if let Some(n) = removing() {
            ConfirmDialog {
                title: t!("nb-delete-title").to_string(),
                message: t!("nb-delete-message", name : n.name.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(None),
                on_confirm: move |_| {
                    let id = n.id.clone();
                    removing.set(None);
                    spawn(async move {
                        match api::notebooks::delete(&id).await {
                            Ok(()) => reload.with_mut(|r| *r += 1),
                            Err(e) => crate::state::toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

#[component]
fn NewNotebook(on_close: EventHandler<()>) -> Element {
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let submit = move |_| {
        let Ok(document) = to_yaml(&blank(&name.peek())) else {
            return;
        };
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::notebooks::create(document).await {
                Ok(n) => open(n.id),
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("nb-add").to_string(),
            submit_label: t!("common-create").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: !name.read().trim().is_empty(),
            div {
                label { class: FIELD_LABEL, r#for: "nb-name", {t!("pipe-col-name")} }
                input {
                    id: "nb-name",
                    class: INPUT,
                    maxlength: "255",
                    value: "{name}",
                    oninput: move |e| name.set(e.value()),
                }
            }
            if let Some(e) = error() {
                p { class: FIELD_ERROR, role: "alert", "{e}" }
            }
        }
    }
}
