//! "To review" (proposals.md D374): the org's proposals by status and kind, a table and
//! the detail of a row in the side drawer, decisions one by one, in a batch or from the keyboard.

use std::collections::HashSet;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::page_render::text;
use pnex_core::ontology::proposal::{
    Assignee, DecisionKind, ProposalKind, ProposalStatus, ProposalView, RoutingUpdate,
};

use crate::api;
use crate::app::Route;
use crate::components::assignee_picker::{use_assignee_choices, AssigneePicker};
use crate::components::badges::date_label;
use crate::components::crud::filters::FilterBar;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::ListPager;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::manifest::LaunchChanges;
use crate::components::ontology::action_dialog::ActionPlan;
use crate::components::ontology::type_label_of;
use crate::components::ontology::type_plan::{ReadChange, TypeChange};
use crate::components::proposals_table::{
    assignee_name, gate_note, given_on, label, origin_label, shown_values, value_rows,
    DecisionDialog,
};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{
    BTN_DANGER, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT, TAB, TAB_ACTIVE,
    TAB_BAR,
};
use crate::state::access::can;
use crate::state::toasts;

const STATUSES: [ProposalStatus; 5] = [
    ProposalStatus::Proposed,
    ProposalStatus::Accepted,
    ProposalStatus::Rejected,
    ProposalStatus::Superseded,
    ProposalStatus::Expired,
];

/// The assignee filter (D1063): everyone's, mine, or also my teams' and roles'.
const ASSIGNED: [(Option<&str>, &str); 3] = [
    (None, "proposals-assigned-all"),
    (Some("me"), "proposals-assigned-me"),
    (Some("my_teams"), "proposals-assigned-teams"),
];

/// True once the due date has passed.
fn overdue(due_at: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(due_at).is_ok_and(|d| d < chrono::Utc::now())
}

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
            Self::Objects => &[
                ProposalKind::ObjectCreate,
                ProposalKind::ObjectUpdate,
                ProposalKind::ActionRun,
                ProposalKind::TypeChange,
            ],
            Self::Links => &[
                ProposalKind::LinkCreate,
                ProposalKind::LinkUpdate,
                ProposalKind::LinkClose,
            ],
            Self::Agent => &[
                ProposalKind::ToolCall,
                ProposalKind::InstructionVersion,
                ProposalKind::ManifestApply,
                ProposalKind::DetectionRuleUpdate,
                ProposalKind::DetectionException,
            ],
            Self::Cases => &[
                ProposalKind::CaseEvent,
                ProposalKind::VoiceSpan,
                ProposalKind::OutpostRead,
            ],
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

