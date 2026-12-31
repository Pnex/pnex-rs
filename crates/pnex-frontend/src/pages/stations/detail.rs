//! Page `/stations/:id`: one station, and its screen for its owner only (D1617). The screen
//! goes through noVNC (`assets/vnc.js`, D1629); PNeX keeps none of it.

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::stations::StationView;
use serde_json::Value;

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::states::ListStates;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, PANEL};
use crate::graph_viewer::call;
use crate::state::access::can;
use crate::state::toasts;

use super::StateDot;

const HOST: &str = "pnex-station-screen";

#[component]
pub fn StationDetail(id: String) -> Element {
    let reload = use_signal(|| 0u32);
    let mut asking = use_signal(|| false);
    let key = id.clone();
    let station = use_resource(move || {
        let id = key.clone();
        async move {
            let _ = reload();
            api::stations::get(&id).await
        }
    });
    let nav = use_navigator();
    let (state, found) = match &*station.value().read() {
        None => (None, None),
        Some(Ok(s)) => (Some(Ok(())), Some(s.clone())),
        Some(Err(e)) => (Some(Err(e.clone())), None),
    };
    let title = found
        .as_ref()
        .map(|s| s.name.clone())
        .unwrap_or_else(|| t!("stations-title").to_string());
    let name = title.clone();
    let delete_id = id.clone();
    let mut reload = reload;
    rsx! {
        ListLayout {
            title,
            subtitle: Some(t!("stations-detail-subtitle").to_string()),
            can_write: false,
            on_back: move |_| {
                nav.push(Route::Stations {});
            },
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            ListStates { state, is_empty: false, empty_message: String::new(),
                if let Some(s) = found.clone() {
                    div { class: "space-y-6",
                        Facts { station: s.clone() }
                        if !s.mine {
                            p { class: "text-sm text-slate", {t!("stations-view-owner-only")} }
                        } else if !s.online {
                            p { class: "text-sm text-slate", {t!("stations-view-offline")} }
                        } else {
                            Screen { id: s.id.clone() }
                        }
                        if can("stations:delete") {
                            div { class: "flex justify-end",
                                button {
                                    class: DANGER_BTN,
                                    r#type: "button",
                                    onclick: move |_| asking.set(true),
                                    {t!("stations-delete")}
                                }
                            }
                        }
                    }
                }
            }
        }
        if asking() {
            ConfirmDialog {
                title: t!("stations-delete").to_string(),
                message: t!("stations-delete-message", name : name.clone()).to_string(),
                confirm_label: t!("stations-delete").to_string(),
                on_cancel: move |_| asking.set(false),
                on_confirm: move |_| {
                    let id = delete_id.clone();
                    asking.set(false);
                    spawn(async move {
                        match api::stations::delete(&id).await {
                            Ok(()) => {
                                nav.push(Route::Stations {});
                            }
                            Err(e) => toasts::error(e),
                        }
                    });
                },
            }
        }
    }
}

#[component]
fn Facts(station: StationView) -> Element {
    let seen = station
        .last_seen_at
        .as_deref()
        .map(date_label)
        .unwrap_or_else(|| "—".to_string());
    rsx! {
        dl { class: "{PANEL} grid grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm",
            dt { class: "text-slate", {t!("stations-col-state")} }
            dd {
                StateDot { station: station.clone() }
            }
            dt { class: "text-slate", {t!("stations-col-owner")} }
            dd { class: "text-ink", "{station.owner_name}" }
            dt { class: "text-slate", {t!("stations-col-flavor")} }
            dd { class: "text-ink", "{station.flavor}" }
            dt { class: "text-slate", {t!("stations-last-seen")} }
            dd { class: "text-ink tabular-nums", "{seen}" }
        }
    }
}

/// `connecting`, `connected`, `closed:…` as noVNC reports it; empty before the bundle loads.
async fn vnc_state() -> String {
    match call("pnexVnc", "state", HOST, None).await {
        Some(Value::String(s)) => s,
        _ => String::new(),
    }
}

/// Opens the view, retrying while the module loads (100 ms × 50).
async fn open(id: &str) -> bool {
    let Some(url) = api::stations::view_url(id).await else {
        return false;
    };
    for _ in 0..50 {
        if call("pnexVnc", "connect", HOST, Some(&url)).await == Some(Value::Bool(true)) {
            return true;
        }
        crate::util::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[component]
fn Screen(id: String) -> Element {
    let mut status = use_signal(String::new);
    let mut attempt = use_signal(|| 0u32);
    let key = id.clone();
    use_resource(move || {
        let id = key.clone();
        async move {
            let _ = attempt();
            if !open(&id).await {
                status.set("closed:lost".to_string());
                return;
            }
            // The state of the view, read until it closes.
            loop {
                let now = vnc_state().await;
                if *status.peek() != now {
                    status.set(now.clone());
                }
                if now.starts_with("closed") || now.is_empty() {
                    break;
                }
                crate::util::sleep(Duration::from_millis(500)).await;
            }
        }
    });
    use_drop(|| {
        spawn(async {
            let _ = call("pnexVnc", "disconnect", HOST, None).await;
        });
    });
    let closed = status().starts_with("closed");
    rsx! {
        div { class: "space-y-2",
            div {
                id: HOST,
                class: "h-[70vh] w-full overflow-hidden rounded-md bg-ink",
                role: "application",
                aria_label: t!("stations-view-label").to_string(),
            }
            div { class: "flex items-center justify-between gap-2",
                p { class: FIELD_HELP,
                    if closed {
                        {t!("stations-view-lost")}
                    } else if status() == "connected" {
                        {t!("stations-view-private")}
                    } else {
                        {t!("stations-view-connecting")}
                    }
                }
                if closed {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| {
                            status.set(String::new());
                            attempt.with_mut(|a| *a += 1);
                        },
                        {t!("stations-reconnect")}
                    }
                }
            }
        }
    }
}
