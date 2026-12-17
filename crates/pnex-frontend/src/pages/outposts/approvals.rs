//! Section « Approbations » of `/outposts/:id` (it-operations.md D1345): who approves a
//! read before it leaves, in which steps, with which delays.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::proposal::{
    ApprovalStep, Assignee, Routing, APPROVAL_COUNT_MAX, APPROVAL_STEPS_MAX,
};
use pnex_core::outposts::{OutpostApproval, OutpostUpdate, OutpostView, EVERY_READ};

use crate::api;
use crate::components::assignee_picker::{use_assignee_choices, AssigneeChoices, AssigneePicker};
use crate::components::crud::form::FormDialog;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{
    BTN_DANGER, BTN_GHOST, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT,
};
use crate::state::access::can;
use crate::state::toasts;

const HOUR_S: i64 = 3600;

fn read_label(read: &str) -> String {
    if read == EVERY_READ {
        t!("outposts-approval-every").to_string()
    } else {
        read.to_string()
    }
}

/// `who ×count`, steps joined in their order.
fn steps_label(choices: &AssigneeChoices, steps: &[ApprovalStep]) -> String {
    if steps.is_empty() {
        return t!("outposts-approval-steps-none").to_string();
    }
    steps
        .iter()
        .map(|s| match s.count {
            1 => choices.name(&s.who),
            n => format!("{} ×{n}", choices.name(&s.who)),
        })
        .collect::<Vec<_>>()
        .join(" → ")
}

fn hours_label(s: Option<i64>) -> String {
    s.map_or_else(
        || "—".to_string(),
        |s| t!("outposts-keep-value", hours : s / HOUR_S).to_string(),
    )
}

/// Whole hours, empty = none; `Err` when the text is not a positive number.
fn parse_hours(text: &str) -> Result<Option<i64>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<i64>() {
        Ok(h) if h > 0 => Ok(Some(h * HOUR_S)),
        _ => Err(()),
    }
}

fn hours_text(s: Option<i64>) -> String {
    s.map(|s| (s / HOUR_S).to_string()).unwrap_or_default()
}

type Row = (String, OutpostApproval);

#[component]
pub fn Approvals(outpost: OutpostView, on_saved: Callback<()>) -> Element {
    let mut editing = use_signal(|| Option::<Option<String>>::None);
    let choices = use_assignee_choices();
    let names = choices.read().clone().unwrap_or_default();
    let manage = can("outposts:manage");
    let rows: Vec<Row> = outpost
        .approvals
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let free = outpost
        .reads
        .iter()
        .any(|r| !outpost.approvals.contains_key(&r.name))
        || !outpost.approvals.contains_key(EVERY_READ);
    let steps_names = names.clone();
    let columns = vec![
        Column::new(t!("outposts-approval-read").to_string(), |r: &Row| {
            let label = read_label(&r.0);
            rsx! {
                span { class: "font-medium text-ink break-words", "{label}" }
            }
        }),
        Column::new(t!("outposts-approval-required").to_string(), |r: &Row| {
            if r.1.required {
                rsx! {
                    {t!("outposts-approval-required-yes")}
                }
            } else {
                rsx! {
                    span { class: "text-slate", {t!("outposts-approval-required-no")} }
                }
            }
        }),
        Column::new(t!("outposts-approval-steps").to_string(), move |r: &Row| {
            let label = steps_label(&steps_names, &r.1.routing.approval);
            rsx! {
                span { class: "break-words", "{label}" }
            }
        }),
        Column::new(t!("outposts-approval-expires").to_string(), |r: &Row| {
            let label = hours_label(r.1.routing.expires_in_s.or(Some(24 * HOUR_S)));
            rsx! {
                span { class: "whitespace-nowrap tabular-nums", "{label}" }
            }
        })
        .secondary(),
    ];
    rsx! {
        section { class: "space-y-3",
            div { class: "flex flex-wrap items-start justify-between gap-2",
                div { class: "min-w-0 max-w-prose",
                    h2 { class: "text-base font-semibold text-ink", {t!("outposts-approvals-title")} }
                    p { class: "mt-1 text-sm text-slate", {t!("outposts-approvals-help")} }
                }
                if manage && free {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| editing.set(Some(None)),
                        {t!("outposts-approvals-add")}
                    }
                }
            }
            if rows.is_empty() {
                p { class: "text-sm text-slate", {t!("outposts-approvals-empty")} }
            } else {
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|r: &Row| r.0.clone()),
                    on_row_click: move |read: String| {
                        if manage {
                            editing.set(Some(Some(read)));
                        }
                    },
                }
            }
        }
        if let Some(read) = editing() {
            RuleDialog {
                key: "{read:?}",
                outpost: outpost.clone(),
                read,
                choices: names,
                on_close: move |_| editing.set(None),
                on_saved: move |_| {
                    editing.set(None);
                    on_saved.call(());
                },
            }
        }
    }
}

