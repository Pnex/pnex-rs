//! The filters of a dashboard (viz.md D1186): one value each, read by the charts bound to
//! them, typed in the bar or set by a click on a mark.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::named_query::NamedParam;
use serde_json::{Map, Value};

use crate::components::icons;
use crate::components::named_request::{raw, typed, ValueField};

#[derive(Clone, Copy, PartialEq)]
pub struct DashFilters {
    declared: Memo<Vec<NamedParam>>,
    /// What the reader set; null = emptied, a default included.
    chosen: Signal<Map<String, Value>>,
}

/// Gives the widgets below the filters their dashboard declares.
pub fn use_filters(declared: impl FnMut() -> Vec<NamedParam> + 'static) -> DashFilters {
    let declared = use_memo(declared);
    use_context_provider(|| DashFilters {
        declared,
        chosen: Signal::new(Map::new()),
    })
}

/// The value of each filter that has one.
fn effective(declared: &[NamedParam], chosen: &Map<String, Value>) -> Map<String, Value> {
    declared
        .iter()
        .filter_map(|p| {
            let v = chosen.get(&p.name).or(p.default.as_ref())?;
            (!v.is_null()).then(|| (p.name.clone(), v.clone()))
        })
        .collect()
}

impl DashFilters {
    pub fn values(&self) -> Map<String, Value> {
        effective(&self.declared.read(), &self.chosen.read())
    }

    pub fn has(&self, name: &str) -> bool {
        self.declared.read().iter().any(|p| p.name == name)
    }

    /// A click on a mark. A filter the dashboard does not declare is left alone.
    pub fn set(&mut self, name: &str, value: Value) {
        if self.has(name) && !value.is_null() {
            self.chosen.write().insert(name.to_string(), value);
        }
    }
}

#[component]
pub fn FilterBar(filters: DashFilters) -> Element {
    let mut chosen = filters.chosen;
    let declared = filters.declared.read().clone();
    if declared.is_empty() {
        return rsx! {};
    }
    let values = filters.values();
    let active: Vec<(String, String)> = chosen
        .read()
        .iter()
        .filter(|(k, _)| filters.has(k))
        .map(|(k, v)| (k.clone(), raw(v)))
        .collect();
    rsx! {
        div { class: "mb-4 space-y-2", "data-testid": "dashboard-filters",
            div { class: "grid gap-3 sm:grid-cols-2 lg:grid-cols-4",
                for p in declared.iter().cloned() {
                    ValueField {
                        key: "{p.name}",
                        value: values.get(&p.name).map(raw).unwrap_or_default(),
                        fixed_only: true,
                        // A filter may stay empty.
                        param: NamedParam {
                            optional: true,
                            ..p.clone()
                        },
                        on_change: move |text: String| {
                            let v = typed(p.kind, &text).unwrap_or(Value::Null);
                            chosen.write().insert(p.name.clone(), v);
                        },
                    }
                }
            }
            if !active.is_empty() {
                div { class: "flex flex-wrap gap-2",
                    for (name, value) in active {
                        button {
                            key: "{name}",
                            r#type: "button",
                            class: "inline-flex min-h-8 items-center gap-1 rounded-md border border-line-strong px-2 text-sm text-ink hover:bg-mist",
                            "data-testid": "filter-chip-{name}",
                            aria_label: t!("chart-filter-clear", name : name.clone()),
                            title: t!("chart-filter-clear", name : name.clone()),
                            onclick: move |_| {
                                chosen.write().remove(&name);
                            },
                            span { class: "wrap-anywhere",
                                "{name}: "
                                if value.is_empty() {
                                    "—"
                                } else {
                                    "{value}"
                                }
                            }
                            icons::X { class: "h-4 w-4 shrink-0" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_default_gives_way_to_the_reader() {
        let declared: Vec<NamedParam> = serde_json::from_value(json!([
            { "name": "since", "type": "date", "default": "2026-01-01" },
            { "name": "region", "type": "text" },
        ]))
        .unwrap();
        let with = |chosen: Value| Value::Object(effective(&declared, chosen.as_object().unwrap()));
        assert_eq!(with(json!({})), json!({ "since": "2026-01-01" }));
        assert_eq!(
            with(json!({ "since": null, "region": "North" })),
            json!({ "region": "North" })
        );
    }
}
