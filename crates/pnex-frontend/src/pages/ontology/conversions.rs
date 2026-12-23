//! What becomes of the stored values a new type version refuses (ontology-evolution.md D1437): one
//! choice per property the server named, sent back with the same definition.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::conversion::{BreakReason, Breaking, Conversion, ConversionOp};
use pnex_core::ontology::{PropertyDef, PropertyKind};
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

/// What the person typed beside the choices, by property.
#[derive(Default, Clone, PartialEq)]
struct Typed {
    factor: std::collections::BTreeMap<String, String>,
    offset: std::collections::BTreeMap<String, String>,
    /// (property, old value) → new value.
    renames: std::collections::BTreeMap<(String, String), String>,
}

impl Typed {
    /// Factor and offset of a unit change; an empty offset is 0.
    fn scale(&self, key: &str) -> Option<(f64, f64)> {
        let read = |s: &str| s.trim().replace(',', ".").parse::<f64>().ok();
        let factor = read(self.factor.get(key)?)?;
        let offset = match self.offset.get(key).map(|s| s.trim()) {
            None | Some("") => 0.0,
            Some(s) => read(s)?,
        };
        (factor != 0.0 && factor.is_finite() && offset.is_finite()).then_some((factor, offset))
    }
}

fn find<'a>(defs: &'a [PropertyDef], key: &str) -> Option<&'a PropertyDef> {
    defs.iter().find(|d| d.key == key)
}

fn unit_of(d: Option<&PropertyDef>) -> Option<String> {
    match d.map(|d| &d.kind) {
        Some(PropertyKind::Number { unit, .. }) => unit.clone(),
        _ => None,
    }
}

/// The values a list loses, and those it accepts now; empty when it is not a list.
fn lost_values(old: Option<&PropertyDef>, new: Option<&PropertyDef>) -> (Vec<String>, Vec<String>) {
    match (old.map(|d| &d.kind), new.map(|d| &d.kind)) {
        (Some(PropertyKind::Enum { values: old }), Some(PropertyKind::Enum { values: new })) => (
            old.iter().filter(|v| !new.contains(v)).cloned().collect(),
            new.clone(),
        ),
        _ => Default::default(),
    }
}

/// The choice of one row: `cast`, `drop`, `fill`, `map`, `scale`, `keep`, or
/// `move:<property>`.
fn conversion(
    b: &Breaking,
    choice: &str,
    filled: &Map<String, Value>,
    typed: &Typed,
    stored: &[PropertyDef],
    properties: &[PropertyDef],
) -> Option<Conversion> {
    let (op, to) = match choice.split_once(':') {
        Some(("move", to)) => (ConversionOp::Move, Some(to.to_string())),
        _ => match choice {
            "cast" => (ConversionOp::Cast, None),
            "drop" => (ConversionOp::Drop, None),
            "fill" => (ConversionOp::Fill, None),
            "map" => (ConversionOp::Map, None),
            "scale" => (ConversionOp::Scale, None),
            "keep" => (ConversionOp::Keep, None),
            _ => return None,
        },
    };
    let value = match op {
        ConversionOp::Fill => Some(filled.get(&b.property).filter(|v| !v.is_null())?.clone()),
        _ => None,
    };
    let old = find(stored, &b.property);
    let values = match op {
        ConversionOp::Map => {
            let (lost, _) = lost_values(old, find(properties, &b.property));
            let renamed = lost.into_iter().map(|v| {
                let new = typed.renames.get(&(b.property.clone(), v.clone()))?;
                (!new.is_empty()).then(|| (v, new.clone()))
            });
            Some(renamed.collect::<Option<_>>()?)
        }
        _ => None,
    };
    let scale = match op {
        ConversionOp::Scale => Some(typed.scale(&b.property)?),
        _ => None,
    };
    Some(Conversion {
        property: b.property.clone(),
        from: unit_of(old).filter(|_| matches!(op, ConversionOp::Scale | ConversionOp::Keep)),
        op,
        to,
        value,
        values,
        factor: scale.map(|(f, _)| f),
        offset: scale.map(|(_, o)| o),
        // shortcut: the form wraps a value in a list of one; cutting a text needs the API or a pack.
        separator: None,
    })
}

pub(crate) fn reason_text(b: &Breaking, unit: &str) -> String {
    let count = b.count;
    match b.reason {
        BreakReason::Unit => t!("onto-convert-unit", count: count, unit: unit),
        BreakReason::Removed => t!("onto-convert-removed", count: count),
        BreakReason::Missing => t!("onto-convert-missing", count: count),
        BreakReason::Occupied => t!("onto-convert-occupied", count: count),
        _ => t!("onto-convert-invalid", count: count),
    }
    .to_string()
}

