//! Body of the `chart` dashboard widget (viz.md D1184): the current version of the chart
//! it names, over the rows its query or its live source gives to the reader.

use std::collections::BTreeMap;
use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::chart::{parse, ChartRead};
use pnex_core::ontology::aggregate::{bind_object, AggregateGroup, AggregateResult, ObjectsSource};
use pnex_core::ontology::api::ObjectTypeView;
use pnex_core::{SeriesBinding, SourceRef, TelemetryPoint, Widget};
use serde_json::{json, Map, Value};

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::dashboard_filters::DashFilters;
use crate::components::dashboard_live::fetch_live_values;
use crate::components::echart::EChart;
use crate::components::objects_widget::{group_label, read as read_objects, single, POLL_SECS};
use crate::util::sleep;

/// A query is read again after 60 s at the soonest (D1182), 5 min without `refresh_s`.
const REFRESH: u32 = 300;
/// A series or a memory value: the default timer of a dashboard (D31).
const LIVE_REFRESH: u32 = 15;

/// The object a type dashboard shows (D187), and the sensor of each of its series.
#[derive(Clone, Copy)]
pub struct ShownObject {
    pub id: Signal<String>,
    pub bindings: Resource<Vec<SeriesBinding>>,
}

#[derive(Clone, PartialEq)]
struct Drawn {
    option: Value,
    rows: Vec<Value>,
    /// Delay before the next read.
    wait: u32,
    /// Column of the clicked mark to the filter it sets (D1186).
    emits: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq)]
enum Shown {
    Drawn(Drawn),
    /// Another renderer.
    Unsupported,
    /// The reason, and the delay before the next read.
    Failed(String, u32),
}

/// The filters a chart waits for are the ones its parameters name; those it sets itself
/// do not filter it.
async fn read(
    key: String,
    mut filters: Map<String, Value>,
    missing: impl Fn(&str) -> bool,
    (object, bindings): (String, Vec<SeriesBinding>),
) -> Shown {
    let chart = match api::charts::get(&key).await {
        Ok(c) => c,
        Err(e) => return Shown::Failed(localize(&e), REFRESH),
    };
    let Ok(doc) = parse(&chart.document) else {
        return Shown::Failed(t!("err-chart-invalid").to_string(), REFRESH);
    };
    let Some(option) = doc.spec.echarts.map(Value::Object) else {
        return Shown::Unsupported;
    };
    let emits = doc.spec.emits;
    if let Some(mut source) = doc.spec.data.source {
        source.bind_series(&bindings);
        let query = source.objects.as_mut().and_then(|o| o.query.as_mut());
        if let (Some(q), false) = (query, object.is_empty()) {
            bind_object(q, &object);
        }
        return read_source(option, source, emits).await;
    }
    if let Some(name) = doc.spec.data.filters().find(|n| missing(n)) {
        let why = t!("chart-filter-missing", name: name.to_string());
        return Shown::Failed(why.to_string(), REFRESH);
    }
    filters.retain(|name, _| !emits.values().any(|f| f == name));
    match api::charts::query(&key, &ChartRead { filters }).await {
        Ok(found) => Shown::Drawn(Drawn {
            option,
            rows: found.rows,
            wait: doc.spec.data.refresh_s.unwrap_or(REFRESH),
            emits,
        }),
        Err(e) => Shown::Failed(localize(&e), REFRESH),
    }
}

async fn read_source(option: Value, source: SourceRef, emits: BTreeMap<String, String>) -> Shown {
    if let Some(o) = &source.objects {
        let wait = POLL_SECS as u32;
        let types = api::ontology::types().await.unwrap_or_default();
        return match read_objects(o, None).await {
            Ok(found) => Shown::Drawn(Drawn {
                option,
                rows: object_rows(o, &found, &types),
                wait,
                emits,
            }),
            Err(e) => Shown::Failed(localize(&e), wait),
        };
    }
    // No object picked yet, or a property of it without a sensor.
    if source.metric.is_empty() && source.memory.is_none() {
        return Shown::Drawn(Drawn {
            option,
            rows: Vec::new(),
            wait: LIVE_REFRESH,
            emits,
        });
    }
    let key = source.series_key();
    match fetch_live_values(vec![source]).await.remove(&key).flatten() {
        Some(points) => Shown::Drawn(Drawn {
            option,
            rows: point_rows(&points),
            wait: LIVE_REFRESH,
            emits,
        }),
        None => Shown::Failed(t!("chart-source-unavailable").to_string(), LIVE_REFRESH),
    }
}

/// `time` in milliseconds, what a time axis of ECharts reads, and `value`.
fn point_rows(points: &[TelemetryPoint]) -> Vec<Value> {
    points
        .iter()
        .map(|p| json!({ "time": p.ts * 1000.0, "value": p.value }))
        .collect()
}

