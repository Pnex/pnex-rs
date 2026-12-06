//! Dedicated "Annotations" page (UX pivot §9 v3, 2026-09-16) — a classic
//! LIST of "annotation set" objects: each entry carries a
//! global name, an associated media (media_asset_id column, 000027) and its
//! annotations, versioned and publishable. Opening a media = seeing the
//! existing sets (media= filter) to reuse rather than duplicate.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::components::annotated_media::{single_media_doc, AnnotatedMediaView, SplatHost};
use crate::components::annotation_editor::panel::AnnotationLayerPanel;
use crate::components::annotation_editor::state::{
    item_rows_flat, move_item_flat, place_item_flat, AnnotationEditorCx,
};
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::gerbe::Gerbe;
use crate::components::icons;
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::modal::Modal;
use crate::components::tour_viewer::{TourViewer, ViewerSource};
use crate::components::ui::{BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM};
use crate::components::ui::{FIELD_LABEL, INPUT};
use crate::state::annotations::OPEN_LAYER;
use crate::state::toasts;
use crate::util::media_blob_url;

#[derive(Clone, PartialEq)]
enum View {
    List,
    Editor(String),
}

#[component]
pub fn Annotations() -> Element {
    let can_write = crate::state::access::can("annotation-layers:write");

    // ─── Base lists (media for names + filter) ───
    let mut view = use_signal(|| View::List);

    // Global search deep link (D69): consume the requested layer id once
    // (guard prevents the effect from re-arming — see flows.rs comment).
    let mut deep_link_done = use_signal(|| false);
    use_effect(move || {
        if deep_link_done() {
            return;
        }
        if let Some(id) = OPEN_LAYER() {
            view.set(View::Editor(id));
            OPEN_LAYER.with_mut(|f| *f = None);
            deep_link_done.set(true);
        }
    });
    let mut sets_reload = use_signal(|| 0u32);
    let search = use_signal(String::new);
    let mut sets_page = use_signal(|| 0i64);
    // Live search narrows the list: restart from the first page.
    use_effect(move || {
        let _ = search.read();
        sets_page.set(0);
    });
    let mut selected_media_filter = use_signal(String::new);
    // D218: label filter ("name" or "name:value").
    let filter_label = use_signal(String::new);
    let mut new_open = use_signal(|| false);
    let mut delete_target = use_signal(|| None::<pnex_core::AnnotationLayerSummary>);

    let media_res = use_resource(move || {
        let _ = sets_reload();
        async move {
            api::media::list_all(&api::media::MediaFilters {
                kinds: vec![
                    api::media::MediaKind::Photo,
                    api::media::MediaKind::Floorplan,
                    api::media::MediaKind::Panorama,
                    api::media::MediaKind::Splat,
                ],
                ..Default::default()
            })
            .await
        }
    });
    // (name, kind) per media — the kind picks the viewer (sphere vs flat).
    let media_map: std::collections::HashMap<String, (String, String)> = media_res
        .value()
        .read()
        .as_ref()
        .and_then(|o| o.as_ref().ok())
        .map(|all| {
            all.iter()
                .map(|m| (m.id.clone(), (m.name.clone(), m.kind.clone())))
                .collect()
        })
        .unwrap_or_default();

    // Org tours (list names + modal picker) — media_map style.
    let tours_res = use_resource(move || {
        let _ = sets_reload();
        async move { api::tours::list_all(&api::tours::TourFilters::default()).await }
    });
    let tour_map: std::collections::HashMap<String, String> = tours_res
        .value()
        .read()
        .as_ref()
        .and_then(|o| o.as_ref().ok())
        .map(|all| all.iter().map(|t| (t.id.clone(), t.name.clone())).collect())
        .unwrap_or_default();

    let sets_res = use_resource(move || {
        let _ = sets_reload();
        let s = search.cloned();
        let media = selected_media_filter.cloned();
        let label = {
            let value = filter_label().trim().to_string();
            (!value.is_empty()).then_some(value)
        };
        async move {
            api::annotation_layers::list(&api::annotation_layers::LayerFilters {
                search: if s.trim().is_empty() {
                    None
                } else {
                    Some(s.trim().to_string())
                },
                media: if media.trim().is_empty() {
                    None
                } else {
                    Some(media.trim().to_string())
                },
                label,
                ..Default::default()
            })
            .await
        }
    });
    let sets: Vec<pnex_core::AnnotationLayerSummary> = sets_res
        .value()
        .read()
        .as_ref()
        .and_then(|o| o.as_ref().ok())
        .cloned()
        .unwrap_or_default();

    // D218: own labels of the rows of the current page.
    let row_labels =
        use_row_labels(
            pnex_core::resources::KIND_ANNOTATION_LAYER,
            move || match &*sets_res.value().read() {
                Some(Ok(all)) => page_slice(all, sets_page())
                    .iter()
                    .map(|s| s.id.clone())
                    .collect(),
                _ => Vec::new(),
            },
        );

    // ─── Render precomputations ───
    let search_placeholder = t!("annot-page-search").to_string();
    let host_id = "pnex-annot-page-host".to_string();
    // Current media of the editor: fixed for a media set (000027).
    let mut cur_media: Signal<Option<String>> = use_signal(|| None);

    // Tour of the open set (tour-scoped sets, 000028): the editor opens the
    // REAL tour, the anchor follows the navigated scene (on_scene_change →
    // cur_media → panel). Starts on the start (or first) scene's media.
    let open_tour_res = use_resource(move || {
        let v = view.cloned();
        async move {
            let View::Editor(id) = v else {
                return None;
            };
            let layer = api::annotation_layers::detail(&id, None).await.ok()?;
            let tour = api::tours::detail(&layer.tour_id?).await.ok()?;
            let scene = tour
                .doc
                .start_scene
                .as_ref()
                .and_then(|sid| tour.doc.scenes.iter().find(|s| &s.id == sid))
                .or_else(|| tour.doc.scenes.first());
            if let Some(sc) = scene {
                cur_media.set(Some(sc.media_asset_id.clone()));
            }
            Some(tour.doc)
        }
    });

    // When opening a media set: set the current media (tour
    // sets update it at each scene navigation).
    use_effect(move || {
        let _ = sets_reload.cloned();
        if let View::Editor(id) = view.cloned() {
            let found = sets_res
                .value()
                .read()
                .as_ref()
                .and_then(|o| o.as_ref().ok())
                .and_then(|all| all.iter().find(|s| s.id == id).cloned());
            if let Some(m) = found.and_then(|s| s.media_asset_id) {
                if cur_media.cloned().as_deref() != Some(m.as_str()) {
                    cur_media.set(Some(m));
                }
            }
        }
    });
    // Editor state owned by the PAGE: flat markers are rendered
    // here (pannellum hotspots only carry the equirect).
    let cx = AnnotationEditorCx::new();
    // Read-only preview of the PUBLISHED annotations (what the map, media
    // page and tours show) — the editor panel is unmounted meanwhile.
    let mut preview = use_signal(|| false);
    let preview_now = preview();
    // Leaving the editor would drop unsaved edits (panel re-boots).
    let preview_disabled = cx.is_dirty();
    let preview_class = if preview_now {
        "ml-auto inline-flex items-center px-3 py-1.5 text-xs font-medium bg-signal-600 text-white rounded-lg"
    } else {
        "ml-auto inline-flex items-center px-3 py-1.5 text-xs text-gray-700 bg-white border border-gray-300 rounded-lg hover:bg-gray-50 disabled:opacity-40"
    };
    let preview_title = if preview_disabled {
        t!("annot-preview-save-first")
    } else {
        t!("annot-preview-hint")
    };
    let sets_now = page_slice(&sets, sets_page());
    let sets_other = sets.clone();
    let media_filter_now = selected_media_filter.cloned();
    let open_set = match view.cloned() {
        View::Editor(id) => sets.iter().find(|s| s.id == id).cloned(),
        _ => None,
    };

    // Synchronous read of the sets resource (CRUD base doctrine)
    // — the historical list had NO state (pending/error rendered an
    // empty table); ListStates introduces them.
    let (list_state, is_empty) = match &*sets_res.value().read() {
        None => (None, false),
        Some(Ok(all)) => (Some(Ok(())), all.is_empty()),
        Some(Err(err)) => (Some(Err(err.clone())), false),
    };
    let sets_count = sets.len() as i64;

    // Table columns — the whole row is clickable (on_row_click,
    // CRUD base extension motivated by this page); the delete button does
    // stop_propagation so as not to trigger the opening.
    let columns = vec![
        Column::new(
            t!("annot-page-col-name").to_string(),
            move |s: &pnex_core::AnnotationLayerSummary| {
                let labels = row_labels.get(&s.id).cloned().unwrap_or_default();
                rsx! {
                    {s.name.clone()}
                    LabelChips { labels }
                }
            },
        )
        .with_td_class("font-medium text-gray-900"),
        Column::new(t!("annot-page-col-media").to_string(), {
            let media_map = media_map.clone();
            let tour_map = tour_map.clone();
            move |s: &pnex_core::AnnotationLayerSummary| {
                let attached_label = match s.media_asset_id.as_ref().and_then(|m| media_map.get(m))
                {
                    Some((n, _)) => n.clone(),
                    None => match s.tour_id.as_ref().and_then(|t| tour_map.get(t)) {
                        Some(n) => format!("{n} ({})", t!("annot-page-tour-badge")),
                        None => t!("annot-page-missing-media").to_string(),
                    },
                };
                rsx! { {attached_label} }
            }
        })
        .with_td_class("text-gray-600")
        .secondary(),
        Column::new(
            t!("annot-page-col-status").to_string(),
            |s: &pnex_core::AnnotationLayerSummary| {
                rsx! {
                    if s.published_version_number.is_some() {
                        span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800",
                            {t!("annot-page-published")}
                        }
                    } else {
                        span { class: "text-gray-500 text-xs", {t!("annot-page-draft")} }
                    }
                }
            },
        ),
        Column::new(
            String::new(),
            move |s: &pnex_core::AnnotationLayerSummary| {
                let s_delete = s.clone();
                let id_open = s.id.clone();
                let id_labels = s.id.clone();
                rsx! {
                    div { class: "inline-flex items-center gap-1.5",
                        // Same as the row click, spelled out like the other lists.
                        button {
                            class: crate::components::ui::BTN_SECONDARY_SM,
                            onclick: move |e| {
                                e.stop_propagation();
                                view.set(View::Editor(id_open.clone()));
                            },
                            {t!("studio-open")}
                        }
                        // Keep clicks (button and its dialog) off the row's open handler.
                        span { onclick: move |e| e.stop_propagation(),
                            LabelsButton {
                                kind: pnex_core::resources::KIND_ANNOTATION_LAYER.to_string(),
                                id: id_labels.clone(),
                                can_write,
                                on_changed: move |_| sets_reload.with_mut(|r| *r += 1),
                            }
                        }
                        button {
                            class: DANGER_BTN,
                            onclick: move |e| {
                                e.stop_propagation();
                                delete_target.set(Some(s_delete.clone()));
                            },
                            icons::Trash2 { class: "h-3.5 w-3.5 inline mr-0.5" }
                            {t!("annot-inspector-delete")}
                        }
                    }
                }
            },
        )
        .with_td_class("text-right")
        .actions(),
    ];

    rsx! {
        match view.cloned() {
            View::List => rsx! {
                ListLayout {
                    title: t!("annot-page-title").to_string(),
                    subtitle: Some(t!("annot-page-subtitle").to_string()),
                    on_refresh: move |_| sets_reload.with_mut(|r| *r += 1),
                    can_write,
                    add_label: Some(t!("annot-page-new").to_string()),
                    on_add: move |_| new_open.set(true),
                    // Filter: search + media (live search, CRUD base canon).
                    FilterBar {
                        SearchInput {
                            placeholder: search_placeholder,
                            value: search,
                            on_submit: move |_| {},
                        }
                        select {
                            aria_label: t!("annot-page-media-filter"),
                            class: INPUT,
                            value: "{media_filter_now}",
                            onchange: move |e| {
                                sets_page.set(0);
                                selected_media_filter.set(e.value());
                            },
                            option { value: "", {t!("annot-page-all-medias")} }
                            for (m_id, (m_name, _)) in media_map.clone() {
                                option { key: "{m_id}", value: "{m_id}", {m_name} }
                            }
                        }
                        LabelFilterInput {
                            placeholder: t!("resources-label-filter-placeholder").to_string(),
                            value: filter_label,
                            on_submit: move |_| {
                                sets_page.set(0);
                                sets_reload.with_mut(|r| *r += 1);
                            },
                        }
                    }
                    ListStates {
                        state: list_state,
                        is_empty,
                        empty_message: t!("annot-page-no-sets").to_string(),
                        DataTable {
                            columns,
                            rows: sets_now,
                            row_key: RowKey::new(|s: &pnex_core::AnnotationLayerSummary| s.id.clone()),
                            on_row_click: Callback::new(move |id: String| view.set(View::Editor(id))),
                        }
                        ListPager { count: sets_count, page: sets_page }
                    }
                }
            },
            View::Editor(_open_id) => rsx! {
                div { class: "p-6 space-y-3",
                    // Bar: back + name + other sets of the same media
                    div { class: "flex items-center gap-3 flex-wrap",
                        button {
                            class: BTN_SECONDARY_SM,
                            onclick: move |_| {
                                preview.set(false);
                                view.set(View::List);
                            },
                            {t!("annot-page-back")}
                        }
                        {open_set.as_ref().map(|s| rsx! {
                            span { class: "text-lg font-semibold text-gray-900", {s.name.clone()} }
                        })}
                        if open_set.as_ref().is_some_and(|s| s.media_asset_id.is_some() || s.tour_id.is_some()) {
                            button {
                                class: preview_class,
                                disabled: !preview_now && preview_disabled,
                                title: preview_title,
                                onclick: move |_| preview.toggle(),
                                icons::Eye { class: "h-3.5 w-3.5 mr-1" }
                                if preview_now {
                                    {t!("annot-preview-back")}
                                } else {
                                    {t!("annot-preview")}
                                }
                            }
                        }
                    }
                    // Other sets on the same media or the same tour (reuse
                    // rather than duplicate).
                    if let Some(cur) = open_set.clone() {
                        {
                            let others: Vec<pnex_core::AnnotationLayerSummary> = sets_other
                                .iter()
                                .filter(|s| {
                                    let same_media = cur
                                        .media_asset_id
                                        .as_deref()
                                        .zip(s.media_asset_id.as_deref())
                                        .is_some_and(|(a, b)| a == b);
                                    let same_tour = cur
                                        .tour_id
                                        .as_deref()
                                        .zip(s.tour_id.as_deref())
                                        .is_some_and(|(a, b)| a == b);
                                    (same_media || same_tour) && s.id != cur.id
                                })
                                .cloned()
                                .collect();
                            rsx! {
                                if !others.is_empty() {
                                    div { class: "flex items-center gap-2 flex-wrap text-xs",
                                        span { class: "text-gray-500", {t!("annot-page-other-sets")} }
                                        for o in others {
                                            button {
                                                key: "other-{o.id}",
                                                class: "px-2 py-1 rounded-lg bg-gray-100 text-gray-700 hover:bg-gray-200",
                                                onclick: move |_| view.set(View::Editor(o.id.clone())),
                                                {o.name.clone()}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    match (
                        open_set.clone(),
                        open_set.clone().and_then(|s| s.media_asset_id),
                        open_set.clone().and_then(|s| s.tour_id),
                    ) {
                        (Some(set), Some(media), _) => {
                            let kind = media_map
                                .get(&media)
                                .map(|(_, k)| k.clone())
                                .unwrap_or_else(|| "panorama".to_string());
                            let is_pano = kind == "panorama";
                            let is_splat = kind == "splat";
                            rsx! {
                                if preview_now {
                                    div { key: "preview-{set.id}", class: "space-y-2",
                                        p { class: "text-xs text-gray-500", {t!("annot-preview-hint")} }
                                        AnnotatedMediaView {
                                            asset_id: media.clone(),
                                            kind: kind.clone(),
                                            host_id: "pnex-annot-page-preview".to_string(),
                                            compact: false,
                                        }
                                    }
                                } else {
                                    div { class: "flex gap-4 items-start",
                                        if is_pano {
                                            TourViewer {
                                                key: "viewer-{set.id}",
                                                doc: single_media_doc(&media),
                                                assets: Default::default(),
                                                source: ViewerSource::Auth,
                                                on_hotspot_move: move |_: (String, f64, f64)| {},
                                                on_scene_change: move |_: String| {},
                                                host_id: host_id.clone(),
                                                compact: false,
                                                show_side_panel: false,
                                                annotations_enabled: false,
                                                editable: false,
                                            }
                                        } else if is_splat {
                                            div {
                                                key: "splat-{set.id}",
                                                class: "relative flex-1 min-w-0 h-[70vh] scene bg-black rounded-lg overflow-hidden",
                                                SplatHost { asset_id: media.clone(), host_id: host_id.clone() }
                                            }
                                        } else {
                                            FlatAnnotViewer {
                                                key: "flat-{set.id}",
                                                media_id: media.clone(),
                                                cx,
                                                set_name: set.name.clone(),
                                            }
                                        }
                                        {
                                            rsx! {
                                                AnnotationLayerPanel {
                                                    key: "panel-{set.id}",
                                                    layer_id: set.id.clone(),
                                                    media_override: cur_media,
                                                    host_id: host_id.clone(),
                                                    // Editor page: annotation markers go
                                                    // through the panel writer (editable host),
                                                    // nav arrows stay fixed anyway.
                                                    can_write,
                                                    cx,
                                                    media_kind: kind.clone(),
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        (Some(set), None, Some(tour_id)) => {
                            // Tour-scoped set (000028): the REAL tour viewer —
                            // the current media follows the navigated scene,
                            // each item anchors on it (D55).
                            let tour_doc_now = open_tour_res.value().cloned().flatten();
                            rsx! {
                                match tour_doc_now {
                                    Some(doc) if preview_now => rsx! {
                                        div { key: "tour-preview-{set.id}", class: "space-y-2",
                                            p { class: "text-xs text-gray-500", {t!("annot-preview-hint")} }
                                            TourViewer {
                                                doc,
                                                assets: Default::default(),
                                                source: ViewerSource::Auth,
                                                on_hotspot_move: move |_: (String, f64, f64)| {},
                                                on_scene_change: move |_: String| {},
                                                host_id: "pnex-annot-page-preview".to_string(),
                                                compact: false,
                                                show_side_panel: true,
                                                annotations_enabled: true,
                                                annotation_tour: Some(tour_id.clone()),
                                                editable: false,
                                            }
                                        }
                                    },
                                    Some(doc) => rsx! {
                                        div { key: "tour-edit-{set.id}", class: "flex gap-4 items-start",
                                            TourViewer {
                                                doc,
                                                assets: Default::default(),
                                                source: ViewerSource::Auth,
                                                on_hotspot_move: move |_: (String, f64, f64)| {},
                                                on_scene_change: move |scene_id: String| {
                                                    let media = open_tour_res
                                                        .value()
                                                        .cloned()
                                                        .flatten()
                                                        .and_then(|d| {
                                                            d.scenes
                                                                .iter()
                                                                .find(|s| s.id == scene_id)
                                                                .map(|s| s.media_asset_id.clone())
                                                        });
                                                    if let Some(m) = media {
                                                        cur_media.set(Some(m));
                                                    }
                                                },
                                                host_id: host_id.clone(),
                                                compact: false,
                                                show_side_panel: true,
                                                annotations_enabled: false,
                                                editable: false,
                                            }
                                            {
                                                rsx! {
                                                    AnnotationLayerPanel {
                                                        key: "panel-{set.id}",
                                                        layer_id: set.id.clone(),
                                                        media_override: cur_media,
                                                        host_id: host_id.clone(),
                                                        can_write,
                                                        cx,
                                                        media_kind: "panorama".to_string(),
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    None => rsx! {
                                        div { class: "h-[70vh] flex items-center justify-center",
                                            Gerbe { size: 36 }
                                        }
                                    },
                                }
                            }
                        }
                        (Some(set), None, None) => rsx! {
                            div { class: "bg-white rounded-xl border border-gray-200 p-8 text-center",
                                p { class: "text-sm text-gray-500", {t!("annot-page-missing-media-body")} }
                                span { {set.name.clone()} }
                            }
                        },
                        _ => rsx! {},
                    }
                }
            },
        }
        // ─── Modal: new set (name + associated media) ───
        if new_open() {
            NewSetModal {
                key: "new-set-{sets_reload.cloned()}",
                media_map: media_map.clone(),
                tour_map: tour_map.clone(),
                on_created: move |id: String| {
                    new_open.set(false);
                    sets_reload.with_mut(|r| *r += 1);
                    view.set(View::Editor(id));
                },
                on_close: move |_| new_open.set(false),
            }
        }
        // ─── Confirmation: deleting a set ───
        if let Some(s) = delete_target.cloned() {
            ConfirmDialog {
                key: "del-{s.id}",
                title: t!("annot-page-delete-confirm-title"),
                message: t!("annot-page-delete-confirm-message"),
                confirm_label: t!("annot-inspector-delete"),
                on_confirm: move |_| {
                    delete_target.set(None);
                    let id = s.id.clone();
                    spawn(async move {
                        match api::annotation_layers::delete(&id).await {
                            Ok(_) => {
                                toasts::success(t!("toast-annot-deleted"));
                                sets_reload.with_mut(|r| *r += 1);
                            }
                            Err(err) => toasts::error(err),
                        }
                    });
                },
                on_cancel: move |_| delete_target.set(None),
            }
        }
    }
}

/// Readable media kind (photo, floor plan, 360 panorama, 3D splat).
fn media_kind_label(kind: &str) -> String {
    match kind {
        "panorama" => t!("annot-page-kind-pano"),
        "floorplan" => t!("annot-page-kind-floorplan"),
        "splat" => t!("annot-page-kind-splat"),
        _ => t!("annot-page-kind-photo"),
    }
    .to_string()
}

/// Creation modal: global name + associated media (UX pivot — a set
/// declares its media at creation).
#[component]
fn NewSetModal(
    media_map: std::collections::HashMap<String, (String, String)>,
    tour_map: std::collections::HashMap<String, String>,
    on_created: Callback<String>,
    on_close: Callback<()>,
) -> Element {
    let mut name = use_signal(String::new);
    let mut choice = use_signal(String::new);
    let mut creating = use_signal(|| false);
    let name_placeholder = t!("annot-page-name-placeholder").to_string();
    let media_hint = t!("annot-page-new-media-hint").to_string();

    let media_map_render = media_map.clone();
    // Choice preview (name + readable kind) — `media:` prefixed value
    // (UUIDs are indistinguishable otherwise).
    let raw_choice = choice.cloned();
    let chosen: Option<(String, String)> = if let Some(id) = raw_choice.strip_prefix("media:") {
        media_map
            .get(id)
            .map(|(n, k)| (n.clone(), media_kind_label(k)))
    } else if let Some(id) = raw_choice.strip_prefix("tour:") {
        tour_map
            .get(id)
            .map(|n| (n.clone(), t!("annot-page-kind-tour").to_string()))
    } else {
        None
    };
    // Sorted by name, with a readable kind.
    let mut media_options: Vec<(String, String, String)> = media_map_render
        .into_iter()
        .map(|(id, (name, kind))| (id, name, media_kind_label(&kind)))
        .collect();
    media_options.sort_by_key(|o| o.1.to_lowercase());
    let mut tour_options: Vec<(String, String)> = tour_map.clone().into_iter().collect();
    tour_options.sort_by_key(|o| o.1.to_lowercase());

    // Computed outside rsx: a multi-line attribute expression is not
    // idempotent under `dx fmt`.
    let submit_disabled =
        creating() || name.read().trim().is_empty() || choice.read().trim().is_empty();

    rsx! {
        Modal {
            title: t!("annot-page-new"),
            max_width: "max-w-lg".to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "space-y-5",
                // Set name
                div {
                    label { r#for: "annotations-field-1", class: FIELD_LABEL,
                        {t!("annot-page-col-name")}
                    }
                    input {
                        id: "annotations-field-1",
                        class: INPUT,
                        placeholder: "{name_placeholder}",
                        value: "{name()}",
                        oninput: move |e| name.set(e.value()),
                    }
                    p { class: "mt-1.5 text-xs text-gray-500", {t!("annot-page-new-name-hint")} }
                }
                // Associated media
                div {
                    label { r#for: "annotations-field-2", class: FIELD_LABEL,
                        {t!("annot-page-col-media")}
                    }
                    select {
                        id: "annotations-field-2",
                        aria_label: t!("annot-page-media-select"),
                        class: INPUT,
                        value: "{choice()}",
                        onchange: move |e| choice.set(e.value()),
                        option { value: "", {t!("annot-page-media-select")} }
                        optgroup { label: t!("annot-page-media-optgroup"),
                            for (m_id, m_name, m_kind) in media_options {
                                option { key: "{m_id}", value: "media:{m_id}", "{m_name} ({m_kind})" }
                            }
                        }
                        if !tour_options.is_empty() {
                            optgroup { label: t!("annot-page-tour-optgroup"),
                                for (t_id, t_name) in tour_options {
                                    option { key: "{t_id}", value: "tour:{t_id}", "{t_name}" }
                                }
                            }
                        }
                    }
                    if let Some((n, k)) = chosen {
                        div { class: "mt-2 flex items-center gap-2 text-xs bg-signal-50 border border-signal-100 text-signal-800 rounded-lg px-3 py-2",
                            span { class: "inline-block h-2.5 w-2.5 rounded-full bg-signal-500" }
                            span { class: "font-medium truncate", "{n}" }
                            span { class: "text-signal-400 ml-auto", "{k}" }
                        }
                    }
                    p { class: "mt-1.5 text-xs text-gray-500", "{media_hint}" }
                }
                // Actions
                div { class: "pt-2 border-t border-gray-100 flex justify-end gap-2",
                    button {
                        class: BTN_SECONDARY,
                        onclick: move |_| on_close.call(()),
                        {t!("annot-page-cancel")}
                    }
                    button {
                        class: BTN_PRIMARY,
                        disabled: submit_disabled,
                        onclick: move |_| {
                            let name = name.read().trim().to_string();
                            let raw = choice.read().trim().to_string();
                            // A set anchors on one media or on a whole tour.
                            let media = raw.strip_prefix("media:").map(|id| id.to_string());
                            let tour = raw.strip_prefix("tour:").map(|id| id.to_string());
                            creating.set(true);
                            spawn(async move {
                                match api::annotation_layers::create(pnex_core::CreateAnnotationLayer {
                                        name,
                                        media_asset_id: media,
                                        tour_id: tour,
                                        description: None,
                                        note: None,
                                    })
                                    .await
                                {
                                    Ok(d) => {
                                        on_created.call(d.id);
                                    }
                                    Err(err) => toasts::error(err),
                                }
                                creating.set(false);
                            });
                        },
                        {
                            if creating() {
                                t!("annot-page-creating").to_string()
                            } else {
                                t!("annot-layer-create").to_string()
                            }
                        }
                    }
                }
            }
        }
    }
}

/// FLAT viewer of an annotated media (photo/floorplan): blob `<img>`,
/// markers in % of the container (MediaPreview style) and placement on click
/// (x/y ∈ [0,1]). The markers live in the dioxus DOM — pannellum
/// hotspots only carry the sphere geometry.
#[component]
fn FlatAnnotViewer(media_id: String, cx: AnnotationEditorCx, set_name: String) -> Element {
    // Blob of the current version (MediaPreview style — the mime is not
    // required: the web blob URL is auto-typed, the native data-URI works).
    let mut blob_url = use_signal(|| None::<String>);
    let id_for_blob = media_id.clone();
    use_effect(move || {
        let id = id_for_blob.clone();
        spawn(async move {
            blob_url.set(None);
            let url = media_blob_url(&api::media::content_path(&id), None).await;
            blob_url.set(url);
        });
    });

    // Rect of the img to convert client px → fraction (post-mount measurement
    // by short polling — the DOM is not measurable yet at the 1st tick).
    // No break: the rect stays FRESH (resize, layout shift) — placement
    // on click and repositioning drag always exact.
    let mut img_rect = use_signal(|| None::<(f64, f64, f64, f64)>);
    let img_id = format!("annot-flat-img-{}", media_id.replace('-', ""));
    let img_id_for_rect = img_id.clone();
    use_effect(move || {
        let img_id = img_id_for_rect.clone();
        spawn(async move {
            loop {
                crate::util::sleep(std::time::Duration::from_millis(250)).await;
                let rect = crate::util::element_rect(&img_id);
                if img_rect.cloned() != rect {
                    img_rect.set(rect);
                }
            }
        });
    });

    // ─── Marker repositioning drag ───
    // pointerdown on the marker → move/up/leave tracking on the container
    // (dashboard_editor style: the surface carries the tracking events).
    // 4 px threshold (viewers.js style): < threshold = simple click → selection.
    let mut drag_item = use_signal(|| None::<String>);
    let mut drag_start = use_signal(|| None::<(f64, f64)>);
    let mut drag_moved = use_signal(|| false);

    // ─── Precomputations ───
    let doc_now = cx.doc.cloned();
    let media_for_rows = media_id.clone();
    let markers: Vec<(String, f64, f64, String, String)> =
        item_rows_flat(&doc_now, &media_for_rows)
            .into_iter()
            .map(|f| (f.id, f.x, f.y, f.kind, f.label))
            .collect();
    let placing_now = cx.placing.cloned();
    let _ = set_name;

    rsx! {
        div { class: "flex-1 min-w-0",
            div { class: "relative scene bg-black rounded-lg overflow-hidden flex items-center justify-center h-[70vh] p-3",
                match blob_url.cloned() {
                    Some(url) => rsx! {
                        div {
                            class: "relative inline-flex",
                            // ─── Drag tracking on the container ───
                            onpointermove: move |e: PointerEvent| {
                                let Some(item) = drag_item.cloned() else {
                                    return;
                                };
                                let Some((sx, sy)) = drag_start.cloned() else {
                                    return;
                                };
                                let c = e.data().client_coordinates();
                                if !drag_moved.cloned()
                                    && (c.x - sx).abs() + (c.y - sy).abs() < 4.0
                                {
                                    return;
                                }
                                drag_moved.set(true);
                                let Some((l, t, w, h)) = img_rect.cloned() else {
                                    return;
                                };
                                if w <= 0.0 || h <= 0.0 {
                                    return;
                                }
                                let x = ((c.x - l) / w).clamp(0.0, 1.0);
                                let y = ((c.y - t) / h).clamp(0.0, 1.0);
                                cx.update_doc(move |doc| {
                                    move_item_flat(doc, &item, x, y);
                                });
                            },
                            onpointerup: move |_| {
                                let item = drag_item.cloned();
                                drag_item.set(None);
                                drag_start.set(None);
                                // Selection after click OR end of drag —
                                // the inspector opens in both cases.
                                if let Some(id) = item {
                                    cx.selected.set(Some(id));
                                }
                                drag_moved.set(false);
                            },
                            onpointerleave: move |_| {
                                // Leaving the container during a drag:
                                // the marker stays at its last valid
                                // position, the state is reset.
                                drag_item.set(None);
                                drag_start.set(None);
                                drag_moved.set(false);
                            },
                            img {
                                id: "{img_id}",
                                src: "{url}",
                                class: "max-h-[calc(70vh-24px)] max-w-full object-contain select-none",
                                draggable: "false",
                                onclick: move |e: Event<MouseData>| {
                                    if !cx.placing.cloned() {
                                        return;
                                    }
                                    let Some((l, t, w, h)) = img_rect.cloned() else {
                                        return;
                                    };
                                    if w <= 0.0 || h <= 0.0 {
                                        return;
                                    }
                                    let px = e.data.client_coordinates().x;
                                    let py = e.data.client_coordinates().y;
                                    let x = ((px - l) / w).clamp(0.0, 1.0);
                                    let y = ((py - t) / h).clamp(0.0, 1.0);
                                    let media = media_for_rows.clone();
                                    cx.update_doc(move |doc| {
                                        let id = place_item_flat(doc, &media, x, y);
                                        cx.selected.set(Some(id));
                                    });
                                },
                            }
                            for (m_id, m_x, m_y, m_kind, m_label) in markers {
                                button {
                                    key: "flat-{m_id}",
                                    class: "absolute h-5 w-5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-md hover:scale-110 transition-transform touch-none {crate::components::annotation_editor::popover::annot_dot_color(&m_kind)}",
                                    style: "left: calc({m_x} * 100%); top: calc({m_y} * 100%);",
                                    title: "{m_label}",
                                    // pointerdown ONLY: tracking (move/up)
                                    // lives on the container — < threshold = simple
                                    // click → selection via onpointerup.
                                    onpointerdown: move |e: PointerEvent| {
                                        e.stop_propagation();
                                        drag_item.set(Some(m_id.clone()));
                                        let c = e.data().client_coordinates();
                                        drag_start.set(Some((c.x, c.y)));
                                        drag_moved.set(false);
                                    },
                                }
                            }
                            if placing_now {
                                div { class: "absolute top-2 left-2 px-2 py-1 text-xs rounded-lg bg-signal-600/90 text-white pointer-events-none",
                                    {t!("annot-place-hint")}
                                }
                            }
                        }
                    },
                    None => rsx! {
                        Gerbe { size: 36, inherit: true }
                    },
                }
            }
        }
    }
}
