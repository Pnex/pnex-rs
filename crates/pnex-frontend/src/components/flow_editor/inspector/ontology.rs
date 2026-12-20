use super::helpers::*;
use super::*;

use crate::components::ontology::set_picker::SetPicker;
use crate::components::ui::FIELD_LABEL;
use pnex_core::ontology::external::EXTERNAL_KEY_PREFIX;
use pnex_core::ontology::flow::{
    CaseDetectionConfig, IdentityMatchConfig, LinkUpsertConfig, ObjectUpsertConfig,
    OntologyAggregateConfig, OntologyQueryConfig, OutboxNodeConfig, QueryOutput,
    DETECTION_LABEL_MAX, LINKED_KEY_PREFIX,
};

// ─────────────── ontology nodes (partners.md D312) ───────────────

const SELECT: &str = "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm";

/// Object types of the org, `(key, label, def)`.
fn type_choices(
    types: &[pnex_core::ontology::api::ObjectTypeView],
    writable: bool,
) -> Vec<(String, String)> {
    types
        .iter()
        .filter(|t| !writable || !t.def.native())
        .map(|t| {
            (
                t.def.key.clone(),
                crate::components::ontology::type_label(&t.def),
            )
        })
        .collect()
}

#[component]
pub(super) fn OntologyQueryForm(
    mut cx: EditorCx,
    initial: OntologyQueryConfig,
    can_write: bool,
) -> Element {
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let all = types.read().clone().unwrap_or_default();
    let choices = type_choices(&all, false);
    let current = initial.clone();
    let mut filters = use_signal(move || {
        serde_json::to_string_pretty(&current.filters).unwrap_or_else(|_| "[]".into())
    });
    let mut filters_bad = use_signal(|| false);
    let props: Vec<String> = all
        .iter()
        .find(|t| t.def.key == initial.object_type)
        .map(|t| {
            t.def
                .properties
                .iter()
                .filter(|p| !p.kind.is_temporal())
                .map(|p| p.key.clone())
                .collect()
        })
        .unwrap_or_default();
    let base = initial.clone();
    let mut patch = move |f: Box<dyn FnOnce(&mut OntologyQueryConfig)>| {
        let mut next = base.clone();
        f(&mut next);
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::OntologyQuery { config } = &mut node.kind {
                *config = next;
            }
        });
    };
    let mut p1 = patch.clone();
    let mut p2 = patch.clone();
    let mut p3 = patch.clone();
    let mut p4 = patch.clone();
    let mut p5 = patch.clone();
    let mut p6 = patch.clone();
    let mut p7 = patch.clone();
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-ontology-query-help")} }
            label { class: FIELD_LABEL, {t!("flows-ontology-type")} }
            select {
                class: SELECT,
                "data-testid": "ontology-query-type",
                disabled: !can_write,
                onchange: move |e| {
                    let v = e.value();
                    p1(
                        Box::new(move |c| {
                            c.object_type = v;
                            c.object_set = None;
                        }),
                    );
                },
                option { value: "", selected: initial.object_type.is_empty(), "—" }
                for (k, label) in choices {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.object_type,
                        "{label}"
                    }
                }
            }
            if !initial.object_type.is_empty() {
                SetPicker {
                    id: "ontology-query-set",
                    type_key: initial.object_type.clone(),
                    value: initial.object_set.clone(),
                    disabled: !can_write,
                    on_pick: move |k| p7(Box::new(move |c| c.object_set = k)),
                }
            }
            label { class: FIELD_LABEL, {t!("flows-ontology-filters")} }
            textarea {
                class: "w-full h-32 px-2 py-1 border border-gray-300 rounded-lg text-xs font-mono",
                disabled: !can_write,
                value: "{filters}",
                oninput: move |e| filters.set(e.value()),
                onchange: move |e| match serde_json::from_str(&e.value()) {
                    Ok(list) => {
                        filters_bad.set(false);
                        p2(Box::new(move |c| c.filters = list));
                    }
                    Err(_) => filters_bad.set(true),
                },
            }
            if filters_bad() {
                p { class: "text-xs text-red-600", {t!("flows-ontology-filters-invalid")} }
            }
            p { class: "text-xs text-gray-500", {t!("flows-ontology-filters-help")} }
            div { class: "grid grid-cols-2 gap-2",
                div {
                    label { class: FIELD_LABEL, {t!("flows-ontology-order")} }
                    select {
                        class: SELECT,
                        disabled: !can_write,
                        onchange: move |e| {
                            let v = Some(e.value()).filter(|v| !v.is_empty());
                            p3(Box::new(move |c| c.order_by = v));
                        },
                        option { value: "", selected: initial.order_by.is_none(),
                            {t!("flows-ontology-order-title")}
                        }
                        for k in props {
                            option {
                                key: "{k}",
                                value: "{k}",
                                selected: initial.order_by.as_deref() == Some(k.as_str()),
                                "{k}"
                            }
                        }
                    }
                }
                div {
                    label { class: FIELD_LABEL, {t!("flows-ontology-limit")} }
                    input {
                        class: SELECT,
                        r#type: "number",
                        min: "1",
                        max: "500",
                        disabled: !can_write,
                        value: "{initial.limit.unwrap_or(100)}",
                        onchange: move |e| {
                            let v = e.value().parse::<u64>().ok();
                            p4(Box::new(move |c| c.limit = v));
                        },
                    }
                }
            }
            label { class: FIELD_LABEL, {t!("flows-ontology-output")} }
            select {
                class: SELECT,
                disabled: !can_write,
                onchange: move |e| {
                    let v = if e.value() == "array" {
                        QueryOutput::Array
                    } else {
                        QueryOutput::Each
                    };
                    p5(Box::new(move |c| c.output = v));
                },
                option {
                    value: "each",
                    selected: initial.output == QueryOutput::Each,
                    {t!("flows-ontology-output-each")}
                }
                option {
                    value: "array",
                    selected: initial.output == QueryOutput::Array,
                    {t!("flows-ontology-output-array")}
                }
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    disabled: !can_write,
                    checked: initial.descending,
                    onchange: move |e| {
                        let v = e.checked();
                        patch(Box::new(move |c| c.descending = v));
                    },
                }
                {t!("flows-ontology-descending")}
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    "data-testid": "ontology-query-identity",
                    disabled: !can_write,
                    checked: initial.resolve_identity,
                    onchange: move |e| {
                        let v = e.checked();
                        p6(Box::new(move |c| c.resolve_identity = v));
                    },
                }
                {t!("flows-ontology-identity")}
            }
        }
    }
}

