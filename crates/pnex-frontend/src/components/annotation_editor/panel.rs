//! Edit panel of an annotation set (D59 + UX pivots 2026-09-16)
//! — the set is imposed by the dedicated page (Data > Annotations): declared
//! media (000027) or tour (000028 — the media follows the navigated scene via
//! `media_override`). Append-only versioning (save = PATCH, optimistic 409),
//! publishable. Items of the current media (list + inspector), place mode
//! (pano click), adjustment drag, versions + publication drawer.
//! Applying the (editable) markers is an effect of the PANEL — the
//! TourViewer passes annotations_enabled=false as soon as the panel is
//! mounted (a single writer of the host at a time).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{validate_annotation_doc, AnnotationGeometry, UpdateAnnotationLayer};

use crate::api;
use crate::api::annotation_layers::{classify_save_error, SaveError};
use crate::components::annotation_editor::inspector::AnnotationInspector;
use crate::components::annotation_editor::state::{
    adopt_bound_controls, has_item, item_rows, item_rows_flat, item_rows_splat, move_item,
    move_item_splat, place_item, place_item_splat, AnnotationEditorCx, EditorItemRow,
};
use crate::components::annotation_editor::versions::AnnotationVersionsDrawer;
use crate::components::modal::Modal;
use crate::components::ui::{BTN_DANGER_SOLID, BTN_SECONDARY_SM};
use crate::tour_viewer as bridge;
use crate::tour_viewer::{AnnotMarkerView, AnnotNs, SplatMarkerView};

