//! "To review" (proposals.md D374): the org's proposals by status and kind, a table and
//! a detail panel beside it, decisions one by one, in a batch or from the keyboard.

use std::collections::HashSet;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::page_render::text;
use pnex_core::ontology::proposal::{DecisionKind, ProposalKind, ProposalStatus, ProposalView};

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::crud::filters::FilterBar;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::ListPager;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::proposals_table::{gate_note, label, shown_values, DecisionDialog};
use crate::components::ui::{
    BTN_DANGER, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT, PANEL, TAB,
    TAB_ACTIVE, TAB_BAR,
};
use crate::state::access::can;
use crate::state::toasts;

const STATUSES: [ProposalStatus; 4] = [
    ProposalStatus::Proposed,
    ProposalStatus::Accepted,
    ProposalStatus::Rejected,
    ProposalStatus::Superseded,
];

/// The kind filter: kinds grouped as a reviewer thinks of them.
#[derive(Clone, Copy, PartialEq)]
enum Group {
    All,
    Objects,
    Links,
    Agent,
    Cases,
    Personal,
}

impl Group {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Objects,
        Self::Links,
        Self::Agent,
        Self::Cases,
        Self::Personal,
    ];

    fn kinds(self) -> &'static [ProposalKind] {
        match self {
            Self::All => &[],
            Self::Objects => &[ProposalKind::ObjectCreate, ProposalKind::ObjectUpdate],
            Self::Links => &[
                ProposalKind::LinkCreate,
                ProposalKind::LinkUpdate,
                ProposalKind::LinkClose,
            ],
            Self::Agent => &[ProposalKind::ToolCall],
            Self::Cases => &[ProposalKind::CaseEvent, ProposalKind::VoiceSpan],
            Self::Personal => &[ProposalKind::ObjectErase, ProposalKind::DatasetMark],
        }
    }

    fn label(self) -> String {
        match self {
            Self::All => t!("proposals-group-all"),
            Self::Objects => t!("proposals-group-objects"),
            Self::Links => t!("proposals-group-links"),
            Self::Agent => t!("proposals-group-agent"),
            Self::Cases => t!("proposals-group-cases"),
            Self::Personal => t!("proposals-group-personal"),
        }
        .to_string()
    }
}

/// What a row and the panel's title say: its own title, else the objects concerned.
fn headline(p: &ProposalView) -> String {
    p.title.clone().unwrap_or_else(|| {
        p.refs
            .iter()
            .map(|r| r.title.as_str())
            .collect::<Vec<_>>()
            .join(" → ")
    })
}

/// A voice is decided where it can be heard (media review), never from here.
fn decidable_here(p: &ProposalView) -> bool {
    p.kind != ProposalKind::VoiceSpan
}

