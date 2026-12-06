//! Inspector of a node group (D1113): name, tone, fold, ungroup.

use dioxus::prelude::*;
use dioxus_i18n::t;

use super::super::{groups, EditorCx};
use crate::components::graph_style::Family;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_LABEL, INPUT};

#[component]
pub(crate) fn GroupInspector(mut cx: EditorCx, can_write: bool) -> Element {
    let Some(id) = cx.selected_group.cloned() else {
        return rsx! {};
    };
    let Some(group) = cx.graph.read().groups.iter().find(|g| g.id == id).cloned() else {
        return rsx! {};
    };
    let tone = group.tone.clone().unwrap_or_default();
    let (id_name, id_tone, id_fold, id_drop) = (id.clone(), id.clone(), id.clone(), id);
    rsx! {
        div { class: "space-y-3",
            label { class: "block",
                span { class: FIELD_LABEL, {t!("flows-group-name")} }
                input {
                    class: INPUT,
                    r#type: "text",
                    value: "{group.name}",
                    disabled: !can_write,
                    oninput: move |event| {
                        let value = event.value();
                        cx.update_graph(|graph| groups::update_group(
                            graph,
                            &id_name,
                            |g| g.name = value,
                        ));
                    },
                }
            }
            label { class: "block",
                span { class: FIELD_LABEL, {t!("flows-group-tone")} }
                select {
                    class: INPUT,
                    disabled: !can_write,
                    onchange: move |event| {
                        let value = event.value();
                        cx.update_graph(|graph| {
                            groups::update_group(
                                graph,
                                &id_tone,
                                |g| g.tone = Family::from_key(&value).map(|f| f.key().to_owned()),
                            )
                        });
                    },
                    option { value: "", selected: tone.is_empty(), {t!("flows-group-tone-neutral")} }
                    for family in Family::ALL {
                        option {
                            key: "{family.key()}",
                            value: family.key(),
                            selected: tone == family.key(),
                            {tone_label(family)}
                        }
                    }
                }
            }
            p { class: "text-xs text-gray-500", {t!("flows-group-help", count : group.nodes.len())} }
            if can_write {
                div { class: "flex gap-2",
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| {
                            cx.update_graph(|graph| groups::update_group(
                                graph,
                                &id_fold,
                                |g| g.collapsed = !g.collapsed,
                            ));
                        },
                        if group.collapsed {
                            {t!("flows-group-expand")}
                        } else {
                            {t!("flows-group-collapse")}
                        }
                    }
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| {
                            cx.update_graph(|graph| groups::remove_group(graph, &id_drop));
                            cx.selected_group.set(None);
                        },
                        {t!("flows-group-ungroup")}
                    }
                }
            }
        }
    }
}

fn tone_label(family: Family) -> String {
    match family {
        Family::Source => t!("flows-group-tone-source"),
        Family::Transform => t!("flows-group-tone-transform"),
        Family::Ai => t!("flows-group-tone-ai"),
        Family::Data => t!("flows-group-tone-data"),
        Family::Action => t!("flows-group-tone-action"),
        Family::Display => t!("flows-group-tone-display"),
    }
}
