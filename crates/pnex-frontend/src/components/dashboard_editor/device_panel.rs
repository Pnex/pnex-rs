//! Guided addition "from a device" (user journey §1.2, D124/D125): pick a
//! device, then each output pin proposes its control card (digital output →
//! switch, PWM → slider) and each published metric its reading (value,
//! gauge, chart). A pin card creates an org control — never a pin binding
//! (D128) — and offers "Create the flow" (draft `control-source` →
//! `device-write`).

use std::collections::{BTreeMap, HashMap};

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::chart::{starter, Starter};
use pnex_core::home::HomeCard;
use pnex_core::ui_control::{ControlKind, ControlRef, ControlSpec, CreateUiControl, UiControl};
use pnex_core::SourceRef;

use super::library;
use super::EditorCx;
use crate::api;
use crate::components::icons;
use crate::components::surface::{create_flow_draft, suggest_key, DraftTarget};
use crate::components::ui::BTN_SECONDARY_SM;
use crate::state::toasts;

/// Home card suggested for a device metric (D141), by name heuristics:
/// card, source role, binary variant.
pub fn suggest_card(metric: &str) -> Option<(HomeCard, &'static str, Option<&'static str>)> {
    let m = metric.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if has(&["smoke", "fumee"]) {
        Some((HomeCard::Binary, "state", Some("smoke")))
    } else if has(&["leak", "fuite", "flood"]) {
        Some((HomeCard::Binary, "state", Some("leak")))
    } else if has(&["door", "porte", "contact"]) {
        Some((HomeCard::Binary, "state", Some("door")))
    } else if has(&["window", "fenetre"]) {
        Some((HomeCard::Binary, "state", Some("window")))
    } else if has(&["motion", "pir", "presence", "occupancy"]) {
        Some((HomeCard::Binary, "state", Some("motion")))
    } else if has(&["co2"]) {
        Some((HomeCard::AirQuality, "co2", None))
    } else if has(&["kwh", "energy", "energie", "index"]) {
        Some((HomeCard::Meter, "energy", None))
    } else if has(&["power", "watt", "puissance"]) {
        Some((HomeCard::Power, "power", None))
    } else if has(&["temp"]) {
        Some((HomeCard::ThermoHygro, "temperature", None))
    } else {
        None
    }
}

/// Sources of a suggested home card: the clicked metric on its role, plus
/// the humidity metric of the same device for a thermo-hygro card (one
/// click gives the whole card).
pub fn suggested_sources(
    card: HomeCard,
    role: &str,
    device: &str,
    metric: &str,
    siblings: &[String],
) -> Vec<SourceRef> {
    let source = |role: &str, metric: &str| SourceRef {
        object_property: None,
        objects: None,
        role: role.to_string(),
        metric: metric.to_string(),
        device_id: device.to_string(),
        window: if card == HomeCard::Meter {
            "24h".into()
        } else {
            "1h".into()
        },
        memory: None,
        labels: Default::default(),
    };
    let mut sources = vec![source(role, metric)];
    if card == HomeCard::ThermoHygro {
        let humidity = siblings.iter().find(|m| {
            let m = m.to_ascii_lowercase();
            ["humid", "hygro"].iter().any(|w| m.contains(w))
        });
        if let Some(h) = humidity {
            sources.push(source("humidity", h));
        }
    }
    sources
}

/// Adds a home card bound to a device metric (role source), or an output
/// pin (state source + declared roles).
fn add_home_from_device(
    cx: EditorCx,
    card: HomeCard,
    title: String,
    sources: Vec<SourceRef>,
    variant: Option<&'static str>,
    roles: &'static [&'static str],
) {
    library::add_home_card(cx, card);
    let id = super::state::next_id("w", cx.counter.cloned());
    let mut layout = cx.layout;
    layout.with_mut(|l| {
        if let Some(w) = l.widgets.iter_mut().find(|w| w.id == id) {
            w.title = title;
            w.source = sources;
            if let Some(h) = w.options.home.as_mut() {
                if let Some(v) = variant {
                    h.variant = Some(v.to_string());
                }
                for role in roles {
                    if let Some(spec) = card.default_spec(role) {
                        h.specs.insert((*role).to_string(), spec);
                    }
                }
            }
        }
    });
}

/// Kind proposed for an output pin mode.
fn kind_for_mode(mode: Option<&str>) -> Option<ControlKind> {
    match mode {
        Some("digital_out") => Some(ControlKind::Switch),
        Some("pwm_out") => Some(ControlKind::Slider),
        _ => None,
    }
}

