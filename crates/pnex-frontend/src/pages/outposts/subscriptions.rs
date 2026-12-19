//! Section « Subscriptions » of `/outposts/:id` (live-monitoring.md D1392): the streams the
//! outpost adds up at the client, and the Table someone chooses for each.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::outposts::{OutpostSubscriptionView, OutpostUpdate, OutpostView};

use crate::api;
use crate::components::badges::date_label;
use crate::components::ui::{FIELD_ERROR, FIELD_LABEL, INPUT, PANEL};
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
        }
    }
}
