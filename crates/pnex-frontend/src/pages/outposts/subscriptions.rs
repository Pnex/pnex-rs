//! Section « Subscriptions » of `/outposts/:id` (live-monitoring.md D1392): the streams the
//! outpost adds up at the client, and the Table someone chooses for each.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::detection::StreamDetection;
use pnex_core::outposts::{OutpostSubscriptionView, OutpostUpdate, OutpostView};

use crate::api;
use crate::components::badges::date_label;
use crate::components::detection_fields::DetectionFields;
use crate::components::ui::{BTN_PRIMARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT, PANEL};
use crate::state::access::can;
use crate::state::toasts;

#[component]
pub fn Subscriptions(outpost: OutpostView, on_saved: Callback<()>) -> Element {
    let manage = can("outposts:manage") && can("datasets:write");
    let tables = use_resource(move || async move {
        if manage {
            api::pipelines::tables("").await.unwrap_or_default()
        } else {
            Vec::new()
        }
    });
    if outpost.subscriptions.is_empty() {
        return rsx! {};
    }
    let choices: Vec<(String, String)> = tables
        .read()
        .iter()
        .flatten()
        .map(|d| (d.id.clone(), d.name.clone()))
        .collect();
    rsx! {
        section { class: "space-y-3",
            div { class: "max-w-prose",
                h2 { class: "text-base font-semibold text-ink", {t!("outposts-subs-title")} }
                p { class: "mt-1 text-sm text-slate", {t!("outposts-subs-help")} }
            }
            for s in outpost.subscriptions.clone() {
                Subscription {
                    key: "{s.subscription.name}",
                    outpost_id: outpost.id.clone(),
                    detection: outpost.detections.get(&s.subscription.name).cloned(),
                    sub: s,
                    choices: choices.clone(),
                    manage,
                    on_saved,
                }
            }
        }
    }
}

