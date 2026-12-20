//! Who decides when one service account applies manifests (api.md D1355).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::manifest::ManifestApproval;

use crate::api;
use crate::api::iam::ServiceAccount;
use crate::components::decision_dialog::DecisionDialog;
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
    let mut busy = use_signal(|| false);
    let title = t!("machine-approval-title", name : account.name.clone()).to_string();
    let save = move |(automatic, routing)| {
        let new = ManifestApproval { automatic, routing };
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
        DecisionDialog {
            title,
            help: t!("machine-approval-help").to_string(),
            automatic_label: t!("machine-approval-automatic").to_string(),
            automatic_help: t!("machine-approval-automatic-help").to_string(),
            automatic: now.automatic,
            routing: now.routing,
            expires_hours: Some(168),
            busy: busy(),
            on_close,
            on_save: save,
        }
    }
}
