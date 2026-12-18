//! Hierarchy tab of the object page (partners.md D305): a tree
//! computed on the links a pack declares, at a date; a node with several
//! parents shows under each, with the others named. Coloured statuses
//! (D339) mark the nodes; the coverage of the tree (D330) sums its users,
//! counts its statuses and lists its white space. A hierarchy that climbs
//! (business-relations.md D1263) is a map of the opened object: its whole
//! group in the middle, what comes before it on the left, after it on the
//! right, and its other relations below.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{
    AroundGroup, AroundSide, HierarchyView, InheritedLink, LinkTypeView, ObjectRef, ObjectTypeView,
};
use pnex_core::ontology::LinkTypeDef;

use super::{
    icon_of, link_facts, link_label, mark_class, mark_label, property_name, tr, value_label,
    TypeIcon,
};
use crate::api;
use crate::app::Route;

/// Lines of a group shown before "show the others".
const FOLD: usize = 6;

/// Lines of the tree shown before "show the others".
const TREE_FOLD: usize = 30;

const INPUT: &str = "px-3 py-2 border border-gray-300 rounded-lg text-sm bg-white";

#[component]
pub fn HierarchyPanel(
    id: String,
    initial: HierarchyView,
    types: Vec<ObjectTypeView>,
    link_types: Vec<LinkTypeView>,
) -> Element {
    let mut key = use_signal(|| initial.key.clone());
    let mut at = use_signal(String::new);
    let gaps_only = use_signal(|| false);
    let mut whole = use_signal(|| false);
    let hid = id.clone();
    let view = use_resource(move || {
        let id = hid.clone();
        let (k, a) = (key(), at());
        async move { api::ontology::hierarchy(&id, &k, &a).await }
    });
    let body = match &*view.read() {
        Some(Ok(v)) if v.nodes.len() <= 1 && v.around.is_empty() && v.inherited.is_empty() => {
            rsx! {
                p { class: "text-sm text-gray-500", {t!("onto-hierarchy-empty")} }
            }
        }
        Some(Ok(v)) => {
            let v = v.clone();
            let mut shown: Vec<_> = v
                .nodes
                .iter()
                .cloned()
                .enumerate()
                .filter(|(i, n)| !gaps_only() || *i == 0 || n.white_space)
                .collect();
            // The opened object always shows.
            let fold = shown
                .iter()
                .position(|(_, n)| n.current)
                .map_or(TREE_FOLD, |i| TREE_FOLD.max(i + 1));
            let folded = if whole() {
                0
            } else {
                shown.len().saturating_sub(fold)
            };
            shown.truncate(shown.len() - folded);
            let tree = rsx! {
                ul { class: "space-y-1", "data-testid": "onto-hierarchy",
                    for (i, n) in shown {
                        li {
                            key: "{i}",
                            class:
                            if n.current {
                                "flex flex-wrap items-center gap-2 rounded-md bg-signal-50 py-1 pr-2 text-sm font-semibold"
                            } else {
                                "flex flex-wrap items-center gap-2 text-sm"
                            },
                            aria_current: if n.current { "true" },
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
                if folded > 0 {
                    button {
                        class: "text-xs text-signal-700 hover:underline",
                        onclick: move |_| whole.set(true),
                        {t!("onto-around-more", count : folded)}
                    }
                }
                if v.truncated {
                    p { class: "text-xs text-amber-700", {t!("onto-hierarchy-truncated")} }
                }
            };
            let side = |s: Option<AroundSide>| -> Vec<AroundGroup> {
                v.around.iter().filter(|g| g.side == s).cloned().collect()
            };
            let (before, after, below) = (
                side(Some(AroundSide::Before)),
                side(Some(AroundSide::After)),
                side(None),
            );
            let mapped = !v.around.is_empty();
            let frame = if mapped {
                "rounded-lg border border-gray-200 bg-gray-50 p-3 space-y-3 min-w-0"
            } else {
                "space-y-3"
            };
            rsx! {
                Coverage { view: v.clone(), types: types.clone(), gaps_only }
                // The group comes first on a narrow screen, in the middle on a wide one.
                div { class:
                    if mapped {
                        "grid gap-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.4fr)_minmax(0,1fr)]"
                    },
                    div { class: "{frame} lg:col-start-2 lg:row-start-1",
                        Inherited {
                            links: v.inherited.clone(),
                            link_types: link_types.clone(),
                        }
                        {tree}
                    }
                    if mapped {
                        div { class: "min-w-0 space-y-5 lg:col-start-1 lg:row-start-1",
                            for g in before {
                                Around {
                                    key: "{g.link}-{g.name}",
                                    group: g.clone(),
                                    me: id.clone(),
                                    link_types: link_types.clone(),
                                }
                            }
                        }
                        div { class: "min-w-0 space-y-5 lg:col-start-3 lg:row-start-1",
                            for g in after {
                                Around {
                                    key: "{g.link}-{g.name}",
                                    group: g.clone(),
                                    me: id.clone(),
                                    link_types: link_types.clone(),
                                }
                            }
                        }
                    }
                }
                if !below.is_empty() {
                    div { class: "grid gap-6 border-t border-gray-200 pt-5 sm:grid-cols-2 lg:grid-cols-3",
                        for g in below {
                            Around {
                                key: "{g.link}-{g.name}",
                                group: g.clone(),
                                me: id.clone(),
                                link_types: link_types.clone(),
                            }
                        }
                    }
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

fn def_of(link_types: &[LinkTypeView], key: &str) -> Option<LinkTypeDef> {
    link_types
        .iter()
        .find(|t| t.def.key == key)
        .map(|t| t.def.clone())
}

#[component]
fn Peer(object: ObjectRef) -> Element {
    rsx! {
        Link {
            class: "break-words text-signal-700 hover:underline",
            to: Route::OntologyObject {
                id: object.id.clone(),
            },
            "{object.title}"
        }
    }
}

/// What the object belongs to, itself or by a parent, which is then named.
#[component]
fn Inherited(links: Vec<InheritedLink>, link_types: Vec<LinkTypeView>) -> Element {
    if links.is_empty() {
        return rsx! {};
    }
    rsx! {
        ul {
            class: "space-y-1 text-sm",
            "data-testid": "onto-hierarchy-inherited",
            for l in links.iter() {
                li { key: "{l.link}-{l.object.id}", class: "text-gray-600",
                    {link_label(def_of(&link_types, &l.link).as_ref(), &l.link, false)}
                    " "
                    Peer { object: l.object.clone() }
                    if let Some(via) = &l.via {
                        " "
                        span { class: "text-gray-500",
                            {t!("onto-hierarchy-via", parent : via.title.clone())}
                        }
                    }
                }
            }
        }
    }
}

/// One group of relations of the opened object.
#[component]
fn Around(group: AroundGroup, me: String, link_types: Vec<LinkTypeView>) -> Element {
    let mut all = use_signal(|| false);
    let def = def_of(&link_types, &group.link);
    let outcome = |v: &str| {
        def.as_ref()
            .and_then(|d| {
                d.attributes
                    .iter()
                    .find(|a| Some(&a.key) == group.by.as_ref())
            })
            .map(|a| value_label(a, v))
            .unwrap_or_else(|| v.to_string())
    };
    // (key, the other end, the line under it)
    let mut lines: Vec<(String, ObjectRef, String)> = group
        .links
        .iter()
        .map(|l| {
            let other = if l.source.id == me {
                &l.target
            } else {
                &l.source
            };
            let facts = link_facts(def.as_ref(), &l.attributes).join(", ");
            (l.id.to_string(), other.clone(), facts)
        })
        .collect();
    lines.extend(group.peers.iter().map(|p| {
        let mut facts = vec![t!("onto-around-shared", count : p.count).to_string()];
        facts.extend(p.outcomes.iter().map(|o| {
            t!("onto-around-outcome", own : outcome(& o.own), other : outcome(& o.other), count : o.count)
                .to_string()
        }));
        (p.object.id.clone(), p.object.clone(), facts.join(", "))
    }));
    let folded = lines.len().saturating_sub(FOLD);
    let missing = (group.total as usize).saturating_sub(lines.len());
    if !all() {
        lines.truncate(FOLD);
    }
    rsx! {
        section { class: "min-w-0", "data-around": "{group.link}",
            h3 { class: "mb-1 text-sm font-semibold text-gray-900",
                {tr(&group.name, &group.names)}
                span { class: "ml-2 font-normal tabular-nums text-gray-500", "{group.total}" }
            }
            ul { class: "space-y-1.5 text-sm",
                for (k, other, facts) in lines {
                    li { key: "{k}",
                        Peer { object: other }
                        if !facts.is_empty() {
                            p { class: "break-words text-xs text-gray-500 line-clamp-3",
                                "{facts}"
                            }
                        }
                    }
                }
            }
            if folded > 0 && !all() {
                button {
                    class: "mt-1 text-xs text-signal-700 hover:underline",
                    onclick: move |_| all.set(true),
                    {t!("onto-around-more", count : folded)}
                }
            }
            if missing > 0 && (all() || folded == 0) {
                p { class: "mt-1 text-xs text-gray-500",
                    {t!("onto-around-missing", count : missing)}
                }
            }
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