/// A list edited as JSON: `on_text` says whether it was understood.
#[component]
fn JsonList(
    label: String,
    help: String,
    testid: String,
    initial: String,
    can_write: bool,
    on_text: Callback<String, bool>,
) -> Element {
    let mut text = use_signal(move || initial.clone());
    let mut bad = use_signal(|| false);
    rsx! {
        label { class: FIELD_LABEL, "{label}" }
        textarea {
            class: "w-full h-24 px-2 py-1 border border-gray-300 rounded-lg text-xs font-mono",
            "data-testid": "{testid}",
            disabled: !can_write,
            value: "{text}",
            oninput: move |e| text.set(e.value()),
            onchange: move |e| bad.set(!on_text.call(e.value())),
        }
        if bad() {
            p { class: "text-xs text-red-600", {t!("flows-ontology-aggregate-invalid")} }
        }
        p { class: "text-xs text-gray-500", "{help}" }
    }
}

fn json_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| "[]".into())
}

/// The metrics and splits stay JSON, like the filters next to them.
#[component]
pub(super) fn OntologyAggregateForm(
    mut cx: EditorCx,
    initial: OntologyAggregateConfig,
    can_write: bool,
) -> Element {
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let choices = type_choices(&types.read().clone().unwrap_or_default(), false);
    let mut save = move |f: Box<dyn FnOnce(&mut OntologyAggregateConfig)>| {
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::OntologyAggregate { config } = &mut node.kind {
                f(config);
            }
        });
    };
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-ontology-aggregate-help")} }
            label { class: FIELD_LABEL, {t!("flows-ontology-type")} }
            select {
                class: SELECT,
                "data-testid": "ontology-aggregate-type",
                disabled: !can_write,
                onchange: move |e| {
                    let v = e.value();
                    save(
                        Box::new(move |c| {
                            c.object_type = v;
                            c.object_set = None;
                        }),
                    );
                },
                option { value: "", selected: initial.object_type.is_empty(), "—" }
                for (k, label) in choices {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.object_type,
                        "{label}"
                    }
                }
            }
            if !initial.object_type.is_empty() {
                SetPicker {
                    id: "ontology-aggregate-set",
                    type_key: initial.object_type.clone(),
                    value: initial.object_set.clone(),
                    disabled: !can_write,
                    on_pick: move |k| save(Box::new(move |c| c.object_set = k)),
                }
            }
            JsonList {
                label: t!("flows-ontology-filters"),
                help: t!("flows-ontology-filters-help"),
                testid: "ontology-aggregate-filters",
                initial: json_text(&initial.filters),
                can_write,
                on_text: move |text: String| match serde_json::from_str(&text) {
                    Ok(list) => {
                        save(Box::new(move |c| c.filters = list));
                        true
                    }
                    Err(_) => false,
                },
            }
            JsonList {
                label: t!("flows-ontology-aggregate-metrics"),
                help: t!("flows-ontology-aggregate-metrics-help"),
                testid: "ontology-aggregate-metrics",
                initial: json_text(&initial.metrics),
                can_write,
                on_text: move |text: String| match serde_json::from_str(&text) {
                    Ok(list) => {
                        save(Box::new(move |c| c.metrics = list));
                        true
                    }
                    Err(_) => false,
                },
            }
            JsonList {
                label: t!("flows-ontology-aggregate-split"),
                help: t!("flows-ontology-aggregate-split-help"),
                testid: "ontology-aggregate-split",
                initial: json_text(&initial.group_by),
                can_write,
                on_text: move |text: String| match serde_json::from_str(&text) {
                    Ok(list) => {
                        save(Box::new(move |c| c.group_by = list));
                        true
                    }
                    Err(_) => false,
                },
            }
        }
    }
}

