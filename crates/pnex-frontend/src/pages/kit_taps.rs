//! The taps of the org on the page « Kits » (hub.md §3.6, D1588): `hub`, the hub of the
//! platform, then the Git repositories of kits an admin added. Each is read like the hub.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::kits::{KitTap, KitTapInput, KitTapUpdate};

use crate::api;
use crate::api::error::ApiError;
use crate::api::error_i18n::localize;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::DANGER_BTN;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::{access, toasts};

#[component]
pub fn Taps(
    state: Option<Result<(), ApiError>>,
    rows: Vec<KitTap>,
    on_change: EventHandler<()>,
) -> Element {
    let mut adding = use_signal(|| false);
    let mut removing = use_signal(|| None::<String>);
    let can_write = access::can("kits.taps:write");
    let can_delete = access::can("kits.taps:delete");
    let toggle = move |tap: KitTap| {
        let update = KitTapUpdate {
            enabled: Some(!tap.enabled),
            ..Default::default()
        };
        spawn(async move {
            match api::kits::change_tap(&tap.name, &update).await {
                Ok(_) => on_change.call(()),
                Err(e) => toasts::error(localize(&e)),
            }
        });
    };
    let columns = vec![
        Column::new(t!("kits-tap").to_string(), |k: &KitTap| {
            let url = k
                .url
                .clone()
                .unwrap_or_else(|| t!("kits-tap-platform-off").to_string());
            rsx! {
                div { class: "text-sm font-medium text-ink break-words", "{k.name}" }
                code { class: "text-xs text-slate break-all", "{url}" }
            }
        }),
        Column::new(t!("kits-tap-key").to_string(), |k: &KitTap| {
            let text = match k.public_key.is_some() {
                true => t!("kits-tap-key-set"),
                false => t!("kits-tap-key-none"),
            };
            rsx! {
                span { class: "text-sm text-slate", "{text}" }
            }
        })
        .secondary(),
        Column::new(t!("kits-tap-state").to_string(), move |k: &KitTap| {
            let on = k.enabled && k.url.is_some();
            let label = if k.enabled {
                t!("kits-tap-turn-off")
            } else {
                t!("kits-tap-turn-on")
            };
            let target = k.clone();
            rsx! {
                span { class: if on { "text-sm text-ink" } else { "text-sm text-slate" },
                    if on {
                        {t!("kits-tap-on")}
                    } else {
                        {t!("kits-tap-off")}
                    }
                }
                if can_write {
                    button {
                        class: "ml-3 text-sm text-signal hover:underline",
                        r#type: "button",
                        onclick: move |_| toggle(target.clone()),
                        "{label}"
                    }
                }
            }
        }),
        Column::new(String::new(), move |k: &KitTap| {
            let name = k.name.clone();
            rsx! {
                if can_delete && !k.builtin {
                    button {
                        class: DANGER_BTN,
                        r#type: "button",
                        onclick: move |_| removing.set(Some(name.clone())),
                        {t!("common-delete")}
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    rsx! {
        section { class: "space-y-3", "data-testid": "kits-taps",
            div { class: "flex items-center justify-between gap-2",
                h2 { class: "text-base font-semibold text-ink", {t!("kits-taps")} }
                if can_write {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| adding.set(true),
                        {t!("kits-tap-add")}
                    }
                }
            }
            p { class: FIELD_HELP, {t!("kits-taps-help")} }
            ListStates {
                state,
                is_empty: rows.is_empty(),
                empty_message: String::new(),
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|k: &KitTap| k.name.clone()),
                }
            }
        }
        if adding() {
            TapForm {
                on_close: move |_| adding.set(false),
                on_saved: move |_| {
                    adding.set(false);
                    on_change.call(());
                },
            }
        }
        if let Some(name) = removing() {
            ConfirmDialog {
                title: t!("kits-tap-delete-title", name : name.clone()).to_string(),
                message: t!("kits-tap-delete-message").to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(None),
                on_confirm: move |_| {
                    let name = name.clone();
                    removing.set(None);
                    spawn(async move {
                        match api::kits::remove_tap(&name).await {
                            Ok(()) => on_change.call(()),
                            Err(e) => toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

#[component]
fn TapForm(on_close: EventHandler<()>, on_saved: EventHandler<()>) -> Element {
    let mut name = use_signal(String::new);
    let mut url = use_signal(String::new);
    let mut token = use_signal(String::new);
    let mut key = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let valid = !name().trim().is_empty() && url().trim().starts_with("https://");
    let submit = move |_| {
        let some = |s: String| (!s.trim().is_empty()).then_some(s);
        let input = KitTapInput {
            name: name().trim().to_string(),
            url: url().trim().to_string(),
            token: some(token()),
            public_key: some(key()),
        };
        busy.set(true);
        spawn(async move {
            match api::kits::add_tap(&input).await {
                Ok(_) => on_saved.call(()),
                Err(e) => toasts::error(localize(&e)),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("kits-tap-add").to_string(),
            submit_label: t!("kits-tap-add").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid,
            div { class: "space-y-4",
                div {
                    label { class: FIELD_LABEL, r#for: "tap-name", {t!("kits-tap-name")} }
                    input {
                        id: "tap-name",
                        class: INPUT,
                        value: "{name}",
                        placeholder: "ops",
                        oninput: move |e| name.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("kits-tap-name-help")} }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "tap-url", {t!("kits-tap-url")} }
                    input {
                        id: "tap-url",
                        class: INPUT,
                        r#type: "url",
                        value: "{url}",
                        placeholder: "https://git.example.com/ops/kits",
                        oninput: move |e| url.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("kits-tap-url-help")} }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "tap-token", {t!("kits-tap-token")} }
                    input {
                        id: "tap-token",
                        class: INPUT,
                        r#type: "password",
                        autocomplete: "off",
                        value: "{token}",
                        oninput: move |e| token.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("kits-tap-token-help")} }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "tap-key", {t!("kits-tap-key")} }
                    textarea {
                        id: "tap-key",
                        class: "{INPUT} font-mono",
                        rows: "4",
                        value: "{key}",
                        placeholder: "-----BEGIN PUBLIC KEY-----",
                        oninput: move |e| key.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("kits-tap-key-help")} }
                }
            }
        }
    }
}
