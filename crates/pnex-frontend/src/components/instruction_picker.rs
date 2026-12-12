//! Choice of a prompt or a skill of the org and the values of a prompt's parameters
//! (ai-instructions.md D1174, D1178): the AI text node, the assistant, the pins of an agent
//! and the test of a version share it.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ai_instructions::{Instruction, InstructionKind};
use pnex_core::named_query::{NamedParam, ParamKind};

use crate::components::ui::{FIELD_LABEL, INPUT};

/// The prompts or the skills of the org (none without the right to read them).
pub fn use_instructions(kind: InstructionKind) -> Vec<Instruction> {
    let list = use_resource(move || async move {
        if !crate::state::access::can("instructions:read") {
            return None;
        }
        crate::api::ai_instructions::list(kind, 200, 0, "", "")
            .await
            .ok()
    });
    let rows = list.value().read().clone().flatten();
    rows.map(|p| p.results).unwrap_or_default()
}

/// Options of a prompt or skill select. Stored by name, which never changes; a name no
/// longer in the org stays shown, the call fails. A draft alone cannot be chosen.
#[component]
pub fn InstructionOptions(list: Vec<Instruction>, current: String, missing: String) -> Element {
    let gone = !current.is_empty() && !list.iter().any(|s| s.name == current);
    rsx! {
        for s in list {
            option {
                key: "{s.id}",
                value: "{s.name}",
                selected: current == s.name,
                disabled: s.active_number.is_none(),
                "{s.name}"
            }
        }
        if gone {
            option { value: "{current}", selected: true, {missing} }
        }
    }
}

/// The parameters of the active version of `chosen`: the one a call reads, not a newer draft.
pub fn use_active_params(chosen: Option<Instruction>) -> Option<Vec<NamedParam>> {
    let params = use_resource(use_reactive((&chosen,), |(chosen,)| async move {
        let chosen = chosen?;
        let versions = crate::api::ai_instructions::versions(&chosen.id)
            .await
            .ok()?;
        versions
            .results
            .into_iter()
            .find(|v| Some(v.number) == chosen.active_number)
            .map(|v| v.params)
    }));
    let read = params.value().read().clone();
    read.flatten()
}

/// One field per parameter of a prompt, its value as text (the server checks the type).
#[component]
pub fn ParamValues(
    params: Vec<NamedParam>,
    values: Signal<serde_json::Map<String, serde_json::Value>>,
) -> Element {
    rsx! {
        for p in params {
            div { key: "{p.name}",
                label { r#for: "param-{p.name}", class: FIELD_LABEL,
                    span { class: "font-mono [overflow-wrap:anywhere]", {p.name.clone()} }
                    if p.optional {
                        span { class: "ml-1 font-normal text-slate", {t!("prompts-param-optional")} }
                    }
                }
                {
                    let name = p.name.clone();
                    let mut set = move |v: String| {
                        if v.is_empty() {
                            values.write().remove(&name);
                        } else {
                            values.write().insert(name.clone(), v.into());
                        }
                    };
                    let current = values
                        .read()
                        .get(&p.name)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    if p.kind == ParamKind::Choice {
                        rsx! {
                            select { id: "param-{p.name}", class: INPUT, onchange: move |e| set(e.value()),
                                option { value: "", selected: current.is_empty(), {t!("prompts-param-pick")} }
                                for v in p.values.clone() {
                                    option { key: "{v}", value: "{v}", selected: current == v, {v.clone()} }
                                }
                            }
                        }
                    } else {
                        rsx! {
                            input {
                                id: "param-{p.name}",
                                class: INPUT,
                                r#type: if p.kind == ParamKind::Date { "date" } else { "text" },
                                value: "{current}",
                                oninput: move |e| set(e.value()),
                            }
                        }
                    }
                }
                if !p.description.is_empty() {
                    p { class: "text-xs text-slate mt-1", {p.description.clone()} }
                }
            }
        }
    }
}

/// Whether every required parameter has a value.
pub fn values_given(
    params: &[NamedParam],
    values: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    params
        .iter()
        .all(|p| p.optional || values.contains_key(&p.name))
}