#[component]
pub(super) fn ObjectUpsertForm(
    mut cx: EditorCx,
    initial: ObjectUpsertConfig,
    can_write: bool,
) -> Element {
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let all = types.read().clone().unwrap_or_default();
    let choices = type_choices(&all, true);
    let keys: Vec<String> = all
        .iter()
        .find(|t| t.def.key == initial.object_type)
        .map(|t| {
            t.def
                .properties
                .iter()
                .filter(|p| p.unique)
                .map(|p| p.key.clone())
                .collect()
        })
        .unwrap_or_default();
    // Link types this object can be found by (D1057), read from its side.
    let links = use_resource(|| async { api::ontology::link_types().await.unwrap_or_default() });
    let linked: Vec<(String, String)> = links
        .read()
        .clone()
        .unwrap_or_default()
        .iter()
        .filter_map(|l| {
            let source = l.def.from_types.contains(&initial.object_type);
            (source || l.def.to_types.contains(&initial.object_type)).then(|| {
                (
                    format!("{LINKED_KEY_PREFIX}{}", l.def.key),
                    crate::components::ontology::link_label(Some(&l.def), &l.def.key, !source),
                )
            })
        })
        .collect();
    let external = initial
        .key
        .strip_prefix(EXTERNAL_KEY_PREFIX)
        .map(str::to_string);
    let is_external = external.is_some();
    // Phone properties of the type: their national numbers take a country (D1056).
    let phones: Vec<String> = all
        .iter()
        .find(|t| t.def.key == initial.object_type)
        .map(|t| {
            t.def
                .properties
                .iter()
                .filter(|p| p.normalize == Some(pnex_core::ontology::schema::Normalize::Phone))
                .map(|p| p.key.clone())
                .collect()
        })
        .unwrap_or_default();
    let base = initial.clone();
    let mut patch = move |next: ObjectUpsertConfig| {
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::ObjectUpsert { config } = &mut node.kind {
                *config = next;
            }
        });
    };
    let mut p1 = patch;
    let mut p2 = patch;
    let mut p3 = patch;
    let mut p4 = patch;
    let mut p5 = patch;
    let (b1, b2, b3, b4, b5) = (
        base.clone(),
        base.clone(),
        base.clone(),
        base.clone(),
        base.clone(),
    );
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-object-upsert-help")} }
            label { class: FIELD_LABEL, {t!("flows-ontology-type")} }
            select {
                class: SELECT,
                "data-testid": "object-upsert-type",
                disabled: !can_write,
                onchange: move |e| {
                    p1(ObjectUpsertConfig {
                        object_type: e.value(),
                        key: String::new(),
                        ..b1.clone()
                    });
                },
                option { value: "", selected: initial.object_type.is_empty(), "—" }
                for (k, label) in choices {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.object_type,
                        "{label}"
                    }
                }
            }
            label { class: FIELD_LABEL, {t!("flows-object-upsert-key")} }
            select {
                class: SELECT,
                disabled: !can_write,
                onchange: move |e| {
                    p2(ObjectUpsertConfig {
                        key: e.value(),
                        ..b2.clone()
                    });
                },
                option { value: "", selected: initial.key.is_empty(), "—" }
                option { value: "id", selected: initial.key == "id",
                    {t!("flows-object-upsert-key-id")}
                }
                for k in keys {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.key,
                        "{k}"
                    }
                }
                option { value: EXTERNAL_KEY_PREFIX, selected: is_external,
                    {t!("flows-object-upsert-key-external")}
                }
                for (k, label) in linked {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.key,
                        {t!("flows-object-upsert-key-linked", link : label)}
                    }
                }
            }
            if let Some(system) = external {
                label { class: FIELD_LABEL, {t!("flows-object-upsert-system")} }
                input {
                    class: SELECT,
                    "data-testid": "object-upsert-system",
                    disabled: !can_write,
                    value: "{system}",
                    onchange: move |e| {
                        p4(ObjectUpsertConfig {
                            key: format!("{EXTERNAL_KEY_PREFIX}{}", e.value().trim()),
                            ..b4.clone()
                        });
                    },
                }
            }
            for k in phones {
                div { key: "{k}",
                    label { class: FIELD_LABEL,
                        {t!("flows-object-upsert-phone-country", property : k.clone())}
                    }
                    input {
                        class: SELECT,
                        maxlength: 2,
                        placeholder: "FR",
                        "data-testid": "object-upsert-phone-{k}",
                        disabled: !can_write,
                        value: "{initial.phone_countries.get(&k).cloned().unwrap_or_default()}",
                        onchange: {
                            let (k, b5) = (k.clone(), b5.clone());
                            move |e: FormEvent| {
                                let mut next = b5.clone();
                                match e.value().trim().to_uppercase() {
                                    c if c.is_empty() => next.phone_countries.remove(&k),
                                    c => next.phone_countries.insert(k.clone(), c),
                                };
                                p5(next);
                            }
                        },
                    }
                }
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    disabled: !can_write,
                    checked: initial.skip_existing,
                    onchange: move |e| {
                        patch(ObjectUpsertConfig {
                            skip_existing: e.checked(),
                            ..base.clone()
                        });
                    },
                }
                {t!("flows-object-upsert-skip-existing")}
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    disabled: !can_write,
                    checked: initial.propose,
                    onchange: move |e| {
                        p3(ObjectUpsertConfig {
                            propose: e.checked(),
                            ..b3.clone()
                        });
                    },
                }
                {t!("flows-object-upsert-propose")}
            }
        }
    }
}

