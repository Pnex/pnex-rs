//! The journal of the calls to outside systems (pipelines.md D1238, D1293): who called
//! what, and how it ended, filtered by period, caller, connector, collection, request,
//! action and result. Never a value nor an address.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::external_calls::ExternalCall;
use pnex_core::named_query::NamedRequestCollection;

use super::collection_name;
use crate::api;
use crate::api::error_i18n::localize_code;
use crate::api::named_requests::CallFilter;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::crud::filters::FilterBar;
use crate::components::crud::pager::ListPager;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{State, StateMark, BTN_GHOST, BTN_SECONDARY_SM, INPUT, PANEL};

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

/// The caller as a filter: a flow without its version and node.
fn caller(c: &ExternalCall) -> String {
    c.source.split('@').next().unwrap_or_default().to_string()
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

/// The start of a period, as the journal reads it.
fn since(period: &str) -> String {
    let hours = match period {
        "24h" => 24,
        "7d" => 24 * 7,
        "30d" => 24 * 30,
        _ => return String::new(),
    };
    (chrono::Utc::now() - chrono::Duration::hours(hours)).to_rfc3339()
}

/// One filter as a select: `options` are `(value, label)`; a value set elsewhere (a
/// button of the panel) stays shown even when it is not among them.
#[component]
fn Pick(
    label: String,
    all: String,
    value: String,
    options: Vec<(String, String)>,
    on_pick: EventHandler<String>,
) -> Element {
    let set = !value.is_empty();
    let known = options.iter().any(|(v, _)| *v == value);
    let tone = if set {
        "border-signal bg-signal-soft"
    } else {
        ""
    };
    rsx! {
        select {
            aria_label: "{label}",
            class: "{INPUT} sm:w-auto {tone}",
            onchange: move |e| on_pick.call(e.value()),
            option { value: "", selected: !set, "{all}" }
            if set && !known {
                option { value: "{value}", selected: true, "{value}" }
            }
            for (v, l) in options {
                option { key: "{v}", value: "{v}", selected: v == value, "{l}" }
            }
        }
    }
}

#[component]
pub(super) fn Calls(
    filter: Signal<CallFilter>,
    collections: Vec<NamedRequestCollection>,
    reload: Signal<u32>,
) -> Element {
    let mut filter = filter;
    let mut page = use_signal(|| 0i64);
    let mut period = use_signal(String::new);
    let mut current = use_signal(|| None::<ExternalCall>);
    let list = use_resource(move || {
        let (mut f, p) = (filter(), page());
        f.from = since(&period());
        async move {
            let _ = reload();
            api::named_requests::calls(&f, PAGE, p * PAGE).await
        }
    });
    // How many of them failed: the same filter, on failures.
    let failed = use_resource(move || {
        let mut f = filter();
        f.from = since(&period());
        f.failed = "true".into();
        async move {
            let _ = reload();
            api::named_requests::calls(&f, 1, 0).await.map(|p| p.count)
        }
    });
    let flows = use_resource(|| async {
        let only = api::flows::FlowFilters {
            limit: Some(200),
            ..Default::default()
        };
        api::flows::list(&only)
            .await
            .map(|p| p.results)
            .unwrap_or_default()
    });
    let requests = use_resource(move || {
        let c = filter().collection;
        async move {
            if c.is_empty() {
                return Vec::new();
            }
            api::named_requests::list(&c, "", "")
                .await
                .unwrap_or_default()
        }
    });
    let (state, count, rows) = match &*list.read() {
        None => (None, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new()),
    };
    let errors = failed.read().clone().and_then(Result::ok).unwrap_or(0);
    let f = filter();
    let active = [
        &f.writes,
        &f.system,
        &f.source,
        &f.collection,
        &f.request,
        &f.failed,
    ]
    .iter()
    .filter(|v| !v.is_empty())
    .count()
        + usize::from(!period().is_empty());
    let mut set = move |edit: fn(&mut CallFilter, String), v: String| {
        page.set(0);
        current.set(None);
        filter.with_mut(|f| edit(f, v));
    };
    let names: Vec<(String, String)> = collections
        .iter()
        .map(|c| (c.id.clone(), collection_name(c)))
        .collect();
    let mut systems: Vec<String> = collections
        .iter()
        .flat_map(|c| c.connectors.clone())
        .collect();
    systems.sort();
    systems.dedup();
    let for_cell = names.clone();
    let columns = vec![
        Column::new(t!("nr-calls-at").to_string(), |c: &ExternalCall| {
            rsx! {
                span { class: "whitespace-nowrap tabular-nums", "{date_label(&c.at)}" }
            }
        }),
        Column::new(t!("nr-col-request").to_string(), move |c: &ExternalCall| {
            let collection = for_cell
                .iter()
                .find(|(id, _)| *id == c.collection)
                .map(|(_, n)| n.clone())
                .unwrap_or_default();
            rsx! {
                span { class: "block font-medium text-ink wrap-anywhere", "{c.request}" }
                if !collection.is_empty() {
                    span { class: "block text-xs text-slate wrap-anywhere", "{collection}" }
                }
            }
        }),
        Column::new(t!("nr-connector").to_string(), |c: &ExternalCall| {
            let tone = if c.writes {
                "text-warn-text"
            } else {
                "text-slate"
            };
            rsx! {
                span { class: "block wrap-anywhere text-ink", "{c.system}" }
                span { class: "block text-xs {tone}",
                    span { class: "font-mono", "{c.method}" }
                    if c.writes {
                        " · "
                        {t!("nr-calls-writes")}
                    }
                }
            }
        })
        .secondary(),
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
    let flow_options: Vec<(String, String)> = flows
        .read()
        .iter()
        .flatten()
        .map(|fl| {
            (
                format!("flow:{}", fl.id),
                t!("nr-calls-from-flow", name : fl.name.clone()).to_string(),
            )
        })
        .collect();
    let request_options: Vec<(String, String)> = requests
        .read()
        .iter()
        .flatten()
        .map(|r| (r.id.clone(), r.query.name.clone()))
        .collect();
    let shown = current();
    let shown_id = shown.as_ref().map(|c| c.id.clone());
    let picked = rows.clone();
    rsx! {
        FilterBar {
            Pick {
                label: t!("nr-calls-period").to_string(),
                all: t!("nr-calls-period-all").to_string(),
                value: period(),
                options: vec![
                    ("24h".to_string(), t!("nr-calls-period-day").to_string()),
                    ("7d".to_string(), t!("nr-calls-period-week").to_string()),
                    ("30d".to_string(), t!("nr-calls-period-month").to_string()),
                ],
                on_pick: move |v| {
                    page.set(0);
                    period.set(v);
                },
            }
            Pick {
                label: t!("nr-calls-source").to_string(),
                all: t!("nr-calls-source-all").to_string(),
                value: f.source.clone(),
                options: flow_options,
                on_pick: move |v| set(|f, v| f.source = v, v),
            }
            Pick {
                label: t!("nr-connector").to_string(),
                all: t!("nr-calls-system-all").to_string(),
                value: f.system.clone(),
                options: systems.into_iter().map(|s| (s.clone(), s)).collect::<Vec<_>>(),
                on_pick: move |v| set(|f, v| f.system = v, v),
            }
            Pick {
                label: t!("nr-collection").to_string(),
                all: t!("nr-calls-collection-all").to_string(),
                value: f.collection.clone(),
                options: names.clone(),
                on_pick: move |v| {
                    set(
                        |f, v| {
                            f.collection = v;
                            f.request.clear();
                        },
                        v,
                    )
                },
            }
            if !f.collection.is_empty() || !f.request.is_empty() {
                Pick {
                    label: t!("nr-col-request").to_string(),
                    all: t!("nr-calls-request-all").to_string(),
                    value: f.request.clone(),
                    options: request_options,
                    on_pick: move |v| set(|f, v| f.request = v, v),
                }
            }
            Pick {
                label: t!("nr-col-mode").to_string(),
                all: t!("nr-mode-all").to_string(),
                value: f.writes.clone(),
                options: vec![
                    ("false".to_string(), t!("nr-mode-read").to_string()),
                    ("true".to_string(), t!("nr-mode-write").to_string()),
                ],
                on_pick: move |v| set(|f, v| f.writes = v, v),
            }
            Pick {
                label: t!("nr-calls-end").to_string(),
                all: t!("nr-calls-end-all").to_string(),
                value: f.failed.clone(),
                options: vec![
                    ("false".to_string(), t!("nr-calls-end-ok").to_string()),
                    ("true".to_string(), t!("nr-calls-end-failed").to_string()),
                ],
                on_pick: move |v| set(|f, v| f.failed = v, v),
            }
        }
        div { class: "mb-4 flex flex-wrap items-center gap-3 text-sm text-slate",
            span { role: "status", {t!("nr-calls-count", n : count, failed : errors)} }
            if active > 0 {
                button {
                    class: BTN_GHOST,
                    r#type: "button",
                    onclick: move |_| {
                        page.set(0);
                        period.set(String::new());
                        current.set(None);
                        filter.set(CallFilter::default());
                    },
                    {t!("nr-calls-clear", n : active)}
                }
            }
            span { class: "basis-full", {t!("nr-calls-help")} }
        }
        ListStates {
            state,
            is_empty: rows.is_empty(),
            empty_message:
            if active > 0 {
                t!("nr-none-found").to_string()
            } else {
                t!("nr-calls-empty").to_string()
            },
            div { class: "flex flex-wrap items-start gap-4",
                div { class: "min-w-0 flex-[999_1_560px] space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|c: &ExternalCall| c.id.clone()),
                        on_row_click: move |id: String| current.set(picked.iter().find(|c| c.id == id).cloned()),
                        active: shown_id,
                    }
                    ListPager { count, page, page_size: PAGE }
                }
                if let Some(c) = shown {
                    Panel {
                        key: "{c.id}",
                        collection: names
                            .iter()
                            .find(|(id, _)| *id == c.collection)
                            .map(|(_, n)| n.clone())
                            .unwrap_or_default(),
                        call: c,
                        on_filter: move |next: CallFilter| {
                            page.set(0);
                            current.set(None);
                            filter.set(next);
                        },
                    }
                }
            }
        }
    }
}

/// One call beside the journal: what it did, why it failed, and the same ones.
#[component]
fn Panel(call: ExternalCall, collection: String, on_filter: EventHandler<CallFilter>) -> Element {
    let c = call;
    let error = c.error.as_ref().map(|code| localize_code(code, None, code));
    let rows = c.rows.map(|n| n.to_string()).unwrap_or_default();
    let fields: Vec<(String, String)> = [
        (t!("nr-calls-at").to_string(), date_label(&c.at)),
        (t!("nr-collection").to_string(), collection),
        (t!("nr-connector").to_string(), c.system.clone()),
        (t!("nr-method").to_string(), c.method.clone()),
        (t!("nr-calls-source").to_string(), source(&c)),
        (
            t!("nr-calls-status").to_string(),
            c.status.map(|s| s.to_string()).unwrap_or_default(),
        ),
        (t!("nr-calls-rows").to_string(), rows),
        (
            t!("nr-calls-duration").to_string(),
            c.duration_ms.map(|d| format!("{d} ms")).unwrap_or_default(),
        ),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .collect();
    let same_request = CallFilter {
        request: c.request_id.clone(),
        ..Default::default()
    };
    let same_caller = CallFilter {
        source: caller(&c),
        ..Default::default()
    };
    let same_system = CallFilter {
        system: c.system.clone(),
        ..Default::default()
    };
    let flow = c.source.starts_with("flow:");
    let request = c.request_id.clone();
    rsx! {
        aside {
            class: "{PANEL} flex min-w-0 max-w-xl flex-[1_1_380px] flex-col divide-y divide-line",
            "aria-label": t!("nr-call-detail"),
            div { class: "space-y-1 p-4",
                h2 { class: "text-lg font-semibold text-ink wrap-anywhere", "{c.request}" }
                if c.writes {
                    p { class: "text-sm text-warn-text", {t!("nr-writes")} }
                }
            }
            dl { class: "grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 p-4 text-sm",
                for (k, v) in fields {
                    div { key: "{k}", class: "contents",
                        dt { class: "text-slate", "{k}" }
                        dd { class: "text-ink wrap-anywhere", "{v}" }
                    }
                }
            }
            if let Some(e) = error {
                div { class: "space-y-1 p-4",
                    p { class: "text-sm font-medium text-alarm", {t!("nr-call-failed")} }
                    p { class: "text-sm text-ink", "{e}" }
                }
            }
            div { class: "flex flex-wrap gap-2 p-4",
                if !request.is_empty() {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| {
                            navigator()
                                .push(Route::NamedRequests {
                                    id: request.clone(),
                                });
                        },
                        {t!("nr-call-open-request")}
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        onclick: move |_| on_filter.call(same_request.clone()),
                        {t!("nr-call-same-request")}
                    }
                }
                button {
                    class: BTN_GHOST,
                    r#type: "button",
                    onclick: move |_| on_filter.call(same_caller.clone()),
                    if flow {
                        {t!("nr-call-same-flow")}
                    } else {
                        {t!("nr-call-same-caller")}
                    }
                }
                button {
                    class: BTN_GHOST,
                    r#type: "button",
                    onclick: move |_| on_filter.call(same_system.clone()),
                    {t!("nr-call-same-connector")}
                }
            }
        }
    }
}
