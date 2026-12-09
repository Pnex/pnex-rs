//! "Functions" registry ("Automation" group) — versioned user functions
//! (js | starlark), live test. List + editor as sub-view
//! (signal `selected` mirrored in `?id=` — `flows.rs` pattern); org scoping comes from the
//! client (`X-Org-Id`), writing is reserved to owner/admin (the server
//! enforces, the UI hides).
//!
//! The interface (inputs, outputs) is structured data of the version (D497),
//! edited in the ports panel and sent with the code. The live test goes
//! through the API (`POST /{id}/test`, ad-hoc code and interface = the
//! editor's — testable **before** save).

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{
    CreateFunction, FunctionDetail, FunctionLanguage, FunctionSignature, FunctionSummary,
    FunctionTestAdHoc, FunctionTestRequest, FunctionTestResponse, FunctionType,
};

use crate::api;
use crate::components::badges::date_label;
use crate::components::code_highlight::{AreaHandle, FunctionCodeEditor, LineMark, MarkSeverity};
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::function_analysis::PortKind;
use crate::components::function_node_preview::FunctionNodePreview;
use crate::components::function_ports::FunctionPortsPanel;
use crate::components::functions_reference::FunctionsReferenceModal;
use crate::components::icons;
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::state::{org, toasts};
use crate::util;

