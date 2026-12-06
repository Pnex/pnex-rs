//! Annotation item inspector (D59) — target type (the `kind` follows),
//! device via the `ResourcePicker` Device tab, gpio for a pin target,
//! text for a note, label, colour, deletion.
//! Dioxus closures style: one local clone named per closure.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{
    AnnotationTarget, ANNOTATION_KIND_CONTROL, ANNOTATION_KIND_DEVICE, ANNOTATION_KIND_PIN,
    ANNOTATION_KIND_READING, ANNOTATION_KIND_STATUS,
};

use crate::components::annotation_editor::state::{
    set_item_color, set_item_label, set_item_target, AnnotationEditorCx,
};
use crate::components::annotation_editor::surface_targets::{
    ControlTargetEditor, ReadingTargetEditor,
};
use crate::components::resource_picker::{PickerTab, ResourcePick, ResourcePicker};
use crate::components::ui::FIELD_LABEL;

/// Default target of a new type (the useful slug/gpio are carried over).
fn target_for_kind(new_kind: &str, current: &AnnotationTarget) -> AnnotationTarget {
    let slug = current_slug(current);
    let gpio = match current {
        AnnotationTarget::Pin { pin_gpio, .. } => *pin_gpio,
        _ => 4,
    };
    match new_kind {
        ANNOTATION_KIND_PIN => AnnotationTarget::Pin {
            device_id: slug.unwrap_or_default(),
            pin_gpio: gpio,
        },
        ANNOTATION_KIND_STATUS => AnnotationTarget::Status {
            device_id: slug.unwrap_or_default(),
        },
        ANNOTATION_KIND_DEVICE => AnnotationTarget::Device {
            device_id: slug.unwrap_or_default(),
        },
        // Own control, provisioned by the server at save (D131); the kind
        // and an optional link to an existing control are set below.
        ANNOTATION_KIND_CONTROL => AnnotationTarget::Control {
            control_id: uuid::Uuid::nil(),
            kind: Some(pnex_core::ui_control::ControlKind::Switch),
        },
        ANNOTATION_KIND_READING => AnnotationTarget::Reading {
            source: Box::new(pnex_core::SourceRef {
                object_property: None,
                objects: None,
                role: "primary".into(),
                metric: String::new(),
                device_id: slug.unwrap_or_default(),
                window: "1h".into(),
                memory: None,
                labels: Default::default(),
            }),
            display: None,
            min: None,
            max: None,
        },
        _ => AnnotationTarget::Note {
            text: String::new(),
        },
    }
}

fn current_slug(target: &AnnotationTarget) -> Option<String> {
    match target {
        AnnotationTarget::Device { device_id }
        | AnnotationTarget::Pin { device_id, .. }
        | AnnotationTarget::Status { device_id } => Some(device_id.clone()),
        AnnotationTarget::Note { .. }
        | AnnotationTarget::Control { .. }
        | AnnotationTarget::Reading { .. } => None,
    }
}

fn kind_of(target: &AnnotationTarget) -> &'static str {
    crate::components::annotation_editor::state::target_kind(target)
}