#[component]
pub(super) fn IdentityMatchForm(
    mut cx: EditorCx,
    initial: IdentityMatchConfig,
    can_write: bool,
) -> Element {
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let mut all = types.read().clone().unwrap_or_default();
    // Only a type that declares clues gives anything to compare.
    all.retain(|t| !t.def.clues.is_empty());
    let choices = type_choices(&all, false);
    let base = initial.clone();
    let mut patch = move |next: IdentityMatchConfig| {
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::IdentityMatch { config } = &mut node.kind {
                *config = next;
            }
        });
    };
    let mut p1 = patch;
    let b1 = base.clone();
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-identity-match-help")} }
            label { class: FIELD_LABEL, {t!("flows-ontology-type")} }
            select {
                class: SELECT,
                "data-testid": "identity-match-type",
                disabled: !can_write,
                onchange: move |e| {
                    p1(IdentityMatchConfig {
                        object_type: e.value(),
                        ..b1.clone()
                    });
                },
                option { value: "", selected: initial.object_type.is_empty(), "—" }
                for (k, label) in choices {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.object_type,
                        "{label}"
                    }
                }
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    "data-testid": "identity-match-automatic",
                    disabled: !can_write,
                    checked: initial.automatic,
                    onchange: move |e| {
                        patch(IdentityMatchConfig {
                            automatic: e.checked(),
                            ..base.clone()
                        });
                    },
                }
                {t!("flows-identity-match-automatic")}
            }
        }
    }
}

