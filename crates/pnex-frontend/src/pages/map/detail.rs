use super::form::PoiFormModal;
use super::*;
use crate::components::ui::{BTN_DANGER, BTN_SECONDARY_SM};

// ─────────────────────────── POI detail (drawer) ───────────────────────────

#[component]
pub(super) fn PoiDetail(
    poi_id: String,
    /// Embedded preview: current target (closing it shows the map again).
    mut preview: Signal<Option<PreviewTarget>>,
    /// POI pin (★): object shown first when opening.
    mut pinned: Signal<Option<PreviewTarget>>,
    on_close: EventHandler<()>,
    on_changed: EventHandler<()>,
) -> Element {
    let mut confirm_delete = use_signal(|| false);
    let mut editing = use_signal(|| false);
    // D43: attach conflict (device already placed elsewhere) — the 409 body
    // feeds the move confirmation box.
    let mut move_conflict = use_signal(|| None::<serde_json::Value>);
    // Detail version: incremented after each successful mutation (device,
    // links, edit) → drawer refetch. Without a reactive dep, the resource only
    // runs once and shows ghost rows after a detach (the next
    // click replays a DELETE on an already deleted link → 404).
    let mut detail_version = use_signal(|| 0u64);
    // Picker of objects to attach (open + initial tab).
    let mut picker_open = use_signal(|| false);
    let mut picker_tab = use_signal(|| PickerTab::Media);
    // Deep-link navigation (attached dashboard → /dashboards?id=…).

    let poi_id_for_res = poi_id.clone();
    let poi_resource = use_resource(move || {
        let _version = detail_version();
        let id = poi_id_for_res.clone();
        async move { viz::poi_detail(&id).await }
    });
    // One clone per closure (poi_id is not Copy and serves several `move`s).
    let poi_id_attach = poi_id.clone();
    let poi_id_delete = poi_id.clone();
    let poi_id_move = poi_id.clone();
    let devices_resource = use_resource(move || async move {
        api::devices::list(&api::devices::DeviceFilters {
            limit: Some(100),
            ..Default::default()
        })
        .await
        .ok()
    });

    let poi = poi_resource.read().clone().and_then(Result::ok);
    let devices = devices_resource
        .read()
        .clone()
        .flatten()
        .map(|p| p.results)
        .unwrap_or_default();

    // Single "attached objects" section: device placements (D43) first,
    // then the `placed_on` edges of all kinds (D42).
    let attached_links: Vec<viz::VizLink> =
        poi.as_ref().map(|p| p.links.clone()).unwrap_or_default();
    let attached_devices: Vec<viz::DevicePlacement> =
        poi.as_ref().map(|p| p.devices.clone()).unwrap_or_default();
    let coord_text = poi
        .as_ref()
        .map(|p| {
            format!(
                "{:.5}°, {:.5}°",
                p.latitude.unwrap_or(0.0),
                p.longitude.unwrap_or(0.0)
            )
        })
        .unwrap_or_default();
    // Owned values for the conditional rsx blocks (no `let`
    // in element bodies).
    let actions_poi = poi.clone();
    let confirm_poi = poi.clone();
    // D43: message of the deletion modal ("devices to
    // re-place" warning) and data of the move confirmation box —
    // all computed outside the rsx.
    let delete_message = confirm_poi.as_ref().map(|p| {
        let mut msg = t!("poi-delete-message", label: p.label.clone()).to_string();
        let device_count = p.devices.len();
        if device_count > 0 {
            msg.push(' ');
            msg.push_str(&t!("poi-delete-devices", count: device_count).to_string());
        }
        msg
    });
    let move_conflict_data = move_conflict().map(|body| {
        (
            body["device_id"].as_str().unwrap_or_default().to_string(),
            body["current_pin_label"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            body["current_placement_id"]
                .as_str()
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or_default(),
        )
    });
    // Device index (pk, slug, type) for the tree — the device containment id
    // = integer PK (D42 registry), not the slug.
    let device_index: Vec<(String, String, String)> = devices
        .iter()
        .map(|d| {
            (
                d.id.to_string(),
                d.device_id.clone(),
                d.device_type.to_string(),
            )
        })
        .collect();

    // ── Pin + preview: seeded from the POI, ONCE per POI (typed
    // `deep_seeded` guard — an effect that re-consumes fixed data loops
    // forever, "Page Unresponsive" lesson 2026-09-13) ──
    let mut seeded_pin = use_signal(|| None::<String>);
    let poi_id_for_seed = poi_id.clone();
    use_effect(move || {
        if seeded_pin.cloned().as_deref() == Some(poi_id_for_seed.as_str()) {
            return;
        }
        let detail_now = poi_resource.value().read().clone().and_then(Result::ok);
        let Some(p) = detail_now else {
            return;
        };
        // Pin name resolved in the edges (object at the root); an object
        // filed in a folder no longer has an edge → fallback on the id (cosmetic).
        let target = match (p.preview_kind.as_deref(), p.preview_id.as_deref()) {
            (Some(kind), Some(id)) if matches!(kind, "media_asset" | "dashboard" | "tour") => {
                let name = p
                    .links
                    .iter()
                    .find(|l| l.target_kind == kind && l.target_id == id)
                    .and_then(|l| l.target_label.clone())
                    .unwrap_or_else(|| id.to_string());
                Some(PreviewTarget {
                    kind: kind.to_string(),
                    id: id.to_string(),
                    name,
                })
            }
            _ => None,
        };
        pinned.set(target.clone());
        // Auto-open: the pinned preview shows when the POI opens.
        preview.set(target);
        seeded_pin.set(Some(poi_id_for_seed.clone()));
    });

    // Setting/removing the pin (★ of the tree rows) — toggle if already
    // pinned on this object; PATCH poi → drawer refetch via on_changed.
    let pin_now = move |t: PreviewTarget| {
        let unpin = pinned
            .cloned()
            .is_some_and(|p| p.kind == t.kind && p.id == t.id);
        let poi = poi_id.clone();
        let name = t.name.clone();
        spawn(async move {
            let body = if unpin {
                serde_json::json!({ "preview_kind": null, "preview_id": null })
            } else {
                serde_json::json!({ "preview_kind": t.kind, "preview_id": t.id })
            };
            match viz::update_poi(&poi, body).await {
                Ok(p) => {
                    pinned.set(match (p.preview_kind, p.preview_id) {
                        (Some(k), Some(i)) => Some(PreviewTarget {
                            kind: k,
                            id: i,
                            name,
                        }),
                        _ => None,
                    });
                    if unpin {
                        toasts::success(t!("poi-unpin").to_string());
                    } else {
                        toasts::success(t!("poi-pin").to_string());
                    }
                }
                Err(err) => toasts::error(format!("{err}")),
            }
            detail_version += 1;
            on_changed.call(());
        });
    };

    // "Edit" navigation of the panel (editing lives in the app's tab).
    let navigator = use_navigator();

    rsx! {
        // Overlay (media.rs school — backdrop + right aside).
        div { class: "fixed inset-0 z-40",
            div {
                class: "absolute inset-0 bg-black/30",
                onclick: move |_| on_close.call(()),
            }
            // ── Embedded read-only preview: full panel left of the drawer,
            // above the backdrop; closing it gives the map back.
            if let Some(target) = preview() {
                // Phone: full screen over the drawer (left of a 384 px drawer
                // there is ~9 px, the header spilled over the drawer);
                // its close button returns to the drawer.
                div {
                    "data-testid": "poi-preview",
                    class: "absolute inset-y-0 left-0 right-0 z-10 bg-white flex flex-col md:right-96",
                    {
                        rsx! {
                            PoiPreviewPanel {
                                key: "preview-{target.kind}-{target.id}",
                                target,
                                on_close: move |_| preview.set(None),
                                on_edit: move |_| {
                                    // Editing = the dedicated app tab (studio for
                                    // tours via the OPEN_TOUR deep-link).
                                    let Some(t) = preview.cloned() else { return };
                                    let nav = navigator;
                                    spawn(async move {
                                        match t.kind.as_str() {
                                            "dashboard" => {
                                                nav.push(Route::Dashboards {
                                                    id: t.id,
                                                    mode: "edit".to_string(),
                                                });
                                            }
                                            "tour" => {
                                                let id = t.id.clone();
                                                OPEN_TOUR.with_mut(|t| *t = Some(id));
                                                nav.push(Route::Studio {});
                                            }
                                            _ => {
                                                nav.push(Route::Media {
                                                    label: String::new(),
                                                });
                                            }
                                        }
                                    });
                                },
                            }
                        }
                    }
                }
            }
            aside { class: "absolute inset-y-0 right-0 w-96 max-w-full bg-white shadow-xl border-l border-gray-200 flex flex-col",
                div { class: "flex items-center justify-between px-4 py-3 border-b border-gray-200",
                    h2 { class: "text-base font-semibold text-gray-900 truncate",
                        if let Some(p) = poi.as_ref() {
                            "{p.emoji} {p.label}"
                        } else {
                            {t!("poi-detail")}
                        }
                    }
                    button {
                        class: "p-1.5 text-gray-500 hover:text-gray-900 rounded-lg hover:bg-gray-100 transition-colors",
                        onclick: move |_| on_close.call(()),
                        icons::X { class: "h-5 w-5" }
                    }
                }
                div { class: "flex-1 overflow-y-auto p-4 space-y-4",
                    match poi.as_ref() {
                        None => rsx! {
                            div { class: "text-sm text-gray-500", {t!("poi-loading")} }
                        },
                        Some(p) => rsx! {
                            // Free-form location (replaces the hierarchy).
                            if let Some(detail) = p.location_detail.clone() {
                                div { class: "text-sm text-gray-600", "{detail}" }
                            }
                            if !coord_text.is_empty() {
                                div { class: "text-xs text-gray-500", "{coord_text}" }
                            }
                            // D42 labels of the POI itself (its folders carry
                            // their own, inherited by the objects inside).
                            div {
                                {
                                    rsx! {
                                        crate::components::labels_editor::LabelsEditor {
                                            key: "{p.id}",
                                            kind: pnex_core::resources::KIND_MAP_PIN.to_string(),
                                            id: p.id.clone(),
                                            can_write: crate::state::access::can("pois:write"),
                                        }
                                    }
                                }
                                crate::components::ontology::object_link::ObjectPageLink {
                                    kind: pnex_core::resources::KIND_MAP_PIN.to_string(),
                                    native_id: p.id.clone(),
                                }
                            }
                            // ── Attached objects: folder tree ──
                            div { class: "space-y-1.5",
                                h3 { class: "text-xs font-semibold text-gray-500", {t!("poi-attachments-title")} }
                                {
                                    rsx! {
                                        PoiTreeSection {
                                            key: "{p.id}",
                                            poi_id: p.id.clone(),
                                            links: attached_links.clone(),
                                            placements: attached_devices.clone(),
                                            devices: device_index.clone(),
                                            version: detail_version,
                                            preview,
                                            pinned,
                                            on_preview: move |t: PreviewTarget| preview.set(Some(t)),
                                            on_pin: pin_now,
                                            on_attach: move |_| {
                                                picker_tab.set(PickerTab::Media);
                                                picker_open.toggle();
                                            },
                                            on_mutated: move |_| {
                                                detail_version += 1;
                                                on_changed.call(());
                                            },
                                        }
                                    }
                                }
                            }
                        },
                    }
                }
                // Action bar (edit + delete).
                if actions_poi.is_some() {
                    div { class: "px-4 py-3 border-t border-gray-200 flex justify-between gap-2",
                        div { class: "flex gap-2",
                            button {
                                class: "px-3 py-1.5 text-sm text-signal-700 border border-signal-200 rounded-lg hover:bg-signal-50 transition-colors",
                                onclick: move |_| editing.set(true),
                                {t!("poi-edit")}
                            }
                            button {
                                class: BTN_SECONDARY_SM,
                                onclick: move |_| {
                                    if let Some(p) = actions_poi.as_ref() {
                                        if let (Some(lat), Some(lon)) = (p.latitude, p.longitude) {
                                            spawn(async move {
                                                map_viewer::flyTo(MAP_HOST, lon, lat, 17.0).await;
                                            });
                                        }
                                    }
                                },
                                {t!("poi-recenter")}
                            }
                        }
                        button {
                            class: BTN_DANGER,
                            onclick: move |_| confirm_delete.set(true),
                            icons::Trash2 { class: "h-4 w-4 inline-block mr-1" }
                            {t!("viz-delete")}
                        }
                    }
                }
            }
        }
        // Edit form (modal shared by creation/editing).
        if let (true, Some(p)) = (editing(), poi.as_ref()) {
            PoiFormModal {
                key: "edit-{p.id}",
                initial: Some(p.clone()),
                coords: (p.latitude.unwrap_or(0.0), p.longitude.unwrap_or(0.0)),
                on_saved: move |_| {
                    editing.set(false);
                    detail_version += 1;
                    on_changed.call(());
                },
                on_close: move |_| editing.set(false),
            }
        }
        // Picker of objects to attach — the picker mutates nothing, the drawer
        // runs the mutation (D42 edge or D43 placement).
        if picker_open() {
            ResourcePicker {
                key: "poi-picker-{detail_version}",
                initial_tab: Some(picker_tab()),
                on_picked: move |pick: ResourcePick| {
                    picker_open.set(false);
                    let id = poi_id_attach.clone();
                    // Auto-pin: first attached previewable object = default
                    // pin (if the POI does not already have one).
                    let pin_candidate: Option<(String, String, String)> = match &pick {
                        ResourcePick::MediaAsset { id, name } => {
                            Some(("media_asset".to_string(), id.clone(), name.clone()))
                        }
                        ResourcePick::Tour { id, name } => {
                            Some(("tour".to_string(), id.clone(), name.clone()))
                        }
                        ResourcePick::Dashboard { id, name } => {
                            Some(("dashboard".to_string(), id.clone(), name.clone()))
                        }
                        ResourcePick::Device { .. } => None,
                    };
                    spawn(async move {
                        let result = match pick {
                            ResourcePick::MediaAsset { id: target, name } => {
                                api::resources::create_edge(
                                        "placed_on",
                                        ("map_pin", &id),
                                        ("media_asset", &target),
                                        Some(serde_json::json!({ "label" : name })),
                                    )
                                    .await
                                    .map(|_| ())
                            }
                            ResourcePick::Tour { id: target, name } => {
                                api::resources::create_edge(
                                        "placed_on",
                                        ("map_pin", &id),
                                        ("tour", &target),
                                        Some(serde_json::json!({ "label" : name })),
                                    )
                                    .await
                                    .map(|_| ())
                            }
                            ResourcePick::Dashboard { id: target, name } => {
                                api::resources::create_edge(
                                        "placed_on",
                                        ("map_pin", &id),
                                        ("dashboard", &target),
                                        Some(serde_json::json!({ "label" : name })),
                                    )
                                    .await
                                    .map(|_| ())
                            }
                            ResourcePick::Device { slug } => {
                                // D43: deliberate attach (never again a
                                // silent replacement — an already placed
                                // device answers 409 and opens the confirmation).
                                viz::attach_poi_device(&id, &slug, None)
                                    .await
                                    .map(|_| ())
                            }
                        };
                        match result {
                            Ok(_) => {
                                detail_version += 1;
                                on_changed.call(());
                                // Auto-pin of the first previewable object.
                                if let Some((kind, target, name)) = pin_candidate {
                                    let already = poi_resource
                                        .value()
                                        .read()
                                        .clone()
                                        .and_then(Result::ok)
                                        .map(|p| p.preview_kind.is_some())
                                        .unwrap_or(false);
                                    if !already {
                                        let body = serde_json::json!(
                                            { "preview_kind" : kind.clone(), "preview_id" : target, }
                                        );
                                        if let Err(err) = viz::update_poi(&id, body).await {
                                            toasts::error(format!("{err}"));
                                        } else {
                                            pinned
                                                .set(
                                                    Some(PreviewTarget {
                                                        kind,
                                                        id: target,
                                                        name,
                                                    }),
                                                );
                                        }
                                    }
                                }
                            }
                            Err(err) if err.status == Some(409) => {
                                // Device already placed: on THIS POI → simple
                                // refresh; elsewhere → move confirmation
                                // box (`errors.args` carries the
                                // current placement, D43, never silent).
                                if let Some(args) = err.args {
                                    if args["current_pin_id"].as_str() == Some(id.as_str()) {
                                        detail_version += 1;
                                        on_changed.call(());
                                    } else {
                                        move_conflict.set(Some(args));
                                    }
                                }
                            }
                            Err(err) => toasts::error(format!("{err}")),
                        }
                    });
                },
                on_close: move |_| picker_open.set(false),
            }
        }
        if confirm_delete() && delete_message.is_some() {
            // D43: placed devices lose their placement (cascade) —
            // "to re-place" warning in the message.
            ConfirmDialog {
                title: t!("poi-delete-title").to_string(),
                message: delete_message.clone().unwrap_or_default(),
                confirm_label: t!("viz-delete").to_string(),
                on_confirm: move |_| {
                    confirm_delete.set(false);
                    let id = poi_id_delete.clone();
                    spawn(async move {
                        match viz::delete_poi(&id).await {
                            Ok(_) => {
                                toasts::success(t!("poi-deleted").to_string());
                                on_close.call(());
                                on_changed.call(());
                            }
                            Err(err) => toasts::error(format!("{err}")),
                        }
                    });
                },
                on_cancel: move |_| confirm_delete.set(false),
            }
        }
        // D43: move confirmation of a device already placed elsewhere
        // (the 409 was silent — this is where the move is decided).
        if let Some((slug, label, placement_id)) = move_conflict_data {
            ConfirmDialog {
                title: t!("poi-device-move-title").to_string(),
                message: t!("poi-device-move-confirm", slug : slug.clone(), label : label.clone())
                    .to_string(),
                confirm_label: t!("poi-device-move-here").to_string(),
                on_confirm: move |_| {
                    move_conflict.set(None);
                    let target = poi_id_move.clone();
                    spawn(async move {
                        match viz::update_poi_placement(
                                placement_id,
                                serde_json::json!({ "pin_id" : target }),
                            )
                            .await
                        {
                            Ok(_) => {
                                toasts::success(t!("poi-device-moved").to_string());
                                detail_version += 1;
                                on_changed.call(());
                            }
                            Err(err) => toasts::error(format!("{err}")),
                        }
                    });
                },
                on_cancel: move |_| move_conflict.set(None),
            }
        }
    }
}
