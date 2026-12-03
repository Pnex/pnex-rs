//! Versions of a dashboard in the common drawer (D221):
//! - **Open** a version → the editor takes that layout (saving creates
//!   v(n+1));
//! - **Restore** → moves the **live** pointer back (media school, no new
//!   version is created).

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::confirm::ConfirmDialog;
use crate::components::versions_drawer::{VersionRow, VersionsDrawer as Drawer};
use crate::state::toasts;

use super::EditorCx;

#[component]
pub fn VersionsDrawer(
    mut cx: EditorCx,
    on_close: Callback<()>,
    on_changed: EventHandler<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    // Every version with its layout: Compare needs the text of both sides.
    let versions = use_resource(move || {
        let _ = reload();
        let id = cx.dashboard_id.cloned();
        async move {
            let list = api::dashboards::versions(&id).await?;
            let details = futures::future::join_all(
                list.iter()
                    .map(|v| api::dashboards::version_detail(&id, v.version_number)),
            )
            .await;
            details.into_iter().collect::<Result<Vec<_>, _>>()
        }
    });
    let mut restoring: Signal<Option<i64>> = use_signal(|| None);
    let all = match &*versions.value().read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    let active = all
        .iter()
        .find(|v| v.current)
        .map_or(0, |v| v.version_number as i32);
    let rows = versions.value().read().clone().map(|r| {
        r.map(|list| {
            list.iter()
                .map(|v| VersionRow {
                    version: v.version_number as i32,
                    yaml: serde_json::to_string_pretty(&v.layout).unwrap_or_default(),
                    created_at: v.created_at.clone(),
                    provenance: Some(v.provenance.clone()),
                    note: None,
                })
                .collect()
        })
    });
    rsx! {
        Drawer {
            rows,
            active_version: active,
            can_write: crate::state::access::can("dashboards:write"),
            approve: Some(("dashboard", cx.dashboard_id.cloned())),
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| {
                if let Some(v) = all.iter().find(|v| v.version_number == i64::from(row.version))
                {
                    let previous = cx.layout.read().clone();
                    cx.history.with_mut(|h| h.push(&previous));
                    cx.layout.set(v.layout.clone());
                    cx.selected.set(None);
                    cx.violations.set(Vec::new());
                    on_close.call(());
                }
            },
            on_restore: move |n: i32| restoring.set(Some(i64::from(n))),
        }

        if let Some(n) = restoring() {
            ConfirmDialog {
                key: "restore-{n}",
                title: t!("ver-restore").to_string(),
                message: t!("ver-restore-confirm", n : n).to_string(),
                confirm_label: t!("ver-restore").to_string(),
                on_confirm: move |_| {
                    restoring.set(None);
                    let id = cx.dashboard_id.cloned();
                    let restored_msg = t!("ver-restored", n : n).to_string();
                    spawn(async move {
                        match api::dashboards::restore(&id, n).await {
                            Ok(d) => {
                                cx.saved_version.set(d.current_version_number);
                                cx.saved_layout.set(d.layout.clone());
                                cx.layout.set(d.layout);
                                toasts::success(restored_msg);
                                on_changed.call(());
                                let next = reload() + 1;
                                reload.set(next);
                            }
                            Err(e) => toasts::error(e),
                        }
                    });
                },
                on_cancel: move |_| restoring.set(None),
            }
        }
    }
}