#[component]
pub(super) fn CaseDetectionForm(
    mut cx: EditorCx,
    initial: CaseDetectionConfig,
    can_write: bool,
) -> Element {
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let all = types.read().clone().unwrap_or_default();
    let choices = type_choices(&all, true);
    let keys: Vec<String> = all
        .iter()
        .find(|t| t.def.key == initial.object_type)
        .map(|t| {
            let unique = t.def.properties.iter().filter(|p| p.unique);
            unique.map(|p| p.key.clone()).collect()
        })
        .unwrap_or_default();
    let external = initial
        .key
        .strip_prefix(EXTERNAL_KEY_PREFIX)
        .map(str::to_string);
    let is_external = external.is_some();
    let mut patch = move |f: Box<dyn FnOnce(&mut CaseDetectionConfig)>| {
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::CaseDetection { config } = &mut node.kind {
                f(config);
            }
        });
    };
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-case-detection-help")} }
            label { class: FIELD_LABEL, {t!("flows-ontology-type")} }
            select {
                class: SELECT,
                "data-testid": "case-detection-type",
                disabled: !can_write,
                onchange: move |e| {
                    let v = e.value();
                    patch(
                        Box::new(move |c| {
                            c.object_type = v;
                            c.key = String::new();
                        }),
                    );
                },
                option { value: "", selected: initial.object_type.is_empty(), "—" }
                for (k, label) in choices {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.object_type,
                        "{label}"
                    }
                }
            }
            label { class: FIELD_LABEL, {t!("flows-case-detection-key")} }
            select {
                class: SELECT,
                "data-testid": "case-detection-key",
                disabled: !can_write,
                onchange: move |e| {
                    let v = e.value();
                    patch(Box::new(move |c| c.key = v));
                },
                option { value: "", selected: initial.key.is_empty(), "—" }
                for k in keys {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.key,
                        "{k}"
                    }
                }
                option { value: EXTERNAL_KEY_PREFIX, selected: is_external,
                    {t!("flows-object-upsert-key-external")}
                }
            }
            if let Some(system) = external {
                label { class: FIELD_LABEL, {t!("flows-object-upsert-system")} }
                input {
                    class: SELECT,
                    "data-testid": "case-detection-system",
                    disabled: !can_write,
                    value: "{system}",
                    onchange: move |e| {
                        let v = format!("{EXTERNAL_KEY_PREFIX}{}", e.value().trim());
                        patch(Box::new(move |c| c.key = v));
                    },
                }
            }
            label { class: FIELD_LABEL, {t!("flows-case-detection-label")} }
            input {
                class: SELECT,
                "data-testid": "case-detection-label",
                disabled: !can_write,
                maxlength: "{DETECTION_LABEL_MAX}",
                placeholder: t!("flows-case-detection-label-placeholder"),
                value: "{initial.label}",
                onchange: move |e| {
                    let v = e.value().trim().to_string();
                    patch(Box::new(move |c| c.label = v));
                },
            }
        }
    }
}

