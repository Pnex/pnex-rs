//! How long an open scenario of the org lives, and who decides its merge (ontology-evolution.md
//! D1448): 31 days and a person unless the org sets otherwise; only someone who may change the
//! schema sets them.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::assignee_picker::use_assignee_choices;
use crate::components::routing_editor::{steps_label, RoutingEditor};
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_ERROR};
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
        let revision = current.revision.clone();
        spawn(async move {
            match api::ontology::set_scenario_duration(&revision, days).await {
                Ok(_) => {
                    input.set(String::new());
                    reload.with_mut(|r| *r += 1);
                }
                Err(err) => toasts::error(err),
            }
            saving.set(false);
        });
    };
    let mut reset = save.clone();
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
                            onclick: move |_| reset(String::new()),
                            {t!("ai-retention-reset-platform")}
                        }
                    }
                }
            }
            MergeRule {}
        }
    }
}

/// Who decides a merge: a person by default, a validator agent first if the org names one.
#[component]
fn MergeRule() -> Element {
    let mut reload = use_signal(|| 0u32);
    let info = use_resource(move || async move {
        let _ = reload();
        let _ = crate::state::org::current();
        api::ontology::scenario_merge_rule().await
    });
    let choices = use_assignee_choices();
    let names = choices.read().clone().unwrap_or_default();
    let mut built =
        use_signal(|| Option::<Result<pnex_core::ontology::proposal::Routing, String>>::None);
    let mut saving = use_signal(|| false);
    let Some(Ok(current)) = info.value().read().clone() else {
        return rsx! {};
    };
    let summary = steps_label(&names, &current.routing.approval);
    let save = move |_| {
        let Some(Ok(routing)) = built() else { return };
        saving.set(true);
        spawn(async move {
            match api::ontology::set_scenario_merge_rule(&routing).await {
                Ok(_) => {
                    built.set(None);
                    reload.with_mut(|r| *r += 1);
                    toasts::success(t!("scenario-merge-saved").to_string());
                }
                Err(err) => toasts::error(err),
            }
            saving.set(false);
        });
    };
    rsx! {
        div {
            class: "border-t border-line pt-3 space-y-2",
            "data-testid": "scenario-merge-rule",
            h3 { class: "text-sm font-semibold text-gray-900", {t!("scenario-merge-title")} }
            p { class: "text-sm text-gray-600", {t!("scenario-merge-help")} }
            p { class: "text-sm text-ink", "{summary}" }
            if current.editable {
                RoutingEditor {
                    initial: current.routing.clone(),
                    choices: names.clone(),
                    expires_hours: None,
                    on_change: move |r| built.set(Some(r)),
                }
                if let Some(Err(e)) = built() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
                button {
                    class: BTN_PRIMARY_SM,
                    disabled: saving() || !matches!(built(), Some(Ok(_))),
                    onclick: save,
                    {t!("common-save")}
                }
            }
        }
    }
}
