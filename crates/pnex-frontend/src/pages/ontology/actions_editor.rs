//! The actions of a type in its editor (ontology-evolution.md D1438): parameters, conditions and
//! declared writes. The server checks the whole declaration when the type is saved.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::action_write::{
    param_of, resolve, ActionCondition, ActionWrite, ME_ROLE, ME_TEAMS,
};
use pnex_core::ontology::api::{FilterOp, PropertyFilter};
use pnex_core::ontology::schema::DESCRIPTION_MAX;
use pnex_core::ontology::{ActionDef, ObjectTypeDef, PropertyDef, PropertyKind, TypeSet};
use serde_json::{Map, Value};

use super::type_editor::{
    blank_property, kind_default, kind_label, EnumDisplay, KindConfig, KINDS, SECTION,
};
use crate::api;
use crate::components::ontology::filter_row::FilterRow;
use crate::components::ontology::{link_label, tr, value_label};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, INPUT};

type Choices = Vec<(String, String)>;

const REMOVE: &str = "ml-auto text-xs text-red-700 hover:underline";
const HEADING: &str = "text-sm font-medium text-gray-900";

fn edit(mut def: Signal<ObjectTypeDef>, index: usize, f: impl FnOnce(&mut ActionDef)) {
    def.with_mut(|d| {
        if let Some(a) = d.actions.get_mut(index) {
            f(a);
        }
    });
}

fn named(p: &PropertyDef) -> String {
    match tr(&p.name, &p.names) {
        n if n.trim().is_empty() => p.key.clone(),
        n => n,
    }
}

