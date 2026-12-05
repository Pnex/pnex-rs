//! Live popover of an annotation (D58) — shared by TourViewer / media page:
//! label, kind, source layer, resolved target or "target not found"
//! (dead reference tolerated — greyed out, never a 500, S7 pattern), live
//! value via a **15 s poll** (D31: no browser WS, `pins_panel` pattern)
//! cancelled on close (task scoped to the component). Lives **outside the
//! canvas** (dioxus panel): `pointer-events-none` container, `auto` card —
//! never a blocking overlay (observed on device 2026-09-10).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{AnnotationTarget, ResolvedAnnotationItem};

use crate::components::gerbe::Gerbe;
use crate::components::icons;

/// Card anchored at the bottom of the parent container (`relative`) — the
/// parent handles opening (selected-item signal) and the per-item `key`.
#[component]
pub fn AnnotationPopover(item: ResolvedAnnotationItem, on_close: Callback<()>) -> Element {
    // Live value: (connected, formatted pin value) — None until the
    // first poll has returned.
    let mut live = use_signal(|| None::<(bool, Option<String>)>);
    // Poll guard (a single loop per instance — dioxus effects are
    // invoked twice).
    let mut poll_started = use_signal(|| false);

    // Resolved target: poll only if the device is alive (device_pk
    // set — None if dead, read model pattern).
    let resolved = item.resolved.clone();
    let device_pk = resolved.as_ref().and_then(|r| r.device_pk);
    let gpio = match &item.target {
        AnnotationTarget::Pin { pin_gpio, .. } => Some(*pin_gpio as i32),
        _ => None,
    };

    use_effect(move || {
        if poll_started() || device_pk.is_none() {
            return;
        }
        poll_started.set(true);
        let pk = device_pk.unwrap();
        spawn(async move {
            loop {
                // Poll cancelled on close: the task is scoped to the
                // component (killed on unmount, TourViewer poll pattern).
                if let Ok(resp) = crate::api::pins::pins(pk).await {
                    let value = gpio.and_then(|g| {
                        resp.pins
                            .iter()
                            .find(|p| p.gpio == g)
                            .and_then(|p| p.last_value.as_ref().map(format_value))
                    });
                    live.set(Some((resp.connected, value)));
                }
                crate::util::sleep(std::time::Duration::from_secs(15)).await;
            }
        });
    });

    // ─── Precomputations (no `let` in the rsx body) ───
    let kind_key = kind_label_key(&item.kind);
    let surface = crate::components::surface::annotation::is_surface_item(&item);
    let surface_items = vec![item.clone()];
    let is_dead = resolved.as_ref().map(|r| r.dead).unwrap_or(false);
    let target_block = target_text(&item, is_dead);
    let live_now = live.cloned();

    rsx! {
        // Non-blocking container: the view stays navigable underneath.
        div { class: "absolute inset-x-0 bottom-0 z-20 pointer-events-none p-3",
            div { class: "pointer-events-auto bg-white rounded-xl shadow-xl border border-gray-200 p-4 max-w-md mx-auto",
                div { class: "flex items-start justify-between gap-3",
                    div { class: "min-w-0",
                        div { class: "flex items-center gap-2",
                            span { class: "inline-block h-3 w-3 rounded-full {annot_dot_color(&item.kind)}" }
                            span { class: "text-sm font-semibold text-gray-900 truncate",
                                {
                                    if item.label.is_empty() { t!(kind_key).to_string() } else { item.label.clone() }
                                }
                            }
                            span { class: "text-xs text-gray-500", {t!(kind_key)} }
                        }
                        div { class: "text-xs text-gray-500 mt-0.5 truncate",
                            span { class: "font-medium text-gray-500", {t!("annot-popover-layer")} }
                            {" · "}
                            {item.layer_name.clone()}
                        }
                    }
                    button {
                        class: "text-gray-500 hover:text-gray-600 shrink-0",
                        onclick: move |_| on_close.call(()),
                        aria_label: t!("common-close"),
                        icons::X { class: "h-4 w-4" }
                    }
                }

                // Control / reading: the dashboard card itself (D129).
                if surface {
                    div { class: "mt-3",
                        crate::components::surface::annotation::AnnotationSurface { items: surface_items }
                    }
                }
                // Target: resolved or dead (greyed out — tolerated reference, S7).
                div {
                    hidden: surface,
                    class:
                    if is_dead {
                        "mt-3 text-xs rounded-lg px-3 py-2 bg-gray-50 text-gray-500 border border-gray-100"
                    } else {
                        "mt-3 text-xs rounded-lg px-3 py-2 bg-signal-50 text-signal-800 border border-signal-100"
                    },
                    {target_block}
                }

                // Live value (device alive; note kind → no section).
                if device_pk.is_some() && item.kind != "note" {
                    div { class: "mt-2 flex items-center gap-2 text-xs text-gray-600 px-3",
                        span { class: "font-medium text-gray-500", {t!("annot-popover-value")} }
                        match live_now {
                            Some((connected, value)) => rsx! {
                                if item.kind == "pin" {
                                    span { class: "font-mono text-gray-900",
                                        {value.unwrap_or_else(|| t!("annot-popover-none").to_string())}
                                    }
                                }
                                span { class:
                                    if connected {
                                        "ml-auto inline-flex items-center gap-1 text-emerald-600"
                                    } else {
                                        "ml-auto inline-flex items-center gap-1 text-gray-500"
                                    },
                                    span { class:
                                        if connected {
                                            "h-2 w-2 rounded-full bg-emerald-500"
                                        } else {
                                            "h-2 w-2 rounded-full bg-gray-300"
                                        } }
                                    {
                                        if connected {
                                            t!("annot-popover-connected").to_string()
                                        } else {
                                            t!("annot-popover-offline").to_string()
                                        }
                                    }
                                }
                            },
                            None => rsx! {
                                Gerbe { size: 14 }
                            },
                        }
                    }
                }
            }
        }
    }
}

