//! Who decides when one service account applies manifests (api.md D1355).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::manifest::ManifestApproval;
use pnex_core::ontology::proposal::Routing;

use crate::api;
use crate::api::iam::ServiceAccount;
use crate::components::assignee_picker::use_assignee_choices;
use crate::components::crud::form::FormDialog;
use crate::components::routing_editor::RoutingEditor;
use crate::components::ui::{FIELD_ERROR, FIELD_HELP};
use crate::state::toasts;

/// Opened from the row of the account.
#[component]
pub(super) fn MachineApproval(
    account: ServiceAccount,
    on_close: EventHandler<()>,
    on_saved: EventHandler<()>,
) -> Element {
    let id = account.id.clone();
    let setting = use_resource(move || {
        let id = id.clone();
        async move { api::manifests::approval(&id).await }
    });
    use_effect(move || {
        if let Some(Err(e)) = &*setting.read() {
            toasts::error(e.clone());
            on_close.call(());
        }
    });
    let Some(Ok(now)) = setting() else {
        return rsx! {};
    };
    rsx! {
        ApprovalDialog {
            account,
            now,
            on_close,
            on_saved,
        }
    }
}

#[component]
fn ApprovalDialog(
    account: ServiceAccount,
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
        let id = account.id.clone();
        busy.set(true);
        spawn(async move {
            match api::manifests::set_approval(&id, &new).await {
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
            title: t!("machine-approval-title", name : account.name.clone()).to_string(),
            submit_label: t!("common-save").to_string(),
            max_width: "max-w-2xl".to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: save,
            busy: busy(),
            valid: true,
            p { class: FIELD_HELP, {t!("machine-approval-help")} }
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
