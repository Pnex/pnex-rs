//! Who decides when a service account applies manifests (api.md D1355), on the service
//! accounts tab.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::manifest::ManifestApproval;
use pnex_core::ontology::proposal::Routing;

use crate::api;
use crate::components::assignee_picker::use_assignee_choices;
use crate::components::crud::form::FormDialog;
use crate::components::routing_editor::{steps_label, RoutingEditor};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP};
use crate::state::access::can;
use crate::state::toasts;

#[component]
pub(super) fn MachineApproval() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut editing = use_signal(|| false);
    let choices = use_assignee_choices();
    let allowed = can("manifests:manage");
    let setting = use_resource(move || {
        let _ = reload();
        async move {
            match allowed {
                true => api::manifests::approval().await.ok(),
                false => None,
            }
        }
    });
    let Some(Some(now)) = setting() else {
        return rsx! {};
    };
    let names = choices.read().clone().unwrap_or_default();
    let who = match now.automatic {
        true => t!("machine-approval-automatic").to_string(),
        false => steps_label(&names, &now.routing.approval),
    };
    rsx! {
        section {
            class: "mb-4 flex flex-wrap items-start justify-between gap-2 rounded-md border border-line p-3",
            "data-testid": "machine-approval",
            div { class: "min-w-0 max-w-prose",
                h2 { class: "text-sm font-semibold text-ink", {t!("machine-approval-title")} }
                p { class: "mt-1 text-sm text-ink", "{who}" }
                p { class: FIELD_HELP, {t!("machine-approval-help")} }
            }
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                onclick: move |_| editing.set(true),
                {t!("access-edit")}
            }
        }
        if editing() {
            ApprovalDialog {
                now,
                on_close: move |_| editing.set(false),
                on_saved: move |_| {
                    editing.set(false);
                    reload.with_mut(|n| *n += 1);
                },
            }
        }
    }
}

#[component]
fn ApprovalDialog(
    now: ManifestApproval,
    on_close: EventHandler<()>,
    on_saved: EventHandler<()>,
) -> Element {
    let choices = use_assignee_choices();
    let names = choices.read().clone().unwrap_or_default();
    let mut automatic = use_signal(|| now.automatic);
    let mut routing = use_signal(|| Ok::<Routing, String>(now.routing.clone()));
    let mut tried = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let save = move |_| {
        tried.set(true);
        let Ok(routing) = routing() else { return };
        let new = ManifestApproval {
            automatic: automatic(),
            routing,
        };
        busy.set(true);
        spawn(async move {
            match api::manifests::set_approval(&new).await {
                Ok(_) => {
                    toasts::success("toast-saved");
                    on_saved.call(());
                }
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("machine-approval-title").to_string(),
            submit_label: t!("common-save").to_string(),
            max_width: "max-w-2xl".to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: save,
            busy: busy(),
            valid: true,
            div {
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "checkbox",
                        aria_describedby: "machine-approval-automatic-help",
                        checked: automatic(),
                        onchange: move |e| automatic.set(e.checked()),
                    }
                    {t!("machine-approval-automatic")}
                }
                p { id: "machine-approval-automatic-help", class: FIELD_HELP,
                    {t!("machine-approval-automatic-help")}
                }
            }
            RoutingEditor {
                initial: now.routing.clone(),
                choices: names,
                expires_hours: 168,
                on_change: move |r| routing.set(r),
            }
            if tried() {
                if let Err(e) = routing() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
            }
        }
    }
}