/// One step being edited: who may still be unset.
#[derive(Clone, PartialEq)]
struct Draft {
    /// Stable key: a removed step must not hand its picker state to the next one.
    key: usize,
    who: Option<Assignee>,
    count: u32,
}

/// Puts the rules back: the field replaces them all.
async fn save(id: &str, approvals: BTreeMap<String, OutpostApproval>) -> bool {
    let change = OutpostUpdate {
        approvals: Some(approvals),
        ..Default::default()
    };
    match api::outposts::update(id, &change).await {
        Ok(_) => {
            toasts::success("toast-saved");
            true
        }
        Err(e) => {
            toasts::error(e);
            false
        }
    }
}

#[component]
fn RuleDialog(
    outpost: OutpostView,
    /// `None`: a new rule.
    read: Option<String>,
    choices: AssigneeChoices,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> Element {
    let rule = read
        .as_ref()
        .and_then(|r| outpost.approvals.get(r))
        .cloned()
        .unwrap_or_default();
    let open: Vec<String> = std::iter::once(EVERY_READ.to_string())
        .chain(outpost.reads.iter().map(|r| r.name.clone()))
        .filter(|r| !outpost.approvals.contains_key(r))
        .collect();
    let mut target = use_signal(|| {
        read.clone()
            .or_else(|| open.first().cloned())
            .unwrap_or_default()
    });
    let mut required = use_signal(|| rule.required);
    let mut assignee = use_signal(|| rule.routing.assignee.clone());
    let mut escalate = use_signal(|| rule.routing.escalate_to.clone());
    let mut steps = use_signal(|| {
        rule.routing
            .approval
            .iter()
            .enumerate()
            .map(|(key, s)| Draft {
                key,
                who: Some(s.who.clone()),
                count: s.count,
            })
            .collect::<Vec<_>>()
    });
    let remind = use_signal(|| hours_text(rule.routing.remind_in_s));
    let due = use_signal(|| hours_text(rule.routing.due_in_s));
    let expires = use_signal(|| hours_text(rule.routing.expires_in_s));
    let mut tried = use_signal(|| false);
    let mut busy = use_signal(|| false);

    let delays = (
        parse_hours(&remind()),
        parse_hours(&due()),
        parse_hours(&expires()),
    );
    let built = match delays {
        (Ok(remind_in_s), Ok(due_in_s), Ok(expires_in_s)) => {
            let approval: Option<Vec<ApprovalStep>> = steps()
                .into_iter()
                .map(|d| {
                    d.who.map(|who| ApprovalStep {
                        who,
                        count: d.count,
                    })
                })
                .collect();
            approval.map(|approval| Routing {
                assignee: assignee(),
                due_in_s,
                remind_in_s,
                expires_in_s,
                escalate_to: escalate().filter(|_| due_in_s.is_some()),
                approval,
            })
        }
        _ => None,
    };
    let error = match &built {
        _ if delays.0.is_err() || delays.1.is_err() || delays.2.is_err() => {
            Some(t!("outposts-approval-hours-invalid").to_string())
        }
        None => Some(t!("outposts-approval-who-missing").to_string()),
        Some(r) => r
            .check()
            .map(|_| t!("outposts-approval-delays-invalid").to_string()),
    };
    let title = match &read {
        Some(r) => t!("outposts-approval-edit", read : read_label(r)).to_string(),
        None => t!("outposts-approvals-add").to_string(),
    };
    let id = outpost.id.clone();
    let rules = outpost.approvals.clone();
    let delete_id = id.clone();
    let mut delete_rules = rules.clone();
    let delete_read = read.clone();
    let step_list = steps();
    let shown_error = error.clone();
    let full = step_list.len() >= APPROVAL_STEPS_MAX;
    rsx! {
        FormDialog {
            title,
            submit_label: t!("common-save").to_string(),
            max_width: "max-w-2xl".to_string(),
            on_close,
            busy: busy(),
            valid: !target().is_empty(),
            on_submit: move |_| {
                tried.set(true);
                let (Some(routing), None) = (built.clone(), error.clone()) else {
                    return;
                };
                let mut all = rules.clone();
                all.insert(
                    target(),
                    OutpostApproval {
                        required: required(),
                        routing,
                    },
                );
                let id = id.clone();
                busy.set(true);
                spawn(async move {
                    if save(&id, all).await {
                        on_saved.call(());
                    }
                    busy.set(false);
                });
            },
            if read.is_none() {
                div {
                    label { class: FIELD_LABEL, r#for: "approval-read",
                        {t!("outposts-approval-read")}
                    }
                    select {
                        id: "approval-read",
                        class: INPUT,
                        onchange: move |e| target.set(e.value()),
                        for r in open.clone() {
                            option {
                                key: "{r}",
                                value: "{r}",
                                selected: target() == r,
                                {read_label(&r)}
                            }
                        }
                    }
                    p { class: FIELD_HELP, {t!("outposts-approval-read-help")} }
                }
            }
            div {
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "checkbox",
                        aria_describedby: "approval-required-help",
                        checked: required(),
                        onchange: move |e| required.set(e.checked()),
                    }
                    {t!("outposts-approval-required-label")}
                }
                p { id: "approval-required-help", class: FIELD_HELP,
                    {t!("outposts-approval-required-help")}
                }
            }
            fieldset { class: "space-y-3",
                legend { class: FIELD_LABEL, {t!("outposts-approval-steps")} }
                p { class: FIELD_HELP,
                    {t!("outposts-approval-steps-help", max : APPROVAL_STEPS_MAX)}
                }
                ol { class: "space-y-3",
                    for (i, d) in step_list.into_iter().enumerate() {
                        li {
                            key: "{d.key}",
                            class: "rounded-md border border-line p-3 space-y-3",
                            div { class: "flex items-center justify-between gap-2",
                                p { class: "text-sm font-medium text-ink",
                                    {t!("outposts-approval-step", n : i + 1)}
                                }
                                button {
                                    class: BTN_GHOST,
                                    r#type: "button",
                                    onclick: move |_| {
                                        steps
                                            .with_mut(|s| {
                                                s.remove(i);
                                            });
                                    },
                                    {t!("outposts-approval-step-remove")}
                                }
                            }
                            div { class: "grid grid-cols-1 gap-3 sm:grid-cols-[minmax(0,1fr)_6rem] sm:items-end",
                                AssigneePicker {
                                    id: format!("approval-step-{i}"),
                                    label: t!("outposts-approval-step-who").to_string(),
                                    choices: choices.clone(),
                                    value: d.who.clone(),
                                    on_change: move |who| steps.with_mut(|s| s[i].who = who),
                                }
                                div {
                                    label {
                                        class: FIELD_LABEL,
                                        r#for: "approval-step-{i}-count",
                                        {t!("outposts-approval-count")}
                                    }
                                    input {
                                        id: "approval-step-{i}-count",
                                        class: INPUT,
                                        r#type: "number",
                                        min: "1",
                                        max: "{APPROVAL_COUNT_MAX}",
                                        value: "{d.count}",
                                        oninput: move |e| {
                                            let n = e.value().parse::<u32>().unwrap_or(1).clamp(1, APPROVAL_COUNT_MAX);
                                            steps.with_mut(|s| s[i].count = n);
                                        },
                                    }
                                }
                            }
                        }
                    }
                }
                if !full {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| {
                            steps
                                .with_mut(|s| {
                                    let key = s.iter().map(|d| d.key + 1).max().unwrap_or(0);
                                    s.push(Draft { key, who: None, count: 1 });
                                });
                        },
                        {t!("outposts-approval-step-add")}
                    }
                }
            }
            fieldset { class: "space-y-2",
                legend { class: FIELD_LABEL, {t!("outposts-approval-assignee")} }
                AssigneePicker {
                    id: "approval-assignee".to_string(),
                    label: t!("outposts-approval-assignee-who").to_string(),
                    choices: choices.clone(),
                    value: assignee(),
                    on_change: move |a| assignee.set(a),
                }
                p { class: FIELD_HELP, {t!("outposts-approval-assignee-help")} }
            }
            fieldset { class: "space-y-2",
                legend { class: FIELD_LABEL, {t!("outposts-approval-delays")} }
                div { class: "grid grid-cols-1 gap-3 sm:grid-cols-3",
                    HoursField {
                        id: "approval-remind",
                        label: t!("outposts-approval-remind").to_string(),
                        value: remind,
                        placeholder: String::new(),
                    }
                    HoursField {
                        id: "approval-due",
                        label: t!("outposts-approval-due").to_string(),
                        value: due,
                        placeholder: String::new(),
                    }
                    HoursField {
                        id: "approval-expires",
                        label: t!("outposts-approval-expires").to_string(),
                        value: expires,
                        placeholder: "24".to_string(),
                    }
                }
                p { class: FIELD_HELP, {t!("outposts-approval-delays-help")} }
            }
            if !due().trim().is_empty() {
                fieldset { class: "space-y-2",
                    legend { class: FIELD_LABEL, {t!("outposts-approval-escalate")} }
                    AssigneePicker {
                        id: "approval-escalate".to_string(),
                        label: t!("outposts-approval-assignee-who").to_string(),
                        choices: choices.clone(),
                        value: escalate(),
                        on_change: move |a| escalate.set(a),
                    }
                }
            }
            if tried() {
                if let Some(e) = shown_error.clone() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
            }
            if let Some(r) = delete_read.clone() {
                div { class: "border-t border-line pt-3",
                    button {
                        class: BTN_DANGER,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| {
                            delete_rules.remove(&r);
                            let (id, all) = (delete_id.clone(), delete_rules.clone());
                            busy.set(true);
                            spawn(async move {
                                if save(&id, all).await {
                                    on_saved.call(());
                                }
                                busy.set(false);
                            });
                        },
                        {t!("outposts-approval-delete")}
                    }
                }
            }
        }
    }
}

#[component]
fn HoursField(
    id: &'static str,
    label: String,
    value: Signal<String>,
    placeholder: String,
) -> Element {
    let mut value = value;
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: id, "{label}" }
            input {
                id,
                class: INPUT,
                r#type: "number",
                inputmode: "numeric",
                min: "1",
                placeholder: "{placeholder}",
                value: "{value}",
                oninput: move |e| value.set(e.value()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_parse_to_seconds_and_refuse_nonsense() {
        assert_eq!(parse_hours(""), Ok(None));
        assert_eq!(parse_hours(" 2 "), Ok(Some(7200)));
        assert_eq!(parse_hours("0"), Err(()));
        assert_eq!(parse_hours("-3"), Err(()));
        assert_eq!(parse_hours("1.5"), Err(()));
        assert_eq!(hours_text(Some(7200)), "2");
    }
}
