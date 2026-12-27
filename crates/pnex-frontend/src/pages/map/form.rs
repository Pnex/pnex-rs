use super::*;
use crate::components::ui::{BTN_PRIMARY, BTN_SECONDARY};
use crate::components::ui::{FIELD_LABEL, INPUT};

// ───────────────────── POI form (create/edit) ───────────────────

/// D43: no more device `<select>` in this form — devices are
/// attached **deliberately** from the drawer ("Attached objects",
/// Device tab picker, confirmed move if they are already placed).
#[component]
pub(super) fn PoiFormModal(
    #[props(default)] initial: Option<viz::Poi>,
    coords: (f64, f64),
    /// Address picked in the address search (label + location prefill).
    #[props(default)]
    suggested: Option<pnex_core::geo::GeocodeResult>,
    on_saved: EventHandler<()>,
    on_close: EventHandler<()>,
) -> Element {
    let mut label = use_signal(|| {
        initial
            .as_ref()
            .map(|p| p.label.clone())
            .or_else(|| suggested.as_ref().map(|h| short_label(&h.label)))
            .unwrap_or_default()
    });
    let mut emoji = use_signal(|| {
        initial
            .as_ref()
            .map(|p| p.emoji.clone())
            .unwrap_or_else(|| "📍".to_string())
    });
    let mut detail = use_signal(|| {
        initial
            .as_ref()
            .and_then(|p| p.location_detail.clone())
            .or_else(|| suggested.as_ref().map(|h| h.label.clone()))
            .unwrap_or_default()
    });
    // New POI from a map click: prefill the location with the address of
    // the point (org reverse geocoder, geo-layers.md §3.4). Silent when no
    // provider is configured.
    let reverse_wanted = initial.is_none() && suggested.is_none();
    use_hook(move || {
        if reverse_wanted {
            spawn(async move {
                let mut detail = detail;
                if let Ok(hits) = crate::api::geo::reverse(coords.0, coords.1).await {
                    if let Some(hit) = hits.first() {
                        if detail.peek().is_empty() {
                            detail.set(hit.label.clone());
                        }
                    }
                }
            });
        }
    });
    let mut lat = use_signal(|| {
        initial
            .as_ref()
            .and_then(|p| p.latitude)
            .unwrap_or(coords.0)
            .to_string()
    });
    let mut lon = use_signal(|| {
        initial
            .as_ref()
            .and_then(|p| p.longitude)
            .unwrap_or(coords.1)
            .to_string()
    });
    let mut saving = use_signal(|| false);

    // Light copy (no double move of `initial` into the closures).
    let is_edit = initial.is_some();
    let edit_id = initial.as_ref().map(|p| p.id.clone());
    let revision = initial
        .as_ref()
        .map(|p| p.revision.clone())
        .unwrap_or_default();

    rsx! {
        Modal {
            title:
            if is_edit {
                t!("poi-edit-title").to_string()
            } else {
                t!("poi-add-title").to_string()
            },
            max_width: "max-w-md".to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "space-y-4",
                div {
                    label { r#for: "form-field-1", class: FIELD_LABEL, {t!("poi-field-label")} }
                    input {
                        id: "form-field-1",
                        class: "{INPUT} w-full",
                        value: "{label}",
                        oninput: move |e| label.set(e.value()),
                    }
                }
                div {
                    label {
                        id: "form-field-emoji-label",
                        r#for: "form-field-emoji",
                        class: "block text-sm font-medium text-gray-700 mb-1",
                        {t!("poi-field-emoji")}
                    }
                    div {
                        class: "flex flex-wrap gap-1 mb-1.5",
                        role: "group",
                        aria_labelledby: "form-field-emoji-label",
                        for e in PALETTE {
                            button {
                                class:
                                if emoji() == e {
                                    "w-9 h-9 text-xl rounded-lg border-2 border-signal-500 bg-signal-50"
                                } else {
                                    "w-9 h-9 text-xl rounded-lg border border-gray-200 hover:border-signal-300"
                                },
                                onclick: move |_| emoji.set(e.to_string()),
                                "{e}"
                            }
                        }
                    }
                    input {
                        id: "form-field-emoji",
                        class: "{INPUT} w-full",
                        placeholder: t!("poi-field-emoji"),
                        value: "{emoji}",
                        oninput: move |e| emoji.set(e.value()),
                    }
                }
                div {
                    label { r#for: "form-field-2", class: FIELD_LABEL, {t!("poi-field-location")} }
                    input {
                        id: "form-field-2",
                        class: "{INPUT} w-full",
                        placeholder: t!("poi-field-location-hint"),
                        value: "{detail}",
                        oninput: move |e| detail.set(e.value()),
                    }
                }
                div { class: "grid grid-cols-2 gap-3",
                    div {
                        label { r#for: "form-field-3", class: FIELD_LABEL, {t!("poi-field-lat")} }
                        input {
                            id: "form-field-3",
                            class: "{INPUT} w-full",
                            value: "{lat}",
                            oninput: move |e| lat.set(e.value()),
                        }
                    }
                    div {
                        label { r#for: "form-field-4", class: FIELD_LABEL, {t!("poi-field-lon")} }
                        input {
                            id: "form-field-4",
                            class: "{INPUT} w-full",
                            value: "{lon}",
                            oninput: move |e| lon.set(e.value()),
                        }
                    }
                }
                div { class: crate::components::modal::MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: BTN_PRIMARY,
                        disabled: saving(),
                        onclick: move |_| {
                            // Client guard: numeric coords required.
                            let (Some(lat_v), Some(lon_v)) = (
                                lat().trim().parse::<f64>().ok(),
                                lon().trim().parse::<f64>().ok(),
                            ) else {
                                toasts::error(t!("poi-coords-invalid").to_string());
                                return;
                            };
                            let body = serde_json::json!(
                                { "label" : label(), "emoji" : emoji(), "location_detail" : detail(),
                                "latitude" : lat_v, "longitude" : lon_v, }
                            );
                            saving.set(true);
                            let edit_id = edit_id.clone();
                            let revision = revision.clone();
                            spawn(async move {
                                let result = if is_edit {
                                    viz::update_poi(edit_id.as_deref().unwrap_or(""), &revision, body)
                                        .await
                                        .map(|_| ())
                                } else {
                                    viz::create_poi(body).await.map(|_| ())
                                };
                                saving.set(false);
                                match result {
                                    Ok(_) => {
                                        toasts::success(
                                            if is_edit {
                                                t!("poi-updated").to_string()
                                            } else {
                                                t!("poi-created").to_string()
                                            },
                                        );
                                        on_saved.call(());
                                    }
                                    Err(err) => toasts::error(format!("{err}")),
                                }
                            });
                        },
                        if saving() {
                            {t!("viz-saving")}
                        } else {
                            {t!("viz-save")}
                        }
                    }
                }
            }
        }
    }
}

/// First part of an address label (`Place Bellecour, 69002 Lyon` →
/// `Place Bellecour`): a short POI name.
fn short_label(label: &str) -> String {
    label.split(',').next().unwrap_or(label).trim().to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_label_keeps_the_first_part() {
        assert_eq!(
            super::short_label("Place Bellecour, 69002 Lyon, France"),
            "Place Bellecour"
        );
        assert_eq!(super::short_label("Lyon"), "Lyon");
    }
}
