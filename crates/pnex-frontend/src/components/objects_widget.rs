//! A widget showing an aggregate of objects (viz.md D584). It
//! reads on its own timer, not in the `series-batch`, then hands the value
//! to the same body as a series: thresholds, formats and symbols stay theirs.

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::aggregate::{
    reads_object, AggregateGroup, AggregateResult, AggregateValue, ObjectsSource, SetAggregateQuery,
};
use pnex_core::{TelemetryPoint, Widget};

use crate::api;
use crate::components::app_widgets::AppRunCx;
use crate::components::ontology::{key_label, tr};
use crate::util::sleep;

pub(crate) const POLL_SECS: u64 = 60;

pub(crate) async fn read(
    o: &ObjectsSource,
    app: Option<(String, std::collections::BTreeMap<String, String>)>,
) -> Result<AggregateResult, crate::api::error::ApiError> {
    if let Some(t) = &o.transitions {
        return api::ontology::transitions(t).await;
    }
    match (&o.object_set, &o.query, app) {
        (Some(set), _, Some((id, params))) => {
            let req = SetAggregateQuery {
                params,
                group_by: o.group_by.clone(),
                metrics: o.metrics.clone(),
                limit: o.limit,
            };
            api::apps::aggregate_set(&id, set, &req).await
        }
        // A type dashboard with no object picked yet.
        (_, Some(q), _) if reads_object(q) => Ok(AggregateResult::default()),
        (_, Some(q), _) => api::ontology::aggregate(&o.request(q.clone())).await,
        // A set outside its application: nothing to read.
        _ => Ok(AggregateResult::default()),
    }
}

/// `10 EUR · 5 USD`, in a fixed order.
pub(crate) fn money_text(v: &AggregateValue, decimals: u8) -> String {
    let d = decimals as usize;
    v.by_currency
        .iter()
        .map(|(c, x)| format!("{x:.d$} {c}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The number of a value: its value, or its only currency's.
pub(crate) fn single(v: &AggregateValue) -> Option<f64> {
    v.value.or_else(|| match v.by_currency.len() {
        1 => v.by_currency.values().next().copied(),
        _ => None,
    })
}

/// What a group is called: the object's title, the enum's label, the date;
/// the objects without a value have their own line.
pub(crate) fn group_label(
    g: &AggregateGroup,
    types: &[pnex_core::ontology::api::ObjectTypeView],
    type_key: Option<&str>,
    property: Option<&str>,
) -> String {
    if let Some(l) = g.labels.first().cloned().flatten() {
        return l;
    }
    let Some(key) = g.key.first().cloned().flatten() else {
        return t!("objects-no-value").to_string();
    };
    let def = type_key
        .and_then(|t| types.iter().find(|v| v.def.key == t))
        .and_then(|v| {
            v.def
                .properties
                .iter()
                .find(|p| Some(p.key.as_str()) == property)
        });
    match def.and_then(|p| p.labels.get(&key)) {
        Some(names) => tr(&key_label(&key), names),
        None => key,
    }
}

#[component]
pub fn ObjectsBody(widget: Widget) -> Element {
    // A screen a pack ships names its widgets per language.
    let mut widget = widget;
    if widget.title.trim().is_empty() {
        if let Some(a) = &widget.options.app {
            widget.title = tr("", &a.titles);
        }
    }
    // A count has no decimals, whatever the widget's default.
    if widget.options.decimals.is_none() {
        let shown = widget
            .source
            .first()
            .and_then(|s| s.objects.as_ref())
            .and_then(|o| o.metrics.iter().find(|m| m.key == o.show));
        if shown.and_then(|m| m.op).is_some_and(|op| !op.numeric()) {
            widget.options.decimals = Some(0);
        }
    }
    let cx = try_use_context::<AppRunCx>();
    let mut tick = use_signal(|| 0u32);
    let mut polling = use_signal(|| false);
    // Props are not tracked by the resource: mirror them (an edit reads again).
    let mut current = use_signal(|| widget.clone());
    if *current.peek() != widget {
        current.set(widget.clone());
    }
    let run_tick = cx.as_ref().map(|c| c.tick);
    let app_cx = cx;
    let data = use_resource(move || {
        let w = current();
        let _ = tick();
        let _ = run_tick.map(|t| t());
        let app = app_cx.as_ref().map(|c| {
            let vars = c.vars.read().clone();
            (c.app.read().id.clone(), vars)
        });
        async move {
            let o = w.source.first()?.objects.clone()?;
            // Only the parameters of this source, filled from the variables.
            let app = app.map(|(id, vars)| {
                let params = o
                    .params
                    .iter()
                    .filter_map(|(p, v)| {
                        let value = vars.get(v).filter(|x| !x.is_empty())?;
                        Some((p.clone(), value.clone()))
                    })
                    .collect::<std::collections::BTreeMap<_, _>>();
                (id, params)
            });
            // A parameter left empty is said below, not sent (D508).
            if app.as_ref().is_some_and(|(_, p)| p.len() < o.params.len()) {
                return None;
            }
            Some(read(&o, app).await)
        }
    });
    if !polling() {
        polling.set(true);
        spawn(async move {
            sleep(Duration::from_secs(POLL_SECS)).await;
            polling.set(false);
            tick.with_mut(|t| *t += 1);
        });
    }

    let Some(o) = widget.source.first().and_then(|s| s.objects.clone()) else {
        return rsx! {};
    };
    // A parameter left empty: said, not sent (D508).
    let pending = cx.as_ref().is_some_and(|c| {
        let vars = c.vars.read();
        o.params
            .values()
            .any(|v| vars.get(v).is_none_or(String::is_empty))
    });
    if pending {
        return rsx! {
            p { class: "p-3 text-xs text-gray-500", {t!("apps-filter-pending")} }
        };
    }
    let state = data.read().clone().flatten();
    let result = match state {
        None => return rsx! {},
        Some(Err(e)) => {
            return rsx! {
                p {
                    class: "p-3 text-xs text-gray-500",
                    "data-testid": "objects-error",
                    {crate::api::error_i18n::localize(&e)}
                }
            };
        }
        Some(Ok(r)) => r,
    };
    let value_of = |g: &AggregateGroup| g.values.get(&o.show).cloned().unwrap_or_default();

    let value = result.groups.first().map(value_of).unwrap_or_default();
    // Several currencies have no single number: they are written out.
    if value.by_currency.len() > 1 {
        let decimals = widget.options.decimals.unwrap_or(0);
        return rsx! {
            div { class: "flex h-full w-full flex-col justify-center rounded-lg px-3",
                span { class: "truncate text-xs font-medium text-gray-500", "{widget.title}" }
                span {
                    class: "text-lg font-semibold tabular-nums",
                    "data-testid": "objects-money",
                    {money_text(&value, decimals)}
                }
            }
        };
    }
    let mut shown = widget.clone();
    if let Some(c) = value.by_currency.keys().next() {
        shown.options.unit.get_or_insert_with(|| c.clone());
    }
    let points: Vec<TelemetryPoint> = single(&value)
        .map(|v| TelemetryPoint {
            ts: crate::util::now_secs(),
            value: v,
        })
        .into_iter()
        .collect();
    rsx! {
        crate::components::dashboard_widget::WidgetBody { widget: shown, points, values: None }
    }
}
