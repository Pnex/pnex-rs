//! A chart drawn by Apache ECharts (viz.md D1180) from an option and its rows.
//! `assets/chart.js` exposes `window.pnexChart`, loaded by `main.rs`.

use std::sync::atomic::{AtomicU64, Ordering};

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{json, Map, Value};

use crate::graph_viewer::call;

const BUNDLE: &str = "pnexChart";
static NEXT_HOST: AtomicU64 = AtomicU64::new(1);

/// Fills its parent, which gives the height. `option` carries no row; `rows` are
/// typed JSON objects, one per row. `on_pick` gets the row of a clicked mark; `on` names
/// the columns and values of the mark shown as selected.
#[component]
pub fn EChart(
    option: Value,
    rows: Vec<Value>,
    #[props(default)] on: Map<String, Value>,
    #[props(default)] on_pick: Option<EventHandler<Value>>,
) -> Element {
    let host = use_hook(|| format!("echart-{}", NEXT_HOST.fetch_add(1, Ordering::Relaxed)));
    let mut failed = use_signal(|| false);
    let id = host.clone();
    use_effect(use_reactive!(|(option, rows, on)| {
        let payload = json!({ "option": option, "rows": rows, "on": on }).to_string();
        let id = id.clone();
        spawn(async move {
            // The bundle loads with the page: wait for it, 5 s at most.
            for _ in 0..50 {
                if let Some(drawn) = call(BUNDLE, "draw", &id, Some(&payload)).await {
                    failed.set(drawn != Value::Bool(true));
                    return;
                }
                crate::util::sleep(std::time::Duration::from_millis(100)).await;
            }
            failed.set(true);
        });
    }));
    let id = host.clone();
    use_drop(move || {
        // A task of this scope would die with it.
        dioxus::core::spawn_forever(async move {
            let _ = call(BUNDLE, "unmount", &id, None).await;
        });
    });
    rsx! {
        div { class: "relative h-full w-full",
            div {
                id: "{host}",
                class: "h-full w-full",
                // ECharts has read the click when it gets here: ask for the mark.
                onclick: move |_| {
                    let Some(on_pick) = on_pick else {
                        return;
                    };
                    let id = host.clone();
                    spawn(async move {
                        if let Some(Value::String(row)) = call(BUNDLE, "picked", &id, None).await {
                            if let Ok(row) = serde_json::from_str(&row) {
                                on_pick.call(row);
                            }
                        }
                    });
                },
            }
            if failed() {
                p {
                    class: "absolute inset-0 p-2 text-xs text-slate",
                    role: "alert",
                    {t!("chart-draw-failed")}
                }
            }
        }
    }
}