/// `origin`: only the proposals of this origin prefix, such as `agent:<id>` from a run
/// (D785); empty for all.
#[component]
pub fn Proposals(origin: String) -> Element {
    let origin = (!origin.trim().is_empty()).then_some(origin);
    let mut status = use_signal(|| ProposalStatus::Proposed);
    let mut group = use_signal(|| Group::All);
    let mut page = use_signal(|| 0i64);
    let mut reload = use_signal(|| 0u32);
    let mut current = use_signal(|| None::<String>);
    let mut checked = use_signal(HashSet::<String>::new);
    let mut dialog = use_signal(|| None::<(ProposalView, DecisionKind)>);
    let mut batch_reject = use_signal(|| false);

    let o = origin.clone();
    let rows = use_resource(move || {
        let o = o.clone();
        let (s, g, p, _) = (status(), group(), page(), reload());
        async move { api::proposals::page(s.as_str(), None, o.as_deref(), g.kinds(), p).await }
    });
    let o = origin.clone();
    let counts = use_resource(move || {
        let o = o.clone();
        let (g, _) = (group(), reload());
        async move {
            let mut out = Vec::new();
            for s in STATUSES {
                out.push(
                    api::proposals::count(s.as_str(), o.as_deref(), g.kinds())
                        .await
                        .ok(),
                );
            }
            out
        }
    });

    let (state, list, count) = match &*rows.read() {
        None => (None, Vec::new(), 0),
        Some(Ok(p)) => (Some(Ok(())), p.results.clone(), p.count),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new(), 0),
    };
    let count_of = |i: usize| -> Option<i64> {
        counts
            .read()
            .as_ref()
            .and_then(|c| c.get(i).copied().flatten())
    };
    let can_decide = can("proposals:decide") && status() == ProposalStatus::Proposed;
    let shown = current()
        .and_then(|id| list.iter().find(|p| p.id == id).cloned())
        .or_else(|| list.first().cloned());
    let shown_id = shown.as_ref().map(|p| p.id.clone());

    // A new filter starts from its first page, with nothing open or ticked.
    let mut reset = move || {
        page.set(0);
        current.set(None);
        checked.set(HashSet::new());
    };
    let decide = move |id: String, d: DecisionKind| {
        spawn(async move {
            match api::proposals::decide(&id, d, None, None).await {
                Ok(_) => {
                    checked.with_mut(|c| {
                        c.remove(&id);
                    });
                    current.set(None);
                    reload.with_mut(|n| *n += 1);
                }
                Err(e) => toasts::error(e),
            }
        });
    };
    let accept_batch = move |_| {
        let ids: Vec<String> = checked().into_iter().collect();
        let done = t!("proposals-batch-accepted", count : ids.len()).to_string();
        spawn(async move {
            let mut ok = true;
            for id in &ids {
                if let Err(e) = api::proposals::decide(id, DecisionKind::Accept, None, None).await {
                    ok = false;
                    toasts::error(e);
                }
            }
            checked.set(HashSet::new());
            current.set(None);
            reload.with_mut(|n| *n += 1);
            if ok {
                toasts::success(done);
            }
        });
    };

    // J/K move through the page, A accepts, R opens the rejection: on the panel's row.
    let ids: Vec<String> = list.iter().map(|p| p.id.clone()).collect();
    let keyed = shown.clone();
    let on_key = move |e: KeyboardEvent| {
        let Key::Character(c) = e.key() else {
            return;
        };
        let at = shown_id
            .as_ref()
            .and_then(|id| ids.iter().position(|i| i == id))
            .unwrap_or(0);
        match c.as_str() {
            "j" if at + 1 < ids.len() => current.set(Some(ids[at + 1].clone())),
            "k" if at > 0 => current.set(Some(ids[at - 1].clone())),
            "a" | "r" if can_decide => {
                if let Some(p) = keyed.clone().filter(decidable_here) {
                    if c == "a" {
                        decide(p.id, DecisionKind::Accept);
                    } else {
                        dialog.set(Some((p, DecisionKind::Reject)));
                    }
                }
            }
            _ => {}
        }
    };

    let columns = vec![
        Column::new(t!("proposals-col-what").to_string(), |p: &ProposalView| {
            let kind = label("proposals-kind", p.kind.as_str());
            let head = headline(p);
            rsx! {
                span { class: "block text-xs text-slate", "{kind}" }
                span { class: "block font-medium text-ink wrap-anywhere", "{head}" }
            }
        }),
        Column::new(
            t!("proposals-col-origin").to_string(),
            |p: &ProposalView| {
                rsx! {
                    span { class: "break-all font-mono text-xs text-slate", "{p.origin}" }
                }
            },
        )
        .secondary(),
        Column::new(
            t!("proposals-col-confidence").to_string(),
            |p: &ProposalView| {
                rsx! {
                    Confidence { value: p.confidence }
                }
            },
        ),
        Column::new(
            t!("proposals-col-created").to_string(),
            |p: &ProposalView| {
                let at = date_label(&p.created_at);
                rsx! {
                    span { class: "text-xs text-slate whitespace-nowrap", "{at}" }
                }
            },
        )
        .secondary(),
    ];
    let ticked = checked().len();

    rsx! {
        ListLayout {
            title: t!("proposals-title").to_string(),
            subtitle: Some(t!("proposals-subtitle").to_string()),
            can_write: false,
            on_refresh: move |_| reload.with_mut(|n| *n += 1),
            tabs: rsx! {
                div { class: TAB_BAR, role: "tablist", "aria-label": t!("proposals-status"),
                    for (i, s) in STATUSES.into_iter().enumerate() {
                        button {
                            key: "{s.as_str()}",
                            class: if status() == s { TAB_ACTIVE } else { TAB },
                            r#type: "button",
                            role: "tab",
                            aria_selected: status() == s,
                            onclick: move |_| {
                                status.set(s);
                                reset();
                            },
                            {label("proposals-status", s.as_str())}
                            if let Some(n) = count_of(i) {
                                span { class: "font-mono text-xs font-normal text-slate", "{n}" }
                            }
                        }
                    }
                }
            },
            filters: rsx! {
                FilterBar {
                    div {
                        class: "flex flex-wrap gap-1.5",
                        role: "group",
                        "aria-label": t!("proposals-group"),
                        for g in Group::ALL {
                            button {
                                key: "{g.label()}",
                                class: if group() == g { "rounded-full border border-signal bg-signal-soft px-3 py-1 text-sm text-signal-800" } else { "rounded-full border border-line-strong bg-surface px-3 py-1 text-sm text-ink hover:bg-gray-50" },
                                r#type: "button",
                                aria_pressed: group() == g,
                                onclick: move |_| {
                                    group.set(g);
                                    reset();
                                },
                                {g.label()}
                            }
                        }
                    }
                    if let Some(o) = origin.clone() {
                        span { class: "text-sm text-slate", {t!("proposals-origin-filter", origin : o)} }
                    }
                }
            },
            div { "data-testid": "proposals",
                if can_decide && ticked > 0 {
                    div {
                        class: "mb-3 flex flex-wrap items-center gap-3 rounded-lg bg-ink px-4 py-2.5 text-sm text-white",
                        role: "region",
                        "aria-label": t!("proposals-batch"),
                        span { {t!("proposals-batch-count", count : ticked)} }
                        div { class: "ml-auto flex flex-wrap gap-2",
                            button {
                                class: "rounded-md bg-white px-3 py-1.5 font-medium text-ink hover:bg-gray-100",
                                r#type: "button",
                                onclick: accept_batch,
                                {t!("proposals-batch-accept")}
                            }
                            button {
                                class: "rounded-md border border-gray-500 px-3 py-1.5 hover:bg-gray-800",
                                r#type: "button",
                                onclick: move |_| batch_reject.set(true),
                                {t!("proposals-batch-reject")}
                            }
                            button {
                                class: "px-2 py-1.5 text-gray-300 hover:text-white",
                                r#type: "button",
                                onclick: move |_| checked.set(HashSet::new()),
                                {t!("proposals-batch-clear")}
                            }
                        }
                    }
                }
                div {
                    class: "flex flex-wrap items-start gap-4 outline-none",
                    tabindex: "0",
                    onkeydown: on_key,
                    div { class: "min-w-0 flex-[999_1_560px]",
                        ListStates {
                            state,
                            is_empty: count == 0,
                            empty_message: t!("proposals-empty").to_string(),
                            DataTable {
                                columns,
                                rows: list,
                                row_key: RowKey::new(|p: &ProposalView| p.id.clone()),
                                on_row_click: move |id: String| current.set(Some(id)),
                                selected: if can_decide { Some(checked) } else { None },
                                active: shown.as_ref().map(|p| p.id.clone()),
                            }
                            ListPager { count, page }
                        }
                        if can_decide {
                            p { class: "mt-2 text-xs text-slate", {t!("proposals-keys")} }
                        }
                    }
                    if let Some(p) = shown.clone() {
                        Detail {
                            key: "{p.id}",
                            proposal: p,
                            can_decide,
                            on_accept: move |id: String| decide(id, DecisionKind::Accept),
                            on_dialog: move |v: (ProposalView, DecisionKind)| dialog.set(Some(v)),
                        }
                    }
                }
            }
            if let Some((p, d)) = dialog() {
                DecisionDialog {
                    proposal: p,
                    decision: d,
                    on_close: move |_| dialog.set(None),
                    on_done: move |_| {
                        dialog.set(None);
                        current.set(None);
                        reload.with_mut(|n| *n += 1);
                    },
                }
            }
            if batch_reject() {
                BatchReject {
                    ids: checked().into_iter().collect::<Vec<_>>(),
                    on_close: move |_| batch_reject.set(false),
                    on_done: move |_| {
                        batch_reject.set(false);
                        checked.set(HashSet::new());
                        current.set(None);
                        reload.with_mut(|n| *n += 1);
                    },
                }
            }
        }
    }
}

