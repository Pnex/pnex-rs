//! Who decides a request, in which steps and with which delays (proposals.md D1063,
//! D1064): the same fields for every producer whose org chooses it.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::proposal::{
    ApprovalStep, Assignee, AssigneeKind, Routing, APPROVAL_COUNT_MAX, APPROVAL_STEPS_MAX,
};

use crate::components::assignee_picker::{AssigneeChoices, AssigneePicker};
use crate::components::ui::{BTN_GHOST, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};

pub const HOUR_S: i64 = 3600;

/// `who ×count`, steps joined in their order.
pub fn steps_label(choices: &AssigneeChoices, steps: &[ApprovalStep]) -> String {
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

/// One step being edited: who may still be unset.
#[derive(Clone, PartialEq)]
struct Draft {
    /// Stable key: a removed step must not hand its picker state to the next one.
    key: usize,
    who: Option<Assignee>,
    count: u32,
}

/// One agent answers once: it has no number of approvals.
fn is_agent(d: &Draft) -> bool {
    d.who
        .as_ref()
        .is_some_and(|w| w.kind == AssigneeKind::Agent)
}

/// `on_change` gets the routing as it stands, or what is wrong with it.
#[component]
pub fn RoutingEditor(
    initial: Routing,
    choices: AssigneeChoices,
    /// Expiry of a request when the field is empty; none: it waits without limit.
    expires_hours: Option<i64>,
    on_change: Callback<Result<Routing, String>>,
) -> Element {
    let mut assignee = use_signal(|| initial.assignee.clone());
    let mut escalate = use_signal(|| initial.escalate_to.clone());
    let mut steps = use_signal(|| {
        initial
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
    let remind = use_signal(|| hours_text(initial.remind_in_s));
    let due = use_signal(|| hours_text(initial.due_in_s));
    let expires = use_signal(|| hours_text(initial.expires_in_s));

    use_effect(move || {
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
        on_change.call(match (built, error) {
            (Some(r), None) => Ok(r),
            (_, e) => Err(e.unwrap_or_default()),
        });
    });
    let step_list = steps();
    let full = step_list.len() >= APPROVAL_STEPS_MAX;
    let delays_help = match expires_hours {
        Some(hours) => t!("outposts-approval-delays-help", hours : hours).to_string(),
        None => t!("outposts-approval-delays-help-open").to_string(),
    };
    rsx! {
        fieldset { class: "space-y-3",
            legend { class: FIELD_LABEL, {t!("outposts-approval-steps")} }
            p { class: FIELD_HELP, {t!("outposts-approval-steps-help", max : APPROVAL_STEPS_MAX)} }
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
                                agents: i == 0,
                                on_change: move |who: Option<Assignee>| {
                                    steps
                                        .with_mut(|s| {
                                            if who.as_ref().is_some_and(|w| w.kind == AssigneeKind::Agent) {
                                                s[i].count = 1;
                                            }
                                            s[i].who = who;
                                        });
                                },
                            }
                            if is_agent(&d) {
                                p { class: "{FIELD_HELP} sm:col-span-2 sm:order-last",
                                    {t!("outposts-approval-agent-help")}
                                }
                            } else {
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
                    placeholder: expires_hours.map(|h| h.to_string()).unwrap_or_default(),
                }
            }
            p { class: FIELD_HELP, "{delays_help}" }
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
