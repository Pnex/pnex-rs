use super::*;
use crate::components::gerbe::Gerbe;
use crate::components::ui::INPUT;

// ───────────────────── address search (geo-layers.md §3.4) ─────────────────────

/// Address search over the map, through the org's default geocoder (server
/// proxy). A result recentres the map; "+ POI" opens the creation form
/// prefilled with the address and its coordinates.
#[component]
pub(super) fn AddressSearch(
    pending_add: Signal<Option<(f64, f64)>>,
    suggested: Signal<Option<pnex_core::geo::GeocodeResult>>,
) -> Element {
    rsx! {
        AddressBox {
            label: t!("geo-search-placeholder").to_string(),
            on_pick: move |h: pnex_core::geo::GeocodeResult| fly_to_hit(&h),
            on_add: move |h: pnex_core::geo::GeocodeResult| {
                fly_to_hit(&h);
                suggested.set(Some(h.clone()));
                pending_add.set(Some((h.lat, h.lon)));
            },
        }
    }
}

/// Address field with its results. Without `on_add` it holds a choice: the
/// picked address stays written in the field.
#[component]
pub(super) fn AddressBox(
    label: String,
    on_pick: EventHandler<pnex_core::geo::GeocodeResult>,
    on_add: Option<EventHandler<pnex_core::geo::GeocodeResult>>,
) -> Element {
    const DEBOUNCE_MS: u64 = 300;
    const MIN_CHARS: usize = 3;

    let mut query = use_signal(String::new);
    let mut hits = use_signal(Vec::<pnex_core::geo::GeocodeResult>::new);
    let mut searched = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);

    let mut run = move || {
        let q = query().trim().to_string();
        if q.is_empty() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let res = api::geo::geocode(&q).await;
            busy.set(false);
            // A slower answer to an older term must not overwrite a newer one.
            if query().trim() != q {
                return;
            }
            match res {
                Ok(found) => {
                    hits.set(dedupe_hits(found));
                    error.set(None);
                }
                Err(err) => {
                    hits.set(Vec::new());
                    error.set(Some(api::error_i18n::localize(&err)));
                }
            }
            searched.set(true);
        });
    };

    rsx! {
        div { class: "relative w-72",
            input {
                r#type: "search",
                class: "{INPUT} w-full",
                placeholder: "{label}",
                aria_label: "{label}",
                value: "{query}",
                oninput: move |e| {
                    let value = e.value();
                    query.set(value.clone());
                    searched.set(false);
                    // Search as you type: sleep-and-compare debounce (school `SidebarSearch`).
                    spawn(async move {
                        crate::util::sleep(std::time::Duration::from_millis(DEBOUNCE_MS)).await;
                        if query() == value && value.trim().chars().count() >= MIN_CHARS {
                            run();
                        }
                    });
                },
                onkeydown: move |e| {
                    if e.key() == Key::Named(NamedKey::Enter) {
                        run();
                    }
                },
            }
            if busy() {
                Gerbe { size: 18 }
            }
            if searched() {
                div { class: "absolute z-10 mt-1 w-full bg-white rounded-lg shadow border border-gray-200 text-sm max-h-72 overflow-y-auto",
                    if let Some(msg) = error() {
                        p { class: "px-3 py-2 text-red-700", {msg} }
                    } else if hits().is_empty() {
                        p { class: "px-3 py-2 text-gray-500", {t!("geo-search-none")} }
                    }
                    for (i, hit) in hits().into_iter().enumerate() {
                        AddressHit {
                            key: "{i}",
                            hit,
                            on_pick: move |h: pnex_core::geo::GeocodeResult| {
                                searched.set(false);
                                if on_add.is_none() {
                                    query.set(h.label.clone());
                                }
                                on_pick.call(h);
                            },
                            on_add: on_add
                                .map(|add| EventHandler::new(move |h: pnex_core::geo::GeocodeResult| {
                                    searched.set(false);
                                    add.call(h);
                                })),
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn AddressHit(
    hit: pnex_core::geo::GeocodeResult,
    on_pick: EventHandler<pnex_core::geo::GeocodeResult>,
    on_add: Option<EventHandler<pnex_core::geo::GeocodeResult>>,
) -> Element {
    let for_add = hit.clone();
    let for_pick = hit.clone();
    rsx! {
        div { class: "flex items-center gap-2 px-3 py-2 hover:bg-gray-50 border-b border-gray-100 last:border-0",
            button {
                r#type: "button",
                class: "flex-1 text-left text-gray-800",
                onclick: move |_| on_pick.call(for_pick.clone()),
                {hit.label.clone()}
            }
            if let Some(on_add) = on_add {
                button {
                    r#type: "button",
                    class: "shrink-0 px-2 py-1 text-xs text-signal-700 border border-signal-200 rounded-lg hover:bg-signal-50",
                    onclick: move |_| on_add.call(for_add.clone()),
                    {t!("geo-search-add-poi")}
                }
            }
        }
    }
}

/// Same label within this distance = one place (two OSM segments of one
/// street, O55).
const DUPLICATE_RADIUS_M: f64 = 200.0;

/// Drops a hit whose label repeats an earlier hit within
/// `DUPLICATE_RADIUS_M`; keeps the provider's ranking.
fn dedupe_hits(found: Vec<pnex_core::geo::GeocodeResult>) -> Vec<pnex_core::geo::GeocodeResult> {
    let mut kept: Vec<pnex_core::geo::GeocodeResult> = Vec::with_capacity(found.len());
    for hit in found {
        let duplicate = kept.iter().any(|k| {
            k.label == hit.label
                && pnex_core::track::haversine_m((k.lon, k.lat), (hit.lon, hit.lat))
                    < DUPLICATE_RADIUS_M
        });
        if !duplicate {
            kept.push(hit);
        }
    }
    kept
}

fn fly_to_hit(hit: &pnex_core::geo::GeocodeResult) {
    let (lat, lon) = (hit.lat, hit.lon);
    spawn(async move {
        map_viewer::flyTo(MAP_HOST, lon, lat, 16.0).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(label: &str, lat: f64, lon: f64) -> pnex_core::geo::GeocodeResult {
        pnex_core::geo::GeocodeResult {
            label: label.into(),
            lat,
            lon,
            bbox: None,
            kind: None,
            confidence: None,
            address: Default::default(),
        }
    }

    #[test]
    fn dedupe_drops_same_label_nearby_only() {
        let street = "Avenue Tony Garnier, 69007 Lyon";
        let out = dedupe_hits(vec![
            hit(street, 45.7300, 4.8300),
            // ~110 m north: second segment of the same street.
            hit(street, 45.7310, 4.8300),
            // Same label far away: a different place.
            hit(street, 45.7600, 4.8300),
            hit("Other", 45.7300, 4.8300),
        ]);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].lat, 45.7300);
        assert_eq!(out[1].lat, 45.7600);
    }
}
