//! What a run of an agent still needs (agents.md D1119), shown in the start dialog: each
//! check says what is missing and, when the user may fix it, fixes it in place.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::ui::{BTN_SECONDARY_SM, INPUT};
use crate::state::access;
use crate::state::toasts;
use pnex_core::agents::{Agent, AgentReadiness, AgentUpdate, ReadinessCheck, ReadinessItem};
use pnex_core::environments::EnvironmentActivate;

fn arg(item: &ReadinessItem, key: &str) -> String {
    item.args.get(key).cloned().unwrap_or_default()
}

/// The sentence of a check: what holds, or what is missing.
fn sentence(item: &ReadinessItem) -> String {
    let env = arg(item, "environment");
    match (item.check, item.ok) {
        (ReadinessCheck::Review, true) => t!("agents-ready-review-ok").to_string(),
        (ReadinessCheck::Review, false) => t!("agents-ready-review-ko").to_string(),
        (ReadinessCheck::Skills, true) => t!("agents-ready-skills-ok").to_string(),
        (ReadinessCheck::Skills, false) => t!("agents-ready-skills-ko").to_string(),
        (ReadinessCheck::Environment, true) => t!("agents-ready-env-ok", env : env).to_string(),
        (ReadinessCheck::Environment, false) => t!("agents-ready-env-ko").to_string(),
        (ReadinessCheck::ActiveBuild, true) => t!("agents-ready-build-ok", env : env).to_string(),
        (ReadinessCheck::ActiveBuild, false) => match item.args.get("ready_build_number") {
            Some(n) => t!("agents-ready-build-inactive", env : env, v : n.clone()).to_string(),
            None => t!("agents-ready-build-none", env : env).to_string(),
        },
        (ReadinessCheck::Scan, true) => t!("agents-ready-scan-ok").to_string(),
        (ReadinessCheck::Scan, false) => {
            t!("agents-ready-scan-ko", count : arg(item, "breaches")).to_string()
        }
        (ReadinessCheck::Runner, true) => {
            t!("agents-ready-runner-ok", capability : arg(item, "capability")).to_string()
        }
        (ReadinessCheck::Runner, false) => {
            t!("agents-ready-runner-ko", capability : arg(item, "capability")).to_string()
        }
        (ReadinessCheck::Llm, true) => t!("agents-ready-llm-ok").to_string(),
        (ReadinessCheck::Llm, false) => t!("agents-ready-llm-ko").to_string(),
    }
}

