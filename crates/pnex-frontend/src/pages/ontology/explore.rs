//! The query of the Objects tab (ontology-evolution.md D1440, D1441): its filters, the links it
//! follows, and the filters and object sets it is saved as.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{
    Direction, FilterOp, Hop, LinkTypeView, ObjectTypeView, OntologyQuery, PropertyFilter,
};
use pnex_core::ontology::object_set::{ObjectSetInput, ObjectSetView, SetShare, SetShareKind};
use pnex_core::ontology::proposal::AssigneeKind;
use pnex_core::ontology::{PropertyDef, TypeSet};
use serde_json::Value;

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::assignee_picker::use_assignee_choices;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::form::FormDialog;
use crate::components::ontology::filter_row::FilterRow;
use crate::components::ontology::property_input::prop_label;
use crate::components::ontology::{link_label, type_label_of};
use crate::components::ui::{
    BTN_GHOST, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT,
};
use crate::state::toasts;

/// A filter still being typed selects nothing: it is left out.
fn complete(f: &PropertyFilter) -> bool {
    matches!(f.op, FilterOp::Exists | FilterOp::Missing)
        || !matches!(&f.value, Value::Null) && f.value != "" && f.value != serde_json::json!([""])
}

/// The filter of an address: `<property>:<value>`.
pub(super) fn filter_of(address: &str) -> Option<PropertyFilter> {
    let (key, value) = address.split_once(':')?;
    Some(PropertyFilter {
        key: key.into(),
        op: FilterOp::Eq,
        value: value.into(),
    })
}

/// The query as run and as saved.
pub(super) fn effective(base: &OntologyQuery, search: &str, label: &str) -> OntologyQuery {
    let text = |s: &str| Some(s.trim().to_string()).filter(|t| !t.is_empty());
    let mut q = base.clone();
    q.text = text(search);
    q.label = text(label);
    q.filters.retain(complete);
    q.reached.retain(complete);
    q
}

/// The types of the rows: the chosen one, then what the last link reaches.
fn end_types(q: &OntologyQuery, links: &[LinkTypeView]) -> TypeSet {
    match q.traverse.last() {
        Some(hop) => links
            .iter()
            .find(|l| l.def.key == hop.link_type)
            .map_or(TypeSet::Any, |l| match hop.direction {
                Direction::In => l.def.from_types.clone(),
                _ => l.def.to_types.clone(),
            }),
        None => q
            .type_key
            .clone()
            .map_or(TypeSet::Any, |t| TypeSet::Only(vec![t])),
    }
}

fn overlap(a: &TypeSet, b: &TypeSet) -> bool {
    match a {
        TypeSet::Any => true,
        TypeSet::Only(keys) => keys.iter().any(|k| b.contains(k)),
    }
}

/// The links that leave the rows, by select value.
fn next_links(q: &OntologyQuery, links: &[LinkTypeView]) -> Vec<(String, Hop)> {
    let here = end_types(q, links);
    let mut out = Vec::new();
    for l in links {
        for (direction, types, mark) in [
            (Direction::Out, &l.def.from_types, "out"),
            (Direction::In, &l.def.to_types, "in"),
        ] {
            if overlap(&here, types) {
                let hop = Hop {
                    link_type: l.def.key.clone(),
                    direction,
                };
                out.push((format!("{}:{mark}", l.def.key), hop));
            }
        }
    }
    out
}

/// Properties a filter on the rows may name.
fn end_props(
    q: &OntologyQuery,
    links: &[LinkTypeView],
    types: &[ObjectTypeView],
) -> Vec<PropertyDef> {
    let here = end_types(q, links);
    if here == TypeSet::Any {
        return Vec::new();
    }
    let mut out: Vec<PropertyDef> = Vec::new();
    for p in types
        .iter()
        .filter(|t| here.contains(&t.def.key))
        .flat_map(|t| &t.def.properties)
        .filter(|p| !p.kind.is_temporal())
    {
        if !out.iter().any(|o| o.key == p.key) {
            out.push(p.clone());
        }
    }
    out
}

/// Filters on the rows: those a link reaches, once the query follows one.
fn row_filters(q: &mut OntologyQuery) -> &mut Vec<PropertyFilter> {
    if q.traverse.is_empty() {
        &mut q.filters
    } else {
        &mut q.reached
    }
}

