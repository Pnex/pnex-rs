use super::helpers::*;
use super::*;

use crate::components::ui::FIELD_LABEL;
use pnex_core::pipelines::PipelineTriggerConfig;

// ─────────────── pipeline-trigger (pipelines.md D1082) ───────────────

/// Pipeline trigger inspector: an org pipeline or a pack pipeline the org
/// installed, by name, and which event.
#[component]
pub(super) fn PipelineTriggerForm(
    mut cx: EditorCx,
    initial: PipelineTriggerConfig,
    can_write: bool,
) -> Element {
    let mut pipeline = use_signal(|| initial.pipeline.clone());
    let mut on = use_signal(|| initial.on.clone());
    let own = use_resource(|| async { crate::api::pipelines::list("").await.unwrap_or_default() });
    let packed = use_resource(|| async {
        crate::api::pipelines::pack_pipelines()
            .await
            .unwrap_or_default()
    });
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
    let packed = packed.read().clone().unwrap_or_default();
    // Pack pipelines grouped by pack, in the board's name order.
    let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for r in packed {
        let pack = r.pack.clone().unwrap_or_default();
        let entry = (r.pipeline_ref, r.name);
        match groups.iter_mut().find(|(p, _)| *p == pack) {
            Some((_, rows)) => rows.push(entry),
            None => groups.push((pack, vec![entry])),
        }
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    // A ref no longer offered (pack removed, pipeline deleted) stays shown: deploy refuses it.
    let current = pipeline();
    let unknown = !current.is_empty()
        && !own.iter().any(|p| p.id == current)
        && !groups
            .iter()
            .any(|(_, rows)| rows.iter().any(|(r, _)| *r == current));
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
                    pipeline.set(e.value());
                    save();
                },
                option { value: "", selected: current.is_empty(), "—" }
                if unknown {
                    option { value: "{current}", selected: true, "{current}" }
                }
                if !own.is_empty() {
                    optgroup { label: t!("flows-pipeline-trigger-org").to_string(),
                        for p in own.iter() {
                            option {
                                key: "{p.id}",
                                value: "{p.id}",
                                selected: current == p.id,
                                "{p.name}"
                            }
                        }
                    }
                }
                for (pack, rows) in groups {
                    optgroup {
                        key: "{pack}",
                        label: t!("pipe-board-origin-pack", pack : pack.clone()).to_string(),
                        for (r, name) in rows {
                            option {
                                key: "{r}",
                                value: "{r}",
                                selected: current == r,
                                "{name}"
                            }
                        }
                    }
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
