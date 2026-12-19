use super::helpers::*;
use super::*;

use crate::components::ui::FIELD_LABEL;
use pnex_core::pipelines::TableConsumerConfig;

// ─────────────── table-consumer (pipelines.md D1241) ───────────────

/// Table consumer inspector: the table by name, as in the table trigger, and where the
/// reading starts.
#[component]
pub(super) fn TableConsumerForm(
    mut cx: EditorCx,
    initial: TableConsumerConfig,
    can_write: bool,
) -> Element {
    let mut dataset = use_signal(|| initial.dataset.clone());
    let mut from = use_signal(|| initial.from.clone());
    let mut save = move || {
        let next = TableConsumerConfig {
            dataset: dataset(),
            from: from(),
        };
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::TableConsumer { config } = &mut node.kind {
                *config = next;
            }
        });
    };

    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-table-consumer-help")} }
            label { class: FIELD_LABEL, r#for: "table-consumer-table",
                {t!("flows-table-consumer-table")}
            }
            input {
                id: "table-consumer-table",
                class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                "data-testid": "table-consumer-table",
                disabled: !can_write,
                value: "{dataset}",
                oninput: move |e| dataset.set(e.value()),
                onchange: move |_| save(),
            }
            label { class: FIELD_LABEL, r#for: "table-consumer-from",
                {t!("flows-table-consumer-from")}
            }
            select {
                id: "table-consumer-from",
                class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                "data-testid": "table-consumer-from",
                disabled: !can_write,
                onchange: move |e| {
                    from.set(e.value());
                    save();
                },
                option { value: "now", selected: from() != "beginning",
                    {t!("flows-table-consumer-now")}
                }
                option { value: "beginning", selected: from() == "beginning",
                    {t!("flows-table-consumer-beginning")}
                }
            }
        }
    }
}
