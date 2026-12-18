//! Body of the `chart` dashboard widget (viz.md D1184): the current version of the chart
//! it names, over the rows its query gives to the reader.

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::chart::{parse, ChartRead};
use pnex_core::Widget;
use serde_json::Value;

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::echart::EChart;
use crate::util::sleep;

/// A query is read again after 60 s at the soonest (D1182), 5 min without `refresh_s`.
const REFRESH: u32 = 300;

#[derive(Clone, PartialEq)]
enum Shown {
    /// The option, the rows, and the delay before the next read.
    Drawn(Value, Vec<Value>, u32),
    /// Another renderer, or a live source.
    Unsupported,
    Failed(String),
}

async fn read(key: String) -> Shown {
    let chart = match api::charts::get(&key).await {
        Ok(c) => c,
        Err(e) => return Shown::Failed(localize(&e)),
    };
    let Ok(doc) = parse(&chart.document) else {
        return Shown::Failed(t!("err-chart-invalid").to_string());
    };
    let (Some(option), Some(_)) = (doc.spec.echarts, doc.spec.data.query) else {
        return Shown::Unsupported;
    };
    match api::charts::query(&key, &ChartRead::default()).await {
        Ok(found) => Shown::Drawn(
            Value::Object(option),
            found.rows,
            doc.spec.data.refresh_s.unwrap_or(REFRESH),
        ),
        Err(e) => Shown::Failed(localize(&e)),
    }
}

#[component]
pub fn ChartBody(widget: Widget) -> Element {
    let mut key = use_signal(String::new);
    // Props are not tracked by the resource: an edit in the inspector reads again.
    let named = widget.options.chart.clone().unwrap_or_default();
    if *key.peek() != named {
        key.set(named);
    }
    let mut tick = use_signal(|| 0u32);
    let shown = use_resource(move || {
        let key = key();
        let _ = tick();
        async move {
            if key.is_empty() {
                return None;
            }
            Some(read(key).await)
        }
    });
    // The next read is armed by the end of the one before.
    use_effect(move || {
        let Some(done) = shown.read().clone() else {
            return;
        };
        let wait = match done {
            Some(Shown::Drawn(_, _, wait)) => wait,
            Some(Shown::Failed(_)) => REFRESH,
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
                Some(Some(Shown::Failed(why))) => rsx! {
                    p { class: text, role: "alert", "{why}" }
                },
                Some(Some(Shown::Drawn(_, rows, _))) if rows.is_empty() => rsx! {
                    p { class: text, {t!("chart-empty")} }
                },
                Some(Some(Shown::Drawn(option, rows, _))) => rsx! {
                    EChart { option, rows }
                },
            }
        }
    }
}
