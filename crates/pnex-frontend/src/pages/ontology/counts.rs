//! How many objects of the query hold each value of a property, as bars that filter it
//! (ontology-evolution.md D1441).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::aggregate::{AggregateQuery, GroupKey, Metric, MetricOp};
use pnex_core::ontology::api::{FilterOp, OntologyQuery, PropertyFilter};
use pnex_core::ontology::{PropertyDef, PropertyKind};
use serde_json::Value;

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::ontology::property_input::prop_label;
use crate::components::ontology::value_label;
use crate::components::ui::{BTN_GHOST, FIELD_ERROR, INPUT};

/// Values shown; the others are summed in one line.
const SHOWN: u32 = 12;
const COUNT: &str = "n";

/// One plain value per object: a place, a period or an amount has no bar of its own.
fn countable(kind: &PropertyKind) -> bool {
    matches!(
        kind,
        PropertyKind::Text { .. }
            | PropertyKind::Number { .. }
            | PropertyKind::Bool
            | PropertyKind::Date
            | PropertyKind::DateTime
            | PropertyKind::Enum { .. }
            | PropertyKind::Url
    )
}

/// The filter that keeps (or leaves out) the objects holding `value`, `None` = no value.
fn filter_on(key: &str, value: Option<&str>, keep: bool) -> PropertyFilter {
    let op = match (value.is_some(), keep) {
        (true, true) => FilterOp::Eq,
        (true, false) => FilterOp::Ne,
        (false, true) => FilterOp::Missing,
        (false, false) => FilterOp::Exists,
    };
    PropertyFilter {
        key: key.to_string(),
        op,
        value: value.map_or(Value::Null, |v| Value::String(v.to_string())),
    }
}

#[component]
pub(super) fn ValueCounts(
    /// The query as run by the list.
    query: OntologyQuery,
    /// Properties its rows may hold.
    props: Vec<PropertyDef>,
    on_filter: EventHandler<PropertyFilter>,
) -> Element {
    let mut picked = use_signal(String::new);
    // Another type: the property may not exist there.
    let property = props.iter().find(|p| p.key == picked()).cloned();
    let key = property.as_ref().map(|p| p.key.clone());
    let counts = use_resource(use_reactive((&query, &key), |(query, key)| async move {
        let request = AggregateQuery {
            query,
            group_by: vec![GroupKey {
                property: Some(key?),
                ..Default::default()
            }],
            metrics: vec![Metric {
                key: COUNT.into(),
                op: Some(MetricOp::Count),
                property: None,
                weight: None,
                filter: None,
                ratio: Vec::new(),
                percent: false,
            }],
            limit: Some(SHOWN),
        };
        Some(api::ontology::aggregate(&request).await)
    }));
    let count = |values: &std::collections::BTreeMap<String, _>| {
        let v: Option<&pnex_core::ontology::aggregate::AggregateValue> = values.get(COUNT);
        v.and_then(|v| v.value).unwrap_or_default()
    };
    let (mut rows, mut others, mut failed) = (Vec::new(), 0.0, None);
    match (&*counts.read(), &property) {
        (Some(Some(Ok(r))), Some(p)) => {
            others = r.others.as_ref().map_or(0.0, |g| count(&g.values));
            rows = r
                .groups
                .iter()
                .map(|g| {
                    let value = g.key.first().cloned().flatten();
                    let label = match &value {
                        Some(v) if matches!(p.kind, PropertyKind::Enum { .. }) => value_label(p, v),
                        Some(v) => v.clone(),
                        None => t!("onto-count-none").to_string(),
                    };
                    (value, label, count(&g.values))
                })
                .collect();
        }
        (Some(Some(Err(e))), _) => failed = Some(localize(e)),
        _ => {}
    }
    let most = rows.iter().map(|r| r.2).fold(1.0, f64::max);
    rsx! {
        section { class: "mb-4 space-y-2", aria_label: t!("onto-count-by"),
            select {
                class: "{INPUT} max-w-[16rem]",
                "data-testid": "onto-count-by",
                aria_label: t!("onto-count-by"),
                onchange: move |e| picked.set(e.value()),
                option { value: "", selected: key.is_none(), {t!("onto-count-by")} }
                for p in props.iter().filter(|p| countable(&p.kind)) {
                    option {
                        key: "{p.key}",
                        value: "{p.key}",
                        selected: key.as_deref() == Some(p.key.as_str()),
                        {prop_label(p)}
                    }
                }
            }
            if let Some(e) = failed {
                p { class: FIELD_ERROR, role: "alert", "{e}" }
            }
            if let Some(key) = key.clone() {
                ul { class: "max-w-2xl space-y-1",
                    for (value, label, n) in rows {
                        ValueBar {
                            key: "{value:?}",
                            label,
                            count: n,
                            share: n / most,
                            on_pick: {
                                let key = key.clone();
                                move |keep: bool| on_filter.call(filter_on(&key, value.as_deref(), keep))
                            },
                        }
                    }
                }
                if others > 0.0 {
                    p { class: "text-xs text-slate", {t!("onto-count-others", n : others)} }
                }
            }
        }
    }
}

#[component]
fn ValueBar(label: String, count: f64, share: f64, on_pick: EventHandler<bool>) -> Element {
    let width = (share * 100.0).clamp(1.0, 100.0);
    rsx! {
        li { class: "grid grid-cols-[minmax(0,10rem)_minmax(0,1fr)_auto] items-center gap-3 text-sm",
            span { class: "truncate text-ink", title: "{label}", "{label}" }
            div { class: "flex min-w-0 items-center gap-2",
                div {
                    class: "h-3 rounded-sm bg-signal",
                    style: "width: {width}%",
                    aria_hidden: "true",
                }
                span { class: "tabular-nums text-slate", "{count}" }
            }
            div { class: "flex gap-1",
                button {
                    r#type: "button",
                    class: BTN_GHOST,
                    aria_label: t!("onto-count-keep-value", value : label.clone()),
                    onclick: move |_| on_pick.call(true),
                    {t!("onto-count-keep")}
                }
                button {
                    r#type: "button",
                    class: BTN_GHOST,
                    aria_label: t!("onto-count-exclude-value", value : label.clone()),
                    onclick: move |_| on_pick.call(false),
                    {t!("onto-count-exclude")}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_keeps_or_leaves_out_its_value() {
        let op = |value, keep| filter_on("status", value, keep).op;
        assert_eq!(op(Some("open"), true), FilterOp::Eq);
        assert_eq!(op(Some("open"), false), FilterOp::Ne);
        assert_eq!(op(None, true), FilterOp::Missing);
        assert_eq!(op(None, false), FilterOp::Exists);
        assert_eq!(filter_on("status", Some("open"), true).value, "open");
    }
}
