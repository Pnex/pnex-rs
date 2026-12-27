use super::search::AddressBox;
use super::*;

/// Tint of the drawn route.
const ROUTE_COLOR: &str = "#0e7c9c";
/// Values of `RouteProfile` on the wire, with their label key.
const PROFILES: [(&str, &str); 4] = [
    ("auto", "map-route-auto"),
    ("bicycle", "map-route-bicycle"),
    ("pedestrian", "map-route-pedestrian"),
    ("truck", "map-route-truck"),
];

/// Route between two addresses, drawn on the map (geo-layers.md §3.4).
/// Computed as soon as both ends are chosen; closing the panel erases it.
#[component]
pub(super) fn RoutePanel() -> Element {
    let mut from = use_signal(|| None::<(f64, f64)>);
    let mut to = use_signal(|| None::<(f64, f64)>);
    let mut profile = use_signal(|| PROFILES[0].0.to_string());
    let route = use_resource(move || async move {
        let (Some(a), Some(b)) = (from(), to()) else {
            return None;
        };
        let res = api::geo::route(a, b, &profile()).await;
        draw(res.as_ref().ok()).await;
        Some(res)
    });
    use_drop(|| {
        dioxus::core::spawn_forever(draw(None));
    });
    let waiting = route.pending() && from().is_some() && to().is_some();

    rsx! {
        div { class: "absolute top-20 left-4 z-10 w-80 max-w-[calc(100%-2rem)] space-y-2 rounded-lg border border-line bg-surface p-3 shadow-lg",
            AddressBox {
                label: t!("map-route-from").to_string(),
                on_pick: move |h: pnex_core::geo::GeocodeResult| from.set(Some((h.lat, h.lon))),
            }
            AddressBox {
                label: t!("map-route-to").to_string(),
                on_pick: move |h: pnex_core::geo::GeocodeResult| to.set(Some((h.lat, h.lon))),
            }
            select {
                class: crate::components::ui::INPUT,
                aria_label: t!("map-route-profile"),
                onchange: move |e| profile.set(e.value()),
                for (value, key) in PROFILES {
                    option { value, selected: profile() == value, {t!(key)} }
                }
            }
            div { role: "status", class: "text-sm",
                if waiting {
                    span { class: "text-slate", {t!("map-route-loading")} }
                } else {
                    match route.read().as_ref() {
                        Some(Some(Ok(r))) => rsx! {
                            span { "data-testid": "map-route-result", class: "font-medium text-ink",
                                {summary(r.distance_m, r.duration_s)}
                            }
                        },
                        Some(Some(Err(e))) => rsx! {
                            span { class: "text-alarm", {api::error_i18n::localize(e)} }
                        },
                        _ => rsx! {},
                    }
                }
            }
        }
    }
}

/// Draws the route, or erases the drawn one.
async fn draw(route: Option<&pnex_core::geo::Route>) {
    let points: Vec<_> = route
        .and_then(|r| r.geometry["coordinates"].as_array())
        .into_iter()
        .flatten()
        .map(|p| serde_json::json!([p[0], p[1], 0]))
        .collect();
    let tracks = if points.is_empty() {
        vec![]
    } else {
        vec![serde_json::json!({ "id": "route", "color": ROUTE_COLOR, "segments": [points] })]
    };
    let data = serde_json::json!({ "recentMs": 0, "fit": true, "tracks": tracks });
    map_viewer::set_tracks(MAP_HOST, &data).await;
}

/// `850 m · 4 min`, `132 km · 1 h 25 min`: units read the same in both languages.
fn summary(distance_m: f64, duration_s: f64) -> String {
    let distance = if distance_m < 1_000.0 {
        format!("{distance_m:.0} m")
    } else {
        format!("{:.0} km", distance_m / 1_000.0)
    };
    let min = (duration_s / 60.0).ceil() as u64;
    let time = match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m:02} min"),
    };
    format!("{distance} · {time}")
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn summary_picks_the_unit() {
        assert_eq!(summary(850.4, 190.0), "850 m · 4 min");
        assert_eq!(summary(131_600.0, 5_100.0), "132 km · 1 h 25 min");
        assert_eq!(summary(1_000.0, 3_600.0), "1 km · 1 h 00 min");
    }
}
