//! A saved chart by its key, in a dashboard widget (viz.md D1184) or a notebook cell: its
//! current version, over the rows its query or its live source gives to the reader.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::aggregate::{
    AggregateBuckets, AggregateRequest, AggregateRow, AggregateWidgetOptions, RangeBuckets,
    SliceBuckets, WidgetBuckets, DEFAULT_TIMEZONE,
};
use pnex_core::apps::AppView;
use pnex_core::chart::{parse, ChartRead};
use pnex_core::ontology::aggregate::{bind_object, AggregateGroup, AggregateResult, ObjectsSource};
use pnex_core::ontology::api::ObjectTypeView;
use pnex_core::{SeriesBinding, SourceRef, TelemetryPoint};
use serde_json::{json, Map, Value};

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::app_widgets::AppRunCx;
use crate::components::dashboard_filters::DashFilters;
use crate::components::dashboard_live::fetch_live_values;
use crate::components::echart::EChart;
use crate::components::named_request::raw;
use crate::components::objects_widget::{group_label, read as read_objects, POLL_SECS};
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
    /// Nothing to draw nor to read again: another renderer, a variable still empty.
    Note(String),
    /// The reason, and the delay before the next read.
    Failed(String, u32),
}

/// The filters a chart waits for are the ones its parameters name; those it sets itself
/// do not filter it.
async fn read(
    key: String,
    draft: Option<String>,
    mut filters: Map<String, Value>,
    missing: impl Fn(&str) -> bool,
    (object, bindings): (String, Vec<SeriesBinding>),
    app: Option<(AppView, BTreeMap<String, String>)>,
) -> Shown {
    let chart = match api::charts::get(&key).await {
        Ok(c) => c,
        Err(e) => return Shown::Failed(localize(&e), REFRESH),
    };
    let Ok(doc) = parse(draft.as_ref().unwrap_or(&chart.document)) else {
        return Shown::Failed(t!("err-chart-invalid").to_string(), REFRESH);
    };
    // The server runs the query it saved, never the one being written.
    let asks = doc.spec.data.query.is_some();
    if asks
        && draft.is_some()
        && parse(&chart.document).map(|c| c.spec.data) != Ok(doc.spec.data.clone())
    {
        return Shown::Note(t!("chart-preview-save").to_string());
    }
    let Some(option) = doc.spec.echarts.map(Value::Object) else {
        return Shown::Note(t!("chart-not-supported").to_string());
    };
    let emits = doc.spec.emits;
    if let Some(mut source) = doc.spec.data.source {
        source.bind_series(&bindings);
        let query = source.objects.as_mut().and_then(|o| o.query.as_mut());
        if let (Some(q), false) = (query, object.is_empty()) {
            bind_object(q, &object);
        }
        if let Some(a) = doc.spec.data.aggregate {
            return read_slices(option, &source, &a, emits).await;
        }
        return read_source(option, source, emits, app).await;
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

async fn read_source(
    option: Value,
    source: SourceRef,
    emits: BTreeMap<String, String>,
    app: Option<(AppView, BTreeMap<String, String>)>,
) -> Shown {
    if let Some(o) = &source.objects {
        let wait = POLL_SECS as u32;
        let set = app.as_ref().and_then(|(a, _)| {
            let set = a.object_sets.get(o.object_set.as_deref()?)?;
            set.query.type_key.clone()
        });
        // Only the parameters of this source, filled from the variables. One left
        // empty is said, not sent (D508).
        let app = app.map(|(a, vars)| {
            let value = |v: &String| vars.get(v).filter(|x| !x.is_empty()).cloned();
            let given = o.params.iter();
            let params: BTreeMap<_, _> = given
                .filter_map(|(p, v)| Some((p.clone(), value(v)?)))
                .collect();
            (a.id, params)
        });
        if app.as_ref().is_some_and(|(_, p)| p.len() < o.params.len()) {
            return Shown::Note(t!("apps-filter-pending").to_string());
        }
        let types = api::ontology::types().await.unwrap_or_default();
        return match read_objects(o, app).await {
            Ok(found) => Shown::Drawn(Drawn {
                option,
                rows: object_rows(o, &found, &types, set.as_deref()),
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

/// Request of a series over `[now - window, now)`, `None` when it is not configured yet.
fn request_of(
    src: &SourceRef,
    opts: &AggregateWidgetOptions,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<AggregateRequest> {
    if src.metric.is_empty() {
        return None;
    }
    let from = (now - chrono::Duration::seconds(opts.window_secs()?)).to_rfc3339();
    let to = now.to_rfc3339();
    let buckets = match &opts.buckets {
        WidgetBuckets::Ranges { stream_id } => AggregateBuckets::Ranges(RangeBuckets {
            scope_kind: "stream".into(),
            scope_id: stream_id.clone(),
            from,
            to,
        }),
        WidgetBuckets::Slices { bounds, timezone } => AggregateBuckets::Slices(SliceBuckets {
            from,
            to,
            bounds: bounds.clone(),
            timezone: timezone.clone().unwrap_or_else(|| DEFAULT_TIMEZONE.into()),
        }),
    };
    Some(AggregateRequest {
        metric: src.metric.clone(),
        device_id: src.device_id.clone(),
        labels: src.labels.clone(),
        op: opts.op,
        buckets,
    })
}

/// `HH:MM–HH:MM` of a range row in local time (day shown over 7 days);
/// slice rows already carry their bounds.
fn span_text(row: &AggregateRow, with_day: bool) -> String {
    let local = |s: &str| {
        chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.with_timezone(&chrono::Local))
    };
    match (local(&row.start), local(&row.end)) {
        (Some(s), Some(e)) if with_day => {
            format!(
                "{} {}–{}",
                s.format("%d/%m"),
                s.format("%H:%M"),
                e.format("%H:%M")
            )
        }
        (Some(s), Some(e)) => format!("{}–{}", s.format("%H:%M"), e.format("%H:%M")),
        _ => format!("{}–{}", row.start, row.end),
    }
}

/// One row per time range or slice of the day (D182), read on the server.
async fn read_slices(
    option: Value,
    source: &SourceRef,
    asked: &AggregateWidgetOptions,
    emits: BTreeMap<String, String>,
) -> Shown {
    let wait = LIVE_REFRESH;
    let rows = match request_of(source, asked, chrono::Utc::now()) {
        // No object picked yet, or a property of it without a sensor.
        None => Vec::new(),
        Some(req) => match api::dashboards::aggregate(&req).await {
            Ok(found) if found.available => slice_rows(&found.rows, asked.window != "24h"),
            Ok(_) => return Shown::Failed(t!("chart-source-unavailable").to_string(), wait),
            Err(e) => return Shown::Failed(localize(&e), wait),
        },
    };
    Shown::Drawn(Drawn {
        option,
        rows,
        wait,
        emits,
    })
}

/// `label`, `span` in local time, `basis` (`planned` when the range did not happen yet)
/// and `value`.
fn slice_rows(rows: &[AggregateRow], with_day: bool) -> Vec<Value> {
    rows.iter()
        .map(|r| {
            json!({
                "label": r.label, "span": span_text(r, with_day),
                "basis": r.basis, "value": r.value,
            })
        })
        .collect()
}

/// `time` in milliseconds, what a time axis of ECharts reads, and `value`.
fn point_rows(points: &[TelemetryPoint]) -> Vec<Value> {
    points
        .iter()
        .map(|p| json!({ "time": p.ts * 1000.0, "value": p.value }))
        .collect()
}

/// Two columns per group, named by its property (`group` for an object reached by a link):
/// its label, then its stable key in `<name>_key`, what a click sets. Then one per metric. Amounts in several currencies are never added
/// up (D580): the group has one row per currency, in `currency` and in its label. A metric
/// without a currency is on the first one only, so that nothing counts twice.
fn object_rows(
    o: &ObjectsSource,
    found: &AggregateResult,
    types: &[ObjectTypeView],
    set_type: Option<&str>,
) -> Vec<Value> {
    let (type_key, history) = match &o.transitions {
        Some(t) => (Some(t.type_key.as_str()), Some(t.property.as_str())),
        None => {
            let asked = o.query.as_ref().and_then(|q| q.type_key.as_deref());
            (asked.or(set_type), None)
        }
    };
    let currencies = |g: &AggregateGroup| -> BTreeSet<String> {
        let all = g.values.values().flat_map(|v| v.by_currency.keys());
        all.cloned().collect()
    };
    let groups = || {
        let others = found.others.iter().map(|g| (g, true));
        found.groups.iter().map(|g| (g, false)).chain(others)
    };
    let several = groups()
        .flat_map(|(g, _)| currencies(g))
        .collect::<BTreeSet<_>>()
        .len()
        > 1;
    let row = |g: &AggregateGroup, others: bool, currency: Option<&str>, first: bool| {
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
            let label = match currency.filter(|_| several && i == 0) {
                Some(c) => format!("{label} · {c}"),
                None => label,
            };
            let name = property.unwrap_or("group");
            row.insert(name.to_string(), label.into());
            row.insert(format!("{name}_key"), json!(key));
        }
        for (metric, v) in &g.values {
            let share = o.metrics.iter().any(|m| &m.key == metric && m.percent);
            // A calculated share or average: one decimal is what a label can show.
            let shown = if v.by_currency.is_empty() {
                v.value
                    .filter(|_| first)
                    .map(|x| match share || history.is_some() {
                        true => (x * 10.0).round() / 10.0,
                        false => x,
                    })
            } else {
                let amount = currency.and_then(|c| v.by_currency.get(c));
                amount.map(|x| (x * 100.0).round() / 100.0)
            };
            row.insert(metric.clone(), json!(shown));
        }
        if let Some(c) = currency {
            row.insert("currency".into(), c.into());
        }
        Value::Object(row)
    };
    let mut rows = Vec::new();
    for (g, others) in groups() {
        let currencies = currencies(g);
        if currencies.is_empty() {
            rows.push(row(g, others, None, true));
        }
        for (i, c) in currencies.iter().enumerate() {
            rows.push(row(g, others, Some(c), i == 0));
        }
    }
    rows
}

/// A click sets a variable of the application, a second one clears it (D726).
fn pick(vars: &mut BTreeMap<String, String>, name: &str, value: &Value) {
    if value.is_null() {
        return;
    }
    let value = raw(value);
    if vars.get(name) == Some(&value) {
        vars.remove(name);
    } else {
        vars.insert(name.to_string(), value);
    }
}

#[component]
pub fn ChartBody(
    chart: String,
    /// A text to draw instead of the saved one, while it is written, and the version it
    /// started from: a save reads the rows again.
    #[props(default)]
    draft: Option<(Option<i32>, String)>,
) -> Element {
    let mut key = use_signal(String::new);
    let mut text = use_signal(|| draft.clone());
    if *text.peek() != draft {
        text.set(draft);
    }
    // Props are not tracked by the resource: an edit in the inspector reads again.
    if *key.peek() != chart {
        key.set(chart);
    }
    let filters = try_use_context::<DashFilters>();
    let object = try_use_context::<ShownObject>();
    let cx = try_use_context::<AppRunCx>();
    let mut tick = use_signal(|| 0u32);
    let shown = use_resource(move || {
        let (key, draft) = (key(), text().map(|(_, document)| document));
        let _ = tick();
        let values = filters.map(|f| f.values()).unwrap_or_default();
        let object = object
            .map(|o| (o.id.cloned(), o.bindings.cloned().unwrap_or_default()))
            .unwrap_or_default();
        let app = cx.map(|c| {
            let _ = (c.tick)();
            (c.app.cloned(), c.vars.cloned())
        });
        async move {
            if key.is_empty() {
                return None;
            }
            // A value being typed: only the last one is read, a new run drops this one.
            if !values.is_empty() || draft.is_some() {
                sleep(Duration::from_millis(300)).await;
            }
            // A preview has no filter: the query takes its defaults.
            let written = draft.is_some();
            let missing = |name: &str| !written && !filters.is_some_and(|f| f.has(name));
            Some(read(key, draft, values, missing, object, app).await)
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
    // What a click set before: the mark that stands for it shows as selected.
    let chosen = move |emits: &BTreeMap<String, String>| -> Map<String, Value> {
        let vars = cx.map(|c| c.vars.read().clone()).unwrap_or_default();
        let values = filters.map(|f| f.values()).unwrap_or_default();
        emits
            .iter()
            .filter_map(|(column, name)| {
                let var = vars.get(name).filter(|v| !v.is_empty());
                let value = var.map(|v| json!(v)).or(values.get(name).cloned())?;
                Some((column.clone(), value))
            })
            .collect()
    };
    let note = "p-3 text-xs text-slate";
    rsx! {
        div { class: "min-h-0 flex-1", "data-testid": "chart-widget",
            match shown.read().clone() {
                None => rsx! {
                    p { class: note, {t!("common-loading")} }
                },
                Some(None) => rsx! {
                    p { class: note, {t!("chart-not-configured")} }
                },
                Some(Some(Shown::Note(why))) => rsx! {
                    p { class: note, "{why}" }
                },
                Some(Some(Shown::Failed(why, _))) => rsx! {
                    p { class: note, role: "alert", "{why}" }
                },
                Some(Some(Shown::Drawn(d))) if d.rows.is_empty() => rsx! {
                    p { class: note, {t!("chart-empty")} }
                },
                Some(Some(Shown::Drawn(d))) => rsx! {
                    EChart {
                        option: d.option,
                        rows: d.rows,
                        name: key(),
                        on: chosen(&d.emits),
                        on_pick: move |row: Value| {
                            for (column, name) in &d.emits {
                                let value = &row[column];
                                if let Some(mut vars) = cx.map(|c| c.vars) {
                                    pick(&mut vars.write(), name, value);
                                } else if let Some(mut filters) = filters {
                                    filters.set(name, value.clone());
                                }
                            }
                        },
                    }
                },
            }
        }
    }
}

/// Which chart to draw, among those of the org.
#[component]
pub fn ChartSelect(
    id: String,
    current: String,
    disabled: bool,
    label: Option<String>,
    on_pick: EventHandler<String>,
) -> Element {
    let charts = use_resource(|| async { api::charts::list("", "").await.unwrap_or_default() });
    let all = charts.read().clone().unwrap_or_default();
    // A chart deleted since: the key still shows.
    let gone = !current.is_empty() && all.iter().all(|c| c.key != current);
    rsx! {
        select {
            id: "{id}",
            class: crate::components::ui::INPUT,
            disabled,
            aria_label: label,
            "data-testid": "{id}",
            onchange: move |e| on_pick.call(e.value()),
            option { value: "", selected: current.is_empty(), {t!("chart-choose")} }
            for c in all.iter() {
                option {
                    key: "{c.key}",
                    value: "{c.key}",
                    selected: c.key == current,
                    "{c.name}"
                }
            }
            if gone {
                option {
                    key: "gone-{current}",
                    value: "{current}",
                    selected: true,
                    "{current}"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_follows_the_widget() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-10-10T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let src = SourceRef {
            metric: "etl_mentions".into(),
            labels: [("stream".to_string(), "inter".to_string())].into(),
            ..serde_json::from_str(r#"{"metric":"","device_id":"","window":"24h"}"#).unwrap()
        };
        let empty = SourceRef {
            metric: String::new(),
            ..src.clone()
        };
        assert!(request_of(&empty, &AggregateWidgetOptions::default(), now).is_none());
        let req = request_of(&src, &AggregateWidgetOptions::default(), now).unwrap();
        let AggregateBuckets::Slices(s) = req.buckets else {
            panic!("slices")
        };
        assert_eq!(s.timezone, DEFAULT_TIMEZONE);
        assert!(s.from.starts_with("2026-10-09T12:00:00"));
        assert_eq!(req.labels.get("stream").map(String::as_str), Some("inter"));
        let ranges = AggregateWidgetOptions {
            window: "7d".into(),
            buckets: WidgetBuckets::Ranges {
                stream_id: "s-1".into(),
            },
            ..Default::default()
        };
        let req = request_of(&src, &ranges, now).unwrap();
        let AggregateBuckets::Ranges(r) = req.buckets else {
            panic!("ranges")
        };
        assert_eq!(
            (r.scope_kind.as_str(), r.scope_id.as_str()),
            ("stream", "s-1")
        );
        assert!(r.from.starts_with("2026-10-03T12:00:00"));
    }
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
    fn a_slice_of_the_day_is_a_row() {
        let slice: AggregateRow = serde_json::from_value(json!({
            "label": "Morning", "start": "06:00", "end": "09:00", "basis": "slice", "value": 4.5,
        }))
        .unwrap();
        assert_eq!(
            slice_rows(&[slice], true),
            [json!({
                "label": "Morning", "span": "06:00–09:00", "basis": "slice", "value": 4.5,
            })]
        );
    }

    #[test]
    fn a_group_is_a_row_of_its_keys_and_metrics() {
        let o: ObjectsSource = serde_json::from_value(json!({
            "query": { "type_key": "deal" },
            "group_by": [{ "property": "stage" }, { "hops": [{ "link_type": "of" }] }],
            "metrics": [{ "key": "n", "op": "count" }, { "key": "amount", "op": "sum" },
                { "key": "share", "ratio": ["n", "n"], "percent": true }],
            "show": "n",
        }))
        .unwrap();
        let value = |v| AggregateValue {
            value: Some(v),
            ..Default::default()
        };
        let money = AggregateValue {
            by_currency: [("EUR".to_string(), 1.0), ("USD".to_string(), 2.345678)].into(),
            ..Default::default()
        };
        let found = AggregateResult {
            groups: vec![AggregateGroup {
                key: vec![Some("won".into()), Some("42".into())],
                labels: vec![None, Some("Acme".into())],
                values: [
                    ("n".to_string(), value(3.0)),
                    ("amount".to_string(), money),
                    ("share".to_string(), value(100.0 / 3.0)),
                ]
                .into(),
            }],
            ..Default::default()
        };
        assert_eq!(
            object_rows(&o, &found, &[], None),
            [
                json!({
                    "stage": "won · EUR", "stage_key": "won", "group": "Acme", "group_key": "42",
                    "n": 3.0, "amount": 1.0, "share": 33.3, "currency": "EUR",
                }),
                json!({
                    "stage": "won · USD", "stage_key": "won", "group": "Acme", "group_key": "42",
                    "n": null, "amount": 2.35, "share": null, "currency": "USD",
                })
            ]
        );
    }

    #[test]
    fn a_second_click_clears_the_variable() {
        let mut vars = BTreeMap::new();
        pick(&mut vars, "stage", &json!("won"));
        assert_eq!(vars["stage"], "won");
        pick(&mut vars, "stage", &json!("lost"));
        assert_eq!(vars["stage"], "lost");
        pick(&mut vars, "stage", &Value::Null);
        pick(&mut vars, "stage", &json!("lost"));
        assert!(vars.is_empty());
    }
}
