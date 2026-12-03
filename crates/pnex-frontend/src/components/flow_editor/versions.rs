//! Version history drawer — paginated list, loading into
//! the editor, deploy of an older version (= server rollback).

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::badges::date_label;
use crate::components::confirm::ConfirmDialog;
use crate::components::gerbe::Gerbe;
use crate::state::toasts;

/// History side drawer. `on_loaded` passes the version to load
/// into the editor (the graph is applied by `FlowEditor`); `on_deployed`
/// is called after a successful deploy/rollback.
#[component]
pub(crate) fn VersionsDrawer(
    flow_id: i64,
    can_write: bool,
    on_close: Callback<()>,
    on_loaded: Callback<pnex_core::FlowVersionDetail>,
    on_deployed: Callback<()>,
) -> Element {
    let reload = use_signal(|| 0u32);
    let versions = use_resource(move || async move {
        let _ = reload();
        api::flows::versions(flow_id, 50, 0).await
    });
    let mut confirm_deploy = use_signal(|| None::<i64>);
    let mut deploying = use_signal(|| false);

    let deploy_target = confirm_deploy();
    let close = move |_| on_close.call(());

    rsx! {
        div { class: "fixed inset-0 z-40",
            // Click outside the drawer → close.
            div { class: "absolute inset-0", onclick: close }
            aside { class: "pnex-drawer-in-right absolute inset-y-0 right-0 w-96 max-w-full bg-white shadow-xl border-l border-gray-200 flex flex-col",
                div { class: "flex items-center justify-between px-4 py-3 border-b border-gray-200",
                    h3 { class: "text-sm font-semibold text-gray-900", {t!("flows-versions-title")} }
                    button {
                        class: "text-gray-500 hover:text-gray-600",
                        onclick: close,
                        {"✕"}
                    }
                }
                {
                    match &*versions.value().read() {
                        Some(Ok(paged)) if paged.results.is_empty() => rsx! {
                            p { class: "p-4 text-sm text-gray-500", {t!("flows-versions-empty")} }
                        },
                        Some(Ok(paged)) => rsx! {
                            ul { class: "flex-1 overflow-y-auto divide-y divide-gray-100",
                                for version in paged.results.clone() {
                                    li { key: "{version.id}", class: "px-4 py-3 space-y-2",
                                        div { class: "flex items-center gap-2",
                                            span { class: "text-sm font-semibold text-gray-900",
                                                {format!("v{}", version.version_number)}
                                            }
                                            if version.deployed {
                                                span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800",
                                                    {t!("flows-version-deployed-tag")}
                                                }
                                            }
                                            span { class: "text-xs text-gray-500 ml-auto", {date_label(&version.created_at)} }
                                        }
                                        div { class: "text-xs text-gray-500",
                                            crate::components::provenance::ProvenanceLine {
                                                p: version.provenance.clone(),
                                                approve: can_write.then(|| crate::components::provenance::ApproveTarget {
                                                    kind: "flow",
                                                    id: flow_id.to_string(),
                                                    n: version.version_number,
                                                }),
                                            }
                                            if let Some(note) = &version.note {
                                                p { class: "mt-0.5 text-gray-600", {note.clone()} }
                                            }
                                        }
                                        div { class: "flex items-center gap-2",
                                            button {
                                                class: "px-2 py-1 text-xs text-signal-700 bg-signal-50 border border-signal-200 rounded-lg hover:bg-signal-100 transition-colors",
                                                onclick: move |_| {
                                                    let flow_id = flow_id;
                                                    let version_number = version.version_number;
                                                    spawn(async move {
                                                        match api::flows::version(flow_id, version_number).await {
                                                            Ok(detail) => on_loaded.call(detail),
                                                            Err(err) => toasts::error(err),
                                                        }
                                                    });
                                                },
                                                {t!("flows-versions-load")}
                                            }
                                            if can_write {
                                                button {
                                                    class: "px-2 py-1 text-xs text-emerald-700 bg-emerald-50 border border-emerald-200 rounded-lg hover:bg-emerald-100 transition-colors",
                                                    onclick: move |_| confirm_deploy.set(Some(version.version_number)),
                                                    {t!("flows-versions-deploy")}
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        },
                        Some(Err(err)) => rsx! {
                            div { class: "m-4 bg-red-50 border border-red-200 rounded-lg p-3 text-sm text-red-700",
                                {err.message.clone()}
                            }
                        },
                        None => rsx! {
                            div { class: "flex-1 flex items-center justify-center",
                                Gerbe { size: 36 }
                            }
                        },
                    }
                }
            }
        }

        // Confirmation of deploying an older version (= rollback).
        if let Some(version_number) = deploy_target {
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
                        match api::flows::rollback(flow_id, version_number).await {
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