#[component]
pub fn ActionsEditor(def: Signal<ObjectTypeDef>, choices: Choices) -> Element {
    let mut def = def;
    let mut open = use_signal(|| None::<usize>);
    let links = use_resource(|| async { api::ontology::link_types().await.unwrap_or_default() });
    let teams = use_resource(|| async { api::iam::teams().await.unwrap_or_default() });
    let own = def.read().key.clone();
    let links: Choices = links
        .read()
        .iter()
        .flatten()
        .filter(|l| match &l.def.from_types {
            TypeSet::Any => true,
            TypeSet::Only(keys) => keys.contains(&own),
        })
        .map(|l| {
            let label = link_label(Some(&l.def), &l.def.key, false);
            (l.def.key.clone(), label)
        })
        .collect();
    let teams: Choices = teams
        .read()
        .iter()
        .flatten()
        .map(|t| (t.id.clone(), t.name.clone()))
        .collect();
    let actions = def.read().actions.clone();
    rsx! {
        div { class: SECTION, "data-testid": "onto-actions",
            div { class: "flex items-center",
                h3 { class: HEADING, {t!("onto-actions-title")} }
                button {
                    r#type: "button",
                    class: "{BTN_SECONDARY_SM} ml-auto",
                    "data-testid": "onto-add-action",
                    onclick: move |_| {
                        def.with_mut(|d| {
                            d.actions
                                .push(ActionDef {
                                    key: String::new(),
                                    name: String::new(),
                                    names: Default::default(),
                                    params: Vec::new(),
                                    confirm: false,
                                    conditions: Vec::new(),
                                    writes: Vec::new(),
                                    interface: String::new(),
                                });
                        });
                        open.set(Some(def.read().actions.len() - 1));
                    },
                    {t!("onto-actions-add")}
                }
            }
            p { class: FIELD_HELP, {t!("onto-actions-help")} }
            if actions.is_empty() {
                p { class: "text-sm text-gray-500", {t!("onto-actions-none")} }
            }
            for (i, a) in actions.into_iter().enumerate() {
                div {
                    key: "{i}",
                    class: "rounded-md border border-gray-200 p-3 space-y-4",
                    "data-action-row": "{i}",
                    div { class: "flex items-center gap-3",
                        button {
                            r#type: "button",
                            class: "min-w-0 text-left text-sm font-medium text-signal-700 hover:underline wrap-anywhere",
                            aria_expanded: open() == Some(i),
                            onclick: move |_| open.set(if open() == Some(i) { None } else { Some(i) }),
                            {
                                match tr(&a.name, &a.names) {
                                    n if n.trim().is_empty() => t!("onto-actions-add").to_string(),
                                    n => n,
                                }
                            }
                        }
                        button {
                            r#type: "button",
                            class: REMOVE,
                            onclick: move |_| {
                                def.write().actions.remove(i);
                                open.set(None);
                            },
                            {t!("common-delete")}
                        }
                    }
                    if open() == Some(i) {
                        ActionFields {
                            index: i,
                            def,
                            choices: choices.clone(),
                            links: links.clone(),
                            teams: teams.clone(),
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ActionFields(
    index: usize,
    def: Signal<ObjectTypeDef>,
    choices: Choices,
    links: Choices,
    teams: Choices,
) -> Element {
    let Some(a) = def.read().actions.get(index).cloned() else {
        return rsx! {};
    };
    rsx! {
        div { class: "grid grid-cols-1 gap-2 sm:grid-cols-3",
            input {
                class: INPUT,
                placeholder: t!("onto-key"),
                aria_label: t!("onto-key"),
                "data-testid": "onto-action-key",
                value: "{a.key}",
                oninput: move |e| {
                    let v = e.value().trim().to_lowercase();
                    edit(def, index, |a| a.key = v);
                },
            }
            input {
                class: INPUT,
                placeholder: t!("onto-prop-name"),
                aria_label: t!("onto-prop-name"),
                "data-testid": "onto-action-name",
                value: "{tr(&a.name, &a.names)}",
                // A typed name replaces the pack translations, as on a property.
                oninput: move |e| {
                    let v = e.value();
                    edit(
                        def,
                        index,
                        |a| {
                            a.name = v;
                            a.names.clear();
                        },
                    );
                },
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    checked: a.confirm,
                    onchange: move |e| edit(def, index, |a| a.confirm = e.checked()),
                }
                {t!("onto-actions-confirm")}
            }
        }
        Part {
            title: t!("onto-actions-params"),
            help: t!("onto-actions-params-help"),
            for (j, p) in a.params.iter().cloned().enumerate() {
                ParamRow {
                    key: "{j}",
                    param: p,
                    choices: choices.clone(),
                    on_change: move |new| {
                        edit(
                            def,
                            index,
                            |a| {
                                if let Some(p) = a.params.get_mut(j) {
                                    *p = new;
                                }
                            },
                        )
                    },
                    on_remove: move |_| edit(def, index, |a| drop(a.params.remove(j))),
                }
            }
            button {
                r#type: "button",
                class: BTN_SECONDARY_SM,
                "data-testid": "onto-action-add-param",
                onclick: move |_| edit(def, index, |a| a.params.push(blank_property())),
                {t!("onto-actions-add-param")}
            }
        }
        Part {
            title: t!("onto-actions-conditions"),
            help: t!("onto-actions-conditions-help"),
            for (j, c) in a.conditions.iter().cloned().enumerate() {
                ConditionRow {
                    key: "{j}",
                    condition: c,
                    keys: condition_keys(&def.read().properties, &a.params),
                    teams: teams.clone(),
                    on_change: move |new| {
                        edit(
                            def,
                            index,
                            |a| {
                                if let Some(c) = a.conditions.get_mut(j) {
                                    *c = new;
                                }
                            },
                        )
                    },
                    on_remove: move |_| edit(def, index, |a| drop(a.conditions.remove(j))),
                }
            }
            button {
                r#type: "button",
                class: BTN_SECONDARY_SM,
                "data-testid": "onto-action-add-condition",
                onclick: move |_| edit(def, index, |a| a.conditions.push(Default::default())),
                {t!("onto-actions-add-condition")}
            }
        }
        Part {
            title: t!("onto-actions-writes"),
            help: t!("onto-actions-writes-help"),
            for (j, w) in a.writes.iter().cloned().enumerate() {
                WriteRow {
                    key: "{j}",
                    write: w,
                    properties: def.read().properties.clone(),
                    params: a.params.clone(),
                    links: links.clone(),
                    on_change: move |new| {
                        edit(
                            def,
                            index,
                            |a| {
                                if let Some(w) = a.writes.get_mut(j) {
                                    *w = new;
                                }
                            },
                        )
                    },
                    on_remove: move |_| edit(def, index, |a| drop(a.writes.remove(j))),
                }
            }
            div { class: "flex flex-wrap gap-2",
                button {
                    r#type: "button",
                    class: BTN_SECONDARY_SM,
                    "data-testid": "onto-action-add-set",
                    onclick: move |_| {
                        edit(
                            def,
                            index,
                            |a| {
                                a
                                    .writes
                                    .push(ActionWrite::Set {
                                        set: Map::new(),
                                    })
                            },
                        )
                    },
                    {t!("onto-actions-write-set")}
                }
                button {
                    r#type: "button",
                    class: BTN_SECONDARY_SM,
                    "data-testid": "onto-action-add-link",
                    onclick: move |_| {
                        let write = ActionWrite::Link {
                            link: String::new(),
                            target: String::new(),
                            attributes: Map::new(),
                        };
                        edit(def, index, |a| a.writes.push(write));
                    },
                    {t!("onto-actions-write-link")}
                }
                button {
                    r#type: "button",
                    class: BTN_SECONDARY_SM,
                    onclick: move |_| {
                        let write = ActionWrite::Unlink {
                            unlink: String::new(),
                            target: None,
                        };
                        edit(def, index, |a| a.writes.push(write));
                    },
                    {t!("onto-actions-write-unlink")}
                }
            }
        }
    }
}

#[component]
fn Part(title: String, help: String, children: Element) -> Element {
    rsx! {
        section { class: "space-y-2",
            h4 { class: HEADING, "{title}" }
            p { class: FIELD_HELP, "{help}" }
            {children}
        }
    }
}

#[component]
fn ParamRow(
    param: PropertyDef,
    choices: Choices,
    on_change: Callback<PropertyDef>,
    on_remove: Callback<()>,
) -> Element {
    let kind = param.kind.wire();
    let now = use_memo(use_reactive!(|(param,)| param));
    let set = move |f: Box<dyn FnOnce(&mut PropertyDef)>| {
        let mut p = now();
        f(&mut p);
        on_change.call(p);
    };
    let p = now();
    rsx! {
        div { class: "space-y-2 border-l-2 border-gray-200 pl-3",
            div { class: "grid grid-cols-1 gap-2 sm:grid-cols-4",
                input {
                    class: INPUT,
                    placeholder: t!("onto-key"),
                    aria_label: t!("onto-key"),
                    "data-testid": "onto-param-key",
                    value: "{p.key}",
                    oninput: move |e| {
                        let v = e.value().trim().to_lowercase();
                        set(Box::new(move |p| p.key = v));
                    },
                }
                input {
                    class: INPUT,
                    placeholder: t!("onto-prop-name"),
                    aria_label: t!("onto-prop-name"),
                    value: "{tr(&p.name, &p.names)}",
                    oninput: move |e| {
                        let v = e.value();
                        set(
                            Box::new(move |p| {
                                p.name = v;
                                p.names.clear();
                            }),
                        );
                    },
                }
                select {
                    class: INPUT,
                    "data-testid": "onto-param-kind",
                    onchange: move |e| {
                        let k = kind_default(&e.value());
                        set(Box::new(move |p| p.kind = k));
                    },
                    for k in KINDS.iter().filter(|k| !kind_default(k).is_temporal()) {
                        option { key: "{k}", value: "{k}", selected: *k == kind, {kind_label(k)} }
                    }
                }
                div { class: "flex items-center gap-3",
                    label { class: "flex items-center gap-1 text-xs text-gray-700",
                        input {
                            r#type: "checkbox",
                            checked: p.required,
                            onchange: move |e| {
                                let v = e.checked();
                                set(Box::new(move |p| p.required = v));
                            },
                        }
                        {t!("onto-required")}
                    }
                    button {
                        r#type: "button",
                        class: REMOVE,
                        onclick: move |_| on_remove.call(()),
                        {t!("common-delete")}
                    }
                }
            }
            KindConfig { prop: p.clone(), choices, on_change }
            EnumDisplay { prop: p.clone(), on_change }
        }
    }
}

/// What a criterion may read: the properties, then the parameters.
fn condition_keys(properties: &[PropertyDef], params: &[PropertyDef]) -> Choices {
    let own = properties
        .iter()
        .filter(|p| !p.key.is_empty() && !p.kind.is_temporal())
        .map(|p| (p.key.clone(), named(p)));
    let asked = params.iter().filter(|p| !p.key.is_empty()).map(|p| {
        let label = t!("onto-actions-param", name: named(p)).to_string();
        (format!("${}", p.key), label)
    });
    own.chain(asked).collect()
}

fn reads_caller(key: &str) -> bool {
    [ME_ROLE, ME_TEAMS].contains(&key)
}

/// A criterion moved to another key: the caller is compared to a list of names, the rest
/// to a value.
fn rekeyed(old: &PropertyFilter, new: PropertyFilter) -> PropertyFilter {
    if old.key == new.key || (!reads_caller(&old.key) && !reads_caller(&new.key)) {
        return new;
    }
    let caller = reads_caller(&new.key);
    PropertyFilter {
        op: if caller { FilterOp::In } else { FilterOp::Eq },
        value: if caller {
            Value::Array(Vec::new())
        } else {
            Value::String(String::new())
        },
        key: new.key,
    }
}

fn group(c: &mut ActionCondition, index: usize) -> &mut Vec<PropertyFilter> {
    match index {
        0 => &mut c.all,
        1 => &mut c.any,
        _ => &mut c.none,
    }
}

#[component]
fn ConditionRow(
    condition: ActionCondition,
    keys: Choices,
    teams: Choices,
    on_change: Callback<ActionCondition>,
    on_remove: Callback<()>,
) -> Element {
    let now = use_memo(use_reactive!(|(condition,)| condition));
    let set = move |f: Box<dyn FnOnce(&mut ActionCondition)>| {
        let mut c = now();
        f(&mut c);
        on_change.call(c);
    };
    let c = now();
    let mut with_caller = keys.clone();
    with_caller.push((ME_ROLE.into(), t!("onto-actions-me-role").to_string()));
    with_caller.push((ME_TEAMS.into(), t!("onto-actions-me-teams").to_string()));
    // The server refuses the caller in "none": a team nobody knows would open the action.
    let groups = [
        (t!("onto-actions-all"), c.all.clone(), with_caller.clone()),
        (t!("onto-actions-any"), c.any.clone(), with_caller),
        (t!("onto-actions-none-of"), c.none.clone(), keys),
    ];
    rsx! {
        div { class: "space-y-3 border-l-2 border-gray-200 pl-3",
            div { class: "flex items-center gap-3",
                input {
                    class: INPUT,
                    placeholder: t!("onto-actions-message"),
                    aria_label: t!("onto-actions-message"),
                    maxlength: DESCRIPTION_MAX as i64,
                    "data-testid": "onto-condition-message",
                    value: "{tr(&c.message, &c.messages)}",
                    oninput: move |e| {
                        let v = e.value();
                        set(
                            Box::new(move |c| {
                                c.message = v;
                                c.messages.clear();
                            }),
                        );
                    },
                }
                button {
                    r#type: "button",
                    class: REMOVE,
                    onclick: move |_| on_remove.call(()),
                    {t!("common-delete")}
                }
            }
            for (g, (label, filters, keys)) in groups.into_iter().enumerate() {
                div {
                    key: "{g}",
                    class: "space-y-2",
                    "data-condition-group": "{g}",
                    div { class: "flex items-center gap-3",
                        span { class: "text-sm text-gray-700", "{label}" }
                        button {
                            r#type: "button",
                            class: "text-xs text-signal-700 hover:underline",
                            disabled: keys.is_empty(),
                            onclick: {
                                let first = keys.first().map(|(k, _)| k.clone()).unwrap_or_default();
                                move |_| {
                                    let blank = PropertyFilter {
                                        key: String::new(),
                                        op: FilterOp::Eq,
                                        value: Value::String(String::new()),
                                    };
                                    let new = PropertyFilter {
                                        key: first.clone(),
                                        ..blank.clone()
                                    };
                                    let new = rekeyed(&blank, new);
                                    set(Box::new(move |c| group(c, g).push(new)));
                                }
                            },
                            {t!("onto-actions-add-filter")}
                        }
                    }
                    for (n, f) in filters.into_iter().enumerate() {
                        CriterionRow {
                            key: "{n}",
                            index: n,
                            filter: f,
                            keys: keys.clone(),
                            teams: teams.clone(),
                            on_change: move |new| {
                                set(
                                    Box::new(move |c| {
                                        if let Some(f) = group(c, g).get_mut(n) {
                                            *f = new;
                                        }
                                    }),
                                )
                            },
                            on_remove: move |_| set(Box::new(move |c| drop(group(c, g).remove(n)))),
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn CriterionRow(
    index: usize,
    filter: PropertyFilter,
    keys: Choices,
    teams: Choices,
    on_change: Callback<PropertyFilter>,
    on_remove: Callback<()>,
) -> Element {
    let old = filter.clone();
    if !reads_caller(&filter.key) {
        return rsx! {
            FilterRow {
                i: index,
                filter,
                props: keys,
                placeholder: String::new(),
                on_change: move |new| on_change.call(rekeyed(&old, new)),
                on_remove: move |_| on_remove.call(()),
            }
        };
    }
    let picked: Vec<String> = match &filter.value {
        Value::Array(list) => list
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        one => one.as_str().map(String::from).into_iter().collect(),
    };
    let mut names: Choices = match filter.key == ME_ROLE {
        true => vec![
            ("owner".into(), t!("role-owner").to_string()),
            ("admin".into(), t!("role-admin").to_string()),
            ("member".into(), t!("role-member").to_string()),
            ("viewer".into(), t!("role-viewer").to_string()),
        ],
        false => teams,
    };
    // A team the reader cannot list, or deleted since, stays visible.
    for p in &picked {
        if !names.iter().any(|(k, _)| k == p) {
            names.push((p.clone(), p.clone()));
        }
    }
    rsx! {
        div {
            class: "flex flex-wrap items-center gap-3",
            "data-filter": "{index}",
            select {
                class: "{INPUT} max-w-[12rem]",
                onchange: move |e| {
                    let new = PropertyFilter {
                        key: e.value(),
                        ..old.clone()
                    };
                    on_change.call(rekeyed(&old, new));
                },
                for (k, l) in keys {
                    option { key: "{k}", value: "{k}", selected: k == filter.key, "{l}" }
                }
            }
            if names.is_empty() {
                span { class: "text-sm text-gray-500", {t!("onto-actions-no-teams")} }
            }
            for (k, l) in names {
                label {
                    key: "{k}",
                    class: "flex items-center gap-1 text-sm text-gray-700 wrap-anywhere",
                    input {
                        r#type: "checkbox",
                        checked: picked.contains(&k),
                        onchange: {
                            let (k, picked, key) = (k.clone(), picked.clone(), filter.key.clone());
                            move |e: FormEvent| {
                                let mut list = picked.clone();
                                list.retain(|p| p != &k);
                                if e.checked() {
                                    list.push(k.clone());
                                }
                                on_change
                                    .call(PropertyFilter {
                                        key: key.clone(),
                                        op: FilterOp::In,
                                        value: list.into(),
                                    });
                            }
                        },
                    }
                    "{l}"
                }
            }
            button {
                r#type: "button",
                class: BTN_SECONDARY_SM,
                onclick: move |_| on_remove.call(()),
                {t!("common-delete")}
            }
        }
    }
}

/// Kinds whose value is typed here; the others come from a parameter.
fn typed_here(kind: &PropertyKind) -> bool {
    matches!(
        kind,
        PropertyKind::Text { .. }
            | PropertyKind::Url
            | PropertyKind::Number { .. }
            | PropertyKind::Bool
            | PropertyKind::Enum { .. }
            | PropertyKind::Date
    )
}

/// The declared value of a typed text: `$` at its start is doubled, or it would name a
/// parameter.
fn literal(kind: &PropertyKind, text: &str) -> Value {
    match kind {
        PropertyKind::Bool => Value::Bool(text == "true"),
        PropertyKind::Number { .. } => text
            .parse::<serde_json::Number>()
            .map_or_else(|_| Value::String(text.to_string()), Value::Number),
        _ if text.starts_with('$') => Value::String(format!("${text}")),
        _ => Value::String(text.to_string()),
    }
}

fn literal_text(value: &Value) -> String {
    match resolve(value, &Map::new()) {
        Value::String(s) => s,
        other => other.to_string(),
    }
}

/// The first value of a property just picked.
fn starter(kind: &PropertyKind) -> Value {
    match kind {
        PropertyKind::Enum { values } => {
            literal(kind, values.first().map(String::as_str).unwrap_or(""))
        }
        PropertyKind::Bool => Value::Bool(true),
        PropertyKind::Number { .. } => Value::from(0),
        k if typed_here(k) => Value::String(String::new()),
        _ => Value::Null,
    }
}

/// The write with entry `at` replaced, or removed; the others keep their place.
fn with_entry(set: &Map<String, Value>, at: usize, new: Option<(String, Value)>) -> ActionWrite {
    let mut entries: Vec<_> = set.clone().into_iter().collect();
    match new {
        Some(e) if at < entries.len() => entries[at] = e,
        Some(e) => entries.push(e),
        None => drop(entries.remove(at)),
    }
    ActionWrite::Set {
        set: entries.into_iter().collect(),
    }
}

#[component]
fn WriteRow(
    write: ActionWrite,
    properties: Vec<PropertyDef>,
    params: Vec<PropertyDef>,
    links: Choices,
    on_change: Callback<ActionWrite>,
    on_remove: Callback<()>,
) -> Element {
    let title = match &write {
        ActionWrite::Set { .. } => t!("onto-actions-write-set"),
        ActionWrite::Link { .. } => t!("onto-actions-write-link"),
        ActionWrite::Unlink { .. } => t!("onto-actions-write-unlink"),
    };
    // A link opens to an object: only a reference names one.
    let targets: Choices = params
        .iter()
        .filter(|p| matches!(p.kind, PropertyKind::Ref { .. }) && !p.key.is_empty())
        .map(|p| (format!("${}", p.key), named(p)))
        .collect();
    let body = match write {
        ActionWrite::Set { set } => rsx! {
            SetFields {
                set,
                properties,
                params,
                on_change,
            }
        },
        ActionWrite::Link {
            link,
            target,
            attributes,
        } => {
            let kept = attributes.len();
            let (t1, a1) = (target.clone(), attributes.clone());
            let l2 = link.clone();
            rsx! {
                div { class: "flex flex-wrap items-center gap-2",
                    Pick {
                        value: link,
                        choices: links,
                        testid: "onto-write-link",
                        on_pick: move |link| {
                            on_change
                                .call(ActionWrite::Link {
                                    link,
                                    target: t1.clone(),
                                    attributes: a1.clone(),
                                })
                        },
                    }
                    span { class: "text-sm text-gray-700", {t!("onto-actions-target-param")} }
                    Pick {
                        value: target,
                        choices: targets.clone(),
                        testid: "onto-write-target",
                        on_pick: move |target| {
                            on_change
                                .call(ActionWrite::Link {
                                    link: l2.clone(),
                                    target,
                                    attributes: attributes.clone(),
                                })
                        },
                    }
                }
                if targets.is_empty() {
                    p { class: FIELD_HELP, {t!("onto-actions-no-target")} }
                }
                if kept > 0 {
                    p { class: FIELD_HELP, {t!("onto-actions-attributes", count : kept)} }
                }
            }
        }
        ActionWrite::Unlink { unlink, target } => {
            let (t1, l2) = (target.clone(), unlink.clone());
            let mut ends = vec![(String::new(), t!("onto-actions-every-target").to_string())];
            ends.extend(targets);
            rsx! {
                div { class: "flex flex-wrap items-center gap-2",
                    Pick {
                        value: unlink,
                        choices: links,
                        testid: "onto-write-unlink",
                        on_pick: move |unlink| {
                            on_change
                                .call(ActionWrite::Unlink {
                                    unlink,
                                    target: t1.clone(),
                                })
                        },
                    }
                    span { class: "text-sm text-gray-700", {t!("onto-actions-target-param")} }
                    Pick {
                        value: target.unwrap_or_default(),
                        choices: ends,
                        testid: "onto-write-unlink-target",
                        on_pick: move |target: String| {
                            on_change
                                .call(ActionWrite::Unlink {
                                    unlink: l2.clone(),
                                    target: (!target.is_empty()).then_some(target),
                                })
                        },
                    }
                }
            }
        }
    };
    rsx! {
        div { class: "space-y-2 border-l-2 border-gray-200 pl-3",
            div { class: "flex items-center gap-3",
                span { class: "text-sm text-gray-700", "{title}" }
                button {
                    r#type: "button",
                    class: REMOVE,
                    onclick: move |_| on_remove.call(()),
                    {t!("common-delete")}
                }
            }
            {body}
        }
    }
}

/// A list with nothing picked at first; a value out of the list stays visible.
#[component]
fn Pick(
    value: String,
    choices: Choices,
    testid: &'static str,
    on_pick: Callback<String>,
) -> Element {
    let known = choices.iter().any(|(k, _)| k == &value);
    rsx! {
        select {
            class: "{INPUT} max-w-[16rem]",
            "data-testid": testid,
            onchange: move |e| on_pick.call(e.value()),
            if !known {
                option { value: "{value}", selected: true,
                    if value.is_empty() {
                        "—"
                    } else {
                        "{value}"
                    }
                }
            }
            for (k, l) in choices {
                option { key: "{k}", value: "{k}", selected: k == value, "{l}" }
            }
        }
    }
}

#[component]
fn SetFields(
    set: Map<String, Value>,
    properties: Vec<PropertyDef>,
    params: Vec<PropertyDef>,
    on_change: Callback<ActionWrite>,
) -> Element {
    let free: Vec<PropertyDef> = properties
        .iter()
        .filter(|p| !p.key.is_empty() && !p.kind.is_temporal() && !set.contains_key(&p.key))
        .cloned()
        .collect();
    let next = free.first().map(|p| (p.key.clone(), starter(&p.kind)));
    let whole = set.clone();
    rsx! {
        for (i, (key, value)) in set.iter().enumerate() {
            SetRow {
                key: "{i}",
                name: key.clone(),
                value: value.clone(),
                prop: properties.iter().find(|p| &p.key == key).cloned(),
                free: free.clone(),
                params: params.clone(),
                on_entry: {
                    let set = set.clone();
                    move |e| on_change.call(with_entry(&set, i, e))
                },
            }
        }
        button {
            r#type: "button",
            class: "text-xs text-signal-700 hover:underline",
            "data-testid": "onto-write-add-property",
            disabled: next.is_none(),
            onclick: move |_| on_change.call(with_entry(&whole, whole.len(), next.clone())),
            {t!("onto-actions-add-set")}
        }
    }
}

/// One property written: from a value, a parameter, or emptied.
#[component]
fn SetRow(
    name: String,
    value: Value,
    prop: Option<PropertyDef>,
    free: Vec<PropertyDef>,
    params: Vec<PropertyDef>,
    on_entry: Callback<Option<(String, Value)>>,
) -> Element {
    let label = prop.as_ref().map(named).unwrap_or_else(|| name.clone());
    let mut keys: Choices = vec![(name.clone(), label)];
    keys.extend(free.iter().map(|p| (p.key.clone(), named(p))));
    let kind = prop.as_ref().map(|p| p.kind.clone());
    let param = value.as_str().and_then(param_of).map(|p| format!("${p}"));
    let from = match (&value, &param) {
        (Value::Null, _) => "empty",
        (_, Some(_)) => "param",
        _ => "value",
    };
    let writable = kind.as_ref().is_some_and(typed_here);
    let asked: Choices = params
        .iter()
        .filter(|p| !p.key.is_empty())
        .map(|p| (format!("${}", p.key), named(p)))
        .collect();
    let first = asked.first().map(|(k, _)| k.clone());
    let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
    let start = kind.as_ref().map(starter).unwrap_or(Value::Null);
    let options: Option<Choices> = match (&prop, &kind) {
        (Some(p), Some(PropertyKind::Enum { values })) => Some(
            values
                .iter()
                .map(|v| (v.clone(), value_label(p, v)))
                .collect(),
        ),
        (_, Some(PropertyKind::Bool)) => Some(vec![
            ("true".into(), t!("onto-yes").to_string()),
            ("false".into(), t!("onto-no").to_string()),
        ]),
        _ => None,
    };
    let input_type = match kind {
        Some(PropertyKind::Date) => "date",
        _ => "text",
    };
    let typed = use_callback(move |text: String| {
        let value = kind.as_ref().map_or(Value::Null, |k| literal(k, &text));
        on_entry.call(Some((n3.clone(), value)));
    });
    rsx! {
        div {
            class: "flex flex-wrap items-center gap-2",
            "data-write-property": "{name}",
            Pick {
                value: name.clone(),
                choices: keys,
                testid: "onto-write-property",
                on_pick: move |key: String| {
                    let value = free
                        .iter()
                        .find(|p| p.key == key)
                        .map_or(Value::Null, |p| starter(&p.kind));
                    on_entry.call(Some((key, value)));
                },
            }
            select {
                class: "{INPUT} max-w-[10rem]",
                "data-testid": "onto-write-from",
                onchange: move |e| {
                    let value = match e.value().as_str() {
                        "param" => first.clone().map_or(Value::Null, Value::String),
                        "value" => start.clone(),
                        _ => Value::Null,
                    };
                    on_entry.call(Some((n1.clone(), value)));
                },
                if writable || from == "value" {
                    option { value: "value", selected: from == "value",
                        {t!("onto-actions-from-value")}
                    }
                }
                option {
                    value: "param",
                    selected: from == "param",
                    disabled: asked.is_empty(),
                    {t!("onto-actions-from-param")}
                }
                option { value: "empty", selected: from == "empty", {t!("onto-actions-from-empty")} }
            }
            if from == "param" {
                Pick {
                    value: param.unwrap_or_default(),
                    choices: asked.clone(),
                    testid: "onto-write-param",
                    on_pick: move |p: String| on_entry.call(Some((n2.clone(), Value::String(p)))),
                }
            }
            if from == "value" {
                if let Some(options) = options {
                    Pick {
                        value: literal_text(&value),
                        choices: options,
                        testid: "onto-write-value",
                        on_pick: typed,
                    }
                } else {
                    input {
                        class: "{INPUT} max-w-[16rem]",
                        r#type: input_type,
                        "data-testid": "onto-write-value",
                        aria_label: t!("onto-actions-from-value"),
                        disabled: !writable,
                        value: "{literal_text(&value)}",
                        oninput: move |e| typed.call(e.value()),
                    }
                }
            }
            button {
                r#type: "button",
                class: REMOVE,
                onclick: move |_| on_entry.call(None),
                {t!("common-delete")}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_typed_value_is_never_taken_for_a_parameter() {
        let text = PropertyKind::Text { max_len: None };
        assert_eq!(literal(&text, "$5"), json!("$$5"));
        assert_eq!(param_of("$$5"), None);
        for t in ["$5", "$$", "plain", ""] {
            assert_eq!(literal_text(&literal(&text, t)), t);
        }
        let number = kind_default("number");
        assert_eq!(literal(&number, "12.5"), json!(12.5));
        // Half typed: left alone, or the field would rewrite it under the cursor.
        assert_eq!(literal_text(&literal(&number, "1.")), "1.");
    }

    #[test]
    fn a_criterion_on_the_caller_compares_a_list() {
        let f = |key: &str, op, value| PropertyFilter {
            key: key.into(),
            op,
            value,
        };
        let status = f("status", FilterOp::Ne, json!("open"));
        let role = rekeyed(&status, f(ME_ROLE, FilterOp::Ne, json!("open")));
        assert_eq!(role, f(ME_ROLE, FilterOp::In, json!([])));
        // Another property keeps its comparison.
        let note = f("note", FilterOp::Ne, json!("open"));
        assert_eq!(rekeyed(&status, note.clone()), note);
        // Role names mean nothing on a team.
        let role = f(ME_ROLE, FilterOp::In, json!(["admin"]));
        let team = f(ME_TEAMS, FilterOp::In, json!(["admin"]));
        assert_eq!(rekeyed(&role, team), f(ME_TEAMS, FilterOp::In, json!([])));
    }

    #[test]
    fn an_entry_of_a_write_is_replaced_added_or_removed() {
        let set = |w| match w {
            ActionWrite::Set { set } => Value::Object(set),
            _ => Value::Null,
        };
        let a = Map::from_iter([("a".to_string(), json!(1)), ("b".to_string(), json!(2))]);
        let e = Some(("c".to_string(), json!(3)));
        assert_eq!(set(with_entry(&a, 0, e.clone())), json!({ "b": 2, "c": 3 }));
        assert_eq!(set(with_entry(&a, 2, e)), json!({ "a": 1, "b": 2, "c": 3 }));
        assert_eq!(set(with_entry(&a, 1, None)), json!({ "a": 1 }));
    }
}