/// The producer's confidence, 0 to 100, as a short bar and its number.
#[component]
fn Confidence(value: Option<f64>) -> Element {
    let Some(v) = value else {
        return rsx! {
            span { class: "text-xs text-idle", {t!("proposals-confidence-none")} }
        };
    };
    let v = v.clamp(0.0, 100.0);
    let bar = if v >= 80.0 {
        "h-1 bg-ok"
    } else if v >= 60.0 {
        "h-1 bg-signal"
    } else {
        "h-1 bg-warn"
    };
    rsx! {
        span {
            class: "flex items-center gap-2",
            title: t!("proposals-confidence-of", value : format!("{v:.0}")),
            span {
                class: "block h-1 w-11 overflow-hidden rounded-sm bg-rail",
                "aria-hidden": "true",
                span { class: "block {bar}", style: "width: {v:.0}%" }
            }
            span { class: "font-mono text-xs text-slate", "{v:.0}" }
        }
    }
}

/// One proposal beside the table: what changes, the objects, the evidence, where it
/// comes from, and the decision.
#[component]
fn Detail(
    proposal: ProposalView,
    can_decide: bool,
    on_accept: EventHandler<String>,
    on_dialog: EventHandler<(ProposalView, DecisionKind)>,
) -> Element {
    let p = proposal;
    // An update shows today's values beside the proposed ones.
    let target = (p.kind == ProposalKind::ObjectUpdate)
        .then(|| p.refs.first().map(|r| r.id.clone()))
        .flatten();
    let today = use_resource(move || {
        let target = target.clone();
        async move {
            match target {
                Some(id) => api::ontology::object(&id).await.ok().map(|o| o.properties),
                None => None,
            }
        }
    });
    let before = today.read().clone().flatten();
    let diff: Vec<(String, String, String)> = shown_values(&p)
        .iter()
        .map(|(k, v)| {
            let was = before
                .as_ref()
                .and_then(|m| m.get(k))
                .map(text)
                .unwrap_or_else(|| "—".into());
            (k.replace('_', " "), was, text(v))
        })
        .collect();
    let has_before = before.is_some();
    // Evidence is untrusted text (a site, a model): shown as text only.
    let evidence: Vec<String> = match &p.evidence {
        serde_json::Value::Object(m) => m
            .iter()
            .map(|(k, v)| format!("{}: {}", k.replace('_', " "), text(v)))
            .collect(),
        serde_json::Value::Null => Vec::new(),
        v => vec![text(v)],
    };
    let kind = label("proposals-kind", p.kind.as_str());
    let head = headline(&p);
    let gate = gate_note(&p);
    let created = date_label(&p.created_at);
    let decided = p.decided_at.as_deref().map(date_label);
    let correctable = p.kind != ProposalKind::ToolCall;
    let here = decidable_here(&p);
    let media = p
        .values
        .get("media_asset_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (a, fix, rej) = (p.id.clone(), p.clone(), p.clone());

    rsx! {
        aside {
            class: "{PANEL} flex min-w-0 max-w-xl flex-[1_1_380px] flex-col",
            "aria-label": t!("proposals-detail"),
            "data-testid": "proposal-detail",
            div { class: "space-y-1 border-b border-line px-5 pb-3 pt-4",
                span { class: "text-xs text-slate",
                    "{kind} "
                    span { class: "font-mono", "{p.type_key}" }
                }
                h2 { class: "text-lg font-semibold leading-snug text-ink wrap-anywhere",
                    "{head}"
                }
                if let Some(g) = gate {
                    p { class: "rounded-md bg-amber-50 px-2.5 py-1.5 text-sm text-amber-900",
                        "{g}"
                    }
                }
            }
            div { class: "space-y-5 px-5 py-4",
                section { class: "space-y-2",
                    h3 { class: "text-sm font-semibold text-ink", {t!("proposals-changes")} }
                    if diff.is_empty() {
                        p { class: "text-sm text-slate", {t!("proposals-changes-none")} }
                    } else {
                        table { class: "w-full overflow-hidden rounded-md border border-line text-sm wrap-anywhere",
                            thead { class: "bg-gray-50 text-left text-xs text-slate",
                                tr {
                                    th { class: "px-2.5 py-1.5 font-medium", {t!("proposals-field")} }
                                    if has_before {
                                        th { class: "px-2.5 py-1.5 font-medium",
                                            {t!("proposals-today")}
                                        }
                                    }
                                    th { class: "px-2.5 py-1.5 font-medium",
                                        {t!("proposals-proposed")}
                                    }
                                }
                            }
                            tbody {
                                for (i, (field, was, now)) in diff.into_iter().enumerate() {
                                    tr {
                                        key: "{i}",
                                        class: "border-t border-ground align-top",
                                        td { class: "px-2.5 py-2 text-slate", "{field}" }
                                        if has_before {
                                            td { class: if was != now { "px-2.5 py-2 text-slate line-through decoration-idle" } else { "px-2.5 py-2 text-slate" },
                                                "{was}"
                                            }
                                        }
                                        td { class: if was != now { "bg-signal-soft px-2.5 py-2 font-medium text-signal-800" } else { "px-2.5 py-2 text-slate" },
                                            "{now}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !p.refs.is_empty() {
                    section { class: "space-y-2",
                        h3 { class: "text-sm font-semibold text-ink", {t!("proposals-col-objects")} }
                        ul { class: "flex flex-wrap gap-x-3 gap-y-1 text-sm",
                            for o in p.refs.iter() {
                                li { key: "{o.id}",
                                    Link {
                                        class: "text-signal-700 hover:underline",
                                        to: Route::OntologyObject {
                                            id: o.id.clone(),
                                        },
                                        "{o.title}"
                                    }
                                }
                            }
                        }
                    }
                }
                if !evidence.is_empty() {
                    section { class: "space-y-2",
                        h3 { class: "text-sm font-semibold text-ink", {t!("proposals-evidence")} }
                        ul { class: "space-y-1.5",
                            for (i, e) in evidence.into_iter().enumerate() {
                                li {
                                    key: "{i}",
                                    class: "rounded-md bg-gray-50 px-2.5 py-2 text-sm leading-relaxed text-ink wrap-anywhere",
                                    "{e}"
                                }
                            }
                        }
                    }
                }
                section { class: "space-y-1",
                    h3 { class: "text-sm font-semibold text-ink", {t!("proposals-col-origin")} }
                    p { class: "break-all font-mono text-xs text-slate", "{p.origin}" }
                    p { class: "text-xs text-slate", {t!("proposals-created-at", at : created)} }
                }
                if let Some(at) = decided {
                    section { class: "space-y-1",
                        h3 { class: "text-sm font-semibold text-ink", {t!("proposals-col-decided")} }
                        p { class: "text-sm text-ink",
                            {
                                match &p.decided_by {
                                    Some(by) => t!("proposals-decided-by", who : by.clone(), at : at),
                                    None => {
                                        t!("proposals-decided-auto", rule : p.reason.clone().unwrap_or_default())
                                    }
                                }
                            }
                        }
                        if p.decided_by.is_some() {
                            if let Some(r) = p.reason.clone() {
                                p { class: "text-sm text-slate", "{r}" }
                            }
                        }
                    }
                }
            }
            if can_decide {
                div { class: "mt-auto flex flex-wrap gap-2 border-t border-line px-5 pb-5 pt-4",
                    if here {
                        button {
                            class: BTN_PRIMARY_SM,
                            r#type: "button",
                            onclick: move |_| on_accept.call(a.clone()),
                            {t!("proposals-accept")}
                        }
                        if correctable {
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: move |_| on_dialog.call((fix.clone(), DecisionKind::Accept)),
                                {t!("proposals-correct")}
                            }
                        }
                        button {
                            class: BTN_DANGER,
                            r#type: "button",
                            onclick: move |_| on_dialog.call((rej.clone(), DecisionKind::Reject)),
                            {t!("proposals-reject")}
                        }
                    } else {
                        Link {
                            class: BTN_PRIMARY_SM,
                            to: Route::MediaReview { id: media },
                            {t!("proposals-listen")}
                        }
                    }
                }
            }
        }
    }
}

/// Reject the ticked proposals with one reason.
#[component]
fn BatchReject(ids: Vec<String>, on_close: EventHandler<()>, on_done: EventHandler<()>) -> Element {
    let mut reason = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let n = ids.len();
    let done = t!("proposals-batch-rejected", count : n).to_string();
    let submit = move |_| {
        let (ids, done) = (ids.clone(), done.clone());
        let r = Some(reason()).filter(|r| !r.trim().is_empty());
        busy.set(true);
        spawn(async move {
            let mut ok = true;
            for id in &ids {
                if let Err(e) =
                    api::proposals::decide(id, DecisionKind::Reject, r.clone(), None).await
                {
                    ok = false;
                    toasts::error(e);
                }
            }
            busy.set(false);
            if ok {
                toasts::success(done);
            }
            on_done.call(());
        });
    };
    rsx! {
        FormDialog {
            title: t!("proposals-batch-reject").to_string(),
            submit_label: t!("proposals-reject").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: true,
            div { class: "space-y-3",
                p { class: "text-sm text-ink", {t!("proposals-batch-count", count : n)} }
                label { class: FIELD_LABEL, {t!("proposals-reason")} }
                textarea {
                    class: INPUT,
                    rows: "3",
                    maxlength: "{pnex_core::ontology::proposal::REASON_MAX}",
                    value: "{reason}",
                    oninput: move |e| reason.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("proposals-reason-help")} }
            }
        }
    }
}
