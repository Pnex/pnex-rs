//! The detection rules on a stream (detection-rules.md D1472): what its events are, in the
//! words of the rules, and the Table of what they find. One form for an outpost and a webhook.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::detection::{DetectionLevel, StreamDetection, NAMINGS};

use crate::app::Route;
use crate::components::ontology::object_key::ObjectKeyFields;
use crate::components::ui::{FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT};

/// One pair per line. A line without `=` keeps an empty field, which the server refuses.
fn pairs(text: &str) -> BTreeMap<String, String> {
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines
        .map(|l| l.split_once('=').unwrap_or((l, "")))
        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
        .collect()
}

fn written(fields: &BTreeMap<String, String>) -> String {
    let lines: Vec<String> = fields.iter().map(|(a, b)| format!("{a} = {b}")).collect();
    lines.join("\n")
}

fn naming_label(n: &str) -> String {
    match n {
        "ecs_windows" => t!("detect-stream-ecs-windows").to_string(),
        "ecs_linux" => t!("detect-stream-ecs-linux").to_string(),
        "sysmon" => "Sysmon".into(),
        _ => "Fibratus".into(),
    }
}

pub fn level_label(l: DetectionLevel) -> String {
    match l {
        DetectionLevel::Critical => t!("detect-level-critical"),
        DetectionLevel::High => t!("detect-level-high"),
        DetectionLevel::Medium => t!("detect-level-medium"),
        DetectionLevel::Low => t!("detect-level-low"),
        DetectionLevel::Informational => t!("detect-level-informational"),
    }
    .to_string()
}

