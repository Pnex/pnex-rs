//! The address of a request written in a flow without a connector (connectors.md D1237).
//! Secret fields are vault slots (security.md S5).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::named_query::node::{DirectAuth, DirectProxy, DirectTarget};
use pnex_core::SecretSlot;

use crate::components::secret_field::{can_manage_secrets, SecretSlotField};
use crate::components::ui::{FIELD_HELP, FIELD_LABEL, INPUT};

#[component]
pub fn TargetFields(
    target: DirectTarget,
    can_write: bool,
    on_change: EventHandler<DirectTarget>,
) -> Element {
    // The graph holds the truth (a save turns a typed secret into a reference): mirrored
    // for the handlers, never read by the render.
    let mut now = use_signal(|| target.clone());
    if *now.peek() != target {
        now.set(target.clone());
    }
    let edit = move |f: Box<dyn FnOnce(&mut DirectTarget)>| {
        let mut next = now.peek().clone();
        f(&mut next);
        on_change.call(next);
    };
    let can_manage = can_write && can_manage_secrets();
    let auth = match &target.auth {
        DirectAuth::None => "none",
        DirectAuth::Basic { .. } => "basic",
        DirectAuth::Bearer { .. } => "bearer",
        DirectAuth::Header { .. } => "header",
    };
    // The word beside the secret, the label of the secret, and the secret itself.
    let (word, secret) = match &target.auth {
        DirectAuth::None => (None, None),
        DirectAuth::Basic { username, password } => (
            Some((t!("nr-target-username").to_string(), username.clone())),
            Some((t!("nr-target-password").to_string(), password.clone())),
        ),
        DirectAuth::Bearer { token } => (
            None,
            Some((t!("nr-target-token").to_string(), token.clone())),
        ),
        DirectAuth::Header { name, value } => (
            Some((t!("nr-target-header-name").to_string(), name.clone())),
            Some((t!("nr-target-header-value").to_string(), value.clone())),
        ),
    };
    let proxied = matches!(target.proxy, DirectProxy::Custom { .. });
    rsx! {
        div { class: "space-y-3",
            div {
                label { class: FIELD_LABEL, r#for: "nr-target-url", {t!("nr-target-url")} }
                input {
                    id: "nr-target-url",
                    class: "{INPUT} font-mono",
                    r#type: "url",
                    placeholder: "https://api.example.com/v1",
                    disabled: !can_write,
                    value: "{target.url}",
                    oninput: move |e| {
                        let url = e.value().trim().to_string();
                        edit(Box::new(move |t| t.url = url));
                    },
                }
                p { class: FIELD_HELP, {t!("nr-target-url-help")} }
            }
            div {
                label { class: FIELD_LABEL, r#for: "nr-target-auth", {t!("nr-target-auth")} }
                select {
                    id: "nr-target-auth",
                    class: INPUT,
                    disabled: !can_write,
                    onchange: move |e| {
                        let auth = match e.value().as_str() {
                            "basic" => {
                                DirectAuth::Basic {
                                    username: String::new(),
                                    password: SecretSlot::Unset,
                                }
                            }
                            "bearer" => {
                                DirectAuth::Bearer {
                                    token: SecretSlot::Unset,
                                }
                            }
                            "header" => {
                                DirectAuth::Header {
                                    name: String::new(),
                                    value: SecretSlot::Unset,
                                }
                            }
                            _ => DirectAuth::None,
                        };
                        edit(Box::new(move |t| t.auth = auth));
                    },
                    option { value: "none", selected: auth == "none", {t!("nr-target-auth-none")} }
                    option { value: "bearer", selected: auth == "bearer",
                        {t!("nr-target-auth-bearer")}
                    }
                    option { value: "header", selected: auth == "header",
                        {t!("nr-target-auth-header")}
                    }
                    option { value: "basic", selected: auth == "basic", {t!("nr-target-auth-basic")} }
                }
            }
            if let Some((label, value)) = word {
                div {
                    label { class: FIELD_LABEL, r#for: "nr-target-word", "{label}" }
                    input {
                        id: "nr-target-word",
                        class: INPUT,
                        disabled: !can_write,
                        value: "{value}",
                        oninput: move |e| {
                            let typed = e.value();
                            edit(
                                Box::new(move |t| {
                                    if let DirectAuth::Basic { username: w, .. }
                                    | DirectAuth::Header { name: w, .. } = &mut t.auth
                                    {
                                        *w = typed;
                                    }
                                }),
                            );
                        },
                    }
                }
            }
            if let Some((label, slot)) = secret {
                SecretSlotField {
                    key: "{auth}",
                    label,
                    slot,
                    can_manage,
                    read_only: !can_write,
                    on_change: move |next: SecretSlot| {
                        edit(
                            Box::new(move |t| {
                                if let DirectAuth::Basic { password: s, .. }
                                | DirectAuth::Bearer { token: s }
                                | DirectAuth::Header { value: s, .. } = &mut t.auth
                                {
                                    *s = next;
                                }
                            }),
                        );
                    },
                }
            }
            label { class: "flex items-center gap-2 text-sm text-ink",
                input {
                    r#type: "checkbox",
                    disabled: !can_write,
                    checked: proxied,
                    onchange: move |e| {
                        let proxy = if e.checked() {
                            DirectProxy::Custom {
                                url: String::new(),
                                username: None,
                                password: SecretSlot::Unset,
                            }
                        } else {
                            DirectProxy::None
                        };
                        edit(Box::new(move |t| t.proxy = proxy));
                    },
                }
                {t!("nr-target-proxy")}
            }
            if let DirectProxy::Custom { url, username, password } = target.proxy.clone() {
                div { class: "space-y-3 border-l border-line pl-3",
                    div {
                        label { class: FIELD_LABEL, r#for: "nr-proxy-url",
                            {t!("nr-target-proxy-url")}
                        }
                        input {
                            id: "nr-proxy-url",
                            class: "{INPUT} font-mono",
                            placeholder: "http://proxy.example.com:3128",
                            disabled: !can_write,
                            value: "{url}",
                            oninput: move |e| {
                                let typed = e.value().trim().to_string();
                                edit(
                                    Box::new(move |t| {
                                        if let DirectProxy::Custom { url, .. } = &mut t.proxy {
                                            *url = typed;
                                        }
                                    }),
                                );
                            },
                        }
                    }
                    div {
                        label { class: FIELD_LABEL, r#for: "nr-proxy-user",
                            {t!("nr-target-username")}
                        }
                        input {
                            id: "nr-proxy-user",
                            class: INPUT,
                            disabled: !can_write,
                            value: username.clone().unwrap_or_default(),
                            oninput: move |e| {
                                let typed = Some(e.value()).filter(|u| !u.is_empty());
                                edit(
                                    Box::new(move |t| {
                                        if let DirectProxy::Custom { username, .. } = &mut t.proxy {
                                            *username = typed;
                                        }
                                    }),
                                );
                            },
                        }
                    }
                    SecretSlotField {
                        label: t!("nr-target-password").to_string(),
                        slot: password,
                        can_manage,
                        read_only: !can_write,
                        on_change: move |next: SecretSlot| {
                            edit(
                                Box::new(move |t| {
                                    if let DirectProxy::Custom { password, .. } = &mut t.proxy {
                                        *password = next;
                                    }
                                }),
                            );
                        },
                    }
                }
            }
        }
    }
}
