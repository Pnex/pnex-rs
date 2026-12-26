//! Page `/outposts/:id`: state of one outpost, how long its rows are kept, a new code, its
//! cut, and the reads played through it (it-operations.md D1325).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::outposts::{
    OutpostActionState, OutpostActionView, OutpostCode, OutpostUpdate, OutpostView,
};
use serde_json::Value;

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, PANEL};
use crate::state::access::can;
use crate::state::toasts;

use super::{hours, seen_label, CodeDialog, KeepField, PresenceDot};

#[derive(Clone, Copy, PartialEq)]
enum Asked {
    Settings,
    Code,
    Revoke,
}

#[component]
pub fn OutpostDetail(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut asked = use_signal(|| Option::<Asked>::None);
    let mut code = use_signal(|| Option::<OutpostCode>::None);
    let key = id.clone();
    let outpost = use_resource(move || {
        let id = key.clone();
        async move {
            let _ = reload();
            api::outposts::get(&id).await
        }
    });
    let nav = use_navigator();
    let (state, found) = match &*outpost.value().read() {
        None => (None, None),
        Some(Ok(o)) => (Some(Ok(())), Some(o.clone())),
        Some(Err(e)) => (Some(Err(e.clone())), None),
    };
    let title = found
        .as_ref()
        .map(|o| o.environment.clone())
        .unwrap_or_else(|| t!("outposts-title").to_string());
    let (manage, delete) = (can("outposts:manage"), can("outposts:delete"));
    let environment = title.clone();
    let code_id = id.clone();
    let revoke_id = id.clone();
    rsx! {
        ListLayout {
            title,
            subtitle: Some(t!("outposts-detail-subtitle").to_string()),
            can_write: false,
            on_back: move |_| {
                nav.push(Route::Outposts {});
            },
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            ListStates { state, is_empty: false, empty_message: String::new(),
                if let Some(o) = found.clone() {
                    div { class: "space-y-6",
                        Status { outpost: o.clone() }
                        super::subscriptions::Subscriptions {
                            outpost: o.clone(),
                            on_saved: move |_| reload.with_mut(|r| *r += 1),
                        }
                        super::approvals::Approvals {
                            outpost: o.clone(),
                            on_saved: move |_| reload.with_mut(|r| *r += 1),
                        }
                        if manage || delete {
                            div { class: "flex flex-wrap justify-end gap-2",
                                if manage {
                                    button {
                                        class: BTN_SECONDARY_SM,
                                        r#type: "button",
                                        onclick: move |_| asked.set(Some(Asked::Settings)),
                                        {t!("outposts-settings")}
                                    }
                                    button {
                                        class: BTN_SECONDARY_SM,
                                        r#type: "button",
                                        onclick: move |_| asked.set(Some(Asked::Code)),
                                        {t!("outposts-code-new")}
                                    }
                                }
                                if delete {
                                    button {
                                        class: DANGER_BTN,
                                        r#type: "button",
                                        onclick: move |_| asked.set(Some(Asked::Revoke)),
                                        {t!("outposts-revoke")}
                                    }
                                }
                            }
                        }
                        if can("outposts:run") {
                            Reads { id: o.id.clone(), reload }
                        }
                    }
                }
            }
        }
        match (asked(), found) {
            (Some(Asked::Settings), Some(o)) => rsx! {
                SettingsDialog {
                    outpost: o,
                    on_close: move |_| asked.set(None),
                    on_saved: move |_| {
                        asked.set(None);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            },
            (Some(Asked::Code), _) => rsx! {
                ConfirmDialog {
                    title: t!("outposts-code-new").to_string(),
                    message: t!("outposts-code-new-message").to_string(),
                    confirm_label: t!("outposts-code-new").to_string(),
                    on_cancel: move |_| asked.set(None),
                    on_confirm: move |_| {
                        let id = code_id.clone();
                        asked.set(None);
                        spawn(async move {
                            match api::outposts::new_code(&id).await {
                                Ok(made) => code.set(Some(made)),
                                Err(e) => toasts::error(e),
                            }
                        });
                    },
                }
            },
            (Some(Asked::Revoke), _) => rsx! {
                ConfirmDialog {
                    title: t!("outposts-revoke").to_string(),
                    message: t!("outposts-revoke-message", environment : environment.clone()).to_string(),
                    confirm_label: t!("outposts-revoke").to_string(),
                    on_cancel: move |_| asked.set(None),
                    on_confirm: move |_| {
                        let id = revoke_id.clone();
                        asked.set(None);
                        spawn(async move {
                            match api::outposts::revoke(&id).await {
                                Ok(()) => {
                                    nav.push(Route::Outposts {});
                                }
                                Err(e) => toasts::error(e),
                            }
                        });
                    },
                }
            },
            _ => rsx! {},
        }
        if let Some(made) = code() {
            CodeDialog {
                environment: environment.clone(),
                code: made,
                on_close: move |_| code.set(None),
            }
        }
    }
}

#[component]
fn Fact(label: String, children: Element) -> Element {
    rsx! {
        div { class: "min-w-0",
            dt { class: "text-xs text-slate", "{label}" }
            dd { class: "mt-1 text-sm text-ink break-words", {children} }
        }
    }
}

#[component]
fn Status(outpost: OutpostView) -> Element {
    let seen = seen_label(outpost.last_seen_at.as_deref());
    let version = outpost.outpost_version.unwrap_or_else(|| "—".to_string());
    let policy = outpost.policy_digest.unwrap_or_else(|| "—".to_string());
    let open_reads = outpost
        .reads
        .iter()
        .filter(|r| r.rows_open)
        .map(|r| r.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    rsx! {
        dl { class: "{PANEL} grid grid-cols-1 gap-4 p-4 sm:grid-cols-4",
            Fact { label: t!("outposts-col-state").to_string(),
                PresenceDot {
                    online: outpost.online,
                    seen: outpost.last_seen_at.is_some(),
                }
            }
            Fact { label: t!("outposts-last-seen").to_string(), "{seen}" }
            Fact { label: t!("outposts-version").to_string(), "{version}" }
            Fact { label: t!("outposts-keep").to_string(),
                {t!("outposts-keep-value", hours : outpost.keep_rows_hours)}
            }
            Fact { label: t!("outposts-llm").to_string(),
                if outpost.llm_rows {
                    span { {t!("outposts-llm-open")} }
                    p { class: "mt-1 text-xs text-slate break-words",
                        if open_reads.is_empty() {
                            {t!("outposts-llm-no-read")}
                        } else {
                            {t!("outposts-llm-reads", names : open_reads.clone())}
                        }
                    }
                } else {
                    {t!("outposts-llm-closed")}
                }
            }
            div { class: "sm:col-span-4",
                Fact { label: t!("outposts-policy").to_string(),
                    span { class: "break-all font-mono text-xs", "{policy}" }
                }
            }
        }
    }
}

#[component]
fn SettingsDialog(outpost: OutpostView, on_close: Callback<()>, on_saved: Callback<()>) -> Element {
    let keep = use_signal(|| outpost.keep_rows_hours.to_string());
    let mut llm = use_signal(|| outpost.llm_rows);
    let mut busy = use_signal(|| false);
    let id = outpost.id.clone();
    rsx! {
        FormDialog {
            title: t!("outposts-settings").to_string(),
            submit_label: t!("common-save").to_string(),
            on_close,
            busy: busy(),
            valid: hours(&keep()).is_some(),
            on_submit: move |_| {
                let id = id.clone();
                let Some(n) = hours(&keep()) else {
                    return;
                };
                busy.set(true);
                spawn(async move {
                    let change = OutpostUpdate {
                        keep_rows_hours: Some(n),
                        llm_rows: Some(llm()),
                        ..Default::default()
                    };
                    match api::outposts::update(&id, &change).await {
                        Ok(_) => {
                            toasts::success("toast-saved");
                            on_saved.call(());
                        }
                        Err(e) => toasts::error(e),
                    }
                    busy.set(false);
                });
            },
            KeepField { keep }
            div {
                label { class: "flex items-center gap-2 text-sm text-gray-700",
                    input {
                        r#type: "checkbox",
                        aria_describedby: "outpost-llm-help",
                        checked: llm(),
                        onchange: move |e| llm.set(e.checked()),
                    }
                    {t!("outposts-llm-allow")}
                }
                p { id: "outpost-llm-help", class: FIELD_HELP, {t!("outposts-llm-help")} }
            }
        }
    }
}

/// Its result may still come.
pub(in crate::pages) fn is_open(state: OutpostActionState) -> bool {
    matches!(
        state,
        OutpostActionState::Queued | OutpostActionState::Claimed
    )
}

fn state_label(state: OutpostActionState) -> (&'static str, String) {
    match state {
        OutpostActionState::Queued => ("bg-idle", t!("outposts-read-queued").to_string()),
        OutpostActionState::Claimed => ("bg-idle", t!("outposts-read-claimed").to_string()),
        OutpostActionState::Succeeded => ("bg-ok", t!("outposts-read-succeeded").to_string()),
        OutpostActionState::Refused => ("bg-warn", t!("outposts-read-refused").to_string()),
        OutpostActionState::Failed => ("bg-alarm", t!("outposts-read-failed").to_string()),
        OutpostActionState::Expired => ("bg-warn", t!("outposts-read-expired").to_string()),
        OutpostActionState::Lost => ("bg-alarm", t!("outposts-read-lost").to_string()),
    }
}

/// The state, and the machine code of a refusal or a failure as the outpost gave it.
#[component]
fn ReadState(state: OutpostActionState, code: Option<String>) -> Element {
    let (dot, label) = state_label(state);
    rsx! {
        span { class: "inline-flex items-center gap-1.5 whitespace-nowrap",
            span {
                class: "h-2 w-2 shrink-0 rounded-full {dot}",
                aria_hidden: "true",
            }
            "{label}"
        }
        if let Some(code) = code {
            span { class: "block font-mono text-xs text-slate break-all", "{code}" }
        }
    }
}

#[component]
fn Reads(id: String, reload: Signal<u32>) -> Element {
    let page = use_signal(|| 0i64);
    let mut open = use_signal(|| Option::<String>::None);
    let list = use_resource(move || {
        let (id, offset) = (id.clone(), page() * PAGE_SIZE);
        async move {
            let _ = reload();
            api::outposts::reads(&id, PAGE_SIZE, offset).await
        }
    });
    let (state, count, rows) = match &*list.value().read() {
        None => (None, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new()),
    };
    let columns = vec![
        Column::new(
            t!("outposts-read-name").to_string(),
            |a: &OutpostActionView| {
                rsx! {
                    span { class: "font-medium text-ink break-words", "{a.name}" }
                    span { class: "text-xs text-slate", " v{a.version}" }
                }
            },
        ),
        Column::new(
            t!("outposts-col-state").to_string(),
            |a: &OutpostActionView| {
                rsx! {
                    ReadState { state: a.state, code: a.code.clone() }
                }
            },
        ),
        Column::new(
            t!("outposts-read-at").to_string(),
            |a: &OutpostActionView| {
                let at = date_label(&a.created_at);
                rsx! {
                    span { class: "whitespace-nowrap tabular-nums", "{at}" }
                }
            },
        ),
        Column::new(
            t!("outposts-read-by").to_string(),
            |a: &OutpostActionView| {
                rsx! {
                    span { class: "font-mono text-xs break-all", "{a.requested_by}" }
                }
            },
        )
        .secondary(),
        Column::new(
            t!("outposts-read-rows").to_string(),
            |a: &OutpostActionView| {
                let n = a.row_count.map_or("—".to_string(), |n| n.to_string());
                rsx! { "{n}" }
            },
        )
        .secondary(),
    ];
    rsx! {
        section { class: "space-y-3",
            h2 { class: "text-base font-semibold text-ink", {t!("outposts-reads-title")} }
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("outposts-reads-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|a: &OutpostActionView| a.id.clone()),
                        on_row_click: move |id: String| open.set(Some(id)),
                    }
                    ListPager { count, page }
                }
            }
        }
        if let Some(id) = open() {
            ReadDrawer {
                key: "{id}",
                id: id.clone(),
                on_close: move |_| open.set(None),
            }
        }
    }
}

/// One read: who, for which case, with which values, and its rows while they are kept.
/// Read again until it ends. With `on_retain`, some rows can be chosen and handed over.
#[component]
pub(in crate::pages) fn ReadDrawer(
    id: String,
    on_close: Callback<()>,
    #[props(default)] on_retain: Option<Callback<(OutpostActionView, Vec<Value>)>>,
) -> Element {
    let mut read = use_signal(|| None);
    use_future(move || {
        let id = id.clone();
        async move {
            loop {
                let got = api::outposts::read(&id).await;
                let wait = got.as_ref().is_ok_and(|a| is_open(a.state));
                read.set(Some(got));
                if !wait {
                    break;
                }
                crate::util::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    });
    let (state, found) = match &*read.read() {
        None => (None, None),
        Some(Ok(a)) => (Some(Ok(())), Some(a.clone())),
        Some(Err(e)) => (Some(Err(e.clone())), None),
    };
    let retain = use_callback(move |rows: Vec<Value>| {
        if let (Some(f), Some(Ok(a))) = (on_retain, &*read.peek()) {
            f.call((a.clone(), rows));
        }
    });
    let title = found
        .as_ref()
        .map_or_else(|| t!("outposts-read").to_string(), |a| a.name.clone());
    rsx! {
        SideDrawer { title, wide: true, on_close,
            ListStates { state, is_empty: false, empty_message: String::new(),
                if let Some(a) = found {
                    div { class: "space-y-4 p-4",
                        dl { class: "grid grid-cols-1 gap-4 sm:grid-cols-3",
                            Fact { label: t!("outposts-col-state").to_string(),
                                ReadState { state: a.state, code: a.code.clone() }
                            }
                            Fact { label: t!("outposts-read-at").to_string(),
                                {date_label(&a.created_at)}
                            }
                            Fact { label: t!("outposts-read-by").to_string(), "{a.requested_by}" }
                            Fact { label: t!("outposts-read-case").to_string(),
                                Link {
                                    class: "text-signal hover:underline",
                                    to: Route::CaseWorkspace {
                                        id: a.case_id.clone(),
                                    },
                                    {t!("outposts-read-case-open")}
                                }
                            }
                            Fact { label: t!("outposts-read-duration").to_string(),
                                {a.duration_ms.map_or("—".to_string(), |ms| format!("{ms} ms"))}
                            }
                        }
                        if !a.params.is_empty() {
                            Json {
                                label: t!("outposts-read-params").to_string(),
                                text: pretty(&a.params),
                            }
                        }
                        if let Some(rows) = a.rows.clone() {
                            RowsTable {
                                rows,
                                on_retain: on_retain.map(|_| retain),
                            }
                        } else if a.state == OutpostActionState::Succeeded {
                            p { class: "text-sm text-slate", {t!("outposts-read-rows-gone")} }
                        }
                        if a.truncated {
                            p { class: "text-sm text-ink", {t!("outposts-read-truncated")} }
                        }
                    }
                }
            }
        }
    }
}

/// Every column the rows hold, in the order they come.
fn columns(rows: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in rows
        .iter()
        .filter_map(Value::as_object)
        .flat_map(|r| r.keys())
    {
        if !out.contains(key) {
            out.push(key.clone());
        }
    }
    out
}

fn cell(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "—".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// The rows as they came, a line each; a long text wraps, nothing is hidden.
#[component]
fn RowsTable(rows: Vec<Value>, on_retain: Option<Callback<Vec<Value>>>) -> Element {
    let mut chosen = use_signal(std::collections::BTreeSet::<usize>::new);
    let columns = columns(&rows);
    let picked = rows.clone();
    rsx! {
        div { class: "space-y-2",
            p { class: "text-xs text-slate",
                {t!("outposts-read-rows")}
                " · {rows.len()}"
            }
            if !rows.is_empty() {
                div { class: "max-h-[60vh] overflow-auto rounded-lg border border-line",
                    table {
                        class: "min-w-full text-xs",
                        "data-testid": "read-rows",
                        thead {
                            tr {
                                if on_retain.is_some() {
                                    th { class: "sticky top-0 border-b border-line bg-surface px-2 py-1.5" }
                                }
                                for c in columns.iter() {
                                    th {
                                        key: "{c}",
                                        class: "sticky top-0 border-b border-line bg-surface px-2 py-1.5 text-left font-medium text-ink",
                                        "{c}"
                                    }
                                }
                            }
                        }
                        tbody {
                            for (i, row) in rows.iter().enumerate() {
                                tr { key: "{i}", class: "align-top",
                                    if on_retain.is_some() {
                                        td { class: "border-b border-line px-2 py-1",
                                            input {
                                                r#type: "checkbox",
                                                aria_label: t!("outposts-read-pick", row : i + 1),
                                                checked: chosen.read().contains(&i),
                                                onchange: move |_| {
                                                    let mut set = chosen.write();
                                                    if !set.remove(&i) {
                                                        set.insert(i);
                                                    }
                                                },
                                            }
                                        }
                                    }
                                    for c in columns.iter() {
                                        td {
                                            key: "{c}",
                                            class: "max-w-md whitespace-pre-wrap border-b border-line px-2 py-1 text-ink [overflow-wrap:anywhere]",
                                            {cell(row.get(c))}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(retain) = on_retain.filter(|_| !rows.is_empty()) {
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    disabled: chosen.read().is_empty(),
                    "data-testid": "read-retain",
                    onclick: move |_| {
                        let set = chosen.peek();
                        retain.call(set.iter().filter_map(|i| picked.get(*i).cloned()).collect());
                    },
                    {t!("cw-retain")}
                }
                p { class: FIELD_HELP, {t!("outposts-read-retain-help")} }
            }
        }
    }
}

fn pretty(v: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

#[component]
fn Json(label: String, text: String) -> Element {
    rsx! {
        div { class: "space-y-1",
            p { class: "text-xs text-slate", "{label}" }
            pre { class: "max-h-96 overflow-auto rounded-lg border border-line bg-gray-50 p-3 font-mono text-xs text-ink",
                "{text}"
            }
        }
    }
}
