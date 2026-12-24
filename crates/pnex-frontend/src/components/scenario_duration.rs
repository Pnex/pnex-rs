//! How long an open scenario of the org lives (ontology-evolution.md D1448): 31 days unless
//! the org sets another value; only someone who may change the schema sets it.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM};
use crate::state::toasts;

#[component]
pub fn ScenarioDurationCard() -> Element {
    let mut reload = use_signal(|| 0u32);
    let info = use_resource(move || async move {
        let _ = reload();
        let _ = crate::state::org::current();
        api::ontology::scenario_duration().await
    });
    let mut input = use_signal(String::new);
    let mut saving = use_signal(|| false);
    let Some(Ok(current)) = info.value().read().clone() else {
        return rsx! {};
    };
    let max = pnex_core::ontology::scenario::SCENARIO_DAYS_MAX;
    let mut save = move |raw: String| {
        let days = match raw.trim() {
            "" => None,
            r => match r.parse::<u32>() {
                Ok(d) if (1..=max).contains(&d) => Some(d),
                _ => {
                    toasts::error(t!("scenario-duration-invalid", max : max).to_string());
                    return;
                }
            },
        };
        saving.set(true);
        spawn(async move {
            match api::ontology::set_scenario_duration(days).await {
                Ok(_) => {
                    input.set(String::new());
                    reload.with_mut(|r| *r += 1);
                }
                Err(err) => toasts::error(err),
            }
            saving.set(false);
        });
    };
    rsx! {
        section {
            class: "rounded-lg border border-line bg-surface p-6 space-y-3",
            "data-testid": "scenario-duration",
            h2 { class: "text-lg font-semibold text-gray-900", {t!("scenario-duration-title")} }
            p { class: "text-sm text-gray-600", {t!("scenario-duration-help")} }
            div { class: "flex items-baseline gap-2",
                span { class: "text-4xl font-bold text-gray-900", "{current.days}" }
                span { class: "text-gray-600", {t!("ai-retention-days")} }
            }
            if current.editable {
                div { class: "flex flex-wrap items-center gap-2",
                    input {
                        class: "w-28 border border-gray-300 rounded-md px-2 py-1 text-sm",
                        r#type: "number",
                        min: "1",
                        max: "{max}",
                        placeholder: t!("ai-retention-placeholder"),
                        value: "{input}",
                        oninput: move |e| input.set(e.value()),
                    }
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: saving(),
                        onclick: move |_| save(input()),
                        {t!("ai-retention-save")}
                    }
                    if current.org_days.is_some() {
                        button {
                            class: BTN_SECONDARY_SM,
                            disabled: saving(),
                            onclick: move |_| save(String::new()),
                            {t!("ai-retention-reset-platform")}
                        }
                    }
                }
            }
        }
    }
}
