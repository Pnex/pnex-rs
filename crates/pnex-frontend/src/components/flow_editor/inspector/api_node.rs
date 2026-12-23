use std::collections::BTreeMap;

use super::helpers::*;
use super::*;

use crate::components::modal::{Modal, MODAL_FOOTER};
use crate::components::ui::{BTN_PRIMARY, BTN_SECONDARY, FIELD_LABEL};
use crate::pages::pipelines::connectors::CopyField;
use crate::state::toasts;
use pnex_core::flow_api::{ApiInConfig, ApiMethod, ApiOutConfig, CallMode, ROUTE_PREFIX};

// ─────────────── api-in / api-out (business-automation.md D1417) ───────────────

const INPUT: &str = "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm";
const AREA: &str = "w-full px-2 py-1 border border-gray-300 rounded-lg text-xs font-mono";

/// `field = rule`, one per line.
fn lines_of(map: &BTreeMap<String, String>) -> String {
    map.iter()
        .map(|(k, v)| format!("{k} = {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn map_of(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

fn callers_of(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| match c.starts_with("role:") {
            true => c.to_string(),
            false => format!("role:{c}"),
        })
        .collect()
}

/// Exposed route inspector: the route, its method and mode, the mapping, the callers.
#[component]
pub(super) fn ApiInForm(mut cx: EditorCx, initial: ApiInConfig, can_write: bool) -> Element {
    let mut route = use_signal(|| initial.route.clone());
    let mut method = use_signal(|| initial.method);
    let mut mode = use_signal(|| initial.mode);
    let mut timeout = use_signal(|| initial.sync_timeout().to_string());
    let mut map = use_signal(|| lines_of(&initial.map));
    let callers_text = initial
        .callers
        .iter()
        .map(|c| c.trim_start_matches("role:"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut callers = use_signal(move || callers_text);
    let mut run_as = use_signal(|| initial.service_account().unwrap_or_default().to_string());
    let mut save = move || {
        let next = ApiInConfig {
            route: route().trim().trim_matches('/').to_string(),
            method: method(),
            mode: mode(),
            sync_timeout_s: timeout().trim().parse().ok(),
            map: map_of(&map()),
            callers: callers_of(&callers()),
            run_as: Some(run_as().trim().to_string())
                .filter(|n| !n.is_empty())
                .map(|n| format!("service_account:{n}")),
        };
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::ApiIn { config } = &mut node.kind {
                *config = next;
            }
        });
    };
    let url = format!("{} {}{}", method().as_str(), ROUTE_PREFIX, route());

    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-api-in-help")} }
            label { class: FIELD_LABEL, r#for: "api-in-route", {t!("flows-api-in-route")} }
            input {
                id: "api-in-route",
                class: INPUT,
                "data-testid": "api-in-route",
                placeholder: "orders/{{customer_id}}",
                disabled: !can_write,
                value: "{route}",
                oninput: move |e| route.set(e.value()),
                onchange: move |_| save(),
            }
            p { class: "text-xs text-gray-500 font-mono break-all", "{url}" }
            label { class: FIELD_LABEL, r#for: "api-in-method", {t!("flows-api-in-method")} }
            select {
                id: "api-in-method",
                class: INPUT,
                disabled: !can_write,
                onchange: move |e| {
                    method.set(if e.value() == "get" { ApiMethod::Get } else { ApiMethod::Post });
                    save();
                },
                option { value: "post", selected: method() == ApiMethod::Post, "POST" }
                option { value: "get", selected: method() == ApiMethod::Get, "GET" }
            }
            label { class: FIELD_LABEL, r#for: "api-in-mode", {t!("flows-api-in-mode")} }
            select {
                id: "api-in-mode",
                class: INPUT,
                "data-testid": "api-in-mode",
                disabled: !can_write,
                onchange: move |e| {
                    mode.set(
                        match e.value().as_str() {
                            "sync" => CallMode::Sync,
                            "async" => CallMode::Async,
                            _ => CallMode::Auto,
                        },
                    );
                    save();
                },
                option { value: "auto", selected: mode() == CallMode::Auto,
                    {t!("flows-api-in-mode-auto")}
                }
                option { value: "sync", selected: mode() == CallMode::Sync,
                    {t!("flows-api-in-mode-sync")}
                }
                option { value: "async", selected: mode() == CallMode::Async,
                    {t!("flows-api-in-mode-async")}
                }
            }
            label { class: FIELD_LABEL, r#for: "api-in-timeout", {t!("flows-api-in-timeout")} }
            input {
                id: "api-in-timeout",
                class: INPUT,
                r#type: "number",
                min: "1",
                max: "120",
                disabled: !can_write,
                value: "{timeout}",
                oninput: move |e| timeout.set(e.value()),
                onchange: move |_| save(),
            }
            label { class: FIELD_LABEL, r#for: "api-in-map", {t!("flows-api-in-map")} }
            textarea {
                id: "api-in-map",
                class: AREA,
                "data-testid": "api-in-map",
                rows: "5",
                placeholder: "customer_id = path.customer_id",
                disabled: !can_write,
                value: "{map}",
                oninput: move |e| map.set(e.value()),
                onchange: move |_| save(),
            }
            p { class: "text-xs text-gray-500", {t!("flows-api-in-map-help")} }
            label { class: FIELD_LABEL, r#for: "api-in-callers", {t!("flows-api-in-callers")} }
            input {
                id: "api-in-callers",
                class: INPUT,
                disabled: !can_write,
                value: "{callers}",
                oninput: move |e| callers.set(e.value()),
                onchange: move |_| save(),
            }
            p { class: "text-xs text-gray-500", {t!("flows-api-in-callers-help")} }
            label { class: FIELD_LABEL, r#for: "api-in-run-as", {t!("flows-api-in-run-as")} }
            input {
                id: "api-in-run-as",
                class: INPUT,
                "data-testid": "api-in-run-as",
                disabled: !can_write,
                value: "{run_as}",
                oninput: move |e| run_as.set(e.value()),
                onchange: move |_| save(),
            }
            p { class: "text-xs text-gray-500", {t!("flows-api-in-run-as-help")} }
            if crate::state::access::can("flows:expose") {
                CallbackKeyRenew {}
            }
        }
    }
}

/// The callback key just made, shown once by the editor (D1425).
#[derive(Clone, Copy)]
pub(crate) struct CallbackKeyShown {
    pub flow_id: i64,
    pub key: Signal<Option<String>>,
}

#[component]
fn CallbackKeyRenew() -> Element {
    let CallbackKeyShown {
        flow_id,
        key: mut shown,
    } = use_context::<CallbackKeyShown>();
    let mut busy = use_signal(|| false);
    let renew = move |_| {
        busy.set(true);
        spawn(async move {
            match crate::api::flows::renew_callback_key(flow_id).await {
                Ok(k) => shown.set(Some(k)),
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    rsx! {
        p { class: "text-xs text-gray-500", {t!("flows-api-in-callback-help")} }
        button {
            r#type: "button",
            class: BTN_SECONDARY,
            "data-testid": "api-in-callback-renew",
            disabled: busy(),
            onclick: renew,
            {t!("flows-api-in-callback-renew")}
        }
    }
}

/// The callback key of the flow: shown this once.
#[component]
pub(crate) fn CallbackKeyModal(secret: String, on_close: EventHandler<()>) -> Element {
    rsx! {
        Modal {
            title: t!("flows-callback-key-title").to_string(),
            max_width: "max-w-lg".to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "space-y-4",
                p { class: "text-sm text-ink", {t!("flows-callback-key-once")} }
                CopyField {
                    id: "flow-callback-key",
                    label: t!("flows-callback-key").to_string(),
                    value: secret,
                }
                div { class: MODAL_FOOTER,
                    button {
                        r#type: "button",
                        class: BTN_PRIMARY,
                        onclick: move |_| on_close.call(()),
                        {t!("flows-callback-key-done")}
                    }
                }
            }
        }
    }
}

/// Answer inspector: the fields of the answer, each read from the message.
#[component]
pub(super) fn ApiOutForm(mut cx: EditorCx, initial: ApiOutConfig, can_write: bool) -> Element {
    let mut body = use_signal(|| lines_of(&initial.body));
    let mut save = move || {
        let next = ApiOutConfig {
            body: map_of(&body()),
        };
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::ApiOut { config } = &mut node.kind {
                *config = next;
            }
        });
    };

    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-api-out-help")} }
            label { class: FIELD_LABEL, r#for: "api-out-body", {t!("flows-api-out-body")} }
            textarea {
                id: "api-out-body",
                class: AREA,
                "data-testid": "api-out-body",
                rows: "4",
                placeholder: "orders = payload.rows",
                disabled: !can_write,
                value: "{body}",
                oninput: move |e| body.set(e.value()),
                onchange: move |_| save(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_give_the_mapping_back() {
        let map = map_of("a = path.a\n\nb = query.b | default(\"x=y\")\nbroken");
        assert_eq!(map["b"], "query.b | default(\"x=y\")");
        assert_eq!(map.len(), 2);
        assert_eq!(map_of(&lines_of(&map)), map);
        assert_eq!(
            callers_of("portal, role:admin,"),
            ["role:portal", "role:admin"]
        );
    }
}