#[component]
pub(super) fn LinkUpsertForm(
    mut cx: EditorCx,
    initial: LinkUpsertConfig,
    can_write: bool,
) -> Element {
    let links = use_resource(|| async { api::ontology::link_types().await.unwrap_or_default() });
    let all = links.read().clone().unwrap_or_default();
    let base = initial.clone();
    let mut patch = move |next: LinkUpsertConfig| {
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::LinkUpsert { config } = &mut node.kind {
                *config = next;
            }
        });
    };
    let mut p1 = patch;
    let b1 = base.clone();
    let mut p2 = patch;
    let b2 = base.clone();
    let mut p3 = patch;
    let b3 = base.clone();
    let mut p4 = patch;
    let b4 = base.clone();
    let mut p5 = patch;
    let b5 = base.clone();
    let mut p6 = patch;
    let b6 = base.clone();
    let mut p7 = patch;
    let b7 = base.clone();
    // Empty: the end is named by its object id.
    let end_key = |system: String| {
        let system = system.trim();
        if system.is_empty() {
            String::new()
        } else {
            format!("{EXTERNAL_KEY_PREFIX}{system}")
        }
    };
    let source_system = initial
        .source_key
        .strip_prefix(EXTERNAL_KEY_PREFIX)
        .unwrap_or("")
        .to_string();
    let target_system = initial
        .target_key
        .strip_prefix(EXTERNAL_KEY_PREFIX)
        .unwrap_or("")
        .to_string();
    let link_system = initial
        .link_key
        .strip_prefix(EXTERNAL_KEY_PREFIX)
        .unwrap_or("")
        .to_string();
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-link-upsert-help")} }
            label { class: FIELD_LABEL, {t!("flows-link-upsert-type")} }
            select {
                class: SELECT,
                "data-testid": "link-upsert-type",
                disabled: !can_write,
                onchange: move |e| {
                    p1(LinkUpsertConfig {
                        link_type: e.value(),
                        ..b1.clone()
                    });
                },
                option { value: "", selected: initial.link_type.is_empty(), "—" }
                for l in all {
                    option {
                        key: "{l.def.key}",
                        value: "{l.def.key}",
                        selected: l.def.key == initial.link_type,
                        {crate::components::ontology::link_label(Some(&l.def), &l.def.key, false)}
                    }
                }
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    disabled: !can_write,
                    checked: initial.close,
                    onchange: move |e| {
                        patch(LinkUpsertConfig {
                            close: e.checked(),
                            ..base.clone()
                        });
                    },
                }
                {t!("flows-link-upsert-close")}
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    disabled: !can_write || initial.close,
                    checked: initial.skip_closed,
                    onchange: move |e| {
                        p2(LinkUpsertConfig {
                            skip_closed: e.checked(),
                            ..b2.clone()
                        });
                    },
                }
                {t!("flows-link-upsert-skip-closed")}
            }
            label { class: "flex items-center gap-2 text-sm text-gray-700",
                input {
                    r#type: "checkbox",
                    disabled: !can_write || initial.close,
                    checked: initial.propose,
                    onchange: move |e| {
                        p3(LinkUpsertConfig {
                            propose: e.checked(),
                            ..b3.clone()
                        });
                    },
                }
                {t!("flows-link-upsert-propose")}
            }
            label { class: FIELD_LABEL, {t!("flows-link-upsert-source-system")} }
            input {
                class: SELECT,
                "data-testid": "link-upsert-source-system",
                disabled: !can_write,
                value: "{source_system}",
                onchange: move |e| {
                    p5(LinkUpsertConfig {
                        source_key: end_key(e.value()),
                        ..b5.clone()
                    });
                },
            }
            label { class: FIELD_LABEL, {t!("flows-link-upsert-target-system")} }
            input {
                class: SELECT,
                "data-testid": "link-upsert-target-system",
                disabled: !can_write,
                value: "{target_system}",
                onchange: move |e| {
                    p6(LinkUpsertConfig {
                        target_key: end_key(e.value()),
                        ..b6.clone()
                    });
                },
            }
            label { class: FIELD_LABEL, {t!("flows-link-upsert-link-system")} }
            input {
                class: SELECT,
                "data-testid": "link-upsert-link-system",
                disabled: !can_write || initial.propose,
                value: "{link_system}",
                onchange: move |e| {
                    p7(LinkUpsertConfig {
                        link_key: end_key(e.value()),
                        ..b7.clone()
                    });
                },
            }
            label { class: FIELD_LABEL, {t!("flows-link-upsert-keep-best")} }
            input {
                class: SELECT,
                "data-testid": "link-upsert-keep-best",
                disabled: !can_write || initial.close,
                value: "{initial.keep_best}",
                onchange: move |e| {
                    p4(LinkUpsertConfig {
                        keep_best: e.value().trim().to_string(),
                        ..b4.clone()
                    });
                },
            }
        }
    }
}