/// Telemetry source of the device metric matching a pin label (the actual
/// state of the output), when the device publishes one.
fn state_source(device: &str, pin: &str, metrics: &[String]) -> Option<SourceRef> {
    metrics
        .iter()
        .find(|m| m.eq_ignore_ascii_case(pin))
        .map(|m| SourceRef {
            object_property: None,
            objects: None,
            role: "state".into(),
            metric: m.clone(),
            device_id: device.to_owned(),
            window: "1h".into(),
            memory: None,
            labels: Default::default(),
        })
}

/// Creates (or reuses, on a key already taken) the control of a pin, then
/// adds its card.
fn add_pin_card(
    cx: EditorCx,
    device: String,
    pin: String,
    kind: ControlKind,
    metrics: Vec<String>,
    mut created: Signal<HashMap<String, UiControl>>,
) {
    let key = suggest_key(&format!("{device}.{pin}"));
    let mut spec = ControlSpec::new(kind);
    if kind == ControlKind::Slider {
        spec.unit = Some("%".into());
    }
    let params = CreateUiControl {
        key: key.clone(),
        label: format!("{device} — {pin}"),
        spec,
    };
    spawn(async move {
        let control = match api::controls::create(params).await {
            Ok(c) => Some(c),
            // Same pin added again: reuse its control (one intention, many
            // surfaces).
            Err(e) if e.status == Some(409) => api::controls::list().await.ok().and_then(|all| {
                all.into_iter()
                    .find(|c| c.key == key && c.spec.kind == kind)
            }),
            Err(e) => {
                toasts::error(e);
                None
            }
        };
        let Some(control) = control else {
            return;
        };
        let id = control.id;
        let source = state_source(&device, &pin, &metrics);
        library::add_configured(cx, kind.widget_type(), move |w| {
            w.options.control = Some(ControlRef { control_id: id });
            w.source = source.into_iter().collect();
        });
        created.with_mut(|m| {
            m.insert(pin, control);
        });
    });
}

