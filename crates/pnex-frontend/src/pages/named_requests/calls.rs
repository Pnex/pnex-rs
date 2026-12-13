//! The journal of the calls to outside systems (pipelines.md D1238): who called what, and
//! how it ended. Never a value nor an address.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::external_calls::ExternalCall;

use crate::api;
use crate::api::error_i18n::localize_code;
use crate::components::badges::date_label;
use crate::components::crud::filters::{FilterBar, SearchInput};
use crate::components::crud::pager::ListPager;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{State, StateMark};

const PAGE: i64 = 25;

/// `flow:12@3:node` → the flow, by its name when it still exists.
fn source(c: &ExternalCall) -> String {
    let (kind, rest) = c.source.split_once(':').unwrap_or((&c.source, ""));
    let name = c.source_name.clone().unwrap_or_else(|| rest.to_string());
    match kind {
        "flow" => t!("nr-calls-from-flow", name: name),
        "pipeline" => t!("nr-calls-from-pipeline", name: name),
        "user" => t!("nr-calls-from-user", name: name),
        "write_back" => t!("nr-calls-from-write-back", name: name),
        _ => name,
    }
    .to_string()
}

fn ended(c: &ExternalCall) -> Element {
    let (state, label) = match (&c.error, c.duration_ms) {
        (Some(code), _) => (State::Alarm, localize_code(code, None, code)),
        (None, None) => (State::Warn, t!("nr-calls-cut").to_string()),
        (None, Some(_)) => (
            State::Ok,
            c.status
                .map_or(t!("nr-calls-ok").to_string(), |s| s.to_string()),
        ),
    };
    rsx! {
        span { class: "[&>span]:whitespace-normal",
            StateMark { state, label }
        }
    }
}

#[component]
pub(super) fn Calls(reload: Signal<u32>) -> Element {
    let mut page = use_signal(|| 0i64);
    let mut writes = use_signal(|| false);
    let system = use_signal(String::new);
    // The filter is an exact name: sent on Enter, not while it is typed.
    let mut asked = use_signal(String::new);
    let list = use_resource(move || {
        let (w, s, p) = (writes(), asked(), page());
        async move {
            let _ = reload();
            api::named_requests::calls(w, s.trim(), PAGE, p * PAGE).await
        }
    });
    let (state, count, rows) = match &*list.read() {
        None => (None, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new()),
    };
    let columns = vec![
        Column::new(t!("nr-calls-at").to_string(), |c: &ExternalCall| {
            rsx! {
                span { class: "tabular-nums", "{date_label(&c.at)}" }
            }
        }),
        Column::new(t!("nr-calls-system").to_string(), |c: &ExternalCall| {
            let tone = if c.writes {
                "text-warn-text"
            } else {
                "text-slate"
            };
            rsx! {
                span { class: "font-medium text-ink wrap-anywhere", "{c.system}" }
                span { class: "block text-xs wrap-anywhere {tone}",
                    span { class: "font-mono", "{c.method}" }
                    if c.writes {
                        " · "
                        {t!("nr-calls-writes")}
                    }
                    if !c.request.is_empty() {
                        " · {c.request}"
                    }
                }
            }
        }),
        Column::new(t!("nr-calls-source").to_string(), |c: &ExternalCall| {
            rsx! {
                span { class: "wrap-anywhere", "{source(c)}" }
            }
        })
        .secondary(),
        Column::new(t!("nr-calls-end").to_string(), ended),
        Column::new(t!("nr-calls-duration").to_string(), |c: &ExternalCall| {
            let ms = c.duration_ms.map(|d| format!("{d} ms")).unwrap_or_default();
            rsx! {
                span { class: "whitespace-nowrap tabular-nums", "{ms}" }
            }
        })
        .secondary(),
    ];
    rsx! {
        div {
            FilterBar {
                SearchInput {
                    placeholder: t!("nr-calls-filter").to_string(),
                    value: system,
                    on_submit: move |_| {
                        page.set(0);
                        asked.set(system());
                    },
                }
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "checkbox",
                        checked: writes(),
                        onchange: move |e| {
                            page.set(0);
                            writes.set(e.checked());
                        },
                    }
                    {t!("nr-calls-only-writes")}
                }
            }
            p { class: "mb-4 text-sm text-slate", {t!("nr-calls-help")} }
            ListStates {
                state,
                is_empty: rows.is_empty(),
                empty_message: t!("nr-calls-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|c: &ExternalCall| c.id.clone()),
                    }
                    ListPager { count, page, page_size: PAGE }
                }
            }
        }
    }
}
