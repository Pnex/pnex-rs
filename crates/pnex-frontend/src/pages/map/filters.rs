use super::*;

/// Current sidebar filters (list AND cluster — same selections).
pub(super) fn current_filters(
    search: Signal<String>,
    emoji: Signal<String>,
    has_device: Signal<bool>,
    has_position: Signal<bool>,
) -> viz::PoiFilters {
    viz::PoiFilters {
        search: Some(search()),
        emoji: Some(emoji()),
        has_device: has_device(),
        has_position: has_position(),
        ..Default::default()
    }
}

/// Cluster refetch (D37) + marker redraw (filtered items + GPS layer).
/// Errors stay silent ("badge, never panic" pattern — no
/// toast on every moveend if the network drops).
/// Returns `false` when the cluster fetch failed: the page shows a status
/// pill and retries.
pub(super) async fn redraw_with(
    positions: &Signal<Vec<viz::DevicePosition>>,
    filters: &viz::PoiFilters,
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    zoom: i32,
) -> bool {
    let Ok(resp) = viz::cluster_pois(west, south, east, north, zoom, filters).await else {
        return false;
    };
    let mut items: Vec<MapItem> = resp
        .items
        .iter()
        .map(|it| MapItem {
            kind: if it.count == 1 { "pin" } else { "cluster" },
            id: it.id.clone(),
            lon: it.lon,
            lat: it.lat,
            label: it.label.clone(),
            emoji: if it.count == 1 {
                it.emoji.clone()
            } else {
                String::new()
            },
            count: it.count,
            color: it.color.clone(),
        })
        .collect();
    for p in positions.read().iter() {
        items.push(MapItem {
            kind: "position",
            id: None,
            lon: p.longitude,
            lat: p.latitude,
            label: p.device_id.clone(),
            emoji: "🛰️".to_string(),
            count: 0,
            color: None,
        });
    }
    // World events layer (D739): a failed read leaves the layer empty.
    if SHOW_WORLD.load(std::sync::atomic::Ordering::Relaxed) {
        // A view across the dateline or onto a copy of the world asks for
        // every longitude rather than an invalid box.
        let (w, e) = if west < -180.0 || east > 180.0 || west >= east {
            (-180.0, 180.0)
        } else {
            (west, east)
        };
        if let Ok(page) =
            crate::api::markets::world_events(w, south.max(-90.0), e, north.min(90.0)).await
        {
            items.extend(page.results.into_iter().map(|w| {
                MapItem {
                    kind: "event",
                    id: Some(w.id),
                    lon: w.lon,
                    lat: w.lat,
                    label: format!("{} · {}", w.title, w.event_at),
                    emoji: world_emoji(&w.kind).to_string(),
                    count: 0,
                    color: Some(
                        if w.status == "confirmed" {
                            "green"
                        } else {
                            "amber"
                        }
                        .into(),
                    ),
                }
            }));
        }
    }
    map_viewer::set_items(MAP_HOST, &items).await;
    true
}

/// The world events layer is shown (sidebar toggle).
pub(super) static SHOW_WORLD: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn world_emoji(kind: &str) -> &'static str {
    match kind {
        "armed_conflict" => "⚔️",
        "attack" => "💥",
        "sanctions" => "🚫",
        "blockade" => "⛔",
        "ceasefire" => "🕊️",
        "natural_disaster" => "🌋",
        _ => "🌐",
    }
}

pub(super) async fn handle_click(
    mut selected: Signal<Option<String>>,
    mut pending_add: Signal<Option<(f64, f64)>>,
    current_zoom: Signal<f64>,
    add_mode: Signal<bool>,
    click: map_viewer::MapClick,
) {
    match click.kind.as_str() {
        // Individual POI → detail drawer.
        "pin" => {
            if let Some(id) = click.id {
                selected.set(Some(id));
            }
        }
        // Numbered cluster → zoom +2 (the moveend refetch will redraw).
        "cluster" => {
            if let (Some(lon), Some(lat)) = (click.lng, click.lat) {
                let zoom = (current_zoom() + 2.0).min(22.0);
                map_viewer::flyTo(MAP_HOST, lon, lat, zoom).await;
            }
        }
        // Device GPS live → info toast.
        "position" => toasts::info(format!("🛰️ {}", click.label)),
        // World event → its object page.
        "event" => {
            if let Some(id) = click.id {
                navigator().push(crate::app::Route::OntologyObject { id });
            }
        }
        // Click on the bare map: in add mode (form closed), capture coords.
        "map" => {
            let coords = click.lng.zip(click.lat).map(|(lon, lat)| (lat, lon));
            if add_mode() && pending_add().is_none() {
                pending_add.set(coords);
            }
        }
        _ => {}
    }
}

// ─────────────────────────── list row ───────────────────────────

#[component]
pub(super) fn PoiRow(
    poi: viz::Poi,
    positions: Vec<viz::DevicePosition>,
    on_select: EventHandler<String>,
    /// D218: the site's own labels, shown under its name (empty = none).
    #[props(default)]
    labels: crate::api::resources::LabelSet,
) -> Element {
    // GPS if one of the placed devices transmits (D43: several possible).
    let has_gps = poi
        .devices
        .iter()
        .any(|d| positions.iter().any(|p| p.device_id == d.device_id));
    let device_count = poi.devices.len();
    let device_line = poi.devices.first().map(|d| {
        if device_count > 1 {
            format!("{} +{}", d.device_id, device_count - 1)
        } else {
            d.device_id.clone()
        }
    });
    rsx! {
        button {
            class: "w-full text-left px-4 py-2.5 border-b border-gray-100 hover:bg-gray-50 transition-colors",
            onclick: move |_| {
                // Fly to the picked POI like "Recenter" (O55); no-op without a map.
                if let (Some(lat), Some(lon)) = (poi.latitude, poi.longitude) {
                    spawn(async move {
                        map_viewer::flyTo(MAP_HOST, lon, lat, 17.0).await;
                    });
                }
                on_select.call(poi.id.clone());
            },
            div { class: "flex items-center gap-2",
                span { class: "text-xl leading-none", {poi.emoji.clone()} }
                span { class: "text-sm font-medium text-gray-900 truncate flex-1", {poi.label.clone()} }
                if device_count == 1 {
                    span { class: "px-1.5 py-0.5 text-xs font-semibold text-signal-700 bg-signal-50 rounded-md",
                        {t!("poi-device-attached-badge")}
                    }
                }
                if device_count > 1 {
                    span { class: "px-1.5 py-0.5 text-xs font-semibold text-signal-700 bg-signal-50 rounded-md",
                        {t!("poi-device-count", count : device_count)}
                    }
                }
                if has_gps {
                    span { class: "px-1.5 py-0.5 text-xs font-semibold text-emerald-700 bg-emerald-50 rounded-md",
                        {t!("poi-gps-badge")}
                    }
                }
            }
            crate::components::labels_editor::LabelChips { labels }
            if let Some(device) = device_line {
                div { class: "text-xs text-gray-500 mt-0.5 truncate", "{device}" }
            }
            if let Some(detail) = poi.location_detail.clone() {
                div { class: "text-xs text-gray-500 mt-0.5 truncate", "{detail}" }
            }
        }
    }
}