/// The checks of `agent`, reloaded after each fix; `ready` says whether all hold.
#[component]
pub(super) fn ReadinessList(
    agent: Agent,
    ready: Signal<Option<bool>>,
    on_runners: Callback<()>,
    on_environments: Callback<()>,
) -> Element {
    let mut ready = ready;
    let mut generation = use_signal(|| 0u32);
    let id = agent.id.clone();
    let checks = use_resource(move || {
        let id = id.clone();
        let _ = generation();
        async move { api::hosted_agents::readiness(&id).await }
    });
    use_effect(move || {
        let value = match &*checks.read() {
            Some(Ok(r)) => Some(r.ready()),
            _ => None,
        };
        ready.set(value);
    });
    let items = match &*checks.read() {
        None => {
            return rsx! {
                p { class: "text-sm text-slate", {t!("agents-ready-loading")} }
            };
        }
        Some(Err(e)) => {
            return rsx! {
                p { class: "text-sm text-alarm", {crate::api::error_i18n::localize(e)} }
            };
        }
        Some(Ok(AgentReadiness { items })) => items.clone(),
    };
    let reload = Callback::new(move |_: ()| generation.with_mut(|g| *g += 1));
    rsx! {
        ul { class: "divide-y divide-line border-y border-line",
            for item in items {
                li {
                    key: "{item.check:?}",
                    class: "flex items-start gap-3 py-3",
                    // StateMark does not wrap: the same marks, before a sentence that does.
                    span {
                        class:
                        if item.ok {
                            "mt-1.5 h-2 w-2 shrink-0 rounded-full bg-ok"
                        } else {
                            "mt-1.5 h-2 w-2 shrink-0 rotate-45 bg-warn"
                        },
                        aria_hidden: "true",
                    }
                    // The fix goes under its sentence: a long name never squeezes either.
                    div { class: "flex-1 min-w-0 space-y-2",
                        p { class:
                            if item.ok {
                                "text-sm text-ink break-words"
                            } else {
                                "text-sm text-warn-text font-medium break-words"
                            },
                            {sentence(&item)}
                        }
                        if !item.ok {
                            Fix {
                                item: item.clone(),
                                agent: agent.clone(),
                                reload,
                                on_runners,
                                on_environments,
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The fix of a missing check, in place when the user holds the right, else who does it.
#[component]
fn Fix(
    item: ReadinessItem,
    agent: Agent,
    reload: Callback<()>,
    on_runners: Callback<()>,
    on_environments: Callback<()>,
) -> Element {
    match item.check {
        ReadinessCheck::Environment if access::can("agents:write") => rsx! {
            AssignEnvironment { agent, reload }
        },
        ReadinessCheck::ActiveBuild
            if item.args.contains_key("ready_build_id") && access::can("environments:build") =>
        {
            let env = arg(&item, "environment_id");
            let build = arg(&item, "ready_build_id");
            let version: i32 = arg(&item, "environment_version").parse().unwrap_or(0);
            let n = arg(&item, "ready_build_number");
            rsx! {
                button {
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| {
                        let (env, build) = (env.clone(), build.clone());
                        spawn(async move {
                            let input = EnvironmentActivate {
                                expected_version: version,
                            };
                            match api::hosted_agents::activate_build(&env, &build, &input).await {
                                Ok(_) => {
                                    toasts::info(t!("agents-env-activated").to_string());
                                    reload.call(());
                                }
                                Err(e) => toasts::error(e),
                            }
                        });
                    },
                    {t!("agents-ready-activate", v : n.clone())}
                }
            }
        }
        ReadinessCheck::ActiveBuild | ReadinessCheck::Scan => rsx! {
            button {
                class: BTN_SECONDARY_SM,
                onclick: move |_| on_environments.call(()),
                {t!("agents-tab-environments")}
            }
        },
        ReadinessCheck::Runner if access::can("runners:manage") => rsx! {
            button {
                class: BTN_SECONDARY_SM,
                onclick: move |_| on_runners.call(()),
                {t!("agents-tab-runners")}
            }
        },
        _ => rsx! {
            span { class: "text-xs text-slate", {t!("agents-ready-admin")} }
        },
    }
}

/// Picks an environment and saves it on the record, on the version that was read.
#[component]
fn AssignEnvironment(agent: Agent, reload: Callback<()>) -> Element {
    let mut picked = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let environments =
        use_resource(move || async move { api::hosted_agents::environments("", "").await });
    let options: Vec<(String, String)> = match &*environments.value().read() {
        Some(Ok(p)) => p
            .results
            .iter()
            .map(|e| (e.id.clone(), e.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let assign = move |_| {
        let mut spec = agent.spec.clone();
        spec.environment_id = Some(picked());
        let input = AgentUpdate {
            expected_version: agent.version,
            description: None,
            spec,
        };
        let id = agent.id.clone();
        busy.set(true);
        spawn(async move {
            let result = api::ai_instructions::update_agent(&id, &input).await;
            busy.set(false);
            match result {
                Ok(_) => reload.call(()),
                Err(e) if e.status == Some(409) => {
                    toasts::error(t!("agents-edit-conflict").to_string())
                }
                Err(e) => toasts::error(e),
            }
        });
    };
    rsx! {
        div { class: "flex flex-wrap items-center gap-2",
            select {
                class: INPUT.replacen("w-full", "w-auto max-w-full", 1),
                aria_label: t!("agents-field-environment").to_string(),
                onchange: move |e| picked.set(e.value()),
                option { value: "", {t!("agents-field-environment-pick")} }
                for (id, name) in options {
                    option { key: "{id}", value: "{id}", {name} }
                }
            }
            button {
                class: BTN_SECONDARY_SM,
                disabled: picked().is_empty() || busy(),
                onclick: assign,
                {t!("agents-ready-assign")}
            }
        }
    }
}