#[component]
pub fn DetectionFields(
    /// Prefix of the ids of the form.
    id: String,
    value: Option<StreamDetection>,
    /// Fields the rules read that no event carried.
    #[props(default)]
    unseen: Vec<String>,
    /// Id of the `datalist` of the Tables.
    tables: String,
    /// Names of the parts of an entity.
    by: Vec<String>,
    on_set: EventHandler<Option<StreamDetection>>,
) -> Element {
    // What was typed comes back when the box is ticked again.
    let mut left = use_signal(|| None::<StreamDetection>);
    let initial = value.as_ref().map(|d| written(&d.source.fields));
    let mut text = use_signal(|| initial.unwrap_or_default());
    let on = value.is_some();
    let d = value.clone().unwrap_or(StreamDetection {
        source: Default::default(),
        table: String::new(),
        cases: Default::default(),
    });
    let levels = DetectionLevel::ALL;
    let parts_of = if by.len() > 1 { by } else { Vec::new() };
    let (of_level, of_object, of_by) = (d.clone(), d.clone(), d.clone());
    let naming = d.source.naming.clone().unwrap_or_default();
    let wrong = pairs(&text())
        .iter()
        .any(|(a, b)| a.is_empty() || b.is_empty());
    let parts = [
        (
            "product",
            t!("detect-stream-product"),
            "windows",
            d.source.product.clone(),
        ),
        (
            "category",
            t!("detect-stream-category"),
            "process_creation",
            d.source.category.clone(),
        ),
        (
            "service",
            t!("detect-stream-service"),
            "security",
            d.source.service.clone(),
        ),
    ];
    let (of_table, of_naming, of_fields) = (d.clone(), d.clone(), d.clone());
    rsx! {
        div { class: "space-y-3",
            label { class: "flex items-start gap-2 text-sm text-ink",
                input {
                    id: "{id}-on",
                    r#type: "checkbox",
                    class: "mt-0.5",
                    checked: on,
                    onchange: move |e| {
                        if e.checked() {
                            on_set.call(Some(left().unwrap_or(d.clone())));
                        } else {
                            left.set(value.clone());
                            on_set.call(None);
                        }
                    },
                }
                span { {t!("detect-stream-on")} }
            }
            if on {
                p { class: FIELD_HELP,
                    {t!("detect-stream-help")}
                    " "
                    Link {
                        class: "underline",
                        new_tab: true,
                        to: Route::DetectionRules {
                            id: String::new(),
                        },
                        {t!("detect-stream-rules")}
                    }
                }
                div { class: "grid grid-cols-1 gap-3 sm:grid-cols-3",
                    for (part, label, example, now) in parts {
                        div { key: "{part}", class: "min-w-0",
                            label { class: FIELD_LABEL, r#for: "{id}-{part}", "{label}" }
                            input {
                                id: "{id}-{part}",
                                class: INPUT,
                                placeholder: "{example}",
                                value: now.unwrap_or_default(),
                                oninput: {
                                    let d = of_table.clone();
                                    move |e: FormEvent| {
                                        let typed = e.value().trim().to_string();
                                        let typed = (!typed.is_empty()).then_some(typed);
                                        let mut d = d.clone();
                                        match part {
                                            "product" => d.source.product = typed,
                                            "category" => d.source.category = typed,
                                            _ => d.source.service = typed,
                                        }
                                        on_set.call(Some(d));
                                    }
                                },
                            }
                        }
                    }
                }
                p { class: FIELD_HELP, {t!("detect-stream-source-help")} }
                div { class: "min-w-0",
                    label { class: FIELD_LABEL, r#for: "{id}-naming", {t!("detect-stream-naming")} }
                    select {
                        id: "{id}-naming",
                        class: INPUT,
                        onchange: move |e| {
                            let mut d = of_naming.clone();
                            d.source.naming = Some(e.value()).filter(|v| !v.is_empty());
                            on_set.call(Some(d));
                        },
                        option { value: "", selected: naming.is_empty(), {t!("detect-stream-same")} }
                        for n in NAMINGS {
                            option {
                                key: "{n}",
                                value: "{n}",
                                selected: n == naming,
                                {naming_label(n)}
                            }
                        }
                    }
                }
                div { class: "min-w-0",
                    label { class: FIELD_LABEL, r#for: "{id}-fields", {t!("detect-stream-fields")} }
                    textarea {
                        id: "{id}-fields",
                        class: "{INPUT} font-mono",
                        rows: "3",
                        spellcheck: "false",
                        placeholder: "EventID = event.code",
                        value: "{text}",
                        oninput: move |e| {
                            text.set(e.value());
                            let mut d = of_fields.clone();
                            d.source.fields = pairs(&e.value());
                            on_set.call(Some(d));
                        },
                    }
                    if wrong {
                        p { class: FIELD_ERROR, role: "alert", {t!("detect-stream-fields-wrong")} }
                    } else {
                        p { class: FIELD_HELP, {t!("detect-stream-fields-help")} }
                    }
                }
                if !unseen.is_empty() {
                    details { class: "text-sm text-ink",
                        summary { class: "cursor-pointer",
                            {t!("detect-stream-unseen", count : unseen.len())}
                        }
                        p { class: FIELD_HELP, {t!("detect-stream-unseen-help")} }
                        p { class: "mt-1 break-words font-mono text-xs", {unseen.join(", ")} }
                    }
                }
                div { class: "min-w-0",
                    label { class: FIELD_LABEL, r#for: "{id}-table", {t!("detect-stream-table")} }
                    input {
                        id: "{id}-table",
                        class: INPUT,
                        list: "{tables}",
                        value: "{of_table.table}",
                        oninput: {
                            let d = of_table.clone();
                            move |e: FormEvent| {
                                let table = e.value();
                                on_set
                                    .call(
                                        Some(StreamDetection {
                                            table,
                                            ..d.clone()
                                        }),
                                    );
                            }
                        },
                    }
                    p { class: FIELD_HELP, {t!("detect-stream-table-help")} }
                }
                div { class: "min-w-0",
                    label { class: FIELD_LABEL, r#for: "{id}-from", {t!("detect-stream-from")} }
                    select {
                        id: "{id}-from",
                        class: INPUT,
                        onchange: move |e| {
                            let mut d = of_level.clone();
                            d.cases.from = DetectionLevel::parse(&e.value());
                            on_set.call(Some(d));
                        },
                        for level in levels {
                            option {
                                key: "{level.as_str()}",
                                value: level.as_str(),
                                selected: d.cases.from == Some(level),
                                {level_label(level)}
                            }
                        }
                        option { value: "never", selected: d.cases.from.is_none(),
                            {t!("detect-stream-from-never")}
                        }
                    }
                    p { class: FIELD_HELP, {t!("detect-stream-from-help")} }
                }
                if d.cases.from.is_some() {
                    ObjectKeyFields {
                        id: "{id}-object",
                        object_type: d.cases.object_type.clone(),
                        object_key: d.cases.key.clone(),
                        key_label: t!("detect-stream-key").to_string(),
                        disabled: false,
                        on_set: move |(object_type, key)| {
                            let mut d = of_object.clone();
                            d.cases.object_type = object_type;
                            d.cases.key = key;
                            on_set.call(Some(d));
                        },
                    }
                    if !parts_of.is_empty() && !d.cases.object_type.is_empty() {
                        div { class: "min-w-0",
                            label { class: FIELD_LABEL, r#for: "{id}-by", {t!("detect-stream-by")} }
                            select {
                                id: "{id}-by",
                                class: INPUT,
                                onchange: move |e| {
                                    let mut d = of_by.clone();
                                    d.cases.by = e.value();
                                    on_set.call(Some(d));
                                },
                                for (n, part) in parts_of.into_iter().enumerate() {
                                    option {
                                        key: "{part}",
                                        value: "{part}",
                                        selected: part == d.cases.by || (n == 0 && d.cases.by.is_empty()),
                                        "{part}"
                                    }
                                }
                            }
                        }
                    }
                    p { class: FIELD_HELP, {t!("detect-stream-object-help")} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_are_read_as_they_are_written() {
        let read = pairs(" EventID = event.code \n\nUser=user.name\nImage");
        assert_eq!(read["EventID"], "event.code");
        assert_eq!(read["Image"], "", "left for the server to refuse");
        assert_eq!(pairs(&written(&read)), read);
    }
}
