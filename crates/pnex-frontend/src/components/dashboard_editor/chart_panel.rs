//! Inspector of the `chart` widget: which chart it draws (viz.md D1184).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::Widget;

use super::EditorCx;
use crate::api;

#[component]
pub fn ChartPanel(cx: EditorCx, widget: Widget, can_write: bool) -> Element {
    let mut layout = cx.layout;
    let charts = use_resource(|| async { api::charts::list().await.unwrap_or_default() });
    let all = charts.read().clone().unwrap_or_default();
    let current = widget.options.chart.clone().unwrap_or_default();
    // A chart deleted since: the key still shows.
    let gone = !current.is_empty() && all.iter().all(|c| c.key != current);
    let id = widget.id.clone();
    rsx! {
        div { class: "space-y-1",
            label {
                r#for: "insp-chart",
                class: "block text-xs font-medium text-slate",
                {t!("chart-label")}
            }
            select {
                id: "insp-chart",
                class: crate::components::ui::INPUT,
                disabled: !can_write,
                "data-testid": "insp-chart",
                onchange: move |e| {
                    let key = e.value();
                    layout
                        .with_mut(|l| {
                            if let Some(w) = l.widgets.iter_mut().find(|w| w.id == id) {
                                w.options.chart = Some(key);
                            }
                        });
                },
                option { value: "", selected: current.is_empty(), {t!("chart-choose")} }
                for c in all.iter() {
                    option {
                        key: "{c.key}",
                        value: "{c.key}",
                        selected: c.key == current,
                        "{c.name}"
                    }
                }
                if gone {
                    option {
                        key: "gone-{current}",
                        value: "{current}",
                        selected: true,
                        "{current}"
                    }
                }
            }
        }
    }
}