/// Most links one query follows (the server refuses more).
const HOPS_MAX: usize = 4;

/// The path followed, the filters on the rows, and the next link.
#[component]
pub(super) fn ExploreBar(
    base: Signal<OntologyQuery>,
    page: Signal<i64>,
    /// The query as the list runs it, its text and labels included.
    run: OntologyQuery,
    types: Vec<ObjectTypeView>,
    links: Vec<LinkTypeView>,
) -> Element {
    let mut base = base;
    let mut page = page;
    let q = base();
    if q.type_key.is_none() && q.traverse.is_empty() {
        return rsx! {
            p { class: "mb-4 text-sm text-slate", {t!("onto-explore-pick-type")} }
        };
    }
    let mut edit = move |f: &mut dyn FnMut(&mut OntologyQuery)| {
        base.with_mut(|q| f(q));
        page.set(0);
    };
    let start = q.type_key.as_deref().map_or_else(
        || t!("onto-all-types").to_string(),
        |t| type_label_of(&types, t),
    );
    let hop_label = |h: &Hop| {
        let def = links
            .iter()
            .find(|l| l.def.key == h.link_type)
            .map(|l| &l.def);
        link_label(def, &h.link_type, h.direction == Direction::In)
    };
    let steps: Vec<String> = q.traverse.iter().map(hop_label).collect();
    let started_with = q.filters.iter().filter(|f| complete(f)).count();
    let last = steps.len();
    let defs = end_props(&q, &links, &types);
    let props: Vec<(String, String)> = defs
        .iter()
        .map(|p| (p.key.clone(), prop_label(p)))
        .collect();
    let mut rows = q.clone();
    let filters = row_filters(&mut rows).clone();
    let next = next_links(&q, &links);
    let mut options: Vec<(String, String)> = next
        .iter()
        .map(|(v, h)| (v.clone(), hop_label(h)))
        .collect();
    options.sort_by(|a, b| a.1.cmp(&b.1));
    // The server filters where the path starts and where it ends, nowhere between.
    let blocked = !q.reached.is_empty() || last >= HOPS_MAX;
    let first = props.first().map(|p| p.0.clone()).unwrap_or_default();
    rsx! {
        div { class: "mb-4 space-y-3", "data-testid": "onto-explore",
            if last > 0 {
                nav {
                    class: "flex flex-wrap items-center gap-1 text-sm text-slate",
                    aria_label: t!("onto-explore-path"),
                    button {
                        r#type: "button",
                        class: BTN_GHOST,
                        onclick: move |_| {
                            edit(
                                &mut |q| {
                                    q.traverse.clear();
                                    q.reached.clear();
                                },
                            )
                        },
                        "{start}"
                    }
                    if started_with > 0 {
                        span { class: "text-xs", {t!("onto-explore-filtered", n : started_with)} }
                    }
                    for (i, step) in steps.into_iter().enumerate() {
                        span { key: "{i}", aria_hidden: "true", "›" }
                        button {
                            r#type: "button",
                            class: BTN_GHOST,
                            aria_current: if i + 1 == last { "step" },
                            disabled: i + 1 == last,
                            onclick: move |_| {
                                edit(
                                    &mut |q| {
                                        q.traverse.truncate(i + 1);
                                        q.reached.clear();
                                    },
                                )
                            },
                            "{step}"
                        }
                    }
                }
            }
            for (i, f) in filters.into_iter().enumerate() {
                FilterRow {
                    key: "{i}",
                    i,
                    filter: f,
                    props: props.clone(),
                    placeholder: t!("onto-explore-value").to_string(),
                    on_change: move |next: PropertyFilter| edit(&mut |q| row_filters(q)[i] = next.clone()),
                    on_remove: move |_| {
                        edit(
                            &mut |q| {
                                row_filters(q).remove(i);
                            },
                        )
                    },
                }
            }
            div { class: "flex flex-wrap items-center gap-2",
                button {
                    r#type: "button",
                    class: BTN_SECONDARY_SM,
                    "data-testid": "onto-filter-add",
                    disabled: props.is_empty(),
                    onclick: move |_| {
                        let key = first.clone();
                        edit(
                            &mut |q| {
                                row_filters(q)
                                    .push(PropertyFilter {
                                        key: key.clone(),
                                        op: FilterOp::Eq,
                                        value: Value::Null,
                                    });
                            },
                        )
                    },
                    {t!("rules-add-filter")}
                }
                NextLink {
                    options,
                    blocked,
                    on_pick: move |value: String| {
                        if let Some((_, hop)) = next.iter().find(|(v, _)| *v == value) {
                            edit(&mut |q| q.traverse.push(hop.clone()));
                        }
                    },
                }
                if blocked {
                    p { class: "text-xs text-slate", {t!("onto-explore-blocked", max : HOPS_MAX)} }
                }
            }
            super::counts::ValueCounts {
                query: run,
                props: defs,
                on_filter: move |f: PropertyFilter| edit(&mut |q| row_filters(q).push(f.clone())),
            }
        }
    }
}