#[component]
pub fn AnnotationLayerPanel(
    /// Edited set (dedicated page — object list).
    layer_id: String,
    /// Current media carried by the caller: fixed for a media set
    /// (000027), media of the navigated scene for a tour set
    /// (000028). The panel follows it.
    media_override: ReadSignal<Option<String>>,
    host_id: String,
    can_write: bool,
    /// Editor state (Copy signals) — owned by the caller: the page renders
    /// the FLAT markers itself (pannellum hotspots only carry the
    /// equirect).
    cx: AnnotationEditorCx,
    /// Kind of the annotated media: `panorama` (sphere geometry), otherwise
    /// flat (photo/floorplan — x/y as a fraction of the container).
    media_kind: String,
) -> Element {
    let is_pano = media_kind == "panorama";
    let is_splat = media_kind == "splat";
    // Viewer whose glue the panel drives (flat images are drawn by the page).
    let ns = if is_splat {
        AnnotNs::Splat
    } else {
        AnnotNs::Tour
    };
    let mut versions_open = use_signal(|| false);
    // Last batch of markers applied to the host (effect dedup).
    let mut applied_markers = use_signal(|| None::<String>);
    // Set whose detail is already loaded (boot dedup).
    let mut booted_for = use_signal(|| None::<String>);
    // Published version of the set (read from the detail).
    let mut published_version = use_signal(|| None::<i64>);
    // DECLARED media of the set (000027) — set at boot; the CURRENT media
    // is read on use (media_override, overrides the declared one).
    let mut declared_media = use_signal(|| None::<String>);

    // ─── Boot: loads the detail of the imposed set (dedicated page) — the
    // initial annotated media = its declared media (000027), then FOLLOWS
    // `media_override` (tour set 000028: media of the current scene).
    use_effect(move || {
        if booted_for.cloned().as_deref() == Some(layer_id.as_str()) {
            return;
        }
        let layer = layer_id.clone();
        booted_for.set(Some(layer.clone()));
        cx.layer_id.set(None);
        spawn(async move {
            if let Ok(d) = api::annotation_layers::detail(&layer, None).await {
                published_version.set(d.published_version_number);
                declared_media.set(d.media_asset_id.clone());
                cx.layer_id.set(Some(d.id.clone()));
                cx.doc.set(d.doc.clone());
                cx.saved_doc.set(d.doc.clone());
                cx.saved_version.set(d.doc_version_number);
                cx.violations.set(Vec::new());
                cx.selected.set(None);
            }
        });
    });

    // Place mode: drive the JS glue (retry included in the bridge) — pano
    // only (on a flat image, the page handles the click itself).
    let host_place = host_id.clone();
    use_effect(move || {
        let placing = cx.placing.cloned() && (is_pano || is_splat);
        let host = host_place.clone();
        spawn(async move {
            bridge::set_place_mode(ns, &host, placing).await;
        });
    });

    // Poll place/move/click (single loop, task scoped to the panel).
    let mut poll_started = use_signal(|| false);
    let mut place_seq = use_signal(|| 0u64);
    let mut move_seq = use_signal(|| 0u64);
    let mut click_seq = use_signal(|| 0u64);
    use_effect(move || {
        if poll_started() {
            return;
        }
        poll_started.set(true);
        spawn(async move {
            loop {
                crate::util::sleep(std::time::Duration::from_millis(250)).await;
                if let Some(p) = bridge::take_annot_place(place_seq.cloned()).await {
                    place_seq.set(p.seq);
                    // DIRECT read of the signals at event time
                    // (the tour's current media, not an effect cache).
                    let asset = media_override
                        .cloned()
                        .or_else(|| declared_media.cloned())
                        .unwrap_or_default();
                    if asset.is_empty() {
                        continue;
                    }
                    // The event carries the geometry of the viewer that
                    // emitted it; a mismatching one (stale event of another
                    // viewer) is ignored.
                    let geometry = p.geometry();
                    cx.update_doc(move |doc| {
                        let id = match geometry {
                            Some(AnnotationGeometry::Equirect { yaw, pitch }) if is_pano => {
                                Some(place_item(doc, &asset, yaw, pitch))
                            }
                            Some(AnnotationGeometry::Splat { x, y, z }) if is_splat => {
                                Some(place_item_splat(doc, &asset, x, y, z))
                            }
                            _ => None,
                        };
                        if let Some(id) = id {
                            cx.selected.set(Some(id));
                        }
                    });
                }
                if let Some(m) = bridge::take_annot_move(move_seq.cloned()).await {
                    move_seq.set(m.seq);
                    let geometry = m.geometry();
                    cx.update_doc(move |doc| match geometry {
                        Some(AnnotationGeometry::Equirect { yaw, pitch }) => {
                            move_item(doc, &m.item_id, yaw, pitch)
                        }
                        Some(AnnotationGeometry::Splat { x, y, z }) => {
                            move_item_splat(doc, &m.item_id, x, y, z)
                        }
                        _ => {}
                    });
                }
                if let Some(c) = bridge::take_annot_click(click_seq.cloned()).await {
                    click_seq.set(c.seq);
                    cx.selected.set(Some(c.item_id));
                }
            }
        });
    });

    // Markers: post-mount application to the host (editable=true), dedup
    // by json. Retry inside the bridge (viewer not mounted yet at the 1st tick).
    // PANORAMA only — flat markers are rendered by the page.
    let host_markers = host_id.clone();
    use_effect(move || {
        if !is_pano && !is_splat {
            return;
        }
        let doc = cx.doc.cloned();
        let asset = media_override
            .cloned()
            .or_else(|| declared_media.cloned())
            .unwrap_or_default();
        if is_splat {
            let rows: Vec<SplatMarkerView> = item_rows_splat(&doc, &asset)
                .into_iter()
                .map(|r| SplatMarkerView {
                    id: r.id,
                    x: r.x,
                    y: r.y,
                    z: r.z,
                    kind: r.kind,
                    label: r.label,
                })
                .collect();
            let json = serde_json::to_string(&rows).unwrap_or_default();
            if applied_markers.cloned().as_deref() == Some(json.as_str()) {
                return;
            }
            applied_markers.set(Some(json));
            let host = host_markers.clone();
            spawn(async move {
                bridge::set_splat_annotations(&host, &rows, true).await;
            });
            return;
        }
        let rows: Vec<AnnotMarkerView> = item_rows(&doc, &asset)
            .into_iter()
            .map(|r| AnnotMarkerView {
                id: r.id,
                yaw: r.yaw,
                pitch: r.pitch,
                kind: r.kind,
                label: r.label,
            })
            .collect();
        let json = serde_json::to_string(&rows).unwrap_or_default();
        if applied_markers.cloned().as_deref() == Some(json.as_str()) {
            return;
        }
        applied_markers.set(Some(json.clone()));
        let host = host_markers.clone();
        spawn(async move {
            bridge::set_annotations(&host, &rows, true).await;
        });
    });

    // ─── Precomputations ───
    let asset_now = media_override
        .cloned()
        .or_else(|| declared_media.cloned())
        .unwrap_or_default();
    let doc_now = cx.doc.cloned();
    let rows_now = if is_pano {
        item_rows(&doc_now, &asset_now)
    } else if is_splat {
        // List coordinates: x / z of the world point (shown as "x, z").
        item_rows_splat(&doc_now, &asset_now)
            .into_iter()
            .map(|r| EditorItemRow {
                id: r.id,
                kind: r.kind,
                label: r.label,
                yaw: r.x,
                pitch: r.z,
            })
            .collect::<Vec<EditorItemRow>>()
    } else {
        item_rows_flat(&doc_now, &asset_now)
            .into_iter()
            .map(|f| EditorItemRow {
                id: f.id,
                kind: f.kind,
                label: f.label,
                yaw: f.x * 100.0,
                pitch: f.y * 100.0,
            })
            .collect::<Vec<EditorItemRow>>()
    };
    let selected_id = cx.layer_id.cloned();
    let dirty = cx.is_dirty();
    let violations_now = cx.violations.cloned();
    let placing_now = cx.placing.cloned();
    let conflict_now = cx.conflict.cloned();
    let versions_open_now = versions_open.cloned();
    let published_now = published_version.cloned();
    let mut publishing = use_signal(|| false);
    // Publication state: viewers (map, media page, tours) only read the
    // published version, so a saved-but-unpublished draft stays invisible.
    let saved_now = cx.saved_version.cloned();
    // Unsaved edits are not published either: warn as well.
    let up_to_date = published_now == Some(saved_now) && !dirty;
    let publish_disabled =
        dirty || publishing() || up_to_date || saved_now < 1 || cx.layer_id.cloned().is_none();

    rsx! {
        div { class: "w-96 shrink-0 flex flex-col border-l border-gray-200 bg-white h-full max-h-[70vh]",
            // ─── Header: title + versions ───
            div { class: "flex items-center justify-between px-3 py-2 border-b border-gray-200",
                span { class: "text-sm font-semibold text-gray-900", {t!("annot-panel-title")} }
                button {
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| versions_open.set(true),
                    disabled: cx.layer_id.cloned().is_none(),
                    crate::components::icons::History { class: "h-3.5 w-3.5 mr-1" }
                    {t!("annot-versions")}
                }
            }
            // ─── Publication: status + publish latest saved version ───
            div { class:
                if up_to_date {
                    "px-3 py-2 border-b border-gray-200 flex items-center gap-2"
                } else {
                    "px-3 py-2 border-b border-amber-200 bg-amber-50 flex items-center gap-2"
                },
                div { class: "min-w-0 flex-1",
                    if let Some(version) = published_now {
                        span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800",
                            {t!("annot-published-tag", version : version)}
                        }
                    } else {
                        span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-amber-100 text-amber-800",
                            {t!("annot-publish-none")}
                        }
                    }
                    if !up_to_date {
                        p { class: "mt-1 text-xs text-amber-800", {t!("annot-publish-needed-hint")} }
                    }
                }
                if can_write {
                    button {
                        class: "px-3 py-1.5 text-xs bg-emerald-600 text-white rounded-lg hover:bg-emerald-700 font-medium disabled:opacity-40 shrink-0",
                        disabled: publish_disabled,
                        title:
                        if dirty {
                            t!("annot-publish-save-first")
                        } else {
                            t!("annot-publish-latest")
                        },
                        onclick: move |_| {
                            let id = cx.layer_id.cloned().unwrap_or_default();
                            publishing.set(true);
                            spawn(async move {
                                match api::annotation_layers::publish(&id, None).await {
                                    Ok(d) => {
                                        published_version.set(d.published_version_number);
                                        crate::state::toasts::success(t!("toast-annot-published"));
                                    }
                                    Err(err) => crate::state::toasts::error(err),
                                }
                                publishing.set(false);
                            });
                        },
                        {t!("annot-publish-latest")}
                    }
                }
            }
            // ─── Toolbar : pose + save ───
            if can_write && cx.layer_id.cloned().is_some() {
                div { class: "px-3 py-2 border-b border-gray-200 flex items-center gap-2",
                    button {
                        class:
                        if placing_now {
                            "px-3 py-1.5 text-xs bg-signal-600 text-white rounded-lg font-medium"
                        } else {
                            "px-3 py-1.5 text-xs bg-white text-gray-700 border border-gray-300 rounded-lg hover:bg-gray-50"
                        },
                        onclick: move |_| cx.placing.toggle(),
                        {t!("annot-place-toggle")}
                    }
                    button {
                        class: "px-3 py-1.5 text-xs bg-emerald-600 text-white rounded-lg hover:bg-emerald-700 font-medium disabled:opacity-40 ml-auto",
                        disabled: !dirty || cx.saving.cloned() || !violations_now.is_empty(),
                        onclick: move |_| {
                            if !cx.is_dirty() {
                                return;
                            }
                            let doc = cx.doc.cloned();
                            cx.saving.set(true);
                            cx.conflict.set(None);
                            let layer = cx.layer_id.cloned().unwrap_or_default();
                            let expected = cx.saved_version.cloned();
                            spawn(async move {
                                let res = api::annotation_layers::update(
                                        &layer,
                                        UpdateAnnotationLayer {
                                            expected_version_number: expected,
                                            doc,
                                            name: None,
                                            note: None,
                                        },
                                    )
                                    .await;
                                match res {
                                    Ok(d) => {
                                        let local = adopt_bound_controls(&cx.doc.cloned(), &d.doc);
                                        cx.doc.set(local);
                                        cx.saved_doc.set(d.doc.clone());
                                        cx.saved_version.set(d.doc_version_number);
                                        crate::state::toasts::success(t!("toast-annot-saved"));
                                    }
                                    Err(err) => {
                                        match classify_save_error(&err) {
                                            SaveError::Conflict { description } => {
                                                cx.conflict.set(Some(description));
                                            }
                                            SaveError::Invalid(vs) => {
                                                cx.violations.set(vs);
                                            }
                                            SaveError::Other(msg) => {
                                                crate::state::toasts::error(msg);
                                            }
                                        }
                                    }
                                }
                                cx.saving.set(false);
                            });
                        },
                        {t!("annot-save")}
                    }
                }
                if placing_now {
                    div { class: "px-3 pb-2 text-xs text-signal-700 bg-signal-50 border-b border-signal-100",
                        {t!("annot-place-hint")}
                    }
                }
            }
            // ─── Violations banner ───
            if !violations_now.is_empty() {
                div { class: "px-3 py-2 bg-red-50 border-b border-red-200 text-xs text-red-700 space-y-1",
                    p { class: "font-semibold", {t!("annot-violations")} }
                    for v in violations_now {
                        p { key: "{v.code}-{v.subject.clone().unwrap_or_default()}",
                            {crate::api::tours::violation_text(v.subject.as_deref(), &v.code, &v.message)}
                        }
                    }
                }
            }

            // ─── List of the current media's items ───
            div { class: "px-3 py-2 border-b border-gray-200",
                span { class: "text-xs font-semibold text-gray-500", {t!("annot-items-title")} }
            }
            div { class: "flex-1 overflow-y-auto",
                if rows_now.is_empty() {
                    p { class: "p-4 text-sm text-gray-500", {t!("annot-items-empty")} }
                }
                ul { class: "divide-y divide-gray-100",
                    for r in rows_now.clone() {
                        li { key: "row-{r.id}",
                            button {
                                class:
                                if cx.selected.cloned().as_deref() == Some(r.id.as_str()) {
                                    "w-full text-left px-3 py-2 hover:bg-gray-50 bg-signal-50"
                                } else {
                                    "w-full text-left px-3 py-2 hover:bg-gray-50"
                                },
                                onclick: move |_| cx.selected.set(Some(r.id.clone())),
                                div { class: "flex items-center gap-2",
                                    span { class: "inline-block h-2.5 w-2.5 rounded-full {crate::components::annotation_editor::popover::annot_dot_color(&r.kind)}" }
                                    span { class: "text-sm text-gray-900 truncate",
                                        {
                                            if r.label.is_empty() {
                                                // Unlabelled item: show its kind.
                                                t!(crate ::components::annotation_editor::popover::kind_label_key(& r.kind))
                                                    .to_string()
                                            } else {
                                                r.label.clone()
                                            }
                                        }
                                    }
                                    span { class: "text-xs text-gray-500 ml-auto font-mono",
                                        // Pano: degrees; flat: percentages
                                        // (x/y ∈ [0,1] mapped ×100 in rows_now).
                                        {
                                            if is_pano {
                                                format!("{:.0}°/{:.0}°", r.yaw, r.pitch)
                                            } else if is_splat {
                                                format!("{:.2}, {:.2}", r.yaw, r.pitch)
                                            } else {
                                                format!("{:.0}%/{:.0}%", r.yaw, r.pitch)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // Inspector (selected item).
                if let Some(id) = cx.selected.cloned() {
                    if has_item(&doc_now, &id) {
                        AnnotationInspector { cx, can_write }
                    }
                }
            }
        }
        // ─── Drawer versions ───
        if versions_open_now {
            AnnotationVersionsDrawer {
                key: "annot-versions-{selected_id.clone().unwrap_or_default()}",
                layer_id: selected_id.clone().unwrap_or_default(),
                can_write,
                published_version: published_now,
                on_close: move |_| versions_open.set(false),
                on_loaded: move |detail: pnex_core::AnnotationLayerVersionDetail| {
                    versions_open.set(false);
                    cx.layer_id.set(Some(detail.id.clone()));
                    cx.doc.set(detail.doc.clone());
                    cx.saved_doc.set(detail.doc);
                    cx.saved_version.set(detail.version_number);
                    cx.violations.set(validate_annotation_doc(&cx.doc.cloned()));
                    cx.selected.set(None);
                },
                // Publish/unpublish: refresh the local published state
                // via the detail (the layer list is no longer loaded).
                on_changed: move |_| {
                    let id = cx.layer_id.cloned().unwrap_or_default();
                    spawn(async move {
                        if let Ok(d) = api::annotation_layers::detail(&id, None).await {
                            published_version.set(d.published_version_number);
                        }
                    });
                },
            }
        }
        // ─── 409 conflict modal (reload / overwrite, as in tours) ───
        if conflict_now.is_some() {
            Modal {
                title: t!("annot-conflict-title"),
                max_width: "max-w-md".to_string(),
                on_close: move |_| cx.conflict.set(None),
                div { class: "space-y-4",
                    p { class: "text-sm text-gray-600", {t!("annot-conflict-text")} }
                    div { class: "flex justify-end gap-2",
                        button {
                            class: BTN_SECONDARY_SM,
                            onclick: move |_| {
                                cx.conflict.set(None);
                                let id = cx.layer_id.cloned().unwrap_or_default();
                                spawn(async move {
                                    if let Ok(d) = api::annotation_layers::detail(&id, None).await {
                                        cx.layer_id.set(Some(d.id.clone()));
                                        cx.doc.set(d.doc.clone());
                                        cx.saved_doc.set(d.doc.clone());
                                        cx.saved_version.set(d.doc_version_number);
                                    }
                                });
                            },
                            {t!("annot-conflict-reload")}
                        }
                        button {
                            class: BTN_DANGER_SOLID,
                            onclick: move |_| {
                                cx.conflict.set(None);
                                let id = cx.layer_id.cloned().unwrap_or_default();
                                spawn(async move {
                                    // Overwrite: restart from the server's current number.
                                    if let Ok(d) = api::annotation_layers::detail(&id, None).await {
                                        let expected = d.doc_version_number;
                                        let doc = cx.doc.cloned();
                                        match api::annotation_layers::update(
                                                &id,
                                                UpdateAnnotationLayer {
                                                    expected_version_number: expected,
                                                    doc,
                                                    name: None,
                                                    note: None,
                                                },
                                            )
                                            .await
                                        {
                                            Ok(d) => {
                                                let local = adopt_bound_controls(&cx.doc.cloned(), &d.doc);
                                                cx.doc.set(local);
                                                cx.saved_doc.set(d.doc.clone());
                                                cx.saved_version.set(d.doc_version_number);
                                                crate::state::toasts::success(t!("toast-annot-saved"));
                                            }
                                            Err(err) => crate::state::toasts::error(err),
                                        }
                                    }
                                });
                            },
                            {t!("annot-conflict-overwrite")}
                        }
                    }
                }
            }
        }
    }
}
