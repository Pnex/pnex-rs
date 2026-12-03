//! Version history drawer of an annotation layer + publishing
//! block (`tour_editor/versions.rs` pattern): publish (default =
//! latest), publish an older version (= repointing, D56),
//! unpublish, load a version into the editor.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::confirm::ConfirmDialog;
use crate::components::ui::BTN_SECONDARY_SM;
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::toasts;

/// Versions of a layer in the common drawer (D221), with the publishing
/// block above them. `on_loaded`: version to load into the editor
/// (restore by editing, D56); `on_changed`: the layer changed on the server.
#[component]
pub fn AnnotationVersionsDrawer(
    layer_id: String,
    can_write: bool,
    published_version: Option<i64>,
    on_close: Callback<()>,
    on_loaded: Callback<pnex_core::AnnotationLayerVersionDetail>,
    on_changed: Callback<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut busy = use_signal(|| false);
    let mut confirm_publish = use_signal(|| None::<i64>);
    let layer_versions = layer_id.clone();
    // Every version with its document: Compare needs the text of both sides.
    let versions = use_resource(move || {
        let _ = reload();
        let layer_id = layer_versions.clone();
        async move {
            let list = api::annotation_layers::versions(&layer_id, 50, 0)
                .await?
                .results;
            let details = futures::future::join_all(
                list.iter()
                    .map(|v| api::annotation_layers::version(&layer_id, v.version_number)),
            )
            .await;
            details.into_iter().collect::<Result<Vec<_>, _>>()
        }
    });
    let all = match &*versions.value().read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    let rows = versions.value().read().clone().map(|r| {
        r.map(|list| {
            list.iter()
                .map(|v| VersionRow {
                    version: v.version_number as i32,
                    yaml: serde_json::to_string_pretty(&v.doc).unwrap_or_default(),
                    created_at: v.created_at.clone(),
                    provenance: Some(v.provenance.clone()),
                    note: v.note.clone(),
                })
                .collect()
        })
    });
    let layer_latest = layer_id.clone();
    let layer_unpub = layer_id.clone();

    rsx! {
        VersionsDrawer {
            rows,
            active_version: published_version.map_or(0, |v| v as i32),
            can_write,
            restore_label: Some(t!("annot-versions-publish").to_string()),
            approve: Some(("annotation_layer", layer_id.clone())),
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| {
                if let Some(v) = all.iter().find(|v| v.version_number == i64::from(row.version))
                {
                    on_loaded.call(v.clone());
                }
            },
            on_restore: move |n: i32| confirm_publish.set(Some(i64::from(n))),
            if can_write {
                div { class: "px-4 py-3 border-b border-gray-200 space-y-2 bg-gray-50",
                    div { class: "flex items-center gap-2 text-xs",
                        if let Some(version) = published_version {
                            span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800",
                                {t!("annot-published-tag", version : version)}
                            }
                        } else {
                            span { class: "text-gray-500", {t!("annot-publish-none")} }
                        }
                    }
                    div { class: "flex flex-wrap gap-2",
                        button {
                            class: "px-3 py-1.5 text-xs bg-emerald-600 text-white rounded-lg hover:bg-emerald-700 transition-colors font-medium disabled:opacity-40",
                            disabled: busy(),
                            onclick: move |_| {
                                busy.set(true);
                                let id = layer_latest.clone();
                                spawn(async move {
                                    match api::annotation_layers::publish(&id, None).await {
                                        Ok(_) => {
                                            toasts::success(t!("toast-annot-published"));
                                            on_changed.call(());
                                            reload.with_mut(|r| *r += 1);
                                        }
                                        Err(err) => toasts::error(err),
                                    }
                                    busy.set(false);
                                });
                            },
                            {t!("annot-publish-latest")}
                        }
                        if published_version.is_some() {
                            button {
                                class: BTN_SECONDARY_SM,
                                disabled: busy(),
                                onclick: move |_| {
                                    busy.set(true);
                                    let id = layer_unpub.clone();
                                    spawn(async move {
                                        match api::annotation_layers::unpublish(&id).await {
                                            Ok(_) => {
                                                toasts::success(t!("toast-annot-unpublished"));
                                                on_changed.call(());
                                                reload.with_mut(|r| *r += 1);
                                            }
                                            Err(err) => toasts::error(err),
                                        }
                                        busy.set(false);
                                    });
                                },
                                {t!("annot-unpublish")}
                            }
                        }
                    }
                }
            }
        }

        // Confirmation: publish an older version (= repointing, D56).
        if let Some(version_number) = confirm_publish() {
            ConfirmDialog {
                key: "annot-publish-{version_number}",
                title: t!("annot-versions-publish-confirm-title"),
                message: format!("v{version_number} — {}", t!("annot-versions-publish-confirm-message")),
                confirm_label: t!("annot-publish-latest"),
                on_confirm: move |_| {
                    confirm_publish.set(None);
                    if busy() {
                        return;
                    }
                    busy.set(true);
                    let id = layer_id.clone();
                    spawn(async move {
                        match api::annotation_layers::publish(&id, Some(version_number)).await {
                            Ok(_) => {
                                toasts::success(t!("toast-annot-published"));
                                on_changed.call(());
                                reload.with_mut(|r| *r += 1);
                            }
                            Err(err) => toasts::error(err),
                        }
                        busy.set(false);
                    });
                },
                on_cancel: move |_| confirm_publish.set(None),
            }
        }
    }
}
