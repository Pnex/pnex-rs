//! Version history drawer + publication block (publish a version,
//! unpublish, copyable public link) — `flow_editor/versions.rs` style.
//!
//! `tour_id` String prop: each closure gets **its own named local
//! clone** (CanvasNode style "one local clone per closure") — a `move`
//! closure cannot share a String with its siblings.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::confirm::ConfirmDialog;
use crate::components::ui::{BTN_DANGER, BTN_SECONDARY_SM};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer as Drawer};
use crate::state::toasts;

/// Versions of a tour in the common drawer (D221), with the publication
/// block above them. `on_loaded`: version to load into the editor
/// (restore by editing); `on_changed`: the tour changed server-side
/// (publish/unpublish/share).
#[component]
pub(crate) fn VersionsDrawer(
    tour_id: String,
    can_write: bool,
    share_token: Option<String>,
    published_version: Option<i64>,
    on_close: Callback<()>,
    on_loaded: Callback<pnex_core::TourVersionDetail>,
    on_changed: Callback<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let tour_id_versions = tour_id.clone();
    // Every version with its document: Compare needs the text of both sides.
    let versions = use_resource(move || {
        let _ = reload();
        let tour_id = tour_id_versions.clone();
        async move {
            let list = api::tours::versions(&tour_id, 50, 0).await?.results;
            let details = futures::future::join_all(
                list.iter()
                    .map(|v| api::tours::version(&tour_id, v.version_number)),
            )
            .await;
            details.into_iter().collect::<Result<Vec<_>, _>>()
        }
    });
    let mut confirm_publish = use_signal(|| None::<i64>);
    let mut busy = use_signal(|| false);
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

    // One named local clone per closure.
    let tour_id_publish_latest = tour_id.clone();
    let tour_id_unpublish = tour_id.clone();
    let tour_id_share = tour_id.clone();
    let tour_id_revoke = tour_id.clone();

    rsx! {
        Drawer {
            rows,
            active_version: published_version.map_or(0, |v| v as i32),
            can_write,
            restore_label: Some(t!("studio-versions-publish").to_string()),
            approve: Some(("tour", tour_id.clone())),
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| {
                if let Some(v) = all.iter().find(|v| v.version_number == i64::from(row.version))
                {
                    on_loaded.call(v.clone());
                }
            },
            on_restore: move |n: i32| confirm_publish.set(Some(i64::from(n))),
            // ─── Publication (writers) ───
            if can_write {
                div { class: "px-4 py-3 border-b border-gray-200 space-y-2 bg-gray-50",
                    div { class: "flex items-center gap-2 text-xs",
                        if let Some(version) = published_version {
                            span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800",
                                {t!("studio-published-tag", version : version)}
                            }
                        } else {
                            span { class: "text-gray-500", {t!("studio-publish-none")} }
                        }
                    }
                    div { class: "flex flex-wrap gap-2",
                        button {
                            class: "px-3 py-1.5 text-xs bg-emerald-600 text-white rounded-lg hover:bg-emerald-700 transition-colors font-medium disabled:opacity-40",
                            disabled: busy(),
                            onclick: move |_| {
                                busy.set(true);
                                let id = tour_id_publish_latest.clone();
                                spawn(async move {
                                    match api::tours::publish(&id, None).await {
                                        Ok(_) => {
                                            toasts::success("toast-tour-published");
                                            on_changed.call(());
                                            reload.with_mut(|r| *r += 1);
                                        }
                                        Err(err) => toasts::error(err),
                                    }
                                    busy.set(false);
                                });
                            },
                            {t!("studio-publish-latest")}
                        }
                        if published_version.is_some() {
                            button {
                                class: BTN_SECONDARY_SM,
                                disabled: busy(),
                                onclick: move |_| {
                                    busy.set(true);
                                    let id = tour_id_unpublish.clone();
                                    spawn(async move {
                                        match api::tours::unpublish(&id).await {
                                            Ok(_) => {
                                                toasts::success("toast-tour-unpublished");
                                                on_changed.call(());
                                                reload.with_mut(|r| *r += 1);
                                            }
                                            Err(err) => toasts::error(err),
                                        }
                                        busy.set(false);
                                    });
                                },
                                {t!("studio-unpublish")}
                            }
                        }
                        {
                            match share_token.clone() {
                                Some(token) => rsx! {
                                    button {
                                        class: "px-3 py-1.5 text-xs text-signal-700 bg-white border border-signal-300 rounded-lg hover:bg-signal-50 transition-colors",
                                        onclick: move |_| {
                                            let url = api::tours::share_url(&token);
                                            crate::util::copy_text(&url);
                                            toasts::success("toast-tour-share-copied");
                                        },
                                        {t!("studio-share-copy")}
                                    }
                                    button {
                                        class: BTN_DANGER,
                                        onclick: move |_| {
                                            busy.set(true);
                                            let id = tour_id_revoke.clone();
                                            spawn(async move {
                                                match api::tours::revoke_share(&id).await {
                                                    Ok(_) => {
                                                        toasts::success("toast-tour-share-revoked");
                                                        on_changed.call(());
                                                        reload.with_mut(|r| *r += 1);
                                                    }
                                                    Err(err) => toasts::error(err),
                                                }
                                                busy.set(false);
                                            });
                                        },
                                        {t!("studio-share-revoke")}
                                    }
                                },
                                None => rsx! {
                                    button {
                                        class: "px-3 py-1.5 text-xs text-signal-700 bg-white border border-signal-300 rounded-lg hover:bg-signal-50 transition-colors disabled:opacity-40",
                                        disabled: busy() || published_version.is_none(),
                                        title: if published_version.is_none() { t!("studio-share-needs-publish") } else { "".to_string() },
                                        onclick: move |_| {
                                            busy.set(true);
                                            let id = tour_id_share.clone();
                                            spawn(async move {
                                                match api::tours::share(&id).await {
                                                    Ok(_) => {
                                                        toasts::success("toast-tour-shared");
                                                        on_changed.call(());
                                                        reload.with_mut(|r| *r += 1);
                                                    }
                                                    Err(err) => toasts::error(err),
                                                }
                                                busy.set(false);
                                            });
                                        },
                                        {t!("studio-share")}
                                    }
                                },
                            }
                        }
                    }
                }
            }
        }

        // Confirmation: publish an earlier version (= re-pointing).
        if let Some(version_number) = confirm_publish() {
            ConfirmDialog {
                key: "publish-{version_number}",
                title: t!("studio-versions-publish-confirm-title"),
                message: format!("v{version_number} — {}", t!("studio-versions-publish-confirm-message")),
                confirm_label: t!("studio-versions-publish"),
                on_confirm: move |_| {
                    confirm_publish.set(None);
                    if busy() {
                        return;
                    }
                    busy.set(true);
                    let id = tour_id.clone();
                    spawn(async move {
                        match api::tours::publish(&id, Some(version_number)).await {
                            Ok(_) => {
                                toasts::success("toast-tour-published");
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
