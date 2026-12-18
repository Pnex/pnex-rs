//! What the person ran in the last day: its state, how long it took, and its code, which
//! goes back in a new cell.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::analysis::{AnalysisLanguage, AnalysisQueryRow, AnalysisState};
use pnex_core::notebook::document::Cell;

use crate::api;
use crate::api::error_i18n::localize_code;
use crate::components::crud::states::ListStates;
use crate::components::ontology::short_time;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::BTN_SECONDARY_SM;
use crate::util::duration_label;

#[component]
pub(super) fn Queries(
    can_write: bool,
    on_close: EventHandler<()>,
    on_add: EventHandler<Cell>,
) -> Element {
    let list = use_resource(api::analysis::history);
    let state = list.read().clone();
    let rows = match &state {
        Some(Ok(rows)) => rows.clone(),
        _ => Vec::new(),
    };
    rsx! {
        SideDrawer {
            title: t!("nb-queries").to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "space-y-3 p-4", "data-testid": "query-history",
                p { class: "text-sm text-slate", {t!("nb-queries-help")} }
                ListStates {
                    state: state.map(|r| r.map(|_| ())),
                    is_empty: rows.is_empty(),
                    empty_message: t!("nb-queries-none").to_string(),
                }
                for row in rows {
                    QueryRow {
                        key: "{row.id}",
                        row,
                        can_write,
                        on_add,
                    }
                }
            }
        }
    }
}

#[component]
fn QueryRow(row: AnalysisQueryRow, can_write: bool, on_add: EventHandler<Cell>) -> Element {
    let (language, starlark) = match row.language {
        AnalysisLanguage::Sql => (t!("nb-kind-sql"), false),
        AnalysisLanguage::Starlark => (t!("nb-kind-starlark"), true),
    };
    let failed = row.state == AnalysisState::Failed;
    let state = match row.state {
        AnalysisState::Queued => t!("nb-query-queued").to_string(),
        AnalysisState::Running => t!("nb-running").to_string(),
        AnalysisState::Done => t!("nb-query-done").to_string(),
        AnalysisState::Failed => {
            let code = row.code.clone().unwrap_or_default();
            localize_code(&code, None, &code)
        }
    };
    let code = row.sql.clone();
    rsx! {
        article { class: "rounded-md border border-line",
            div { class: "flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2 text-xs text-slate",
                span { "{language}" }
                span { class: "tabular-nums", {short_time(&row.created_at)} }
                if let Some(ms) = row.duration_ms {
                    span { class: "tabular-nums", {duration_label(ms)} }
                }
                if can_write {
                    button {
                        class: "{BTN_SECONDARY_SM} ml-auto",
                        r#type: "button",
                        onclick: move |_| on_add.call(cell_of(starlark, code.clone())),
                        {t!("nb-query-insert")}
                    }
                }
            }
            p { class:
                if failed {
                    "px-3 pb-2 text-sm text-alarm"
                } else {
                    "px-3 pb-2 text-sm text-ink"
                },
                "{state}"
            }
            pre { class: "max-h-40 overflow-auto whitespace-pre-wrap break-words border-t border-line bg-gray-50 px-3 py-2 font-mono text-xs text-ink",
                "{row.sql}"
            }
        }
    }
}

/// Its name is given by the notebook.
fn cell_of(starlark: bool, code: String) -> Cell {
    let name = String::new();
    if starlark {
        Cell::Starlark { name, code }
    } else {
        Cell::Sql { name, code }
    }
}
