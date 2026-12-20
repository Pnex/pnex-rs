//! Section « Approbations » of `/outposts/:id` (it-operations.md D1345): who approves a
//! read before it leaves, in which steps, with which delays.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::proposal::Routing;
use pnex_core::outposts::{OutpostApproval, OutpostUpdate, OutpostView, EVERY_READ};

use crate::api;
use crate::components::assignee_picker::{use_assignee_choices, AssigneeChoices};
use crate::components::crud::form::FormDialog;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::routing_editor::{steps_label, RoutingEditor, HOUR_S};
use crate::components::ui::{
    BTN_DANGER, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT,
};
use crate::state::access::can;
use crate::state::toasts;

fn read_label(read: &str) -> String {
    if read == EVERY_READ {
        t!("outposts-approval-every").to_string()
    } else {
        read.to_string()
    }
}

fn hours_label(s: Option<i64>) -> String {
    s.map_or_else(
        || "—".to_string(),
        |s| t!("outposts-keep-value", hours : s / HOUR_S).to_string(),
    )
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
    let mut built = use_signal(|| Ok::<Routing, String>(rule.routing.clone()));
    let mut tried = use_signal(|| false);
    let mut busy = use_signal(|| false);

    let title = match &read {
        Some(r) => t!("outposts-approval-edit", read : read_label(r)).to_string(),
        None => t!("outposts-approvals-add").to_string(),
    };
    let id = outpost.id.clone();
    let rules = outpost.approvals.clone();
    let delete_id = id.clone();
    let mut delete_rules = rules.clone();
    let delete_read = read.clone();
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
                let Ok(routing) = built() else { return };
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
            RoutingEditor {
                initial: rule.routing.clone(),
                choices: choices.clone(),
                expires_hours: Some(24),
                on_change: move |r| built.set(r),
            }
            if tried() {
                if let Err(e) = built() {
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