#[component]
pub fn Functions(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    // The open function mirrors the `?id=` of the URL, as in flows.rs (O31).
    let mut selected = use_signal(|| id.parse::<i64>().ok());
    use_effect(use_reactive((&id,), move |(id,)| {
        let want = id.parse::<i64>().ok();
        if *selected.peek() != want {
            selected.set(want);
        }
    }));
    use_effect(move || {
        let want = selected().map(|f| f.to_string()).unwrap_or_default();
        if let crate::app::Route::Functions { id } = router().current::<crate::app::Route>() {
            if id != want {
                navigator().replace(crate::app::Route::Functions { id: want });
            }
        }
    });
    let search = use_signal(String::new);
    // D218: own label filter ("name" or "name:value"), applied server-side.
    let filter_label = use_signal(String::new);
    // Client-side pagination (search is client-side too and the API
    // caps the registry at 200 entries) — page reset to 0 by the clamp
    // below when the search shrinks the result.
    let mut page = use_signal(|| 0i64);
    let mut create_open = use_signal(|| false);
    // Deletion target (id, name) — confirmation on demand.
    let mut delete_target = use_signal(|| None::<(i64, String)>);

    let can_write = crate::state::access::can("functions:write");

    let list = use_resource(move || {
        let _ = reload();
        let label = Some(filter_label().trim().to_string());
        async move { api::functions::list_labeled(label).await }
    });

    // D218: own labels of the loaded rows (whole list, paged client-side).
    let row_labels = use_row_labels(pnex_core::resources::KIND_FUNCTION, move || {
        match &*list.value().read() {
            Some(Ok(all)) => all.iter().map(|f| f.id.to_string()).collect(),
            _ => Vec::new(),
        }
    });

    // Synchronous read of the resource (CRUD base doctrine) + client-side
    // filter resolved outside the rsx (no `let` nor `continue` in the
    // rsx). Iso: the empty state applies to the raw rows — a search
    // with no result keeps the table (headers) rendered. The page is clamped
    // to the useful range (the search can shrink the result).
    let (list_state, is_empty, rows, filtered_count) = match &*list.value().read() {
        Some(Ok(all)) => {
            let needle = search().trim().to_lowercase();
            let filtered: Vec<FunctionSummary> = all
                .iter()
                .filter(|s| needle.is_empty() || s.name.to_lowercase().contains(&needle))
                .cloned()
                .collect();
            let count = filtered.len() as i64;
            let current = page().clamp(0, (count - 1).max(0) / PAGE_SIZE);
            let rows: Vec<FunctionSummary> = filtered
                .into_iter()
                .skip((current * PAGE_SIZE) as usize)
                .take(PAGE_SIZE as usize)
                .collect();
            (Some(Ok(())), all.is_empty(), rows, count)
        }
        Some(Err(err)) => (Some(Err(err.clone())), false, Vec::new(), 0),
        None => (None, false, Vec::new(), 0),
    };

    // Table columns — the action closures capture the page's signals
    // (Copy).
    let columns = vec![
        Column::new(
            t!("functions-col-name").to_string(),
            move |summary: &FunctionSummary| {
                let labels = row_labels.get(&summary.id.to_string()).cloned().unwrap_or_default();
                rsx! {
                    {summary.name.clone()}
                    LabelChips { labels }
                }
            },
        )
        .with_td_class("font-medium text-gray-900"),
        Column::new(
            t!("functions-col-language").to_string(),
            |summary: &FunctionSummary| {
                rsx! {
                    span { class: "inline-flex items-center px-2.5 py-0.5 rounded-full text-xs font-medium {language_badge(summary.language)} w-fit",
                        {language_label(summary.language)}
                    }
                }
            },
        ),
        Column::new(
            t!("functions-col-version").to_string(),
            |summary: &FunctionSummary| {
                rsx! { {format!("v{}", summary.current_version_number)} }
            },
        )
        .with_td_class("text-sm text-gray-600").secondary(),
        Column::new(
            t!("functions-col-updated").to_string(),
            |summary: &FunctionSummary| {
                rsx! { {date_label(&summary.updated_at)} }
            },
        )
        .with_td_class("text-gray-500 text-sm").secondary(),
        Column::new(
            t!("common-actions").to_string(),
            move |summary: &FunctionSummary| {
                let pk = summary.id;
                // Cloned before the onclick closure: the `summary` reference
                // does not leave the cell body (E0521).
                let name_delete = summary.name.clone();
                rsx! {
                    div { class: "flex items-center gap-1.5",
                        button {
                            class: crate::components::ui::BTN_SECONDARY_SM,
                            onclick: move |_| selected.set(Some(pk)),
                            {t!("functions-open")}
                        }
                        LabelsButton {
                            kind: pnex_core::resources::KIND_FUNCTION.to_string(),
                            id: pk.to_string(),
                            can_write,
                            on_changed: move |_| reload.with_mut(|r| *r += 1),
                        }
                        if can_write {
                            button {
                                class: DANGER_BTN,
                                onclick: move |_| delete_target.set(Some((pk, name_delete.clone()))),
                                icons::Trash2 { class: "h-3.5 w-3.5 inline mr-0.5" }
                                {t!("functions-delete")}
                            }
                        }
                    }
                }
            },
        ).actions(),
    ];

    rsx! {
        ListLayout {
            title: t!("nav-functions").to_string(),
            subtitle: Some(t!("functions-subtitle").to_string()),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            // Editor subview draws its own header — drop the CRUD title and
            // "New function" button entirely (we are in the editor, not in
            // the list).
            header: selected().is_none(),
            can_write,
            add_label: Some(t!("functions-new").to_string()),
            on_add: move |_| create_open.set(true),
            if org::current().is_none() {
                p { class: "text-gray-500 text-center py-12", {t!("orgs-empty")} }
            } else {
                match selected() {
                    Some(fn_id) => rsx! {
                        FunctionEditor {
                            key: "{fn_id}",
                            fn_id,
                            can_write,
                            on_back: move |_| {
                                selected.set(None);
                                // Back to the list: refetch — the server
                                // truth (create, rename, save done in the
                                // editor) shows without a refresh button.
                                reload.with_mut(|r| *r += 1);
                            },
                        }
                    },
                    None => rsx! {
                        // Client-side search (the list returns up to 200
                        // entries — a function registry does not paginate):
                        // live filtering on typing, the signal is enough.
                        FilterBar {
                            SearchInput {
                                placeholder: t!("functions-search-placeholder").to_string(),
                                value: search,
                                on_submit: move |_| {},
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

                        ListStates {
                            state: list_state,
                            is_empty,
                            empty_message: t!("functions-empty").to_string(),
                            DataTable {
                                columns,
                                rows,
                                row_key: RowKey::new(|summary: &FunctionSummary| { summary.id.to_string() }),
                            }
                            ListPager { count: filtered_count, page }
                        }

                        // Confirmed deletion of a row.
                        if let Some((fn_id, fn_name)) = delete_target() {
                            ConfirmDialog {
                                title: t!("functions-confirm-delete-title"),
                                message: t!(
                                    "common-quoted-message", name : fn_name.clone(), message :
                                    t!("functions-confirm-delete-message")
                                ),
                                confirm_label: t!("functions-delete"),
                                on_confirm: move |_| {
                                    delete_target.set(None);
                                    let target = fn_id;
                                    spawn(async move {
                                        match api::functions::delete(target).await {
                                            Ok(()) => toasts::success("toast-function-deleted"),
                                            // 409 `function-in-use` names the flows in its args.
                                            Err(err) => toasts::error(err),
                                        }
                                        reload.with_mut(|r| *r += 1);
                                    });
                                },
                                on_cancel: move |_| delete_target.set(None),
                            }
                        }

                        // Creation modal (mounted on demand).
                        if create_open() {
                            CreateFunctionModal {
                                on_close: move |_| create_open.set(false),
                                on_created: move |fn_id| {
                                    create_open.set(false);
                                    selected.set(Some(fn_id));
                                    reload.with_mut(|r| *r += 1);
                                },
                            }
                        }
                    },
                }
            }
        }
    }
}

/// Language badge colour — full literal classes (Tailwind scan).
fn language_badge(language: FunctionLanguage) -> &'static str {
    match language {
        FunctionLanguage::Js => "bg-amber-100 text-amber-800",
        FunctionLanguage::Starlark => "bg-sky-100 text-sky-800",
    }
}

fn language_label(language: FunctionLanguage) -> String {
    match language {
        FunctionLanguage::Js => t!("functions-lang-js").to_string(),
        FunctionLanguage::Starlark => t!("functions-lang-starlark").to_string(),
    }
}

/// i18n label of a declared type (signature preview).
fn type_label(ty: FunctionType) -> String {
    match ty {
        FunctionType::Number => t!("functions-type-number").to_string(),
        FunctionType::String => t!("functions-type-string").to_string(),
        FunctionType::Bool => t!("functions-type-bool").to_string(),
        FunctionType::Any => t!("functions-type-any").to_string(),
    }
}

mod create_modal;
mod editor;
mod test_modal;
mod versions_drawer;

use create_modal::CreateFunctionModal;
use editor::FunctionEditor;
use test_modal::FunctionTestModal;
use versions_drawer::FunctionVersionsDrawer;
