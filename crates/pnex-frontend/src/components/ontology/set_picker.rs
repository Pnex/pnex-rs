//! Keeps the objects of an object set of the org (ontology-evolution.md D1441), beside a type and its
//! filters. Nothing is drawn while the org has no set to offer.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::object_set::ObjectSetView;

use crate::api;
use crate::components::ui::{FIELD_LABEL, INPUT};

/// Whether the set may hold objects of the type: what a set reaches by links is not told here.
fn fits(s: &ObjectSetView, type_key: &str) -> bool {
    !s.query.traverse.is_empty() || s.query.type_key.as_deref().is_none_or(|t| t == type_key)
}

#[component]
pub fn SetPicker(
    id: String,
    type_key: String,
    value: Option<String>,
    #[props(default)] disabled: bool,
    on_pick: EventHandler<Option<String>>,
) -> Element {
    let sets = use_resource(|| async { api::ontology::object_sets().await.unwrap_or_default() });
    let offered: Vec<(String, String)> = sets
        .read()
        .iter()
        .flatten()
        .filter(|s| fits(s, &type_key))
        .filter_map(|s| Some((s.key.clone()?, s.name.clone())))
        .collect();
    if offered.is_empty() && value.is_none() {
        return rsx! {};
    }
    // A deleted set stays readable: the reader sees what no longer works.
    let lost = value
        .clone()
        .filter(|v| sets.read().is_some() && !offered.iter().any(|(k, _)| k == v));
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "{id}", {t!("onto-set-pick")} }
            select {
                id: "{id}",
                class: INPUT,
                disabled,
                onchange: move |e| on_pick.call(Some(e.value()).filter(|v| !v.is_empty())),
                option { value: "", selected: value.is_none(), {t!("onto-set-pick-none")} }
                for (k, name) in offered {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: value.as_deref() == Some(k.as_str()),
                        "{name}"
                    }
                }
                if let Some(k) = lost {
                    option { value: "{k}", selected: true, {t!("onto-set-pick-lost", key : k.clone())} }
                }
            }
        }
    }
}
