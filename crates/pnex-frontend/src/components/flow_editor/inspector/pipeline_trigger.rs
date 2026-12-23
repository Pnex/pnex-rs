use super::helpers::*;
use super::*;

use crate::components::ui::FIELD_LABEL;
use pnex_core::pipelines::PipelineTriggerConfig;

// ─────────────── pipeline-trigger (pipeline-observation.md D1082) ───────────────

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
            PipelineSelect {
                id: "pipeline-trigger-pipeline",
                current: pipeline(),
                asked: false,
                can_write,
                on_pick: move |v| {
                    pipeline.set(v);
                    save();
                },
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

/// A pipeline by its name: those of the org, then those of its packs by pack.
#[component]
pub(super) fn PipelineSelect(
    id: String,
    current: String,
    /// Only those of the org that take rows from a flow.
    asked: bool,
    can_write: bool,
    on_pick: EventHandler<String>,
) -> Element {
    let own = use_resource(|| async { crate::api::pipelines::list("").await.unwrap_or_default() });
    let packed = use_resource(|| async {
        crate::api::pipelines::pack_pipelines()
            .await
            .unwrap_or_default()
    });
    let mut own = own.read().clone().unwrap_or_default();
    // Only a document with an `asked` axis takes rows; the server checks the rest.
    own.retain(|p| !asked || p.document.contains("asked"));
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
    let unknown = !current.is_empty()
        && !own.iter().any(|p| p.id == current)
        && !groups
            .iter()
            .any(|(_, rows)| rows.iter().any(|(r, _)| *r == current));

    rsx! {
        select {
            id: "{id}",
            class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
            "data-testid": "{id}",
            disabled: !can_write,
            onchange: move |e| on_pick.call(e.value()),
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
    }
}
