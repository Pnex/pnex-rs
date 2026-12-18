//! Inspector of the `chart` widget: which chart it draws (viz.md D1184).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::Widget;

use super::EditorCx;
use crate::components::chart_widget::ChartSelect;

#[component]
pub fn ChartPanel(cx: EditorCx, widget: Widget, can_write: bool) -> Element {
    let mut layout = cx.layout;
    let id = widget.id.clone();
    rsx! {
        div { class: "space-y-1",
            label {
                r#for: "insp-chart",
                class: "block text-xs font-medium text-slate",
                {t!("chart-label")}
            }
            ChartSelect {
                id: "insp-chart",
                current: widget.options.chart.clone().unwrap_or_default(),
                disabled: !can_write,
                on_pick: move |key| {
                    layout
                        .with_mut(|l| {
                            if let Some(w) = l.widgets.iter_mut().find(|w| w.id == id) {
                                w.options.chart = Some(key);
                            }
                        });
                },
            }
            if let Some(key) = widget.options.chart.clone().filter(|k| !k.is_empty()) {
                Link {
                    class: "text-sm text-signal hover:underline",
                    to: crate::app::Route::Charts {
                        id: key.replacen('/', ".", 1),
                    },
                    new_tab: true,
                    {t!("chart-edit")}
                }
            }
        }
    }
}