/// Colour of the kind dot (consistent with `.pnex-annot-{kind}`) — also
/// used by the flat markers of the media page.
/// Fluent key of an item kind (device, pin, status, control, reading, note).
pub fn kind_label_key(kind: &str) -> &'static str {
    match kind {
        "device" => "annot-kind-device",
        "pin" => "annot-kind-pin",
        "status" => "annot-kind-status",
        "control" => "annot-kind-control",
        "reading" => "annot-kind-reading",
        _ => "annot-kind-note",
    }
}

pub fn annot_dot_color(kind: &str) -> &'static str {
    match kind {
        "device" => "bg-signal-600",
        "pin" => "bg-violet-600",
        "status" => "bg-emerald-600",
        "control" => "bg-teal-600",
        "reading" => "bg-sky-600",
        _ => "bg-amber-600",
    }
}

/// Target block: note → text; device/pin/status → slug (+ gpio for a
/// pin); dead → "target not found" (greyed out).
fn target_text(item: &ResolvedAnnotationItem, is_dead: bool) -> String {
    if is_dead {
        return t!("annot-popover-dead").to_string();
    }
    match &item.target {
        AnnotationTarget::Note { text } => text.clone(),
        AnnotationTarget::Device { device_id } => {
            format!("{} · {device_id}", t!("annot-kind-device"))
        }
        AnnotationTarget::Status { device_id } => {
            format!("{} · {device_id}", t!("annot-kind-status"))
        }
        AnnotationTarget::Pin {
            device_id,
            pin_gpio,
            ..
        } => format!("{} · {device_id} · gpio {pin_gpio}", t!("annot-kind-pin")),
        // Rendered as cards (`AnnotationSurface`), never as text.
        AnnotationTarget::Control { .. } | AnnotationTarget::Reading { .. } => String::new(),
    }
}

/// Live pin value formatted for display (JSON → plain text).
fn format_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