/// 10 `from` in the new unit, with no trailing zero.
fn ten(scale: (f64, f64)) -> String {
    let s = format!("{:.6}", 10.0 * scale.0 + scale.1);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Factor and offset of a unit change, with what 10 becomes.
#[component]
fn UnitFields(property: String, from: String, to: String, mut typed: Signal<Typed>) -> Element {
    let shown = typed.read().scale(&property).map(ten);
    let (factor, offset) = (property.clone(), property.clone());
    rsx! {
        div { class: "grid grid-cols-2 gap-3",
            div {
                label { class: FIELD_LABEL, r#for: "convert-{property}-factor",
                    {t!("onto-convert-factor")}
                }
                input {
                    id: "convert-{property}-factor",
                    class: INPUT,
                    inputmode: "decimal",
                    oninput: move |e| {
                        typed.write().factor.insert(factor.clone(), e.value());
                    },
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "convert-{property}-offset",
                    {t!("onto-convert-offset")}
                }
                input {
                    id: "convert-{property}-offset",
                    class: INPUT,
                    inputmode: "decimal",
                    oninput: move |e| {
                        typed.write().offset.insert(offset.clone(), e.value());
                    },
                }
            }
        }
        p { role: "status", class: "text-xs text-gray-600",
            if let Some(result) = shown {
                {t!("onto-convert-scale-example", from : from, result : result, unit : to)}
            }
        }
    }
}

/// The new name of each value the list loses.
#[component]
fn RenameFields(
    property: String,
    lost: Vec<String>,
    accepted: Vec<String>,
    typed: Signal<Typed>,
) -> Element {
    rsx! {
        for v in lost {
            RenameField {
                key: "{v}",
                property: property.clone(),
                value: v,
                accepted: accepted.clone(),
                typed,
            }
        }
    }
}

#[component]
fn RenameField(
    property: String,
    value: String,
    accepted: Vec<String>,
    mut typed: Signal<Typed>,
) -> Element {
    let id = format!("convert-{property}-{value}");
    let row = (property, value.clone());
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "{id}", {t!("onto-convert-map-value", value : value)} }
            select {
                id: "{id}",
                class: INPUT,
                onchange: move |e| {
                    typed.write().renames.insert(row.clone(), e.value());
                },
                option { value: "", {t!("onto-convert-pick")} }
                for a in accepted {
                    option { key: "{a}", value: "{a}", "{a}" }
                }
            }
        }
    }
}

#[component]
pub(crate) fn ConversionDialog(
    breaking: Vec<Breaking>,
    /// Properties the stored values follow.
    stored: Vec<PropertyDef>,
    /// Properties of the definition being saved.
    properties: Vec<PropertyDef>,
    busy: bool,
    on_close: Callback<()>,
    on_convert: Callback<Vec<Conversion>>,
) -> Element {
    let mut choices = use_signal(std::collections::BTreeMap::<String, String>::new);
    let filled = use_signal(Map::<String, Value>::new);
    let typed = use_signal(Typed::default);
    let chosen: Vec<Option<Conversion>> = breaking
        .iter()
        .filter(|b| b.reason != BreakReason::Occupied)
        .map(|b| {
            let choice = match b.reason {
                BreakReason::Missing => "fill".to_string(),
                _ => choices.read().get(&b.property).cloned().unwrap_or_default(),
            };
            conversion(
                b,
                &choice,
                &filled.read(),
                &typed.read(),
                &stored,
                &properties,
            )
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
                        let (lost, accepted) = lost_values(find(&stored, &b.property), target.as_ref());
                        let from = unit_of(find(&stored, &b.property)).unwrap_or_default();
                        let unit = unit_of(target.as_ref()).unwrap_or_default();
                        let reason = reason_text(&b, &from);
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
                                if matches!(b.reason, BreakReason::Removed | BreakReason::Invalid | BreakReason::Unit) {
                                    label { class: FIELD_LABEL, r#for: "convert-{b.property}", {t!("onto-convert-choice")} }
                                    select {
                                        id: "convert-{b.property}",
                                        class: INPUT,
                                        onchange: move |e| {
                                            choices.write().insert(key.clone(), e.value());
                                        },
                                        option { value: "", selected: current.is_empty(), {t!("onto-convert-pick")} }
                                        if b.reason == BreakReason::Unit {
                                            option { value: "scale", selected: current == "scale", {t!("onto-convert-scale")} }
                                            option { value: "keep", selected: current == "keep",
                                                {t!("onto-convert-keep", unit : from.clone())}
                                            }
                                        } else {
                                            if !lost.is_empty() && !accepted.is_empty() {
                                                option { value: "map", selected: current == "map", {t!("onto-convert-map")} }
                                            }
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
                                if current == "scale" {
                                    UnitFields {
                                        property: b.property.clone(),
                                        from,
                                        to: unit,
                                        typed,
                                    }
                                }
                                if current == "map" {
                                    RenameFields {
                                        property: b.property.clone(),
                                        lost,
                                        accepted,
                                        typed,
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