/// The outbox consumer a read or ack node uses (ontology.md D1061); the page size of a read.
#[component]
pub(super) fn OutboxForm(
    mut cx: EditorCx,
    initial: OutboxNodeConfig,
    can_write: bool,
    read: bool,
) -> Element {
    let consumers =
        use_resource(|| async { api::ontology::outbox_consumers().await.unwrap_or_default() });
    let keys: Vec<String> = consumers
        .read()
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.key)
        .collect();
    let mut save = move |f: Box<dyn FnOnce(&mut OutboxNodeConfig)>| {
        patch_selected(&mut cx, move |node: &mut FlowNode| {
            if let FlowNodeKind::OntologyOutboxRead { config }
            | FlowNodeKind::OntologyOutboxAck { config } = &mut node.kind
            {
                f(config);
            }
        });
    };
    let help = if read {
        t!("flows-outbox-read-help")
    } else {
        t!("flows-outbox-ack-help")
    };
    let limit = initial.limit.map(|l| l.to_string()).unwrap_or_default();
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {help} }
            label { class: FIELD_LABEL, {t!("flows-outbox-consumer")} }
            select {
                class: SELECT,
                "data-testid": "outbox-consumer",
                disabled: !can_write,
                onchange: move |e| {
                    let v = e.value();
                    save(Box::new(move |c| c.consumer = v));
                },
                option { value: "", selected: initial.consumer.is_empty(), "—" }
                for k in keys {
                    option {
                        key: "{k}",
                        value: "{k}",
                        selected: k == initial.consumer,
                        "{k}"
                    }
                }
            }
            if read {
                label { class: FIELD_LABEL, {t!("flows-outbox-limit")} }
                input {
                    class: crate::components::ui::INPUT,
                    r#type: "number",
                    min: "1",
                    max: "1000",
                    placeholder: "500",
                    "data-testid": "outbox-limit",
                    disabled: !can_write,
                    value: "{limit}",
                    onchange: move |e| {
                        let v = e.value().trim().parse::<u32>().ok();
                        save(Box::new(move |c| c.limit = v));
                    },
                }
            }
        }
    }
}
