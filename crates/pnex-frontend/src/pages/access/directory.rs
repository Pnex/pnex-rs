//! The directory of the org (iam.md §17, D1573–D1577): the address and the SCIM token its
//! administrator enters in the directory, and who decides on the people it adds.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::badges::date_label;
use crate::components::confirm::ConfirmDialog;
use crate::components::ui::{BTN_SECONDARY, BTN_SECONDARY_SM, INPUT};
use crate::state::toasts;

#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    Issue,
    Revoke,
}

#[component]
pub(super) fn DirectoryTab(reload: Signal<u32>, can_write: bool) -> Element {
    let mut state = use_resource(move || async move {
        let _ = reload();
        api::iam::directory().await
    });
    let mut token = use_signal(|| None::<String>);
    let mut confirm = use_signal(|| None::<Confirm>);
    let mut busy = use_signal(|| false);
    let address = format!("{}/scim/v2", api::config::api_base());
    let address_copy = address.clone();

    let mut issue = move || {
        busy.set(true);
        spawn(async move {
            match api::iam::issue_directory_token().await {
                Ok(t) => {
                    token.set(Some(t));
                    state.restart();
                }
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    let mut revoke = move || {
        busy.set(true);
        spawn(async move {
            match api::iam::revoke_directory_token().await {
                Ok(()) => {
                    token.set(None);
                    toasts::success("toast-directory-revoked");
                    state.restart();
                }
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    let set_automatic = move |automatic: bool| {
        spawn(async move {
            match api::iam::set_directory_automatic(automatic).await {
                Ok(_) => {
                    toasts::success("toast-saved");
                    state.restart();
                }
                Err(e) => toasts::error(e),
            }
        });
    };

    let s = match &*state.read() {
        Some(Ok(s)) => s.clone(),
        Some(Err(e)) => {
            return rsx! {
                p { class: "text-slate text-center py-12", {e.to_string()} }
            };
        }
        None => return rsx! {},
    };
    rsx! {
        div { class: "max-w-2xl space-y-6 py-4",
            p { class: "text-sm text-slate", {t!("directory-help")} }
            dl { class: "grid grid-cols-[max-content_1fr] gap-x-6 gap-y-2 text-sm",
                dt { class: "text-slate", {t!("directory-address")} }
                dd { class: "flex items-center gap-2",
                    code { class: "break-all font-mono text-xs text-ink", "{address}" }
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| {
                            crate::util::copy_text(&address_copy);
                            toasts::success("toast-copied");
                        },
                        {t!("access-copy")}
                    }
                }
                dt { class: "text-slate", {t!("directory-token")} }
                dd {
                    match &s.token_at {
                        Some(at) => t!("directory-token-since", date : date_label(at)),
                        None => t!("directory-token-none"),
                    }
                }
                dt { class: "text-slate", {t!("directory-people")} }
                dd { {t!("directory-people-count", users : s.users, proposed : s.proposed)} }
            }
            if let Some(secret) = token() {
                div { class: "rounded-md border border-signal-200 bg-signal-50 p-3 space-y-2",
                    p { class: "text-sm font-medium text-signal-800", {t!("access-secret-once")} }
                    div { class: "flex items-center gap-2",
                        code { class: "flex-1 break-all rounded-md bg-surface px-2 py-1 font-mono text-xs text-ink",
                            "{secret}"
                        }
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| {
                                crate::util::copy_text(&secret);
                                toasts::success("toast-access-secret-copied");
                            },
                            {t!("access-copy")}
                        }
                    }
                }
            }
            if can_write {
                div { class: "flex flex-wrap gap-2",
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| {
                            if s.enabled {
                                confirm.set(Some(Confirm::Issue));
                            } else {
                                issue();
                            }
                        },
                        if s.enabled {
                            {t!("directory-token-replace")}
                        } else {
                            {t!("directory-token-issue")}
                        }
                    }
                    if s.enabled {
                        button {
                            class: BTN_SECONDARY,
                            r#type: "button",
                            disabled: busy(),
                            onclick: move |_| confirm.set(Some(Confirm::Revoke)),
                            {t!("directory-token-revoke")}
                        }
                    }
                }
                label { class: "flex items-start gap-2 text-sm",
                    input {
                        r#type: "checkbox",
                        class: "mt-1",
                        checked: s.automatic,
                        onchange: move |e| set_automatic(e.checked()),
                    }
                    span {
                        span { class: "font-medium text-ink", {t!("directory-automatic")} }
                        br {}
                        span { class: "text-slate", {t!("directory-automatic-help")} }
                    }
                }
            }
            Groups { reload, can_write }
        }
        if let Some(c) = confirm() {
            ConfirmDialog {
                title: match c {
                    Confirm::Issue => t!("directory-token-replace").to_string(),
                    Confirm::Revoke => t!("directory-token-revoke").to_string(),
                },
                message: match c {
                    Confirm::Issue => t!("directory-token-replace-message").to_string(),
                    Confirm::Revoke => t!("directory-token-revoke-message").to_string(),
                },
                confirm_label: match c {
                    Confirm::Issue => t!("directory-token-replace").to_string(),
                    Confirm::Revoke => t!("directory-token-revoke").to_string(),
                },
                on_cancel: move |_| confirm.set(None),
                on_confirm: move |_| {
                    confirm.set(None);
                    match c {
                        Confirm::Issue => issue(),
                        Confirm::Revoke => revoke(),
                    }
                },
            }
        }
    }
}

/// The groups the directory sent, and the role each gives (D1577).
#[component]
fn Groups(reload: Signal<u32>, can_write: bool) -> Element {
    let mut groups = use_resource(move || async move {
        let _ = reload();
        api::iam::directory_groups().await
    });
    let set_role = move |id: String, role: String| {
        spawn(async move {
            let role = (!role.is_empty()).then_some(role);
            match api::iam::set_directory_group_role(&id, role.as_deref()).await {
                Ok(_) => {
                    toasts::success("toast-saved");
                    groups.restart();
                }
                Err(e) => toasts::error(e),
            }
        });
    };
    let list = match &*groups.read() {
        Some(Ok(g)) => g.clone(),
        Some(Err(e)) => {
            return rsx! {
                p { class: "text-sm text-slate", {e.to_string()} }
            };
        }
        None => return rsx! {},
    };
    let roles = [
        ("", t!("directory-group-no-role")),
        ("viewer", t!("access-managed-viewer")),
        ("member", t!("access-managed-member")),
        ("admin", t!("access-managed-admin")),
    ];
    rsx! {
        section { class: "space-y-2",
            h3 { class: "text-sm font-semibold text-ink", {t!("directory-groups")} }
            p { class: "text-sm text-slate", {t!("directory-groups-help")} }
            if list.is_empty() {
                p { class: "text-sm text-slate", {t!("directory-groups-empty")} }
            } else {
                table { class: "w-full text-sm",
                    thead {
                        tr { class: "text-left text-slate",
                            th { class: "py-1 font-medium", {t!("directory-group")} }
                            th { class: "py-1 font-medium", {t!("directory-people")} }
                            th { class: "py-1 font-medium", {t!("directory-group-role")} }
                        }
                    }
                    tbody {
                        for g in list {
                            tr { key: "{g.id}", class: "border-t border-line",
                                td { class: "py-2 text-ink", "{g.name}" }
                                td { class: "py-2 text-slate", "{g.members}" }
                                td { class: "py-2",
                                    select {
                                        class: INPUT,
                                        aria_label: t!("directory-group-role").to_string(),
                                        disabled: !can_write,
                                        onchange: {
                                            let id = g.id.clone();
                                            move |e: FormEvent| set_role(id.clone(), e.value())
                                        },
                                        for (value, label) in roles.iter() {
                                            option {
                                                key: "{value}",
                                                value: "{value}",
                                                selected: g.role.as_deref().unwrap_or("") == *value,
                                                {label.clone()}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
