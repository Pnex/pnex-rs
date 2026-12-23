//! The lifecycle of a type, a property or a link type (ontology-evolution.md D1447): the field of the
//! editors and the note shown where something new would be made with it.

use chrono::{Days, NaiveDate, Utc};
use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::lifecycle::{Lifecycle, State, REASON_MAX};

const INPUT: &str = crate::components::ui::INPUT;
const LABEL: &str = crate::components::ui::FIELD_LABEL;
/// Days a new deprecation leaves before its end date.
const NOTICE_DAYS: u64 = 30;

pub fn today() -> NaiveDate {
    Utc::now().date_naive()
}

/// The state shown to a person, blocked included.
pub fn state_label(l: &Lifecycle) -> String {
    match l.state(today()) {
        State::Experimental => t!("onto-life-experimental"),
        State::Active => t!("onto-life-active"),
        State::Deprecated => t!("onto-life-deprecated"),
        State::Blocked => t!("onto-life-blocked"),
    }
    .to_string()
}

/// `saved`: the stored lifecycle; once published, a definition never goes back to a draft.
#[component]
pub fn LifecycleField(
    id: String,
    value: Lifecycle,
    saved: Lifecycle,
    on_change: Callback<Lifecycle>,
) -> Element {
    let now = today();
    let draft_ok = matches!(saved, Lifecycle::Experimental);
    let choice = |active: bool| {
        if active {
            "rounded-md border border-signal px-2 py-1 text-xs text-ink"
        } else {
            "rounded-md border border-line px-2 py-1 text-xs text-slate disabled:opacity-50"
        }
    };
    let deprecated = match &value {
        Lifecycle::Deprecated {
            reason,
            ends_on,
            replaced_by,
        } => Some((
            reason.clone(),
            *ends_on,
            replaced_by.clone().unwrap_or_default(),
        )),
        _ => None,
    };
    let label_id = format!("{id}-label");
    let is_deprecated = deprecated.is_some();
    let field_id = id.clone();
    rsx! {
        div { class: "space-y-2",
            span { class: LABEL, id: "{label_id}", {t!("onto-life")} }
            div {
                class: "flex flex-wrap items-center gap-1.5",
                role: "group",
                "aria-labelledby": "{label_id}",
                button {
                    r#type: "button",
                    class: choice(value == Lifecycle::Experimental),
                    disabled: !draft_ok,
                    title: if draft_ok { String::new() } else { t!("onto-life-no-draft").to_string() },
                    "aria-pressed": value == Lifecycle::Experimental,
                    "data-testid": "{id}-experimental",
                    onclick: move |_| on_change.call(Lifecycle::Experimental),
                    {t!("onto-life-experimental")}
                }
                button {
                    r#type: "button",
                    class: choice(value.is_active()),
                    "aria-pressed": value.is_active(),
                    "data-testid": "{id}-active",
                    onclick: move |_| on_change.call(Lifecycle::Active),
                    {t!("onto-life-active")}
                }
                button {
                    r#type: "button",
                    class: choice(is_deprecated),
                    "aria-pressed": is_deprecated,
                    "data-testid": "{id}-deprecated",
                    onclick: move |_| {
                        if !matches!(value, Lifecycle::Deprecated { .. }) {
                            on_change
                                .call(Lifecycle::Deprecated {
                                    reason: String::new(),
                                    ends_on: now + Days::new(NOTICE_DAYS),
                                    replaced_by: None,
                                });
                        }
                    },
                    {t!("onto-life-deprecated")}
                }
            }
            if let Some((reason, ends_on, by)) = deprecated {
                DeprecationFields {
                    id: field_id,
                    reason,
                    ends_on,
                    by,
                    on_change,
                }
            } else {
                p { class: "text-xs text-gray-500", {t!("onto-life-help")} }
            }
        }
    }
}

#[component]
fn DeprecationFields(
    id: String,
    reason: String,
    ends_on: NaiveDate,
    by: String,
    on_change: Callback<Lifecycle>,
) -> Element {
    let set = move |reason: String, ends_on: NaiveDate, by: String| {
        let by = by.trim().to_string();
        on_change.call(Lifecycle::Deprecated {
            reason,
            ends_on,
            replaced_by: (!by.is_empty()).then_some(by),
        });
    };
    let date = ends_on.to_string();
    let blocked = today() >= ends_on;
    rsx! {
        div { class: "grid grid-cols-1 gap-2 sm:grid-cols-3",
            label { class: "sm:col-span-3",
                span { class: LABEL, {t!("onto-life-reason")} }
                input {
                    class: INPUT,
                    required: true,
                    maxlength: REASON_MAX as i64,
                    "data-testid": "{id}-reason",
                    value: "{reason}",
                    oninput: {
                        let by = by.clone();
                        move |e: FormEvent| set(e.value(), ends_on, by.clone())
                    },
                }
            }
            label {
                span { class: LABEL, {t!("onto-life-ends-on")} }
                input {
                    class: INPUT,
                    r#type: "date",
                    "data-testid": "{id}-ends-on",
                    value: "{date}",
                    onchange: {
                        let (reason, by) = (reason.clone(), by.clone());
                        move |e: FormEvent| {
                            if let Ok(d) = e.value().parse::<NaiveDate>() {
                                set(reason.clone(), d, by.clone());
                            }
                        }
                    },
                }
            }
            label { class: "sm:col-span-2",
                span { class: LABEL, {t!("onto-life-replaced-by")} }
                input {
                    class: INPUT,
                    "data-testid": "{id}-replaced-by",
                    value: "{by}",
                    oninput: move |e| set(reason.clone(), ends_on, e.value()),
                }
            }
        }
        p { class: if blocked { "text-xs text-red-700" } else { "text-xs text-amber-700" },
            if blocked {
                {t!("onto-life-blocked-since", date : date.clone())}
            } else {
                {t!("onto-life-blocks-on", date : date.clone())}
            }
        }
    }
}

/// What a person reads before making something new with a deprecated or blocked
/// definition; nothing for a draft or an active one.
#[component]
pub fn LifecycleNote(name: String, value: Lifecycle) -> Element {
    let Lifecycle::Deprecated {
        reason,
        ends_on,
        replaced_by,
    } = &value
    else {
        return rsx! {};
    };
    let date = ends_on.to_string();
    let blocked = value.blocked(today());
    rsx! {
        p {
            class:
            if blocked {
                "rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
            } else {
                "rounded-md bg-amber-50 px-3 py-2 text-sm text-amber-800"
            },
            role: "status",
            "data-testid": "lifecycle-note",
            if blocked {
                {
                    t!(
                        "onto-life-note-blocked", name : name.clone(), date : date.clone(), reason :
                        reason.clone()
                    )
                }
            } else {
                {
                    t!(
                        "onto-life-note-deprecated", name : name.clone(), date : date.clone(), reason
                        : reason.clone()
                    )
                }
            }
            if let Some(by) = replaced_by {
                " "
                {t!("onto-life-note-replaced", by : by.clone())}
            }
        }
    }
}