/// What a row and the panel's title say: its own title, else the call an agent asks for,
/// else the objects concerned.
fn headline(p: &ProposalView) -> String {
    p.title.clone().unwrap_or_else(|| {
        if p.kind == ProposalKind::ToolCall {
            let text = |v: Option<&serde_json::Value>| Some(v?.as_str()?.to_string());
            let name = p.values.get("arguments");
            // A call of an MCP script has them in its body.
            let name = name.map(|a| a.get("body").unwrap_or(a));
            let name = name.and_then(|a| text(a.get("name")).or_else(|| text(a.get("title"))));
            let tool = text(p.values.get("tool")).into_iter();
            return tool.chain(name).collect::<Vec<_>>().join(" · ");
        }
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
    let mut assigned = use_signal(|| None::<&'static str>);
    let mut page = use_signal(|| 0i64);
    let mut reload = use_signal(|| 0u32);
    let mut current = use_signal(|| None::<String>);
    let mut checked = use_signal(HashSet::<String>::new);
    let mut dialog = use_signal(|| None::<(ProposalView, DecisionKind)>);
    let mut batch_reject = use_signal(|| false);
    let mut reassign = use_signal(|| None::<ProposalView>);
    let mut seen = use_signal(|| None::<(String, String)>);
    // The conversions given in place of those of a machine, with the plan they were read on.
    let mut change = use_signal(|| None::<ReadChange>);

    let o = origin.clone();
    let rows = use_resource(move || {
        let o = o.clone();
        let (s, g, a, p, _) = (status(), group(), assigned(), page(), reload());
        async move {
            let q = api::proposals::Query {
                origin: o.as_deref(),
                kinds: g.kinds(),
                assigned: a,
                ..Default::default()
            };
            api::proposals::page(s.as_str(), q, p).await
        }
    });
    let o = origin.clone();
    let counts = use_resource(move || {
        let o = o.clone();
        let (g, a, _) = (group(), assigned(), reload());
        async move {
            let q = api::proposals::Query {
                origin: o.as_deref(),
                kinds: g.kinds(),
                assigned: a,
                ..Default::default()
            };
            let mut out = Vec::new();
            for s in STATUSES {
                out.push(api::proposals::count(s.as_str(), q).await.ok());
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
    let shown = current().and_then(|id| list.iter().find(|p| p.id == id).cloned());
    let shown_id = shown.as_ref().map(|p| p.id.clone());

    // A new filter starts from its first page, with nothing open or ticked.
    let mut reset = move || {
        page.set(0);
        current.set(None);
        checked.set(HashSet::new());
    };
    // Once decided, the drawer moves to the next row: a review goes down the list.
    let mut advance = move |id: &str| {
        if current.peek().as_deref() != Some(id) {
            return;
        }
        let next = match &*rows.peek() {
            Some(Ok(p)) => p.results.iter().skip_while(|r| r.id != id).nth(1),
            _ => None,
        }
        .map(|r| r.id.clone());
        current.set(next);
    };
    let decide = move |id: String, d: DecisionKind| {
        spawn(async move {
            // The differences on screen, when the proposal has some of its own.
            let read = seen.peek().clone().filter(|(of, _)| *of == id);
            let typed = change.peek().clone().filter(|c| c.proposal == id);
            let (read, values) = match typed.filter(|_| d == DecisionKind::Accept) {
                Some(c) => (Some(c.fingerprint), c.values),
                None => (read.map(|r| r.1), None),
            };
            match api::proposals::decide(&id, d, None, values, read).await {
                Ok(_) => {
                    checked.with_mut(|c| {
                        c.remove(&id);
                    });
                    advance(&id);
                    reload.with_mut(|n| *n += 1);
                }
                Err(e) => {
                    toasts::error(e);
                    // What it would change may have moved: read it again.
                    reload.with_mut(|n| *n += 1);
                }
            }
        });
    };
    let accept_batch = move |_| {
        let ids: Vec<String> = checked().into_iter().collect();
        let done = t!("proposals-batch-accepted", count : ids.len()).to_string();
        spawn(async move {
            let mut ok = true;
            for id in &ids {
                if let Err(e) =
                    api::proposals::decide(id, DecisionKind::Accept, None, None, None).await
                {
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

    // J/K move through the page, A accepts, R opens the rejection: on the open row.
    let ids: Vec<String> = list.iter().map(|p| p.id.clone()).collect();
    let keyed = shown.clone();
    let on_key = move |e: KeyboardEvent| {
        let Key::Character(c) = e.key() else {
            return;
        };
        let at = shown_id
            .as_ref()
            .and_then(|id| ids.iter().position(|i| i == id));
        let next = at.map_or(0, |i| i + 1);
        match c.as_str() {
            "j" if next < ids.len() => current.set(Some(ids[next].clone())),
            "k" if next > 1 => current.set(Some(ids[next - 2].clone())),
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
                let origin = origin_label(p);
                rsx! {
                    span { class: "break-words text-sm text-slate", title: "{p.origin}", "{origin}" }
                }
            },
        )
        .secondary(),
        Column::new(
            t!("proposals-col-assignee").to_string(),
            |p: &ProposalView| {
                let who = p.assignee.as_ref().map(assignee_name);
                let due = p.due_at.clone();
                let late = due.as_deref().is_some_and(overdue);
                rsx! {
                    span { class: "block text-sm text-ink wrap-anywhere",
                        {who.unwrap_or_else(|| t!("proposals-assignee-none").to_string())}
                    }
                    if let Some(d) = due {
                        span { class: if late { "block text-xs font-medium text-warn whitespace-nowrap" } else { "block text-xs text-slate whitespace-nowrap" },
                            {t!("proposals-due", at : date_label(&d))}
                        }
                    }
                }
            },
        ),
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
                                class:
                                if group() == g {
                                    "rounded-full border border-signal bg-signal-soft px-3 py-1 text-sm text-signal-800"
                                } else {
                                    "rounded-full border border-line-strong bg-surface px-3 py-1 text-sm text-ink hover:bg-gray-50"
                                },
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
                    div {
                        class: "flex flex-wrap gap-1.5",
                        role: "group",
                        "aria-label": t!("proposals-assigned"),
                        for (value, key) in ASSIGNED {
                            button {
                                key: "{key}",
                                class:
                                if assigned() == value {
                                    "rounded-full border border-signal bg-signal-soft px-3 py-1 text-sm text-signal-800"
                                } else {
                                    "rounded-full border border-line-strong bg-surface px-3 py-1 text-sm text-ink hover:bg-gray-50"
                                },
                                r#type: "button",
                                aria_pressed: assigned() == value,
                                onclick: move |_| {
                                    assigned.set(value);
                                    reset();
                                },
                                {t!(key)}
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
                        // Beside the count, not at the far end: the drawer covers the right.
                        div { class: "flex flex-wrap gap-2",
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
                div { class: "outline-none", tabindex: "0", onkeydown: on_key,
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
                    // No key: J and K change the content, the drawer does not slide again.
                    if let Some(p) = shown.clone() {
                        Detail {
                            refresh: reload(),
                            on_read: move |r| seen.set(Some(r)),
                            on_change: move |c| change.set(Some(c)),
                            proposal: p,
                            can_decide,
                            on_close: move |_| current.set(None),
                            on_accept: move |id: String| decide(id, DecisionKind::Accept),
                            on_dialog: move |v: (ProposalView, DecisionKind)| dialog.set(Some(v)),
                            on_reassign: move |v: ProposalView| reassign.set(Some(v)),
                        }
                    }
                }
            }
            if let Some((p, d)) = dialog() {
                DecisionDialog {
                    proposal: p.clone(),
                    decision: d,
                    on_close: move |_| dialog.set(None),
                    on_done: move |_| {
                        dialog.set(None);
                        advance(&p.id);
                        reload.with_mut(|n| *n += 1);
                    },
                }
            }
            if let Some(p) = reassign() {
                Reassign {
                    proposal: p,
                    on_close: move |_| reassign.set(None),
                    on_done: move |_| {
                        reassign.set(None);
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

/// One proposal in the side drawer: what changes, the objects, the evidence, where it
/// comes from, and the decision.
#[component]
fn Detail(
    proposal: ProposalView,
    /// Changes when the page reads its rows again.
    refresh: u32,
    /// Id of the proposal and digest of the differences shown.
    on_read: EventHandler<(String, String)>,
    on_change: EventHandler<ReadChange>,
    can_decide: bool,
    on_close: EventHandler<()>,
    on_accept: EventHandler<String>,
    on_dialog: EventHandler<(ProposalView, DecisionKind)>,
    on_reassign: EventHandler<ProposalView>,
) -> Element {
    let p = proposal;
    // An update shows the values it replaces, as the producer saw them (D1069).
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let known = types.read().clone().unwrap_or_default();
    let diff = value_rows(&p, &known);
    let has_before = p.kind == ProposalKind::ObjectUpdate;
    // Where it is, or will be, written in an external system (D1069).
    let writes_to = p.writes_to.join(", ");
    let write_backs: Vec<(String, String, Option<String>)> = p
        .write_backs
        .iter()
        .map(|w| {
            (
                w.system.clone(),
                label("proposals-write-back-state", w.state.as_str()),
                w.reason
                    .as_deref()
                    .map(|r| crate::api::error_i18n::localize_code(r, None, r)),
            )
        })
        .collect();
    let evidence = crate::components::proposals_table::evidence_lines(&p);
    let kind = label("proposals-kind", p.kind.as_str());
    let head = headline(&p);
    let origin = origin_label(&p);
    let gate = gate_note(&p);
    let created = date_label(&p.created_at);
    let decided = p.decided_at.as_deref().map(date_label);
    // A correction is a new write: never with approval steps (D1064).
    let correctable = !matches!(
        p.kind,
        ProposalKind::ToolCall
            | ProposalKind::OutpostRead
            | ProposalKind::ManifestApply
            | ProposalKind::DetectionRuleUpdate
            | ProposalKind::DetectionException
            | ProposalKind::ActionRun
            | ProposalKind::TypeChange
            | ProposalKind::BranchChange
    ) && p.approval.is_empty();
    let steps: Vec<(String, Vec<String>)> = p
        .approval
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let by = given_on(&p, i)
                .iter()
                .map(|a| match a.reason.as_deref() {
                    Some(why) => {
                        t!("proposals-approval-by-why", who : a.by.clone(), why : why.trim_start_matches("validator: ").to_string())
                    }
                    None => t!("proposals-approval-by", who : a.by.clone()),
                })
                .map(|line| line.to_string())
                .collect();
            (
                t!(
                    "proposals-approval-step",
                    step : i + 1,
                    steps : p.approval.len(),
                    who : assignee_name(&s.who),
                    given : given_on(&p, i).len(),
                    count : s.count
                )
                .to_string(),
                by,
            )
        })
        .collect();
    let here = decidable_here(&p);
    // What an action a machine asked for would write, while someone still decides.
    let asked = p.kind == ProposalKind::ActionRun && p.status == ProposalStatus::Proposed;
    let plan = p.refs.first().filter(|_| asked).map(|o| {
        let action = p.values.get("action").and_then(serde_json::Value::as_str);
        let action = action.unwrap_or_default().to_string();
        (o.id.clone(), action, shown_values(&p))
    });
    let media = p
        .values
        .get("media_asset_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (a, fix, rej, hand) = (p.id.clone(), p.clone(), p.clone(), p.clone());
    let who = p.assignee.as_ref().map(assignee_name);
    let due = p.due_at.as_deref().map(|d| (date_label(d), overdue(d)));
    let expires = p.expires_at.as_deref().map(date_label);

    rsx! {
        div { class: "contents", "data-testid": "proposal-detail",
            SideDrawer {
                title: head,
                subtitle: format!("{kind} · {}", type_label_of(&known, &p.type_key)),
                on_close,
                footer: can_decide.then(|| rsx! {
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
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| on_reassign.call(hand.clone()),
                            {t!("proposals-reassign")}
                        }
                    } else {
                        Link { class: BTN_PRIMARY_SM, to: Route::MediaReview { id: media }, {t!("proposals-listen")} }
                    }
                }),
                div {
                    key: "{p.id}",
                    class: "space-y-5 px-4 py-4 outline-none",
                    tabindex: "-1",
                    // The next proposal opens at its top, and takes back the focus that a
                    // decision dialog held: the keys keep working.
                    onmounted: move |e| async move {
                        let _ = e.scroll_to(ScrollBehavior::Instant).await;
                        let _ = e.set_focus(true).await;
                    },
                    if let Some(g) = gate {
                        p { class: "rounded-md bg-amber-50 px-2.5 py-1.5 text-sm text-amber-900",
                            "{g}"
                        }
                    }
                    if p.kind == ProposalKind::ScenarioMerge && p.status == ProposalStatus::Proposed {
                        crate::pages::scenarios::MergeGap { proposal: p.id.clone() }
                    }
                    if p.kind == ProposalKind::InstructionVersion {
                        SkillDraft { values: p.values.clone() }
                    } else if p.kind == ProposalKind::DetectionRuleUpdate {
                        RuleChange { values: p.values.clone() }
                    } else if p.kind == ProposalKind::DetectionException {
                        RuleException { values: p.values.clone() }
                    } else if p.kind == ProposalKind::TypeChange {
                        TypeChange {
                            proposal: p.clone(),
                            refresh,
                            on_read: on_change,
                        }
                    } else if p.kind == ProposalKind::ManifestApply {
                        LaunchChanges {
                            proposal: p.id.clone(),
                            refresh,
                            on_read,
                        }
                    } else {
                        section { class: "space-y-2",
                            h3 { class: "text-sm font-semibold text-ink", {t!("proposals-changes")} }
                            if diff.is_empty() {
                                p { class: "text-sm text-slate", {t!("proposals-changes-none")} }
                            } else {
                                table { class: "w-full overflow-hidden rounded-md border border-line text-sm wrap-anywhere",
                                    thead { class: "bg-gray-50 text-left text-xs text-slate",
                                        tr {
                                            th { class: "px-2.5 py-1.5 font-medium",
                                                {t!("proposals-field")}
                                            }
                                            if has_before {
                                                th { class: "px-2.5 py-1.5 font-medium",
                                                    {t!("proposals-before")}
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
                                                td { class: "px-2.5 py-2 text-slate wrap-break-word",
                                                    "{field}"
                                                }
                                                if has_before {
                                                    td { class:
                                                        if was != now {
                                                            "px-2.5 py-2 text-slate line-through decoration-idle"
                                                        } else {
                                                            "px-2.5 py-2 text-slate"
                                                        },
                                                        "{was}"
                                                    }
                                                }
                                                td { class:
                                                    if was != now {
                                                        "bg-signal-soft px-2.5 py-2 font-medium text-signal-800"
                                                    } else {
                                                        "px-2.5 py-2 text-slate"
                                                    },
                                                    "{now}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some((object, action, params)) = plan {
                        ActionPlan { object, action, params }
                    }
                    if !writes_to.is_empty() || !write_backs.is_empty() {
                        section {
                            class: "space-y-1",
                            "data-testid": "proposal-write-back",
                            h3 { class: "text-sm font-semibold text-ink",
                                {t!("proposals-write-back")}
                            }
                            if !writes_to.is_empty() {
                                p { class: "text-sm text-ink wrap-anywhere",
                                    {t!("proposals-writes-to", systems : writes_to)}
                                }
                            }
                            for (i, (system, state, reason)) in write_backs.into_iter().enumerate() {
                                p {
                                    key: "{i}",
                                    class: "text-sm text-ink wrap-anywhere",
                                    span { class: "font-mono", "{system}" }
                                    " · {state}"
                                    if let Some(r) = reason {
                                        span { class: "block text-xs text-slate", "{r}" }
                                    }
                                }
                            }
                        }
                    }
                    if !p.refs.is_empty() {
                        section { class: "space-y-2",
                            h3 { class: "text-sm font-semibold text-ink",
                                {t!("proposals-col-objects")}
                            }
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
                        h3 { class: "text-sm font-semibold text-ink", {t!("proposals-col-assignee")} }
                        p { class: "text-sm text-ink wrap-anywhere",
                            {who.unwrap_or_else(|| t!("proposals-assignee-none").to_string())}
                            if p.escalated {
                                span { class: "ml-2 rounded-md bg-amber-50 px-1.5 py-0.5 text-xs text-amber-900",
                                    {t!("proposals-escalated")}
                                }
                            }
                        }
                        if let Some((d, late)) = due {
                            p { class:
                                if late {
                                    "text-xs font-medium text-warn"
                                } else {
                                    "text-xs text-slate"
                                },
                                {t!("proposals-due", at : d)}
                            }
                        }
                        if let Some(e) = expires {
                            p { class: "text-xs text-slate", {t!("proposals-expires", at : e)} }
                        }
                    }
                    if !steps.is_empty() {
                        section {
                            class: "space-y-1",
                            "data-testid": "proposal-approvals",
                            h3 { class: "text-sm font-semibold text-ink",
                                {t!("proposals-approvals")}
                            }
                            ol { class: "space-y-1.5",
                                for (i, (line, by)) in steps.into_iter().enumerate() {
                                    li {
                                        key: "{i}",
                                        class: "text-sm text-ink wrap-anywhere",
                                        "{line}"
                                        for (j, who) in by.into_iter().enumerate() {
                                            span {
                                                key: "{j}",
                                                class: "block text-xs text-slate",
                                                "{who}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    {
                        rsx! {
                            NoticeLog { key: "{p.id}", id: p.id.clone() }
                        }
                    }
                    section { class: "space-y-1",
                        h3 { class: "text-sm font-semibold text-ink", {t!("proposals-col-origin")} }
                        p {
                            class: "break-words text-sm text-ink",
                            title: "{p.origin}",
                            "{origin}"
                        }
                        p { class: "text-xs text-slate", {t!("proposals-created-at", at : created)} }
                    }
                    if let Some(at) = decided {
                        section { class: "space-y-1",
                            h3 { class: "text-sm font-semibold text-ink",
                                {t!("proposals-col-decided")}
                            }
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
            }
        }
    }
}

/// A skill draft (proposals.md D1138): its rules with their evidence, its replay
/// against the texts people sent (D1141), and the change of its text.
#[component]
fn SkillDraft(values: serde_json::Map<String, serde_json::Value>) -> Element {
    let rules: Vec<(String, String)> = values
        .get("rules")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .map(|r| {
            let revisions = r["revision_ids"].as_array().map_or(0, Vec::len);
            let authors = r["authors"]
                .as_u64()
                .or_else(|| r["authors"].as_array().map(|a| a.len() as u64))
                .unwrap_or(0);
            (
                text(&r["text"]),
                t!("proposals-skill-rule-evidence", revisions : revisions, authors : authors)
                    .to_string(),
            )
        })
        .collect();
    let gap = |v: &serde_json::Value| v["score"].as_f64().map(|s| format!("{:.0} %", s * 100.0));
    let replay = values.get("replay").filter(|r| !r.is_null());
    let draft = replay.and_then(|r| gap(&r["draft"]));
    let base = replay.and_then(|r| gap(&r["base"]));
    let cases = replay
        .and_then(|r| r["draft"]["cases"].as_u64())
        .unwrap_or(0);
    let number = values
        .get("number")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let base_number = values
        .get("base_number")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let change: Option<pnex_core::text_diff::TextDiff> = values
        .get("diff")
        .and_then(|d| serde_json::from_value(d.clone()).ok());
    rsx! {
        section { class: "space-y-2", "data-testid": "skill-draft-rules",
            h3 { class: "text-sm font-semibold text-ink", {t!("proposals-skill-rules")} }
            if rules.is_empty() {
                p { class: "text-sm text-slate", {t!("proposals-skill-rules-none")} }
            }
            ul { class: "space-y-1.5",
                for (i, (rule, evidence)) in rules.into_iter().enumerate() {
                    li {
                        key: "{i}",
                        class: "rounded-md bg-gray-50 px-2.5 py-2 text-sm leading-relaxed text-ink wrap-anywhere",
                        "{rule}"
                        span { class: "block text-xs text-slate", "{evidence}" }
                    }
                }
            }
        }
        section { class: "space-y-1", "data-testid": "skill-draft-replay",
            h3 { class: "text-sm font-semibold text-ink", {t!("proposals-skill-replay")} }
            if let Some(d) = draft {
                p { class: "text-sm text-ink tabular-nums",
                    {t!("proposals-skill-replay-draft", number : number, gap : d)}
                }
                if let Some(b) = base {
                    p { class: "text-sm text-slate tabular-nums",
                        {t!("proposals-skill-replay-base", number : base_number, gap : b)}
                    }
                }
                p { class: "text-xs text-slate", {t!("proposals-skill-replay-hint", cases : cases)} }
            } else {
                p { class: "text-sm text-slate", {t!("proposals-skill-replay-none")} }
            }
        }
        if let Some(c) = change {
            section { class: "space-y-2",
                h3 { class: "text-sm font-semibold text-ink", {t!("proposals-skill-text")} }
                crate::components::versions_drawer::DiffView { diff: c }
            }
        }
    }
}

/// What the source of a detection rule did to it (detection-rules.md D1471), and the way to
/// the rule.
#[component]
fn RuleChange(values: serde_json::Map<String, serde_json::Value>) -> Element {
    let word = |k: &str| text(values.get(k).unwrap_or(&serde_json::Value::Null));
    let gone = word("change") == "gone";
    let modified = values.get("modified") == Some(&true.into());
    let change: Option<pnex_core::text_diff::TextDiff> = values
        .get("diff")
        .and_then(|d| serde_json::from_value(d.clone()).ok());
    rsx! {
        section {
            class: "space-y-2 text-sm",
            "data-testid": "detection-rule-change",
            p { class: "text-ink",
                if gone {
                    {t!("proposals-rule-gone")}
                } else {
                    {t!("proposals-rule-text")}
                }
            }
            if modified {
                p { class: "rounded-md bg-amber-50 px-2.5 py-1.5 text-amber-900",
                    {t!("proposals-rule-modified")}
                }
            }
            p { class: "text-slate wrap-anywhere",
                {
                    t!(
                        "detect-source", repository : word("repository"), version : word("version"),
                        path : word("path")
                    )
                }
            }
            Link {
                class: "text-signal-700 hover:underline",
                to: Route::DetectionRules {
                    id: word("rule_id"),
                },
                {t!("proposals-rule-open")}
            }
        }
        if let Some(c) = change {
            section { class: "space-y-2",
                h3 { class: "text-sm font-semibold text-ink", {t!("proposals-skill-text")} }
                crate::components::versions_drawer::DiffView { diff: c }
            }
        }
    }
}

/// An exception a machine proposed from rejected findings (detection-rules.md D1466).
#[component]
fn RuleException(values: serde_json::Map<String, serde_json::Value>) -> Element {
    let rule = text(values.get("rule_id").unwrap_or(&serde_json::Value::Null));
    let count = values
        .get("rejected")
        .and_then(|r| r.as_array())
        .map_or(0, Vec::len);
    let reason = values
        .get("exception")
        .and_then(|e| e.get("reason"))
        .map(text)
        .unwrap_or_default();
    let change: Option<pnex_core::text_diff::TextDiff> = values
        .get("diff")
        .and_then(|d| serde_json::from_value(d.clone()).ok());
    rsx! {
        section {
            class: "space-y-2 text-sm",
            "data-testid": "detection-rule-exception",
            p { class: "text-ink", {t!("proposals-rule-exception", count : count)} }
            if !reason.is_empty() {
                p { class: "text-slate wrap-anywhere", "{reason}" }
            }
            Link {
                class: "text-signal-700 hover:underline",
                to: Route::DetectionRules { id: rule },
                {t!("proposals-rule-open")}
            }
        }
        if let Some(c) = change {
            section { class: "space-y-2",
                h3 { class: "text-sm font-semibold text-ink", {t!("proposals-skill-text")} }
                crate::components::versions_drawer::DiffView { diff: c }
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
                    api::proposals::decide(id, DecisionKind::Reject, r.clone(), None, None).await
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

/// Hand a proposal to a member, a team or a role of the org, and move its due date.
#[component]
fn Reassign(
    proposal: ProposalView,
    on_close: EventHandler<()>,
    on_done: EventHandler<()>,
) -> Element {
    let mut assignee = use_signal(|| {
        proposal.assignee.as_ref().map(|a| Assignee {
            kind: a.kind,
            reference: a.reference.clone(),
        })
    });
    let mut due = use_signal(|| {
        proposal
            .due_at
            .as_deref()
            .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%Y-%m-%dT%H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    });
    let mut busy = use_signal(|| false);
    let choices = use_assignee_choices();
    let id = proposal.id.clone();
    let submit = move |_| {
        let id = id.clone();
        let due_at = chrono::NaiveDateTime::parse_from_str(&due(), "%Y-%m-%dT%H:%M")
            .ok()
            .and_then(|n| n.and_local_timezone(chrono::Local).single())
            .map(|d| d.to_rfc3339());
        let update = RoutingUpdate {
            assignee: assignee(),
            due_at,
        };
        busy.set(true);
        spawn(async move {
            let done = api::proposals::routing(&id, &update).await;
            busy.set(false);
            match done {
                Ok(_) => {
                    toasts::success(t!("proposals-reassigned").to_string());
                    on_done.call(());
                }
                Err(e) => toasts::error(e),
            }
        });
    };
    rsx! {
        FormDialog {
            title: t!("proposals-reassign").to_string(),
            submit_label: t!("proposals-reassign-save").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: assignee().is_some() || !due().is_empty(),
            div { class: "space-y-3",
                AssigneePicker {
                    id: "reassign".to_string(),
                    label: t!("proposals-col-assignee").to_string(),
                    choices: choices.read().clone().unwrap_or_default(),
                    value: assignee(),
                    on_change: move |a| assignee.set(a),
                }
                label { class: FIELD_LABEL, r#for: "reassign-due", {t!("proposals-due-label")} }
                input {
                    id: "reassign-due",
                    class: INPUT,
                    r#type: "datetime-local",
                    value: "{due}",
                    oninput: move |e| due.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("proposals-due-help")} }
            }
        }
    }
}

/// Who was told about the proposal: each member's bell, their e-mail, the team's
/// channel, with the state of each (D1068). Hidden while empty.
#[component]
fn NoticeLog(id: String) -> Element {
    let rows = use_resource(move || {
        let id = id.clone();
        async move { api::proposals::notices(&id).await.unwrap_or_default() }
    });
    let list = rows.read().clone().unwrap_or_default();
    if list.is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "space-y-2",
            h3 { class: "text-sm font-semibold text-ink", {t!("proposals-notices")} }
            ul { class: "divide-y divide-line rounded-md border border-line",
                for (i, n) in list.into_iter().enumerate() {
                    li {
                        key: "{i}",
                        class: "flex items-start justify-between gap-3 px-2.5 py-2 text-sm",
                        div { class: "min-w-0",
                            p { class: "text-ink wrap-anywhere", "{n.recipient}" }
                            p { class: "text-xs text-slate",
                                {notice_via(&n.via)}
                                " · "
                                {crate::components::notices_tab::kind_name(&n.kind)}
                                " · "
                                {date_label(n.done_at.as_deref().unwrap_or(&n.created_at))}
                            }
                        }
                        span { class: notice_state_class(&n.state), {notice_state(&n.state)} }
                    }
                }
            }
        }
    }
}

fn notice_via(via: &str) -> String {
    match via {
        "app" => t!("proposals-notice-via-app").to_string(),
        "email" => t!("proposals-notice-via-email").to_string(),
        "team" => t!("proposals-notice-via-team").to_string(),
        other => other.to_string(),
    }
}

fn notice_state(state: &str) -> String {
    match state {
        "unread" => t!("proposals-notice-unread").to_string(),
        "read" => t!("proposals-notice-read").to_string(),
        "pending" => t!("proposals-notice-pending").to_string(),
        "sent" => t!("proposals-notice-sent").to_string(),
        "failed" => t!("proposals-notice-failed").to_string(),
        "off" => t!("proposals-notice-off").to_string(),
        other => other.to_string(),
    }
}

fn notice_state_class(state: &str) -> &'static str {
    match state {
        "failed" => "shrink-0 rounded-md bg-red-50 px-1.5 py-0.5 text-xs text-alarm",
        "pending" | "unread" => {
            "shrink-0 rounded-md bg-amber-50 px-1.5 py-0.5 text-xs text-amber-900"
        }
        _ => "shrink-0 rounded-md bg-gray-100 px-1.5 py-0.5 text-xs text-slate",
    }
}