/// One column per group, named by its property (`group` for an object reached by a link),
/// then one per metric. An amount in several currencies has no single number: null.
fn object_rows(o: &ObjectsSource, found: &AggregateResult, types: &[ObjectTypeView]) -> Vec<Value> {
    let (type_key, history) = match &o.transitions {
        Some(t) => (Some(t.type_key.as_str()), Some(t.property.as_str())),
        None => (o.query.as_ref().and_then(|q| q.type_key.as_deref()), None),
    };
    let row = |g: &AggregateGroup, others: bool| {
        let mut row = Map::new();
        for (i, key) in g.key.iter().enumerate() {
            let property = history.or_else(|| o.group_by.get(i)?.property.as_deref());
            let one = AggregateGroup {
                key: vec![key.clone()],
                labels: vec![g.labels.get(i).cloned().flatten()],
                ..Default::default()
            };
            let label = if others {
                t!("objects-others").to_string()
            } else {
                group_label(&one, types, type_key, property)
            };
            row.insert(property.unwrap_or("group").to_string(), label.into());
        }
        for (metric, v) in &g.values {
            row.insert(metric.clone(), json!(single(v)));
        }
        Value::Object(row)
    };
    found
        .groups
        .iter()
        .map(|g| row(g, false))
        .chain(found.others.iter().map(|g| row(g, true)))
        .collect()
}

#[component]
pub fn ChartBody(widget: Widget) -> Element {
    let mut key = use_signal(String::new);
    // Props are not tracked by the resource: an edit in the inspector reads again.
    let named = widget.options.chart.clone().unwrap_or_default();
    if *key.peek() != named {
        key.set(named);
    }
    let filters = try_use_context::<DashFilters>();
    let object = try_use_context::<ShownObject>();
    let mut tick = use_signal(|| 0u32);
    let shown = use_resource(move || {
        let key = key();
        let _ = tick();
        let values = filters.map(|f| f.values()).unwrap_or_default();
        let object = object
            .map(|o| (o.id.cloned(), o.bindings.cloned().unwrap_or_default()))
            .unwrap_or_default();
        async move {
            if key.is_empty() {
                return None;
            }
            // A value being typed: only the last one is read, a new run drops this one.
            if !values.is_empty() {
                sleep(Duration::from_millis(300)).await;
            }
            let missing = |name: &str| !filters.is_some_and(|f| f.has(name));
            Some(read(key, values, missing, object).await)
        }
    });
    // The next read is armed by the end of the one before.
    use_effect(move || {
        let Some(done) = shown.read().clone() else {
            return;
        };
        let wait = match done {
            Some(Shown::Drawn(Drawn { wait, .. }) | Shown::Failed(_, wait)) => wait,
            _ => return,
        };
        let armed = *tick.peek();
        spawn(async move {
            sleep(Duration::from_secs(wait.into())).await;
            if *tick.peek() == armed {
                tick += 1;
            }
        });
    });
    let text = "p-3 text-xs text-slate";
    rsx! {
        div { class: "min-h-0 flex-1", "data-testid": "chart-widget",
            match shown.read().clone() {
                None => rsx! {},
                Some(None) => rsx! {
                    p { class: text, {t!("chart-not-configured")} }
                },
                Some(Some(Shown::Unsupported)) => rsx! {
                    p { class: text, {t!("chart-not-supported")} }
                },
                Some(Some(Shown::Failed(why, _))) => rsx! {
                    p { class: text, role: "alert", "{why}" }
                },
                Some(Some(Shown::Drawn(d))) if d.rows.is_empty() => rsx! {
                    p { class: text, {t!("chart-empty")} }
                },
                Some(Some(Shown::Drawn(d))) => rsx! {
                    EChart {
                        option: d.option,
                        rows: d.rows,
                        on_pick: move |row: Value| {
                            let Some(mut filters) = filters else {
                                return;
                            };
                            for (column, name) in &d.emits {
                                filters.set(name, row[column].clone());
                            }
                        },
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::ontology::aggregate::AggregateValue;

    #[test]
    fn a_point_is_a_row_in_milliseconds() {
        let rows = point_rows(&[TelemetryPoint {
            ts: 1.5,
            value: 20.0,
        }]);
        assert_eq!(rows, [json!({ "time": 1500.0, "value": 20.0 })]);
    }

    #[test]
    fn a_group_is_a_row_of_its_keys_and_metrics() {
        let o: ObjectsSource = serde_json::from_value(json!({
            "query": { "type_key": "deal" },
            "group_by": [{ "property": "stage" }, { "hops": [{ "link_type": "of" }] }],
            "metrics": [{ "key": "n", "op": "count" }, { "key": "amount", "op": "sum" }],
            "show": "n",
        }))
        .unwrap();
        let value = |v| AggregateValue {
            value: Some(v),
            ..Default::default()
        };
        let money = AggregateValue {
            by_currency: [("EUR".to_string(), 1.0), ("USD".to_string(), 2.0)].into(),
            ..Default::default()
        };
        let found = AggregateResult {
            groups: vec![AggregateGroup {
                key: vec![Some("won".into()), Some("42".into())],
                labels: vec![None, Some("Acme".into())],
                values: [("n".to_string(), value(3.0)), ("amount".to_string(), money)].into(),
            }],
            ..Default::default()
        };
        assert_eq!(
            object_rows(&o, &found, &[]),
            [json!({ "stage": "won", "group": "Acme", "n": 3.0, "amount": null })]
        );
    }
}