#[component]
fn NextLink(
    options: Vec<(String, String)>,
    blocked: bool,
    on_pick: EventHandler<String>,
) -> Element {
    let disabled = blocked || options.is_empty();
    rsx! {
        select {
            class: "{INPUT} max-w-[16rem]",
            "data-testid": "onto-follow-link",
            aria_label: t!("onto-explore-follow"),
            disabled,
            onchange: move |e| on_pick.call(e.value()),
            option { value: "", selected: true, {t!("onto-explore-follow")} }
            for (value, label) in options {
                option { key: "{value}", value: "{value}", "{label}" }
            }
        }
    }
}

/// Picks a filter or an object set, saves the query as one, changes or deletes it.
#[component]
pub(super) fn SavedQueries(
    base: Signal<OntologyQuery>,
    search: Signal<String>,
    label: Signal<String>,
    page: Signal<i64>,
) -> Element {
    let (mut base, mut search, mut label, mut page) = (base, search, label, page);
    let mut opened = use_signal(String::new);
    let mut saving = use_signal(|| false);
    let mut deleting = use_signal(|| false);
    let mut comparing = use_signal(|| false);
    let mut sets = use_resource(|| async { api::ontology::object_sets().await });
    let all = sets
        .read()
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let to_compare = all.clone();
    let failed = matches!(&*sets.read(), Some(Err(_)));
    let current = all.iter().find(|s| s.id == opened()).cloned();
    let groups: Vec<(String, Vec<ObjectSetView>)> = [
        (t!("onto-sets-org"), 0),
        (t!("onto-filters-mine"), 1),
        (t!("onto-filters-shared"), 2),
    ]
    .into_iter()
    .map(|(title, n)| {
        let group = |s: &&ObjectSetView| match (&s.key, s.mine) {
            (Some(_), _) => n == 0,
            (None, true) => n == 1,
            (None, false) => n == 2,
        };
        (
            title.to_string(),
            all.iter().filter(group).cloned().collect(),
        )
    })
    .filter(|(_, sets): &(String, Vec<_>)| !sets.is_empty())
    .collect();
    let about = current
        .as_ref()
        .map(|s| s.description.clone())
        .unwrap_or_default();
    let author = current
        .as_ref()
        .filter(|s| !s.mine)
        .map(|s| match &s.author {
            Some(name) => t!("onto-set-by", name : name.clone()).to_string(),
            None => t!("onto-set-author-left").to_string(),
        });
    let editable = current.as_ref().is_some_and(|s| s.editable);
    let can_save = crate::state::access::can("ontology.filters:write");
    let can_delete = crate::state::access::can("ontology.filters:delete") && editable;
    let delete_message = current
        .as_ref()
        .map(|s| t!("onto-set-delete-message", name : s.name.clone()).to_string())
        .unwrap_or_default();
    rsx! {
        div { class: "mb-4 space-y-1.5",
            div { class: "flex flex-wrap items-center gap-2",
                select {
                    class: "{INPUT} max-w-[18rem]",
                    "data-testid": "onto-saved",
                    aria_label: t!("onto-saved-pick"),
                    onchange: move |e| {
                        let id = e.value();
                        let q = all
                            .iter()
                            .find(|s| s.id == id)
                            .map(|s| s.query.clone())
                            .unwrap_or_default();
                        search.set(q.text.clone().unwrap_or_default());
                        label.set(q.label.clone().unwrap_or_default());
                        base.set(q);
                        page.set(0);
                        opened.set(id);
                    },
                    option { value: "", selected: opened().is_empty(), {t!("onto-saved-pick")} }
                    for (title, sets) in groups {
                        optgroup { key: "{title}", label: "{title}",
                            for s in sets {
                                option {
                                    key: "{s.id}",
                                    value: "{s.id}",
                                    selected: s.id == opened(),
                                    "{s.name}"
                                }
                            }
                        }
                    }
                }
                if can_save {
                    button {
                        r#type: "button",
                        class: BTN_SECONDARY_SM,
                        "data-testid": "onto-save-query",
                        onclick: move |_| saving.set(true),
                        {t!("onto-save-query")}
                    }
                }
                if !to_compare.is_empty() {
                    button {
                        r#type: "button",
                        class: BTN_SECONDARY_SM,
                        "data-testid": "onto-compare",
                        onclick: move |_| comparing.set(true),
                        {t!("onto-compare")}
                    }
                }
                if can_delete {
                    button {
                        r#type: "button",
                        class: BTN_SECONDARY_SM,
                        "data-testid": "onto-delete-query",
                        onclick: move |_| deleting.set(true),
                        {t!("common-delete")}
                    }
                }
            }
            if failed {
                p { class: FIELD_ERROR, role: "alert", {t!("onto-saved-failed")} }
            }
            if !about.is_empty() {
                p { class: "text-sm text-slate", "{about}" }
            }
            if let Some(author) = author {
                p { class: "text-xs text-slate", "{author}" }
            }
        }
        if saving() {
            SaveDialog {
                query: effective(&base(), &search(), &label()),
                current: current.clone(),
                on_close: move |_| saving.set(false),
                on_saved: move |s: ObjectSetView| {
                    saving.set(false);
                    opened.set(s.id);
                    sets.restart();
                    toasts::success(t!("onto-set-saved").to_string());
                },
            }
        }
        if comparing() {
            super::compare::CompareDialog {
                query: effective(&base(), &search(), &label()),
                sets: to_compare,
                on_close: move |_| comparing.set(false),
            }
        }
        if deleting() {
            ConfirmDialog {
                title: t!("onto-set-delete").to_string(),
                message: delete_message,
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| deleting.set(false),
                on_confirm: move |_| {
                    let id = opened();
                    deleting.set(false);
                    spawn(async move {
                        match api::ontology::delete_object_set(&id).await {
                            Ok(_) => {
                                opened.set(String::new());
                                sets.restart();
                            }
                            Err(e) => toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

/// A key made from a name: lowercase ASCII letters, digits and `_`.
fn key_of(name: &str) -> String {
    let plain = name.to_lowercase();
    let mut out = String::new();
    for c in plain.chars() {
        match c {
            'a'..='z' | '0'..='9' => out.push(c),
            'à' | 'â' | 'ä' => out.push('a'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'î' | 'ï' => out.push('i'),
            'ô' | 'ö' => out.push('o'),
            'ù' | 'û' | 'ü' => out.push('u'),
            'ç' => out.push('c'),
            _ if !out.is_empty() && !out.ends_with('_') => out.push('_'),
            _ => {}
        }
    }
    let out = out.trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
    out.trim_end_matches('_').chars().take(40).collect()
}

#[component]
fn SaveDialog(
    query: OntologyQuery,
    current: Option<ObjectSetView>,
    on_close: EventHandler<()>,
    on_saved: EventHandler<ObjectSetView>,
) -> Element {
    let editable = current.clone().filter(|s| s.editable);
    let has_current = editable.is_some();
    let start = editable.clone();
    let mut replace = use_signal(|| has_current);
    let mut name = use_signal(|| start.as_ref().map(|s| s.name.clone()).unwrap_or_default());
    let mut about = use_signal(|| {
        start
            .as_ref()
            .map(|s| s.description.clone())
            .unwrap_or_default()
    });
    let mut is_set = use_signal(|| start.as_ref().is_some_and(|s| s.key.is_some()));
    let mut key = use_signal(|| {
        start
            .as_ref()
            .and_then(|s| s.key.clone())
            .unwrap_or_default()
    });
    let mut key_typed = use_signal(|| !key.peek().is_empty());
    let shared = use_signal(|| start.as_ref().map(|s| s.shared.clone()).unwrap_or_default());
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let held = editable.clone().filter(|_| replace());
    // A set keeps its key: what names it would lose it.
    let keyed = held.as_ref().is_some_and(|s| s.key.is_some());
    let submit = move |_| {
        let held = held.clone();
        let input = ObjectSetInput {
            name: name().trim().to_string(),
            description: about().trim().to_string(),
            key: is_set().then(|| key().trim().to_string()),
            query: query.clone(),
            shared: if is_set() { Vec::new() } else { shared() },
            expected_version: held.as_ref().map(|s| s.version),
        };
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::ontology::save_object_set(held.as_ref().map(|s| s.id.as_str()), &input).await
            {
                Ok(s) => on_saved.call(s),
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("onto-save-query").to_string(),
            submit_label: t!("common-save").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: !name().trim().is_empty() && (!is_set() || !key().trim().is_empty()),
            div { class: "space-y-4",
                if has_current {
                    label { class: "flex items-center gap-2 text-sm text-ink",
                        input {
                            r#type: "checkbox",
                            checked: replace(),
                            onchange: move |e| replace.set(e.checked()),
                        }
                        {t!("onto-set-replace")}
                    }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "set-name", {t!("pipe-col-name")} }
                    input {
                        id: "set-name",
                        class: INPUT,
                        value: "{name}",
                        oninput: move |e| {
                            name.set(e.value());
                            if !key_typed() {
                                key.set(key_of(&e.value()));
                            }
                        },
                    }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "set-about", {t!("onto-set-description")} }
                    input {
                        id: "set-about",
                        class: INPUT,
                        value: "{about}",
                        oninput: move |e| about.set(e.value()),
                    }
                }
                if crate::state::access::can("ontology:write") {
                    div {
                        label { class: "flex items-center gap-2 text-sm text-ink",
                            input {
                                r#type: "checkbox",
                                "data-testid": "set-is-org",
                                checked: is_set(),
                                disabled: keyed,
                                onchange: move |e| is_set.set(e.checked()),
                            }
                            {t!("onto-set-make")}
                        }
                        p { class: FIELD_HELP, {t!("onto-set-make-help")} }
                    }
                }
                if is_set() {
                    div {
                        label { class: FIELD_LABEL, r#for: "set-key", {t!("onto-set-key")} }
                        input {
                            id: "set-key",
                            class: "{INPUT} font-mono",
                            disabled: keyed,
                            value: "{key}",
                            oninput: move |e| {
                                key_typed.set(true);
                                key.set(e.value());
                            },
                        }
                        p { class: FIELD_HELP, {t!("onto-set-key-help")} }
                    }
                } else {
                    Sharing { shared }
                }
                if let Some(e) = error() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
            }
        }
    }
}

fn share_value(s: &SetShare) -> String {
    match s.kind {
        SetShareKind::User => format!("user:{}", s.reference),
        SetShareKind::Team => format!("team:{}", s.reference),
        SetShareKind::Org => "org:".into(),
    }
}

fn share_of(value: &str) -> Option<SetShare> {
    let (kind, reference) = value.split_once(':')?;
    Some(SetShare {
        kind: match kind {
            "user" => SetShareKind::User,
            "team" => SetShareKind::Team,
            _ => SetShareKind::Org,
        },
        reference: reference.to_string(),
    })
}

/// Who else uses a filter: the org, teams, people.
#[component]
fn Sharing(shared: Signal<Vec<SetShare>>) -> Element {
    let mut shared = shared;
    let choices = use_assignee_choices();
    let choices = choices.read().clone().unwrap_or_default();
    let org = t!("onto-share-org").to_string();
    let named = |s: &SetShare| {
        let kind = match s.kind {
            SetShareKind::Org => return org.clone(),
            SetShareKind::User => AssigneeKind::User,
            SetShareKind::Team => AssigneeKind::Team,
        };
        let all = choices.options(kind);
        let found = all.iter().find(|(r, _)| *r == s.reference);
        found.map_or_else(|| t!("onto-share-gone").to_string(), |(_, n)| n.clone())
    };
    let chosen: Vec<(SetShare, String)> = shared().iter().map(|s| (s.clone(), named(s))).collect();
    let offered = |kind: &str, options: &[(String, String)]| -> Vec<(String, String)> {
        options
            .iter()
            .map(|(r, n)| (format!("{kind}:{r}"), n.clone()))
            .filter(|(v, _)| !chosen.iter().any(|(s, _)| share_value(s) == *v))
            .collect()
    };
    let teams = offered("team", choices.options(AssigneeKind::Team));
    let people = offered("user", choices.options(AssigneeKind::User));
    let open_to_org = chosen.iter().any(|(s, _)| s.kind == SetShareKind::Org);
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "set-share", {t!("onto-share")} }
            if !chosen.is_empty() {
                ul { class: "mb-2 flex flex-wrap gap-2",
                    for (s, name) in chosen {
                        li {
                            key: "{share_value(&s)}",
                            class: "inline-flex items-center gap-1 rounded-md border border-line px-2 py-1 text-sm",
                            "{name}"
                            button {
                                r#type: "button",
                                class: "px-1 text-slate hover:text-ink",
                                aria_label: t!("onto-share-remove", name : name.clone()),
                                onclick: move |_| shared.with_mut(|v| v.retain(|x| *x != s)),
                                "×"
                            }
                        }
                    }
                }
            }
            select {
                id: "set-share",
                class: INPUT,
                onchange: move |e| {
                    if let Some(s) = share_of(&e.value()) {
                        shared.with_mut(|v| v.push(s));
                    }
                },
                option { value: "", selected: true, {t!("onto-share-add")} }
                if !open_to_org {
                    option { value: "org:", "{org}" }
                }
                if !teams.is_empty() {
                    optgroup { label: t!("proposals-assignee-team").to_string(),
                        for (v, n) in teams {
                            option { key: "{v}", value: "{v}", "{n}" }
                        }
                    }
                }
                if !people.is_empty() {
                    optgroup { label: t!("proposals-assignee-user").to_string(),
                        for (v, n) in people {
                            option { key: "{v}", value: "{v}", "{n}" }
                        }
                    }
                }
            }
            p { class: FIELD_HELP, {t!("onto-share-help")} }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_filter_being_typed_is_left_out() {
        let base: OntologyQuery = serde_json::from_value(json!({
            "type_key": "site",
            "filters": [{ "key": "a", "op": "eq", "value": "" },
                        { "key": "b", "op": "in", "value": [""] },
                        { "key": "c", "op": "missing" },
                        { "key": "d", "op": "gt", "value": 3 }]
        }))
        .unwrap();
        let q = effective(&base, "  north ", "");
        let kept: Vec<_> = q.filters.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(kept, ["c", "d"]);
        assert_eq!((q.text.as_deref(), q.label), (Some("north"), None));
    }

    #[test]
    fn the_next_links_leave_what_the_last_one_reached() {
        let link = |key: &str, from: &str, to: &str| -> LinkTypeView {
            serde_json::from_value(json!({ "version": 1, "def": {
                "key": key, "name": key, "inverse_name": format!("{key} of"),
                "from_types": [from], "to_types": [to] } }))
            .unwrap()
        };
        let links = [link("holds", "site", "room"), link("cools", "unit", "room")];
        let mut q = OntologyQuery {
            type_key: Some("site".into()),
            ..Default::default()
        };
        let values = |q: &OntologyQuery| -> Vec<String> {
            next_links(q, &links).into_iter().map(|l| l.0).collect()
        };
        assert_eq!(values(&q), ["holds:out"]);
        q.traverse.push(next_links(&q, &links).remove(0).1);
        assert_eq!(values(&q), ["holds:in", "cools:in"]);
    }

    #[test]
    fn a_key_is_made_from_a_name() {
        assert_eq!(key_of("Équipements à réviser"), "equipements_a_reviser");
        assert_eq!(key_of("2026 — Sites "), "sites");
        assert!(pnex_core::ontology::schema::valid_key(&key_of(
            "Sites (nord)"
        )));
    }
}