/// Inspection panel of the selected item (nothing rendered if none).
#[component]
pub fn AnnotationInspector(cx: AnnotationEditorCx, can_write: bool) -> Element {
    let item_id = cx.selected.cloned();
    let Some(item_id) = item_id else {
        return rsx! {};
    };
    let doc = cx.doc.cloned();
    let Some(item) = doc.items.iter().find(|it| it.id == item_id).cloned() else {
        return rsx! {};
    };
    let mut picker_open = use_signal(|| false);
    let kind_now = kind_of(&item.target).to_string();
    let color_now = item.color.clone().unwrap_or_else(|| "#2563eb".to_string());
    let _ = can_write;

    let pos = match &item.geometry {
        pnex_core::AnnotationGeometry::Equirect { yaw, pitch } => {
            format!("yaw {:.1} / pitch {:.1}", yaw, pitch)
        }
        pnex_core::AnnotationGeometry::Flat { x, y } => {
            format!("x {:.0}% / y {:.0}%", x * 100.0, y * 100.0)
        }
        pnex_core::AnnotationGeometry::Splat { x, y, z } => {
            format!("x {:.2} / y {:.2} / z {:.2}", x, y, z)
        }
    };
    let slug_now =
        current_slug(&item.target).unwrap_or_else(|| t!("annot-inspector-none").to_string());
    let gpio_now = match &item.target {
        AnnotationTarget::Pin { pin_gpio, .. } => *pin_gpio,
        _ => 0,
    };
    let note_now = match &item.target {
        AnnotationTarget::Note { text } => text.clone(),
        _ => String::new(),
    };

    // One clone named per closure (dioxus closures style: two `move`
    // closures cannot share the same String).
    let kind_target = item.target.clone();
    let id_del = item.id.clone();
    let id_kind = item.id.clone();
    let id_gpio = item.id.clone();
    let id_note = item.id.clone();
    let id_label = item.id.clone();
    let id_color = item.id.clone();
    let id_color_reset = item.id.clone();
    let id_picker = item.id.clone();

    rsx! {
        div { class: "border-t border-gray-200 p-3 space-y-3 bg-gray-50",
            div { class: "flex items-center justify-between",
                span { class: "text-xs font-semibold text-gray-500", {t!("annot-inspector-title")} }
                button {
                    class: "text-xs text-red-600 hover:text-red-700 font-medium",
                    onclick: move |_| {
                        let id = id_del.clone();
                        cx.update_doc(move |doc| crate::components::annotation_editor::state::remove_item(
                            doc,
                            &id,
                        ));
                        cx.selected.set(None);
                    },
                    {t!("annot-inspector-delete")}
                }
            }
            label { class: FIELD_LABEL,
                {t!("annot-inspector-kind")}
                select {
                    class: "mt-1 w-full rounded-lg border-gray-300 text-sm",
                    value: "{kind_now}",
                    onchange: move |e| {
                        let target = target_for_kind(&e.value(), &kind_target);
                        let id = id_kind.clone();
                        cx.update_doc(move |doc| set_item_target(doc, &id, target));
                    },
                    option { value: "note", {t!("annot-kind-note")} }
                    option { value: "device", {t!("annot-kind-device")} }
                    option { value: "pin", {t!("annot-kind-pin")} }
                    option { value: "status", {t!("annot-kind-status")} }
                    option { value: "control", {t!("annot-kind-control")} }
                    option { value: "reading", {t!("annot-kind-reading")} }
                }
            }
            if let AnnotationTarget::Control { control_id, kind } = item.target.clone() {
                ControlTargetEditor {
                    key: "{item.id}",
                    cx,
                    item_id: item.id.clone(),
                    current: control_id,
                    kind,
                }
            }
            if let AnnotationTarget::Reading { source, display, min, max } = item.target.clone() {
                ReadingTargetEditor {
                    key: "{item.id}",
                    cx,
                    item_id: item.id.clone(),
                    source: *source,
                    display,
                    min,
                    max,
                }
            }
            if matches!(kind_now.as_str(), "device" | "pin" | "status") {
                div { class: "text-xs text-gray-600",
                    {t!("annot-inspector-target")}
                    span { class: "ml-1 font-mono text-gray-900", "{slug_now}" }
                    button {
                        class: "ml-2 px-2 py-0.5 text-xs text-signal-700 bg-signal-50 border border-signal-200 rounded-lg hover:bg-signal-100",
                        onclick: move |_| picker_open.set(true),
                        {t!("annot-inspector-pick")}
                    }
                    if matches!(item.target, AnnotationTarget::Pin { .. }) {
                        div { class: "mt-2 flex items-center gap-2",
                            label {
                                r#for: "inspector-field-1",
                                class: "text-xs text-gray-500",
                                {t!("annot-inspector-gpio")}
                            }
                            input {
                                id: "inspector-field-1",
                                class: "w-20 rounded-lg border-gray-300 text-sm",
                                r#type: "number",
                                min: "0",
                                value: "{gpio_now}",
                                onchange: move |e| {
                                    if let Ok(gpio) = e.value().parse::<u32>() {
                                        let id = id_gpio.clone();
                                        cx.update_doc(move |doc| {
                                            if let Some(it) = doc.items.iter_mut().find(|it| it.id == id) {
                                                if let AnnotationTarget::Pin { pin_gpio, .. } = &mut it.target {
                                                    *pin_gpio = gpio;
                                                }
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
            }
            if kind_now == "note" {
                label { class: FIELD_LABEL,
                    {t!("annot-inspector-text")}
                    textarea {
                        class: "mt-1 w-full rounded-lg border-gray-300 text-sm",
                        value: "{note_now}",
                        oninput: move |e| {
                            let text = e.value();
                            let id = id_note.clone();
                            cx.update_doc(move |doc| {
                                if let Some(it) = doc.items.iter_mut().find(|it| it.id == id) {
                                    if let AnnotationTarget::Note { text: t } = &mut it.target {
                                        *t = text;
                                    }
                                }
                            });
                        },
                    }
                }
            }

            // Label
            label { class: FIELD_LABEL,
                {t!("annot-inspector-label")}
                input {
                    class: "mt-1 w-full rounded-lg border-gray-300 text-sm",
                    value: "{item.label}",
                    oninput: move |e| {
                        let label = e.value();
                        let id = id_label.clone();
                        cx.update_doc(move |doc| set_item_label(doc, &id, label));
                    },
                }
            }
            // Colour
            div { class: "flex items-center gap-3",
                label {
                    r#for: "inspector-field-2",
                    class: "text-xs font-medium text-gray-600",
                    {t!("annot-inspector-color")}
                }
                input {
                    id: "inspector-field-2",
                    r#type: "color",
                    class: "h-7 w-10 rounded-md border border-gray-300",
                    value: "{color_now}",
                    onchange: move |e| {
                        let color = e.value();
                        let id = id_color.clone();
                        cx.update_doc(move |doc| set_item_color(doc, &id, Some(color)));
                    },
                }
                button {
                    class: "text-xs text-gray-500 hover:text-gray-700",
                    onclick: move |_| {
                        let id = id_color_reset.clone();
                        cx.update_doc(move |doc| set_item_color(doc, &id, None));
                    },
                    {t!("annot-inspector-color-reset")}
                }
            }
            // Position (read-only — adjusted by pano click/drag)
            div { class: "text-xs text-gray-500 font-mono", "{pos}" }
        }
        // Picker device (modal)
        if picker_open() {
            ResourcePicker {
                initial_tab: PickerTab::Device,
                on_picked: move |pick: ResourcePick| {
                    picker_open.set(false);
                    if let ResourcePick::Device { slug } = pick {
                        let id = id_picker.clone();
                        cx.update_doc(move |doc| {
                            if let Some(it) = doc.items.iter_mut().find(|it| it.id == id) {
                                let new_target = match &it.target {
                                    AnnotationTarget::Pin { pin_gpio, .. } => {
                                        AnnotationTarget::Pin {
                                            device_id: slug.clone(),
                                            pin_gpio: *pin_gpio,
                                        }
                                    }
                                    AnnotationTarget::Status { .. } => {
                                        AnnotationTarget::Status {
                                            device_id: slug.clone(),
                                        }
                                    }
                                    _ => {
                                        AnnotationTarget::Device {
                                            device_id: slug.clone(),
                                        }
                                    }
                                };
                                it.target = new_target.clone();
                                it.kind = crate::components::annotation_editor::state::target_kind(
                                        &new_target,
                                    )
                                    .to_string();
                            }
                        });
                    }
                },
                on_close: move |_| picker_open.set(false),
            }
        }
    }
}