#[component]
fn Subscription(
    outpost_id: String,
    detection: Option<StreamDetection>,
    sub: OutpostSubscriptionView,
    choices: Vec<(String, String)>,
    manage: bool,
    on_saved: Callback<()>,
) -> Element {
    let mut busy = use_signal(|| false);
    let name = sub.subscription.name.clone();
    let field = format!("outpost-sub-{name}");
    let columns = [
        sub.subscription.by.join(", "),
        sub.subscription.measures.join(", "),
    ]
    .join(" · ");
    let chosen = sub.dataset_id.clone().unwrap_or_default();
    let table = sub.dataset_name.clone();
    let state = match (&sub.dataset_id, &sub.kept_until) {
        (None, _) => t!("outposts-subs-waits").to_string(),
        (_, None) => t!("outposts-subs-nothing").to_string(),
        (_, Some(at)) => t!("outposts-subs-until", at : date_label(at)).to_string(),
    };
    let error = sub
        .error
        .as_ref()
        .map(|code| api::error_i18n::localize_code(code, None, code));
    // The chosen one stays shown while the list loads.
    let mut options = choices;
    if let Some(table) = table.clone() {
        if !options.iter().any(|(id, _)| *id == chosen) {
            options.insert(0, (chosen.clone(), table));
        }
    }
    let rules = rsx! {
        Rules {
            outpost_id: outpost_id.clone(),
            sub: sub.clone(),
            detection,
            choices: options.iter().map(|(_, label)| label.clone()).collect::<Vec<_>>(),
            on_saved,
        }
    };
    let mut save = move |id: String| {
        let (outpost_id, name) = (outpost_id.clone(), name.clone());
        busy.set(true);
        spawn(async move {
            let change = OutpostUpdate {
                tables: Some(BTreeMap::from([(name, id)])),
                ..Default::default()
            };
            match api::outposts::update(&outpost_id, &change).await {
                Ok(_) => toasts::success("toast-saved"),
                Err(e) => toasts::error(e),
            }
            busy.set(false);
            on_saved.call(());
        });
    };
    let step = sub.subscription.step_secs;
    rsx! {
        div { class: "{PANEL} grid grid-cols-1 gap-4 p-4 sm:grid-cols-2",
            div { class: "min-w-0 space-y-1",
                p { class: "font-medium text-ink break-words", "{sub.subscription.name}" }
                p { class: "text-xs text-slate break-words", "{columns}" }
                p { class: "text-xs text-slate", {t!("outposts-subs-step", seconds : step)} }
                p { class: "text-sm text-ink", "{state}" }
                if let Some(error) = error {
                    p { class: FIELD_ERROR, role: "alert", "{error}" }
                }
            }
            div { class: "min-w-0",
                label { class: FIELD_LABEL, r#for: "{field}", {t!("outposts-subs-table")} }
                if manage {
                    select {
                        id: "{field}",
                        class: INPUT,
                        disabled: busy(),
                        onchange: move |e| save(e.value()),
                        option { value: "", selected: chosen.is_empty(), {t!("outposts-subs-none")} }
                        for (id, label) in options {
                            option {
                                key: "{id}",
                                value: "{id}",
                                selected: id == chosen,
                                "{label}"
                            }
                        }
                    }
                } else {
                    p { class: "text-sm text-ink",
                        {table.unwrap_or_else(|| t!("outposts-subs-none").to_string())}
                    }
                }
            }
            div { class: "min-w-0 border-t border-line pt-4 sm:col-span-2", {rules} }
        }
    }
}

/// The detection rules on one subscription: the client opens it, then someone puts them on.
#[component]
fn Rules(
    outpost_id: String,
    sub: OutpostSubscriptionView,
    detection: Option<StreamDetection>,
    choices: Vec<String>,
    on_saved: Callback<()>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let kept = detection.clone();
    let mut draft = use_signal(|| detection);
    if !sub.subscription.detections {
        return rsx! {
            p { class: FIELD_HELP, {t!("detect-stream-closed")} }
        };
    }
    if !(can("outposts:manage") && can("datasets:write") && can("detections:write")) {
        return rsx! {
            p { class: "text-sm text-ink",
                {
                    if kept.is_some() {
                        t!("detect-stream-running")
                    } else {
                        t!("detect-stream-none")
                    }
                }
            }
        };
    }
    let name = sub.subscription.name.clone();
    let list = format!("outpost-detect-tables-{name}");
    let changed = draft() != kept;
    let no_table = draft().is_some_and(|d| d.table.trim().is_empty());
    let save = move |_| {
        let (outpost_id, name) = (outpost_id.clone(), name.clone());
        busy.set(true);
        spawn(async move {
            // Without a Table, the rules stop.
            let none = StreamDetection {
                source: Default::default(),
                table: String::new(),
                cases: Default::default(),
            };
            let change = OutpostUpdate {
                detections: Some(BTreeMap::from([(name, draft().unwrap_or(none))])),
                ..Default::default()
            };
            match api::outposts::update(&outpost_id, &change).await {
                Ok(_) => {
                    error.set(None);
                    toasts::success("toast-saved");
                    on_saved.call(());
                }
                Err(e) => error.set(Some(api::error_i18n::localize(&e))),
            }
            busy.set(false);
        });
    };
    rsx! {
        div { class: "space-y-3",
            datalist { id: "{list}",
                for c in choices {
                    option { key: "{c}", value: "{c}" }
                }
            }
            DetectionFields {
                id: "outpost-detect-{sub.subscription.name}",
                value: draft(),
                unseen: sub.unseen_fields.clone(),
                tables: "{list}",
                by: sub.subscription.by.clone(),
                on_set: move |d| draft.set(d),
            }
            if let Some(error) = error() {
                p { class: FIELD_ERROR, role: "alert", "{error}" }
            }
            if changed {
                button {
                    r#type: "button",
                    class: BTN_PRIMARY_SM,
                    disabled: busy() || no_table,
                    onclick: save,
                    {t!("detect-stream-save")}
                }
            }
        }
    }
}
