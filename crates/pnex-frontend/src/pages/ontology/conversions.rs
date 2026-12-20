//! What becomes of the stored values a new type version refuses (ontology.md D1437): one
//! choice per property the server named, sent back with the same definition.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::conversion::{BreakReason, Breaking, Conversion, ConversionOp};
use pnex_core::ontology::PropertyDef;
use serde_json::{Map, Value};

use crate::app::Route;
use crate::components::crud::layout::PRIMARY_BTN;
use crate::components::modal::{Modal, MODAL_FOOTER};
use crate::components::ontology::property_input::PropertyInput;
use crate::components::ui::{BTN_SECONDARY, FIELD_LABEL, INPUT};

/// The refusals a 409 `ontology-type-breaking` carries.
pub(super) fn breaking_of(e: &crate::api::error::ApiError) -> Option<Vec<Breaking>> {
    if e.code.as_deref() != Some(pnex_core::err_codes::ONTOLOGY_TYPE_BREAKING) {
        return None;
    }
    serde_json::from_value(e.args.as_ref()?.get("breaking")?.clone()).ok()
}

/// The choice of one row: `cast`, `drop`, `fill`, or `move:<property>`.
fn conversion(b: &Breaking, choice: &str, filled: &Map<String, Value>) -> Option<Conversion> {
    let (op, to) = match choice.split_once(':') {
        Some(("move", to)) => (ConversionOp::Move, Some(to.to_string())),
        _ => match choice {
            "cast" => (ConversionOp::Cast, None),
            "drop" => (ConversionOp::Drop, None),
            "fill" => (ConversionOp::Fill, None),
            _ => return None,
        },
    };
    let value = match op {
        ConversionOp::Fill => Some(filled.get(&b.property).filter(|v| !v.is_null())?.clone()),
        _ => None,
    };
    Some(Conversion {
        property: b.property.clone(),
        op,
        to,
        value,
    })
}

#[component]
pub(super) fn ConversionDialog(
    breaking: Vec<Breaking>,
    /// Properties of the definition being saved.
    properties: Vec<PropertyDef>,
    busy: bool,
    on_close: Callback<()>,
    on_convert: Callback<Vec<Conversion>>,
) -> Element {
    let mut choices = use_signal(std::collections::BTreeMap::<String, String>::new);
    let filled = use_signal(Map::<String, Value>::new);
    let chosen: Vec<Option<Conversion>> = breaking
        .iter()
        .filter(|b| b.reason != BreakReason::Occupied)
        .map(|b| {
            let choice = match b.reason {
                BreakReason::Missing => "fill".to_string(),
                _ => choices.read().get(&b.property).cloned().unwrap_or_default(),
            };
            conversion(b, &choice, &filled.read())
        })
        .collect();
    let ready = chosen.iter().all(Option::is_some);
    rsx! {
        Modal {
            title: t!("onto-convert-title").to_string(),
            max_width: "sm:max-w-xl",
            on_close,
            div { class: "space-y-4", "data-testid": "onto-convert",
                p { class: "text-sm text-gray-600", {t!("onto-convert-intro")} }
                for b in breaking.clone() {
                    {
                        let key = b.property.clone();
                        let target = properties.iter().find(|p| p.key == b.property).cloned();
                        let current = choices.read().get(&b.property).cloned().unwrap_or_default();
                        let reason = match b.reason {
                            BreakReason::Removed => t!("onto-convert-removed", count : b.count),
                            BreakReason::Missing => t!("onto-convert-missing", count : b.count),
                            BreakReason::Occupied => t!("onto-convert-occupied", count : b.count),
                            _ => t!("onto-convert-invalid", count : b.count),
                        };
                        rsx! {
                            div {
                                key: "{b.property}-{b.reason:?}",
                                class: "space-y-2 rounded-lg border border-line p-3",
                                "data-convert": "{b.property}",
                                p { class: "text-sm text-gray-900",
                                    code { "{b.property}" }
                                    " · {reason}"
                                }
                                p { class: "flex flex-wrap gap-3 text-xs",
                                    for (i, id) in b.examples.iter().filter(|id| !id.is_empty()).cloned().enumerate() {
                                        Link {
                                            key: "{id}",
                                            class: "text-signal underline",
                                            new_tab: true,
                                            to: Route::OntologyObject { id },
                                            {t!("onto-convert-example", number : i + 1)}
                                        }
                                    }
                                }
                                if let Some(d) = target.clone().filter(|_| b.reason == BreakReason::Missing) {
                                    PropertyInput { def: d, doc: filled }
                                }
                                if matches!(b.reason, BreakReason::Removed | BreakReason::Invalid) {
                                    label { class: FIELD_LABEL, r#for: "convert-{b.property}", {t!("onto-convert-choice")} }
                                    select {
                                        id: "convert-{b.property}",
                                        class: INPUT,
                                        onchange: move |e| {
                                            choices.write().insert(key.clone(), e.value());
                                        },
                                        option { value: "", selected: current.is_empty(), {t!("onto-convert-pick")} }
                                        if target.is_some() {
                                            option { value: "cast", selected: current == "cast", {t!("onto-convert-cast")} }
                                        }
                                        for p in properties.iter().filter(|p| p.key != b.property && !p.kind.is_temporal()) {
                                            option {
                                                key: "{p.key}",
                                                value: "move:{p.key}",
                                                selected: current == format!("move:{}", p.key),
                                                {t!("onto-convert-move", property : p.key.clone())}
                                            }
                                        }
                                        option { value: "drop", selected: current == "drop", {t!("onto-convert-drop")} }
                                    }
                                }
                            }
                        }
                    }
                }
                p { class: "text-xs text-gray-500", {t!("onto-convert-history")} }
                div { class: MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: PRIMARY_BTN,
                        r#type: "button",
                        "data-testid": "onto-convert-save",
                        disabled: busy || !ready,
                        onclick: move |_| on_convert.call(chosen.iter().flatten().cloned().collect()),
                        {t!("onto-convert-save")}
                    }
                }
            }
        }
    }
}
