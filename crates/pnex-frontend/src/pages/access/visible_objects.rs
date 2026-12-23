//! Visible objects tab (ontology-evolution.md D1442): which objects of a type a member reads, and
//! the attributes an admin gives each member to compare. Owners and admins read every
//! object. The server checks every right; the tab hides what the caller may not do.

use std::collections::{BTreeMap, BTreeSet};

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{ObjectTypeView, ObjectView, RowPolicyInput, RowPolicyView};
use pnex_core::ontology::{is_system_key, PropertyDef, PropertyKind, TypeSet};
use pnex_core::{OrgMember, OrgRole};

use super::roles::use_add_request;
use super::{member_label, AddRequest};
use crate::api;
use crate::api::error_i18n::localize;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::DANGER_BTN;
use crate::components::crud::pager::{page_slice, ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ontology::ref_search::{ObjectMenu, ObjectTitle};
use crate::components::ontology::{tr, type_label, type_label_of, value_label};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::{org, toasts};

type Attributes = BTreeMap<String, Vec<String>>;

#[component]
pub(crate) fn VisibleObjectsTab(
    reload: Signal<u32>,
    add: Signal<AddRequest>,
    can_write: bool,
) -> Element {
    // `Some(None)` = a new rule, `Some(Some(rule))` = a change.
    let mut editing = use_signal(|| None::<Option<RowPolicyView>>);
    use_add_request(add, move || editing.set(Some(None)));
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let types = types.read().clone().unwrap_or_default();
    let rules = use_resource(move || {
        let _ = reload();
        async move { api::iam::row_policies().await }
    });
    let (state, all) = match &*rules.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    rsx! {
        div { class: "space-y-10",
            RulesSection {
                state,
                all: all.clone(),
                types: types.clone(),
                reload,
                editing,
                can_write,
            }
            MembersSection { rules: all.clone(), types: types.clone(), can_write }
        }
        if let Some(rule) = editing() {
            RuleForm {
                rule,
                governed: all.iter().map(|r| r.type_key.clone()).collect::<Vec<_>>(),
                types,
                on_close: move |_| editing.set(None),
                on_saved: move |_| {
                    editing.set(None);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
    }
}

fn property<'a>(types: &'a [ObjectTypeView], rule: &RowPolicyView) -> Option<&'a PropertyDef> {
    let t = types.iter().find(|t| t.def.key == rule.type_key)?;
    t.def.properties.iter().find(|p| p.key == rule.property)
}

/// A property a rule may compare: whoever writes a free text would give themselves the access.
fn comparable(p: &PropertyDef) -> bool {
    matches!(p.kind, PropertyKind::Enum { .. } | PropertyKind::Ref { .. })
}

#[component]
fn RulesSection(
    state: Option<Result<(), api::error::ApiError>>,
    all: Vec<RowPolicyView>,
    types: Vec<ObjectTypeView>,
    reload: Signal<u32>,
    editing: Signal<Option<Option<RowPolicyView>>>,
    can_write: bool,
) -> Element {
    let mut removing = use_signal(|| None::<RowPolicyView>);
    let page = use_signal(|| 0i64);
    let count = all.len() as i64;
    let rows = page_slice(&all, page().clamp(0, (count - 1).max(0) / PAGE_SIZE));
    let (names, named) = (types.clone(), types.clone());
    let columns = vec![
        Column::new(
            t!("access-vis-col-type").to_string(),
            move |r: &RowPolicyView| {
                let compared = property(&names, r)
                    .map(|p| tr(&p.name, &p.names))
                    .unwrap_or_else(|| r.property.clone());
                rsx! {
                    div { class: "text-sm font-medium text-ink break-words",
                        {type_label_of(&names, &r.type_key)}
                    }
                    div { class: "text-xs text-slate break-words",
                        {
                            t!(
                                "access-vis-compares", property : compared, attribute : r.attribute
                                .clone()
                            )
                        }
                    }
                }
            },
        ),
        Column::new(
            t!("access-vis-col-warnings").to_string(),
            |r: &RowPolicyView| {
                rsx! {
                    div { class: "space-y-1 text-xs text-slate break-words",
                        if r.without_value > 0 {
                            p { {t!("access-vis-without-value", count : r.without_value)} }
                        }
                        if !r.tables.is_empty() {
                            p { {t!("access-vis-tables", tables : r.tables.join(", "))} }
                        }
                    }
                }
            },
        ),
        Column::new(String::new(), move |r: &RowPolicyView| {
            let (open, gone) = (r.clone(), r.clone());
            rsx! {
                if can_write {
                    div { class: "flex flex-wrap justify-end gap-2",
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| editing.set(Some(Some(open.clone()))),
                            {t!("access-edit")}
                        }
                        button {
                            class: DANGER_BTN,
                            r#type: "button",
                            onclick: move |_| removing.set(Some(gone.clone())),
                            {t!("common-delete")}
                        }
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    rsx! {
        section { class: "space-y-3",
            h2 { class: super::governance::SECTION_TITLE, {t!("access-vis-rules")} }
            p { class: FIELD_HELP, {t!("access-vis-rules-help")} }
            ListStates {
                state,
                is_empty: all.is_empty(),
                empty_message: t!("access-vis-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|r: &RowPolicyView| r.type_key.clone()),
                    }
                    ListPager { count, page }
                }
            }
        }
        if let Some(r) = removing() {
            ConfirmDialog {
                title: t!("access-vis-delete-title").to_string(),
                message: t!("access-vis-delete-message", name : type_label_of(& named, & r.type_key))
                    .to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(None),
                on_confirm: move |_| {
                    let key = r.type_key.clone();
                    removing.set(None);
                    spawn(async move {
                        match api::iam::delete_row_policy(&key).await {
                            Ok(()) => reload.with_mut(|r| *r += 1),
                            Err(e) => toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

#[component]
fn RuleForm(
    rule: Option<RowPolicyView>,
    governed: Vec<String>,
    types: Vec<ObjectTypeView>,
    on_close: EventHandler<()>,
    on_saved: EventHandler<()>,
) -> Element {
    let is_new = rule.is_none();
    let first = rule.unwrap_or(RowPolicyView {
        type_key: String::new(),
        property: String::new(),
        attribute: String::new(),
        without_value: 0,
        tables: Vec::new(),
    });
    let mut type_key = use_signal(|| first.type_key.clone());
    let mut prop = use_signal(|| first.property.clone());
    let mut attribute = use_signal(|| first.attribute.clone());
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    // One rule per type; a type without anything to compare cannot have one.
    let mut offered: Vec<(String, String)> = types
        .iter()
        .filter(|t| !is_system_key(&t.def.key) && t.def.properties.iter().any(comparable))
        .filter(|t| !is_new || !governed.contains(&t.def.key))
        .map(|t| (t.def.key.clone(), type_label(&t.def)))
        .collect();
    offered.sort_by_key(|(_, label)| label.to_lowercase());
    let properties: Vec<(String, String)> = types
        .iter()
        .find(|t| t.def.key == type_key())
        .map(|t| {
            let compared = t.def.properties.iter().filter(|p| comparable(p));
            compared
                .map(|p| (p.key.clone(), tr(&p.name, &p.names)))
                .collect()
        })
        .unwrap_or_default();
    let submit = move |_| {
        let key = type_key();
        let body = RowPolicyInput {
            property: prop(),
            attribute: attribute().trim().to_string(),
        };
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::iam::set_row_policy(&key, &body).await {
                Ok(_) => on_saved.call(()),
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    let (chosen_type, chosen_prop) = (type_key(), prop());
    let nothing_to_compare = properties.is_empty();
    let valid = !chosen_type.is_empty()
        && !chosen_prop.is_empty()
        && pnex_core::governance::key_ok(attribute().trim());
    rsx! {
        FormDialog {
            title:
            if is_new {
                t!("access-vis-new").to_string()
            } else {
                t!("access-vis-edit").to_string()
            },
            submit_label: t!("pipe-save").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid,
            div { class: "space-y-3",
                div {
                    label { class: FIELD_LABEL, r#for: "vis-type", {t!("access-vis-col-type")} }
                    select {
                        id: "vis-type",
                        class: INPUT,
                        disabled: !is_new,
                        onchange: move |e| {
                            type_key.set(e.value());
                            prop.set(String::new());
                        },
                        option { value: "", selected: chosen_type.is_empty(), {t!("gov-choose")} }
                        for (key, label) in offered {
                            option {
                                key: "{key}",
                                value: "{key}",
                                selected: chosen_type == key,
                                "{label}"
                            }
                        }
                    }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "vis-property", {t!("access-vis-property")} }
                    select {
                        id: "vis-property",
                        class: INPUT,
                        disabled: nothing_to_compare,
                        onchange: move |e| {
                            // The key of the property is the plain name of the attribute.
                            if attribute.peek().is_empty() {
                                attribute.set(e.value());
                            }
                            prop.set(e.value());
                        },
                        option { value: "", selected: chosen_prop.is_empty(), {t!("gov-choose")} }
                        for (key, label) in properties {
                            option {
                                key: "{key}",
                                value: "{key}",
                                selected: chosen_prop == key,
                                "{label}"
                            }
                        }
                    }
                    p { class: FIELD_HELP, {t!("access-vis-property-help")} }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "vis-attribute", {t!("access-vis-attribute")} }
                    input {
                        id: "vis-attribute",
                        class: "{INPUT} font-mono",
                        value: "{attribute}",
                        oninput: move |e| attribute.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("access-vis-attribute-help")} }
                }
                p { class: "text-sm text-ink", {t!("access-vis-effect")} }
                if let Some(e) = error() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
            }
        }
    }
}

/// A member the rules apply to, with their attributes; `None` = not read.
#[derive(Clone, PartialEq)]
struct Governed {
    member: OrgMember,
    attributes: Option<Attributes>,
}

/// The members subject to the rules. Owners and admins read every object.
async fn governed_members() -> Result<Vec<OrgMember>, api::error::ApiError> {
    let Some(id) = org::current() else {
        return Ok(Vec::new());
    };
    let mut members = api::orgs::detail(id).await?.members;
    members.retain(|m| !matches!(m.role, OrgRole::Owner | OrgRole::Admin));
    Ok(members)
}

#[component]
fn MembersSection(
    rules: Vec<RowPolicyView>,
    types: Vec<ObjectTypeView>,
    can_write: bool,
) -> Element {
    let mut editing = use_signal(|| None::<Governed>);
    let mut viewing = use_signal(|| None::<OrgMember>);
    let mut saved = use_signal(|| 0u32);
    let page = use_signal(|| 0i64);
    let members = use_resource(governed_members);
    let (failed, all) = match &*members.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let count = all.len() as i64;
    let shown = page_slice(&all, page().clamp(0, (count - 1).max(0) / PAGE_SIZE));
    // The attributes of the page shown only: one read per member.
    let rows = use_resource(use_reactive!(|shown| {
        let _ = saved();
        async move {
            futures::future::join_all(shown.into_iter().map(|member| async move {
                let attributes = api::iam::member_attributes(member.user_id).await.ok();
                Governed { member, attributes }
            }))
            .await
        }
    }));
    let rows = rows.read().clone();
    let state = match failed {
        Some(Ok(())) if rows.is_none() => None,
        other => other,
    };
    let columns = vec![
        Column::new(t!("gov-col-member").to_string(), |g: &Governed| {
            rsx! {
                span { class: "text-sm font-medium text-ink break-words", {member_label(&g.member)} }
            }
        }),
        Column::new(t!("access-vis-attributes").to_string(), |g: &Governed| {
            rsx! {
                match &g.attributes {
                    None => rsx! { "—" },
                    Some(a) if a.is_empty() => rsx! {
                        span { class: "text-xs text-slate", {t!("access-vis-no-attribute")} }
                    },
                    Some(a) => rsx! {
                        for (key, values) in a.clone() {
                            div { key: "{key}", class: "text-xs text-slate break-words",
                                code { "{key}" }
                                " "
                                {t!("access-vis-values", count : values.len())}
                            }
                        }
                    },
                }
            }
        }),
        Column::new(String::new(), move |g: &Governed| {
            let target = g.clone();
            let member = g.member.clone();
            // Unread attributes would be erased by a save.
            let ready = g.attributes.is_some();
            rsx! {
                div { class: "flex flex-wrap justify-end gap-2",
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| viewing.set(Some(member.clone())),
                        {t!("access-vis-view-as")}
                    }
                    if can_write && ready {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| editing.set(Some(target.clone())),
                            {t!("access-edit")}
                        }
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    rsx! {
        section { class: "space-y-3",
            h2 { class: super::governance::SECTION_TITLE, {t!("access-vis-members")} }
            p { class: FIELD_HELP, {t!("access-vis-members-help")} }
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("access-vis-members-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows: rows.unwrap_or_default(),
                        row_key: RowKey::new(|g: &Governed| g.member.user_id.to_string()),
                    }
                    ListPager { count, page }
                }
            }
        }
        if let Some(m) = viewing() {
            ReachDialog {
                member: m,
                types: types.clone(),
                on_close: move |_| viewing.set(None),
            }
        }
        if let Some(g) = editing() {
            AttributesForm {
                member: g.member,
                attributes: g.attributes.unwrap_or_default(),
                rules,
                types,
                on_close: move |_| editing.set(None),
                on_saved: move |_| {
                    editing.set(None);
                    saved.with_mut(|n| *n += 1);
                },
            }
        }
    }
}

/// What a member reads of each type under a rule, as counts: nobody acts as them.
#[component]
fn ReachDialog(
    member: OrgMember,
    types: Vec<ObjectTypeView>,
    on_close: EventHandler<()>,
) -> Element {
    let user_id = member.user_id;
    let reach = use_resource(move || async move { api::iam::row_policy_reach(user_id).await });
    let (state, rows) = match &*reach.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    rsx! {
        crate::components::modal::Modal {
            title: t!("access-vis-view-as-title", member : member_label(& member)).to_string(),
            max_width: "max-w-lg".to_string(),
            on_close: move |_| on_close.call(()),
            ListStates {
                state,
                is_empty: rows.is_empty(),
                empty_message: t!("access-vis-empty").to_string(),
                ul { class: "divide-y divide-line",
                    for r in rows {
                        li { key: "{r.type_key}", class: "space-y-1 py-3",
                            div { class: "flex flex-wrap items-baseline justify-between gap-2",
                                span { class: "text-sm font-medium text-ink break-words",
                                    {type_label_of(&types, &r.type_key)}
                                }
                                span { class: "text-sm tabular-nums text-ink",
                                    {t!("access-vis-sees", visible : r.visible, total : r.total)}
                                }
                            }
                            if !r.hidden.is_empty() {
                                p { class: "text-xs text-slate break-words",
                                    {t!("access-vis-misses")}
                                    " "
                                    {r.hidden.iter().map(|h| h.title.clone()).collect::<Vec<_>>().join(", ")}
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What the rules let an attribute hold: listed values, or objects of these types.
#[derive(Clone, Default, PartialEq)]
struct Choices {
    /// Each value with the property that lists it, for its label.
    values: Vec<(String, PropertyDef)>,
    types: Vec<String>,
}

/// The choices of each attribute the rules compare; two rules may share one attribute.
fn choices(rules: &[RowPolicyView], types: &[ObjectTypeView]) -> BTreeMap<String, Choices> {
    let mut out = BTreeMap::<String, Choices>::new();
    for rule in rules {
        let c = out.entry(rule.attribute.clone()).or_default();
        match property(types, rule).map(|p| (p, &p.kind)) {
            Some((p, PropertyKind::Enum { values })) => {
                for v in values {
                    if !c.values.iter().any(|(known, _)| known == v) {
                        c.values.push((v.clone(), p.clone()));
                    }
                }
            }
            Some((_, PropertyKind::Ref { to_type })) if !c.types.contains(to_type) => {
                c.types.push(to_type.clone());
            }
            _ => {}
        }
    }
    out
}

#[component]
fn AttributesForm(
    member: OrgMember,
    attributes: Attributes,
    rules: Vec<RowPolicyView>,
    types: Vec<ObjectTypeView>,
    on_close: EventHandler<()>,
    on_saved: EventHandler<()>,
) -> Element {
    let mut held = use_signal(|| {
        let sets = attributes.iter();
        sets.map(|(k, v)| (k.clone(), v.iter().cloned().collect::<BTreeSet<_>>()))
            .collect::<BTreeMap<_, _>>()
    });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut offered = choices(&rules, &types);
    // An attribute no rule reads any more stays visible, so it can be taken away.
    for key in attributes.keys() {
        offered.entry(key.clone()).or_default();
    }
    let user_id = member.user_id;
    let submit = move |_| {
        // The server refuses an attribute without a value: leaving it out removes it.
        let body: Attributes = held()
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::iam::set_member_attributes(user_id, &body).await {
                Ok(_) => on_saved.call(()),
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    let mut put = move |key: &str, value: String, on: bool| {
        held.with_mut(|h| {
            let values = h.entry(key.to_string()).or_default();
            if on {
                values.insert(value);
            } else {
                values.remove(&value);
            }
        });
    };
    rsx! {
        FormDialog {
            title: t!("access-vis-member-title", member : member_label(& member)).to_string(),
            submit_label: t!("pipe-save").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            div { class: "space-y-5",
                if offered.is_empty() {
                    p { class: FIELD_HELP, {t!("access-vis-no-rule")} }
                }
                for (key, choice) in offered {
                    fieldset { key: "{key}", class: "space-y-1",
                        legend { class: "{FIELD_LABEL} font-mono", "{key}" }
                        for (value, def) in choice.values.clone() {
                            label {
                                key: "{value}",
                                class: "flex items-center gap-3 px-1 py-1 text-sm text-ink cursor-pointer",
                                input {
                                    r#type: "checkbox",
                                    checked: held.read().get(&key).is_some_and(|v| v.contains(&value)),
                                    onchange: {
                                        let (key, value) = (key.clone(), value.clone());
                                        move |e: FormEvent| put(&key, value.clone(), e.checked())
                                    },
                                }
                                span { class: "min-w-0 break-words", {value_label(&def, &value)} }
                            }
                        }
                        for value in held.read()
                            .get(&key)
                            .into_iter()
                            .flatten()
                            .filter(|v| !choice.values.iter().any(|(known, _)| known == *v))
                            .cloned()
                            .collect::<Vec<_>>()
                        {
                            div {
                                key: "{value}",
                                class: "flex items-center justify-between gap-3 px-1 text-sm text-ink",
                                ObjectTitle { id: value.clone() }
                                button {
                                    class: BTN_SECONDARY_SM,
                                    r#type: "button",
                                    onclick: {
                                        let (key, value) = (key.clone(), value.clone());
                                        move |_| put(&key, value.clone(), false)
                                    },
                                    {t!("access-vis-remove")}
                                }
                            }
                        }
                        if !choice.types.is_empty() {
                            ObjectMenu {
                                label: t!("access-vis-add-object").to_string(),
                                types: TypeSet::Only(choice.types.clone()),
                                testid: "visible-objects-pick",
                                on_pick: {
                                    let key = key.clone();
                                    move |o: ObjectView| put(&key, o.id, true)
                                },
                            }
                        }
                    }
                }
                if let Some(e) = error() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_rules_on_one_attribute_offer_the_values_of_both() {
        let view = |key: &str, prop: serde_json::Value| -> ObjectTypeView {
            serde_json::from_value(serde_json::json!({
                "def": { "key": key, "name": key, "properties": [prop] }, "version": 1
            }))
            .unwrap()
        };
        let types = [
            view(
                "site",
                serde_json::json!({ "key": "zone", "name": "Zone", "kind": "enum", "values": ["north", "south"] }),
            ),
            view(
                "asset",
                serde_json::json!({ "key": "area", "name": "Area", "kind": "enum", "values": ["south", "east"] }),
            ),
            view(
                "order",
                serde_json::json!({ "key": "at", "name": "At", "kind": "ref", "to_type": "site" }),
            ),
        ];
        let rule = |t: &str, p: &str| RowPolicyView {
            type_key: t.into(),
            property: p.into(),
            attribute: "region".into(),
            without_value: 0,
            tables: Vec::new(),
        };
        let found = choices(
            &[
                rule("site", "zone"),
                rule("asset", "area"),
                rule("order", "at"),
            ],
            &types,
        );
        let c = &found["region"];
        let values: Vec<&str> = c.values.iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(values, ["north", "south", "east"]);
        assert_eq!(c.types, ["site"]);
    }
}
