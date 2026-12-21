//! The object a text names: its type, and the unique property or the outside system that
//! holds the text. One form for the flow node `case_detection` and a stream with rules.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::external::EXTERNAL_KEY_PREFIX;

use crate::api;
use crate::components::ui::{FIELD_LABEL, INPUT};

#[component]
pub fn ObjectKeyFields(
    /// Prefix of the ids and the test ids of the form.
    id: String,
    object_type: String,
    object_key: String,
    /// What the text is, as the label of the property.
    key_label: String,
    disabled: bool,
    /// The type and the key. Another type has no key yet.
    on_set: EventHandler<(String, String)>,
) -> Element {
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let all = types.read().clone().unwrap_or_default();
    let keys: Vec<String> = all
        .iter()
        .find(|t| t.def.key == object_type)
        .map(|t| {
            let unique = t.def.properties.iter().filter(|p| p.unique);
            unique.map(|p| p.key.clone()).collect()
        })
        .unwrap_or_default();
    let choices: Vec<(String, String)> = all
        .iter()
        .filter(|t| !t.def.native())
        .map(|t| (t.def.key.clone(), super::type_label(&t.def)))
        .collect();
    let system = object_key
        .strip_prefix(EXTERNAL_KEY_PREFIX)
        .map(str::to_string);
    let is_external = system.is_some();
    let (of_key, of_system) = (object_type.clone(), object_type.clone());
    rsx! {
        div { class: "space-y-3",
            div { class: "min-w-0",
                label { class: FIELD_LABEL, r#for: "{id}-type", {t!("flows-ontology-type")} }
                select {
                    id: "{id}-type",
                    class: INPUT,
                    "data-testid": "{id}-type",
                    disabled,
                    onchange: move |e| on_set.call((e.value(), String::new())),
                    option { value: "", selected: object_type.is_empty(), "—" }
                    for (k, label) in choices {
                        option {
                            key: "{k}",
                            value: "{k}",
                            selected: k == object_type,
                            "{label}"
                        }
                    }
                }
            }
            if !object_type.is_empty() {
                div { class: "min-w-0",
                    label { class: FIELD_LABEL, r#for: "{id}-key", "{key_label}" }
                    select {
                        id: "{id}-key",
                        class: INPUT,
                        "data-testid": "{id}-key",
                        disabled,
                        onchange: move |e| on_set.call((of_key.clone(), e.value())),
                        option { value: "", selected: object_key.is_empty(), "—" }
                        for k in keys {
                            option {
                                key: "{k}",
                                value: "{k}",
                                selected: k == object_key,
                                "{k}"
                            }
                        }
                        option { value: EXTERNAL_KEY_PREFIX, selected: is_external,
                            {t!("flows-object-upsert-key-external")}
                        }
                    }
                }
            }
            if let Some(system) = system {
                div { class: "min-w-0",
                    label { class: FIELD_LABEL, r#for: "{id}-system",
                        {t!("flows-object-upsert-system")}
                    }
                    input {
                        id: "{id}-system",
                        class: INPUT,
                        "data-testid": "{id}-system",
                        disabled,
                        value: "{system}",
                        onchange: move |e| {
                            let key = format!("{EXTERNAL_KEY_PREFIX}{}", e.value().trim());
                            on_set.call((of_system.clone(), key));
                        },
                    }
                }
            }
        }
    }
}