#[component]
pub fn DevicePanel(cx: EditorCx, by_source: BTreeMap<String, Vec<String>>) -> Element {
    let mut open = cx.devices_open;
    let devices = use_resource(|| async {
        api::devices::list_all(&api::devices::DeviceFilters {
            active: Some(true),
            ..Default::default()
        })
        .await
        .unwrap_or_default()
    });
    let mut device = use_signal(|| None::<(i64, String)>);
    let created: Signal<HashMap<String, UiControl>> = use_signal(HashMap::new);
    let pins = use_resource(move || {
        let pk = device().map(|d| d.0);
        async move {
            let Some(pk) = pk else {
                return Vec::new();
            };
            api::pins::pinout(pk)
                .await
                .map(|p| p.pins)
                .unwrap_or_default()
                .into_iter()
                .filter(|p| kind_for_mode(p.mode.as_deref()).is_some())
                .collect::<Vec<_>>()
        }
    });
    let list = devices.read().clone().unwrap_or_default();
    let slug = device().map(|d| d.1).unwrap_or_default();
    let metrics: Vec<String> = by_source.get(&slug).cloned().unwrap_or_default();
    let outputs: Vec<(String, ControlKind)> = pins
        .read()
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| kind_for_mode(p.mode.as_deref()).map(|k| (p.label, k)))
        .collect();
    let dirty = *cx.layout.read() != *cx.saved_layout.read();
    let close_label = t!("eshell-close");

    rsx! {
        div { class: "pnex-pop-in absolute left-0 top-12 z-30 flex max-h-[75vh] w-80 flex-col overflow-hidden rounded-xl border border-gray-200 bg-white shadow-xl",
            div { class: "flex items-center justify-between px-3 pt-3",
                span { class: "text-sm font-semibold text-gray-900", {t!("db-from-device")} }
                button {
                    class: "text-gray-500 hover:text-gray-600",
                    title: "{close_label}",
                    onclick: move |_| open.set(false),
                    icons::X { class: "h-4 w-4" }
                }
            }
            div { class: "space-y-3 overflow-y-auto p-3",
                select {
                    class: "w-full px-2 py-1.5 border border-gray-300 rounded-md text-sm bg-white",
                    onchange: move |e| {
                        let v = e.value();
                        let found = devices
                            .read()
                            .clone()
                            .unwrap_or_default()
                            .into_iter()
                            .find(|d| d.device_id == v)
                            .map(|d| (d.id, d.device_id));
                        device.set(found);
                    },
                    option {
                        value: "",
                        selected: device().is_none(),
                        disabled: true,
                        {t!("insp-control-flow-device")}
                    }
                    for d in list {
                        option { key: "{d.id}", value: "{d.device_id}", "{d.device_id}" }
                    }
                }
                if device().is_some() {
                    p { class: "text-xs font-medium text-gray-500", {t!("db-from-device-outputs")} }
                    if outputs.is_empty() {
                        p { class: "text-xs text-gray-500", {t!("db-from-device-no-output")} }
                    }
                    for (pin, kind) in outputs {
                        PinRow {
                            key: "{pin}",
                            cx,
                            device: slug.clone(),
                            pin: pin.clone(),
                            kind,
                            metrics: metrics.clone(),
                            created,
                            dirty,
                        }
                    }
                    p { class: "text-xs font-medium text-gray-500", {t!("db-from-device-metrics")} }
                    if metrics.is_empty() {
                        p { class: "text-xs text-gray-500", {t!("db-from-device-no-metric")} }
                    }
                    for m in metrics.clone() {
                        MetricRow {
                            key: "{m}",
                            cx,
                            device: slug.clone(),
                            metric: m.clone(),
                            siblings: metrics.clone(),
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PinRow(
    cx: EditorCx,
    device: String,
    pin: String,
    kind: ControlKind,
    metrics: Vec<String>,
    created: Signal<HashMap<String, UiControl>>,
    dirty: bool,
) -> Element {
    let made = created.read().get(&pin).cloned();
    let action = match kind {
        ControlKind::Slider => t!("db-from-device-add-slider").to_string(),
        _ => t!("db-from-device-add-switch").to_string(),
    };
    let (d, p, m) = (device.clone(), pin.clone(), metrics.clone());
    // Home card of the pin (D141): a light, dimmable on a PWM output; its
    // controls are declared by the card and provisioned at save.
    let light_sources: Vec<SourceRef> = state_source(&device, &pin, &metrics).into_iter().collect();
    let light_roles: &'static [&'static str] = if kind == ControlKind::Slider {
        &["level"]
    } else {
        &[]
    };
    let light_title = format!("{device} — {pin}");
    rsx! {
        div { class: "rounded-lg border border-gray-200 p-2 space-y-1",
            div { class: "flex items-center justify-between gap-2",
                span { class: "truncate text-sm text-gray-800", "{pin}" }
                div { class: "flex shrink-0 gap-1",
                    button {
                        class: "rounded-md border border-amber-300 px-2 py-0.5 text-xs font-medium text-amber-800 hover:bg-amber-50",
                        onclick: move |_| {
                            add_home_from_device(
                                cx,
                                HomeCard::Light,
                                light_title.clone(),
                                light_sources.clone(),
                                None,
                                light_roles,
                            )
                        },
                        {t!("db-from-device-add-light")}
                    }
                    button {
                        class: "rounded-md bg-teal-600 px-2 py-0.5 text-xs font-medium text-white hover:bg-teal-700",
                        onclick: move |_| add_pin_card(cx, d.clone(), p.clone(), kind, m.clone(), created),
                        "{action}"
                    }
                }
            }
            if let Some(control) = made {
                if dirty {
                    p { class: "text-xs text-amber-700", {t!("insp-control-flow-save-first")} }
                } else {
                    button {
                        class: "w-full rounded-md border border-teal-200 px-2 py-0.5 text-xs text-teal-700 hover:bg-teal-50",
                        onclick: move |_| create_flow_draft(&control, &device, &DraftTarget::Pin(pin.clone())),
                        {t!("insp-control-flow-create")}
                    }
                }
            }
        }
    }
}

#[component]
fn MetricRow(cx: EditorCx, device: String, metric: String, siblings: Vec<String>) -> Element {
    let suggestion = suggest_card(&metric);
    let (sd, sm) = (device.clone(), metric.clone());
    let rows = [
        ("stat", t!("lib-kind-stat").to_string()),
        ("gauge", t!("lib-kind-gauge").to_string()),
    ];
    let (cd, cm) = (device.clone(), metric.clone());
    rsx! {
        // Name on its own line, actions below and wrapping: four buttons
        // (suggested card + value, gauge, chart) overflow the narrow panel.
        div { class: "space-y-1.5 rounded-lg border border-gray-200 p-2",
            span { class: "block truncate text-sm text-gray-800", "{metric}" }
            div { class: "flex flex-wrap gap-1",
                if let Some((card, role, variant)) = suggestion {
                    button {
                        class: "rounded-md border border-amber-300 px-1.5 py-0.5 text-xs text-amber-800 hover:bg-amber-50",
                        title: t!("db-from-device-home-card").to_string(),
                        onclick: move |_| {
                            let sources = suggested_sources(card, role, &sd, &sm, &siblings);
                            add_home_from_device(cx, card, sd.clone(), sources, variant, &[]);
                        },
                        {crate::components::surface::home_card::card_label(card)}
                    }
                }
                for (kind, label) in rows {
                    ReadingButton {
                        key: "{kind}",
                        cx,
                        kind: kind.to_string(),
                        label,
                        device: device.clone(),
                        metric: metric.clone(),
                    }
                }
                button {
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| add_chart(cx, cd.clone(), cm.clone()),
                    {t!("lib-kind-chart")}
                }
            }
        }
    }
}

/// Creates the chart of a metric, or takes the one that exists, then adds it.
fn add_chart(cx: EditorCx, device: String, metric: String) {
    let name = format!("{device} {metric}");
    let key = pnex_core::manifest::key_from(&name, "chart");
    let (device, metric) = (&device, &metric);
    let document = starter(&name, Starter::Series { device, metric });
    spawn(async move {
        match api::charts::create(document).await {
            Err(e) if e.code.as_deref() != Some(pnex_core::err_codes::CHART_KEY_TAKEN) => {
                toasts::error(crate::api::error_i18n::localize(&e));
            }
            _ => {
                library::add_configured(cx, pnex_core::CHART, move |w| {
                    w.options.chart = Some(key);
                });
            }
        }
    });
}

#[component]
fn ReadingButton(
    cx: EditorCx,
    kind: String,
    label: String,
    device: String,
    metric: String,
) -> Element {
    rsx! {
        button {
            class: BTN_SECONDARY_SM,
            onclick: move |_| {
                let (d, m) = (device.clone(), metric.clone());
                library::add_configured(
                    cx,
                    &kind,
                    move |w| {
                        w.title = m.clone();
                        w.source = vec![
                            SourceRef {
                                object_property: None,
                                objects: None,
                                role: "primary".into(),
                                metric: m,
                                device_id: d,
                                window: "1h".into(),
                                memory: None,
                                labels: Default::default(),
                            },
                        ];
                    },
                );
            },
            "{label}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_names_suggest_home_cards() {
        let card = suggest_card;
        assert_eq!(
            card("temperature"),
            Some((HomeCard::ThermoHygro, "temperature", None))
        );
        assert_eq!(
            card("kitchen_smoke"),
            Some((HomeCard::Binary, "state", Some("smoke")))
        );
        assert_eq!(
            card("porte_entree"),
            Some((HomeCard::Binary, "state", Some("door")))
        );
        assert_eq!(card("energy_kwh"), Some((HomeCard::Meter, "energy", None)));
        assert_eq!(card("power_w"), Some((HomeCard::Power, "power", None)));
        assert_eq!(card("co2"), Some((HomeCard::AirQuality, "co2", None)));
        assert_eq!(card("rssi"), None);
        for m in ["temperature", "smoke", "door", "kwh", "power", "co2", "pir"] {
            let (c, role, _) = suggest_card(m).unwrap();
            assert!(
                c.source_role(role).is_some(),
                "{m}: {role} is a role of {c:?}"
            );
        }
    }

    #[test]
    fn thermo_hygro_suggestion_pairs_the_humidity_metric() {
        let siblings = vec!["humidity".to_string(), "temperature".to_string()];
        let sources = suggested_sources(
            HomeCard::ThermoHygro,
            "temperature",
            "climate-1",
            "temperature",
            &siblings,
        );
        let roles: Vec<(&str, &str)> = sources
            .iter()
            .map(|s| (s.role.as_str(), s.metric.as_str()))
            .collect();
        assert_eq!(
            roles,
            [("temperature", "temperature"), ("humidity", "humidity")]
        );
        assert!(sources.iter().all(|s| s.device_id == "climate-1"));
        // No humidity on the device: the temperature alone.
        let sources = suggested_sources(
            HomeCard::ThermoHygro,
            "temperature",
            "d",
            "temp",
            &["temp".to_string()],
        );
        assert_eq!(sources.len(), 1);
    }
}
