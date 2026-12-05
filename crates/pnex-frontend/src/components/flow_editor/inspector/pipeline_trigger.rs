use super::helpers::*;
use super::*;

use crate::components::ui::FIELD_LABEL;
use pnex_core::pipelines::PipelineTriggerConfig;

// ─────────────── pipeline-trigger (pipelines.md D1082) ───────────────

/// Value of the select entry that opens the pack pipeline field.
const PACK: &str = "pack";

/// Pipeline trigger inspector: an org pipeline by name, or a pack pipeline by
/// `<pack>/<key>`, and which event.
#[component]
pub(super) fn PipelineTriggerForm(
    mut cx: EditorCx,
    initial: PipelineTriggerConfig,
    can_write: bool,
) -> Element {
    let mut pipeline = use_signal(|| initial.pipeline.clone());
    let mut on = use_signal(|| initial.on.clone());
    let mut pack = use_signal(|| initial.pack_key().is_some());
    let own = use_resource(|| async { crate::api::pipelines::list("").await.unwrap_or_default() });
    let mut save = move || {
        let next = PipelineTriggerConfig {
            pipeline: pipeline(),
            on: on(),
        };
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::PipelineTrigger { config } = &mut node.kind {
                *config = next;
            }
        });
    };
    let own = own.read().clone().unwrap_or_default();
    let events = [
        ("", t!("flows-pipeline-trigger-all")),
        ("run_finished", t!("flows-pipeline-trigger-run-finished")),
        (
            "partition_completed",
            t!("flows-pipeline-trigger-partition-completed"),
        ),
        ("caught_up", t!("flows-pipeline-trigger-caught-up")),
    ];

    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-pipeline-trigger-help")} }
            label { class: FIELD_LABEL, r#for: "pipeline-trigger-pipeline",
                {t!("flows-pipeline-trigger-pipeline")}
            }
            select {
                id: "pipeline-trigger-pipeline",
                class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                "data-testid": "pipeline-trigger-pipeline",
                disabled: !can_write,
                onchange: move |e| {
                    let v = e.value();
                    pack.set(v == PACK);
                    if v != PACK {
                        pipeline.set(v);
                        save();
                    }
                },
                option { value: "", selected: !pack() && pipeline().is_empty(), "—" }
                for p in own.iter() {
                    option {
                        key: "{p.id}",
                        value: "{p.id}",
                        selected: !pack() && pipeline() == p.id,
                        "{p.name}"
                    }
                }
                option { value: PACK, selected: pack(), {t!("flows-pipeline-trigger-pack")} }
            }
            if pack() {
                input {
                    class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                    "data-testid": "pipeline-trigger-pack",
                    "aria-label": t!("flows-pipeline-trigger-pack").to_string(),
                    placeholder: "markets/histdata_m1",
                    disabled: !can_write,
                    value: "{pipeline}",
                    oninput: move |e| pipeline.set(e.value()),
                    onchange: move |_| save(),
                }
            }
            label { class: FIELD_LABEL, r#for: "pipeline-trigger-on",
                {t!("flows-pipeline-trigger-on")}
            }
            select {
                id: "pipeline-trigger-on",
                class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                "data-testid": "pipeline-trigger-on",
                disabled: !can_write,
                onchange: move |e| {
                    on.set(e.value());
                    save();
                },
                for (value, label) in events {
                    option { key: "{value}", value, selected: on() == value, "{label}" }
                }
            }
        }
    }
}
