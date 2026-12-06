//! Hierarchy tab of the object page (partners.md D305): a tree
//! computed on the links a pack declares, at a date; a node with several
//! parents shows under each, with the others named. Coloured statuses
//! (D339) mark the nodes; the coverage of the tree (D330) sums its users,
//! counts its statuses and lists its white space.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{HierarchyView, ObjectTypeView};

use super::{icon_of, mark_class, mark_label, property_name, tr, TypeIcon};
use crate::api;
use crate::app::Route;

const INPUT: &str = "px-3 py-2 border border-gray-300 rounded-lg text-sm bg-white";

#[component]
pub fn HierarchyPanel(id: String, initial: HierarchyView, types: Vec<ObjectTypeView>) -> Element {
    let mut key = use_signal(|| initial.key.clone());
    let mut at = use_signal(String::new);
    let gaps_only = use_signal(|| false);
    let hid = id.clone();
    let view = use_resource(move || {
        let id = hid.clone();
        let (k, a) = (key(), at());
        async move { api::ontology::hierarchy(&id, &k, &a).await }
    });
    let body = match &*view.read() {
        Some(Ok(v)) if v.nodes.len() <= 1 => rsx! {
            p { class: "text-sm text-gray-500", {t!("onto-hierarchy-empty")} }
        },
        Some(Ok(v)) => {
            let v = v.clone();
            let shown: Vec<_> = v
                .nodes
                .iter()
                .cloned()
                .enumerate()
                .filter(|(i, n)| !gaps_only() || *i == 0 || n.white_space)
                .collect();
            rsx! {
                Coverage { view: v.clone(), types: types.clone(), gaps_only }
                ul { class: "space-y-1", "data-testid": "onto-hierarchy",
                    for (i, n) in shown {
                        li {
                            key: "{i}",
                            class: "flex flex-wrap items-center gap-2 text-sm",
                            style: "padding-left: {n.depth * 20}px",
                            TypeIcon {
                                icon: types
                                    .iter()
                                    .find(|t| t.def.key == n.type_key)
                                    .map(|t| icon_of(&t.def))
                                    .unwrap_or_default(),
                                class: "h-4 w-4 text-gray-500",
                            }
                            Link {
                                class: "text-signal-700 hover:underline",
                                to: Route::OntologyObject {
                                    id: n.id.clone(),
                                },
                                "{n.title}"
                            }
                            for m in n.marks.iter() {
                                span {
                                    key: "{m.property}",
                                    class: "inline-flex items-center gap-1 text-xs text-gray-600",
                                    title: "{property_name(&types, &m.property)}",
                                    span { class: "h-2 w-2 rounded-full {mark_class(&m.color)}" }
                                    "{mark_label(&m.value, &m.labels)}"
                                }
                            }
                            if n.white_space {
                                span { class: "rounded-md border border-dashed border-gray-300 px-1 text-xs text-gray-500",
                                    {t!("onto-hierarchy-white-space")}
                                }
                            }
                            if !n.also_under.is_empty() {
                                span { class: "text-xs text-gray-500",
                                    {t!("onto-hierarchy-also-under", parents : n.also_under.join(", "))}
                                }
                            }
                        }
                    }
                }
                if v.truncated {
                    p { class: "text-xs text-amber-700", {t!("onto-hierarchy-truncated")} }
                }
            }
        }
        Some(Err(e)) => {
            let msg = crate::api::error_i18n::localize(e);
            rsx! {
                p { class: "text-sm text-red-600", "{msg}" }
            }
        }
        None => rsx! {},
    };
    rsx! {
        div { class: "bg-white rounded-lg border border-gray-200 p-4 space-y-3",
            div { class: "flex flex-wrap items-center gap-3",
                if initial.hierarchies.len() > 1 {
                    select { class: INPUT, onchange: move |e| key.set(e.value()),
                        for h in initial.hierarchies.clone() {
                            option {
                                key: "{h.key}",
                                value: "{h.key}",
                                selected: key() == h.key,
                                {tr(&h.name, &h.names)}
                            }
                        }
                    }
                }
                label { class: "text-sm text-gray-700", {t!("onto-hierarchy-at")} }
                input {
                    class: INPUT,
                    r#type: "date",
                    value: "{at}",
                    onchange: move |e| at.set(e.value()),
                }
            }
            {body}
        }
    }
}

/// Coverage of the tree (D330): statuses counted, sums, white space.
#[component]
fn Coverage(view: HierarchyView, types: Vec<ObjectTypeView>, gaps_only: Signal<bool>) -> Element {
    if view.counts.is_empty()
        && view.totals.is_empty()
        && view.tallies.is_empty()
        && !view.has_coverage
    {
        return rsx! {};
    }
    rsx! {
        div {
            class: "flex flex-wrap items-center gap-3 rounded-md border border-gray-200 bg-gray-50 p-2 text-xs text-gray-700",
            "data-testid": "onto-hierarchy-coverage",
            for c in view.counts.iter() {
                span {
                    key: "{c.property}-{c.value}",
                    class: "inline-flex items-center gap-1",
                    title: "{property_name(&types, &c.property)}",
                    span { class: "h-2 w-2 rounded-full {mark_class(&c.color)}" }
                    "{mark_label(&c.value, &c.labels)} · {c.count}"
                }
            }
            for s in view.totals.iter() {
                span { key: "{s.property}", "{property_name(&types, &s.property)} : {s.total}" }
            }
            for c in view.tallies.iter() {
                span { key: "{c.link}-{c.value:?}", "data-tally": "{c.link}",
                    if let Some(v) = &c.value {
                        "{crate::components::ontology::tr(&c.name, &c.names)} · {mark_label(v, &c.labels)} : {c.count}"
                    } else {
                        "{crate::components::ontology::tr(&c.name, &c.names)} : {c.count}"
                    }
                }
            }
            if view.has_coverage {
                label { class: "inline-flex items-center gap-1",
                    input {
                        r#type: "checkbox",
                        checked: gaps_only(),
                        onchange: move |e| gaps_only.set(e.checked()),
                    }
                    {t!("onto-hierarchy-white-space-only", count : view.white_space)}
                }
            }
        }
    }
}
