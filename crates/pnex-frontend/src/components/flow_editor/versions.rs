//! Versions of a flow in the common drawer (D221): Open loads a version
//! into the editor, Compare diffs its graph, Deploy runs an older version
//! (= server rollback, no new version).

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::confirm::ConfirmDialog;
use crate::components::versions_drawer::{VersionRow, VersionsDrawer as Drawer};
use crate::state::toasts;

/// `on_loaded` passes the version to load into the editor (the graph is
/// applied by `FlowEditor`); `on_deployed` is called after a rollback.
#[component]
pub(crate) fn VersionsDrawer(
    flow_id: i64,
    can_write: bool,
    on_close: Callback<()>,
    on_loaded: Callback<pnex_core::FlowVersionDetail>,
    on_deployed: Callback<()>,
) -> Element {
    // Every version with its graph: Compare needs the text of both sides.
    let versions = use_resource(move || async move {
        let list = api::flows::versions(flow_id, 50, 0).await?.results;
        let details = futures::future::join_all(
            list.iter()
                .map(|v| api::flows::version(flow_id, v.version_number)),
        )
        .await;
        details.into_iter().collect::<Result<Vec<_>, _>>()
    });
    let mut confirm_deploy = use_signal(|| None::<i32>);
    let mut deploying = use_signal(|| false);
    let all = match &*versions.value().read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    // Active = the deployed version, else the latest saved one.
    let active = all
        .iter()
        .find(|v| v.deployed)
        .or(all.first())
        .map_or(0, |v| v.version_number as i32);
    let rows = versions.value().read().clone().map(|r| {
        r.map(|list| {
            list.iter()
                .map(|v| VersionRow {
                    version: v.version_number as i32,
                    yaml: serde_json::to_string_pretty(&v.graph).unwrap_or_default(),
                    created_at: v.created_at.clone(),
                    provenance: Some(v.provenance.clone()),
                    note: v.note.clone(),
                })
                .collect()
        })
    });
    rsx! {
        Drawer {
            rows,
            active_version: active,
            can_write,
            restore_label: Some(t!("flows-versions-deploy").to_string()),
            approve: Some(("flow", flow_id.to_string())),
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| {
                if let Some(v) = all.iter().find(|v| v.version_number == i64::from(row.version))
                {
                    on_loaded.call(v.clone());
                }
            },
            on_restore: move |n: i32| confirm_deploy.set(Some(n)),
        }
        // Confirmation of deploying an older version (= rollback).
        if let Some(version_number) = confirm_deploy() {
            ConfirmDialog {
                key: "deploy-{version_number}",
                title: t!("flows-versions-deploy-confirm-title"),
                message: format!("v{version_number} — {}", t!("flows-versions-deploy-confirm-message")),
                confirm_label: t!("flows-versions-deploy"),
                on_confirm: move |_| {
                    confirm_deploy.set(None);
                    if deploying() {
                        return;
                    }
                    deploying.set(true);
                    spawn(async move {
                        match api::flows::rollback(flow_id, i64::from(version_number)).await {
                            Ok(_) => {
                                toasts::success("toast-flow-deployed");
                                on_deployed.call(());
                            }
                            Err(err) => toasts::error(err),
                        }
                        deploying.set(false);
                    });
                },
                on_cancel: move |_| confirm_deploy.set(None),
            }
        }
    }
}
