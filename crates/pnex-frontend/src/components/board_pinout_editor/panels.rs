//! Selected-pin configuration surface: right slide-over drawer and the
//! configuration panel body (existing PinCard reused as-is).

use super::*;

use super::view::{cap_color, gpio_label};
use crate::components::pins_panel::PinCard;
use crate::components::side_drawer::SideDrawer;

/// Configuration panel of the selected pin: existing PinCard (provisioned
/// pin), reserved panel (screen enabled) or "not provisioned" hint
/// (profile pin never announced). No pin selected → hint.
#[component]
fn PinConfigPanel(
    mut selected: Signal<Option<String>>,
    pinout_pins: Vec<api::pins::PinoutPin>,
    pins_data: Option<api::pins::PinsResponse>,
    device_pk: i64,
    connected: bool,
    can_write: bool,
    on_changed: Callback<()>,
) -> Element {
    let Some(label) = selected() else {
        return rsx! {
            div { class: "rounded-lg border border-gray-200 p-6 text-center text-sm text-gray-500",
                {t!("board-select-pin")}
            }
        };
    };
    let Some(pin) = pinout_pins.iter().find(|p| p.label == label).cloned() else {
        return rsx! {};
    };
    // Reserved screen pin (or power/gnd/en selected): informative panel.
    let non_gpio = pin.kind.as_deref().is_some_and(|k| k != "gpio");
    if pin.reserved || non_gpio {
        return rsx! {
            div { class: "rounded-lg border border-gray-200 p-4 space-y-2",
                div { class: "flex items-center justify-between",
                    span { class: "font-semibold text-gray-900", {pin.label.clone()} }
                    span { class: "text-xs text-gray-500", {gpio_label(pin.gpio)} }
                }
                if pin.reserved {
                    div { class: "rounded-lg bg-teal-50 border border-teal-200 px-3 py-2 text-sm text-teal-800",
                        // "reserved for the screen" — the pin can be
                        // reserved by a chosen external screen, not
                        // only a soldered one (builtin).
                        {t!("board-pin-reserved-screen")}
                    }
                    for w in pin.warnings {
                        p { class: "text-xs text-teal-700",
                            {crate::api::error_i18n::localize_field("", &w)}
                        }
                    }
                } else {
                    p { class: "text-sm text-gray-500", {t!("board-non-configurable")} }
                }
            }
        };
    }
    // Provisioned pin → PinCard (all the command machinery).
    let card = pins_data
        .as_ref()
        .and_then(|d| d.pins.iter().find(|p| Some(p.gpio) == pin.gpio).cloned());
    if let Some(info) = card {
        return rsx! {
            PinCard {
                key: "{info.gpio}",
                device_pk,
                pin: info,
                connected,
                can_write,
                on_changed,
            }
        };
    }
    // Profile pin never provisioned (device never connected).
    let (color, _key) = cap_color(&pin.fns, pin.kind.as_deref());
    rsx! {
        div { class: "rounded-lg border border-gray-200 p-4 space-y-2",
            div { class: "flex items-center justify-between",
                span { class: "font-semibold text-gray-900", {pin.label.clone()} }
                span { class: "text-xs text-gray-500", {gpio_label(pin.gpio)} }
            }
            span {
                class: "inline-block w-3 h-3 rounded-md",
                style: "background:{color}",
            }
            for w in pin.warnings {
                p { class: "text-xs text-amber-700",
                    {crate::api::error_i18n::localize_field("", &w)}
                }
            }
            p { class: "text-sm text-gray-500", {t!("pins-not-provisioned")} }
        }
    }
}

/// Drawer of the selected pin; its form is `PinConfigPanel`.
#[component]
pub(super) fn PinDrawer(
    mut selected: Signal<Option<String>>,
    pinout_pins: Vec<api::pins::PinoutPin>,
    pins_data: Option<api::pins::PinsResponse>,
    device_pk: i64,
    connected: bool,
    can_write: bool,
    on_changed: Callback<()>,
) -> Element {
    let Some(label) = selected() else {
        return rsx! {};
    };
    let gpio = pinout_pins
        .iter()
        .find(|p| p.label == label)
        .and_then(|p| p.gpio)
        .map(|g| format!("GPIO{g}"));
    rsx! {
        SideDrawer {
            title: label,
            subtitle: gpio,
            on_close: move |_| selected.set(None),
            div { class: "p-4",
                PinConfigPanel {
                    selected,
                    pinout_pins,
                    pins_data,
                    device_pk,
                    connected,
                    can_write,
                    on_changed,
                }
            }
        }
    }
}
