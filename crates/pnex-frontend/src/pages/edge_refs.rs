//! `/edges/refs` page — Edge registries: WiFi credentials
//! (`wifi_credentials`) and PNeX servers (`pnex_hosts`), the entries
//! consumed by the device wizard and the firmware build queue.
//!
//! `pages/notifications.rs` school: pill tabs (WiFi / servers) above the
//! CRUD base (ListLayout + DataTable + ConfirmDialog). Creation = upsert
//! POST (key (org, ssid) / (org, host)); editing = in-place PUT (id
//! kept, rename possible, 409 if the targeted key exists elsewhere).
//! Owner/admin rights as everywhere (the server enforces, the UI hides).

use crate::components::secret_field::{can_manage_secrets, SecretDraft, SecretField};
use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{PnexHost, WifiCredential};

use crate::api;
use crate::components::badges::date_label;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::icons;
use crate::components::ui::{BTN_PRIMARY, BTN_SECONDARY};
use crate::components::ui::{FIELD_LABEL, INPUT};
use crate::state::{org, toasts};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Wifi,
    Hosts,
}

/// Host display (same rendering as the wizard picker) — devices always
/// connect over TLS (D70: wss only).
fn host_display(host: &str) -> String {
    format!("wss://{host}")
}

#[component]
pub fn EdgeRefs() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut tab = use_signal(|| Tab::Wifi);
    // Forms: None = closed, Some(None) = creation, Some(Some(row)) =
    // editing (upsert POST on the same key).
    let mut edit_wifi = use_signal(|| None::<Option<WifiCredential>>);
    let mut edit_host = use_signal(|| None::<Option<PnexHost>>);
    let mut delete_target = use_signal(|| None::<(&'static str, i64, String)>);

    let can_write = crate::state::access::can("edge:write");

    // Modal-signal values read BEFORE the rsx (no `let` in rsx).
    let wifi_modal = edit_wifi.read().clone();
    let host_modal = edit_host.read().clone();
    let delete_modal = delete_target.read().clone();

    let wifis = use_resource(move || {
        let _ = reload();
        async move { api::wifi::list().await }
    });
    let hosts = use_resource(move || {
        let _ = reload();
        async move { api::hosts::list_with_default().await }
    });

    rsx! {
        ListLayout {
            title: t!("edgerefs-title").to_string(),
            subtitle: Some(t!("edgerefs-subtitle").to_string()),
            tabs: rsx! {
                div { class: crate::components::ui::TAB_BAR, role: "tablist",
                    for tab_def in [(Tab::Wifi, "edgerefs-tab-wifi"), (Tab::Hosts, "edgerefs-tab-hosts")] {
                        button {
                            key: "{tab_def.1}",
                            class:
                            if tab() == tab_def.0 {
                                crate::components::ui::TAB_ACTIVE
                            } else {
                                crate::components::ui::TAB
                            },
                            r#type: "button",
                            role: "tab",
                            aria_selected: tab() == tab_def.0,
                            onclick: move |_| tab.set(tab_def.0),
                            span { class: "inline-flex items-center gap-1.5",
                                match tab_def.0 {
                                    Tab::Wifi => rsx! {
                                        icons::Wifi { class: "h-4 w-4" }
                                    },
                                    Tab::Hosts => rsx! {
                                        icons::Server { class: "h-4 w-4" }
                                    },
                                }
                                {t!(tab_def.1)}
                            }
                        }
                    }
                }
            },
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write,
            // The "add" label follows the active tab (WiFi vs servers).
            add_label: Some(
                if tab() == Tab::Wifi {
                    t!("edgerefs-new-wifi").to_string()
                } else {
                    t!("edgerefs-new-host").to_string()
                },
            ),
            on_add: move |_| match tab() {
                Tab::Wifi => edit_wifi.set(Some(None)),
                Tab::Hosts => edit_host.set(Some(None)),
            },
            if org::current().is_none() {
                p { class: "text-gray-500 text-center py-12", {t!("orgs-empty")} }
            } else {
                match tab() {
                    Tab::Wifi => rsx! {
                        WifiTab {
                            wifis,
                            can_write,
                            edit_wifi,
                            delete_target,
                        }
                    },
                    Tab::Hosts => rsx! {
                        HostsTab {
                            hosts,
                            can_write,
                            edit_host,
                            delete_target,
                        }
                    },
                }
            }

            // ── Modals ──────────────────────────────────────────────
            if let Some(existing) = wifi_modal {
                WifiForm {
                    key: "{existing.as_ref().map(|w| w.id).unwrap_or_default()}",
                    existing,
                    on_close: move |_| edit_wifi.set(None),
                    on_saved: move |_| {
                        edit_wifi.set(None);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            }
            if let Some(existing) = host_modal {
                HostForm {
                    key: "{existing.as_ref().map(|h| h.id).unwrap_or_default()}",
                    existing,
                    on_close: move |_| edit_host.set(None),
                    on_saved: move |_| {
                        edit_host.set(None);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            }
            if let Some((what, id, name)) = delete_modal {
                ConfirmDialog {
                    title: t!("edgerefs-confirm-delete-title"),
                    message: t!(
                        "common-quoted-message", name : name.clone(), message :
                        t!("edgerefs-confirm-delete-message")
                    ),
                    confirm_label: t!("common-delete"),
                    on_confirm: move |_| {
                        let (what, id, _) = (what, id, name.clone());
                        delete_target.set(None);
                        spawn(async move {
                            let result = match what {
                                "wifi" => api::wifi::delete(id).await,
                                _ => api::hosts::delete(id).await,
                            };
                            match result {
                                Ok(()) => {
                                    toasts::success("toast-edgerefs-deleted");
                                    reload.with_mut(|r| *r += 1);
                                }
                                Err(err) => toasts::error(err),
                            }
                        });
                    },
                    on_cancel: move |_| delete_target.set(None),
                }
            }
        }
    }
}

/// Typed results for the tab props (readable aliases).
type WifiListResult = Result<Vec<WifiCredential>, crate::api::error::ApiError>;
type HostListResult = Result<Vec<PnexHost>, crate::api::error::ApiError>;

#[component]
fn WifiTab(
    wifis: Resource<WifiListResult>,
    can_write: bool,
    mut edit_wifi: Signal<Option<Option<WifiCredential>>>,
    mut delete_target: Signal<Option<(&'static str, i64, String)>>,
) -> Element {
    // Synchronous read of the resource (CRUD base doctrine).
    let page = use_signal(|| 0i64);
    let (list_state, is_empty, count, rows) = match &*wifis.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(all)) => (
            Some(Ok(())),
            all.is_empty(),
            all.len() as i64,
            page_slice(all, page()),
        ),
        Some(Err(err)) => (Some(Err(err.clone())), false, 0, Vec::new()),
    };

    let columns = vec![
        Column::new(
            t!("builds-field-ssid").to_string(),
            |wifi: &WifiCredential| {
                rsx! { {wifi.ssid.clone()} }
            },
        )
        .with_td_class("font-medium text-gray-900"),
        // The password lives in the vault (D110): the row only points at its secret.
        Column::new(
            t!("edgerefs-col-secret").to_string(),
            |wifi: &WifiCredential| {
                let name = wifi.password.as_ref().map(|p| p.name.clone());
                rsx! {
                    if let Some(name) = name {
                        Link {
                            to: crate::app::Route::Secrets {},
                            class: "rounded-md bg-gray-100 px-2 py-0.5 font-mono text-xs text-gray-700 hover:bg-gray-200 break-all",
                            {name}
                        }
                    } else {
                        span { class: "text-sm text-gray-500", {t!("edgerefs-no-secret")} }
                    }
                }
            },
        ),
        Column::new(
            t!("edgerefs-col-created").to_string(),
            |wifi: &WifiCredential| {
                rsx! { {date_label(&wifi.created_at)} }
            },
        )
        .with_td_class("text-gray-600").secondary(),
        Column::new(
            t!("common-actions").to_string(),
            move |wifi: &WifiCredential| {
                // Cloned before the onclick closures (a &T reference does not
                // leave the cell body).
                let wifi_edit = wifi.clone();
                let id_delete = wifi.id;
                let name_delete = wifi.ssid.clone();
                rsx! {
                    if can_write {
                        div { class: "flex gap-2",
                            button {
                                class: "px-3 py-1 text-sm border border-gray-300 rounded-lg hover:bg-gray-50",
                                onclick: move |_| edit_wifi.set(Some(Some(wifi_edit.clone()))),
                                {t!("edgerefs-edit")}
                            }
                            button {
                                class: DANGER_BTN,
                                onclick: move |_| delete_target.set(Some(("wifi", id_delete, name_delete.clone()))),
                                icons::Trash2 { class: "h-3.5 w-3.5 inline mr-0.5" }
                                {t!("common-delete")}
                            }
                        }
                    }
                }
            },
        ).actions(),
    ];

    rsx! {
        ListStates {
            state: list_state,
            is_empty,
            empty_message: t!("edgerefs-empty-wifi").to_string(),
            DataTable {
                columns,
                rows,
                row_key: RowKey::new(|wifi: &WifiCredential| wifi.id.to_string()),
                manifest: "WifiCredential",
            }
            ListPager { count, page }
        }
    }
}

#[component]
fn HostsTab(
    hosts: Resource<HostListResult>,
    can_write: bool,
    mut edit_host: Signal<Option<Option<PnexHost>>>,
    mut delete_target: Signal<Option<(&'static str, i64, String)>>,
) -> Element {
    // Synchronous read of the resource (CRUD base doctrine).
    let page = use_signal(|| 0i64);
    let (list_state, is_empty, count, rows) = match &*hosts.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(all)) => (
            Some(Ok(())),
            all.is_empty(),
            all.len() as i64,
            page_slice(all, page()),
        ),
        Some(Err(err)) => (Some(Err(err.clone())), false, 0, Vec::new()),
    };

    let columns = vec![
        Column::new(t!("builds-field-server").to_string(), |host: &PnexHost| {
            rsx! {
                {host_display(&host.host)}
                if host.id == 0 {
                    p { class: "text-xs font-normal text-gray-500", {t!("wizard-host-default-hint")} }
                }
            }
        })
        .with_td_class("font-medium text-gray-900"),
        Column::new(t!("edgerefs-col-created").to_string(), |host: &PnexHost| {
            rsx! { {date_label(&host.created_at)} }
        })
        .with_td_class("text-gray-600").secondary(),
        Column::new(t!("common-actions").to_string(), move |host: &PnexHost| {
            let host_edit = host.clone();
            let id_delete = host.id;
            let name_delete = host_display(&host.host);
            rsx! {
                // The deployment's default host (id 0) is not a saved entry.
                if can_write && id_delete != 0 {
                    div { class: "flex gap-2",
                        button {
                            class: "px-3 py-1 text-sm border border-gray-300 rounded-lg hover:bg-gray-50",
                            onclick: move |_| edit_host.set(Some(Some(host_edit.clone()))),
                            {t!("edgerefs-edit")}
                        }
                        button {
                            class: DANGER_BTN,
                            onclick: move |_| delete_target.set(Some(("host", id_delete, name_delete.clone()))),
                            icons::Trash2 { class: "h-3.5 w-3.5 inline mr-0.5" }
                            {t!("common-delete")}
                        }
                    }
                }
            }
        }).actions(),
    ];

    rsx! {
        ListStates {
            state: list_state,
            is_empty,
            empty_message: t!("edgerefs-empty-hosts").to_string(),
            DataTable {
                columns,
                rows,
                row_key: RowKey::new(|host: &PnexHost| host.id.to_string()),
                manifest: "EdgeHost",
            }
            ListPager { count, page }
        }
    }
}

/// WiFi form (creation/editing) — upsert POST, key = SSID: the field
/// becomes read-only when editing (changing the key would create another
/// entry, leaving the old one).
#[component]
fn WifiForm(
    existing: Option<WifiCredential>,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> Element {
    let is_edit = existing.is_some();
    let edit_id = existing.as_ref().map(|w| w.id);
    let mut ssid = use_signal(|| {
        existing
            .as_ref()
            .map(|w| w.ssid.clone())
            .unwrap_or_default()
    });
    // Vault field (security.md S6): type a value or pick a secret; an
    // existing entry shows "set · <name>".
    let password =
        use_signal(|| SecretDraft::from_view(existing.as_ref().and_then(|w| w.password.clone())));
    let can_manage = can_manage_secrets();
    let mut busy = use_signal(|| false);

    let ssid_placeholder = t!("builds-field-ssid");
    let submit = move |_| {
        let ssid_value = ssid().trim().to_string();
        let password_input = password().to_input();
        if ssid_value.is_empty() || password_input.is_none() {
            toasts::error("edgerefs-form-incomplete");
            return;
        }
        busy.set(true);
        spawn(async move {
            let input = pnex_core::WifiCredentialInput {
                ssid: ssid_value,
                password: password_input,
            };
            // Editing = in-place PUT (id kept, rename possible,
            // 409 if the targeted ssid exists elsewhere); creation = upsert POST.
            let outcome = match edit_id {
                Some(id) => api::wifi::update(id, input).await,
                None => api::wifi::create(input).await,
            };
            match outcome {
                Ok(_) => {
                    toasts::success("toast-saved");
                    on_saved.call(());
                }
                Err(err) => {
                    busy.set(false);
                    toasts::error(err);
                }
            }
        });
    };

    rsx! {
        crate::components::modal::Modal {
            title: if is_edit { t!("edgerefs-edit-wifi") } else { t!("edgerefs-new-wifi") },
            max_width: "max-w-lg".to_string(),
            on_close,
            div { class: "space-y-4",
                label { class: "block",
                    span { class: FIELD_LABEL, {t!("builds-field-ssid")} }
                    input {
                        class: "{INPUT} w-full",
                        r#type: "text",
                        placeholder: "{ssid_placeholder}",
                        value: "{ssid}",
                        oninput: move |e| ssid.set(e.value()),
                    }
                }
                SecretField {
                    label: t!("builds-field-wifi-password").to_string(),
                    draft: password,
                    can_manage,
                }
                // D118: no automatic rebuild, flashed devices keep the old
                // credentials until reflashed one by one.
                if is_edit {
                    p { class: "text-xs text-amber-700 bg-amber-50 border border-amber-200 rounded-lg p-2",
                        {t!("edgerefs-wifi-rotation-hint")}
                    }
                }
                div { class: crate::components::modal::MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: BTN_PRIMARY,
                        r#type: "button",
                        disabled: busy,
                        onclick: submit,
                        if busy() {
                            {t!("common-loading")}
                        } else if is_edit {
                            {t!("common-save")}
                        } else {
                            {t!("common-add")}
                        }
                    }
                }
            }
        }
    }
}

/// PNeX server form (creation/editing) — upsert POST, key = host.
#[component]
fn HostForm(existing: Option<PnexHost>, on_close: Callback<()>, on_saved: Callback<()>) -> Element {
    let is_edit = existing.is_some();
    let edited = existing.as_ref().map(|h| (h.id, h.revision.clone()));
    // New entry: prefilled with the page's host — behind the TLS edge it is
    // exactly what devices must reach over wss (same default as the wizard).
    let mut host = use_signal(|| {
        existing
            .as_ref()
            .map(|h| h.host.clone())
            .unwrap_or_else(crate::util::default_device_host)
    });
    let mut busy = use_signal(|| false);

    let host_placeholder = t!("builds-field-server");

    let submit = move |_| {
        let host_value = host().trim().to_string();
        if host_value.is_empty() {
            toasts::error("edgerefs-form-incomplete");
            return;
        }
        busy.set(true);
        let edited = edited.clone();
        spawn(async move {
            let input = pnex_core::PnexHostInput { host: host_value };
            // Editing = in-place PUT (id kept, rename possible, 409
            // if the targeted host exists elsewhere); creation = upsert POST.
            let outcome = match edited {
                Some((id, revision)) => api::hosts::update(id, &revision, input).await,
                None => api::hosts::create(input).await,
            };
            match outcome {
                Ok(_) => {
                    toasts::success("toast-saved");
                    on_saved.call(());
                }
                Err(err) => {
                    busy.set(false);
                    toasts::error(err);
                }
            }
        });
    };

    rsx! {
        crate::components::modal::Modal {
            title: if is_edit { t!("edgerefs-edit-host") } else { t!("edgerefs-new-host") },
            max_width: "max-w-lg".to_string(),
            on_close,
            div { class: "space-y-4",
                label { class: "block",
                    span { class: FIELD_LABEL, {t!("builds-field-server")} }
                    input {
                        class: "{INPUT} w-full",
                        r#type: "text",
                        placeholder: "{host_placeholder}",
                        value: "{host}",
                        oninput: move |e| host.set(e.value()),
                    }
                    if crate::util::is_loopback_host(&host()) {
                        p { class: "mt-1 text-xs text-amber-600",
                            {t!("devices-host-loopback-hint")}
                        }
                    }
                    p { class: "mt-1 text-xs text-gray-500", {t!("edgerefs-host-tls-hint")} }
                }
                // Server-side LAN detection: prefills the host (saving
                // stays a "Save" click further down).
                crate::components::lan_detect::LanDetect { on_pick: move |picked| host.set(picked) }
                div { class: crate::components::modal::MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: BTN_PRIMARY,
                        r#type: "button",
                        disabled: busy,
                        onclick: submit,
                        if busy() {
                            {t!("common-loading")}
                        } else if is_edit {
                            {t!("common-save")}
                        } else {
                            {t!("common-add")}
                        }
                    }
                }
            }
        }
    }
}
