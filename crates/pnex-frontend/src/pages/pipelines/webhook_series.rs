//! What a webhook does with its calls (live-monitoring.md D1393): keep them for a
//! pipeline, or add their events up as series and drop them.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_aggregate::{Filter, Function, Measure, Part, Spec, TimeUnit};
use pnex_core::connectors::{SeriesState, WebhookSeries};
use pnex_core::outposts::SERIES_COLUMNS;

use crate::api;
use crate::components::badges::date_label;
use crate::components::detection_fields::DetectionFields;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT};

const UNITS: [TimeUnit; 4] = [
    TimeUnit::Rfc3339,
    TimeUnit::Seconds,
    TimeUnit::Millis,
    TimeUnit::Micros,
];
const FUNCTIONS: [Function; 4] = [Function::Count, Function::Sum, Function::Min, Function::Max];

fn unit_label(u: TimeUnit) -> String {
    match u {
        TimeUnit::Rfc3339 => t!("pipe-series-unit-text"),
        TimeUnit::Seconds => t!("pipe-series-unit-seconds"),
        TimeUnit::Millis => t!("pipe-series-unit-millis"),
        TimeUnit::Micros => t!("pipe-series-unit-micros"),
    }
    .to_string()
}

fn function_label(f: Function) -> String {
    match f {
        Function::Count => t!("pipe-series-count"),
        Function::Sum => t!("pipe-series-sum"),
        Function::Min => t!("pipe-series-min"),
        Function::Max => t!("pipe-series-max"),
    }
    .to_string()
}

fn blank() -> WebhookSeries {
    WebhookSeries {
        name: String::new(),
        environment: "prod".into(),
        table: String::new(),
        detection: None,
        grace_secs: 10,
        spec: Spec {
            time: String::new(),
            time_unit: TimeUnit::Rfc3339,
            by: vec![part()],
            step_secs: 60,
            measures: vec![Measure {
                name: "events".into(),
                ..measure()
            }],
            max_entities: 1000,
        },
    }
}

fn part() -> Part {
    Part {
        name: String::new(),
        field: String::new(),
    }
}

fn measure() -> Measure {
    Measure {
        name: String::new(),
        function: Function::Count,
        field: None,
        only: None,
    }
}

/// One value of the form, written back into the series at each change.
#[component]
fn Field(
    id: String,
    label: String,
    value: String,
    #[props(default)] help: Option<String>,
    #[props(default)] number: bool,
    #[props(default)] list: Option<String>,
    /// Writes when the field is left rather than at each key.
    #[props(default)]
    late: bool,
    on_set: EventHandler<String>,
) -> Element {
    rsx! {
        div { class: "min-w-0",
            label { class: FIELD_LABEL, r#for: "{id}", "{label}" }
            input {
                id: "{id}",
                class: INPUT,
                r#type: if number { "number" } else { "text" },
                min: if number { "0" },
                list,
                value: "{value}",
                oninput: move |e| {
                    if !late {
                        on_set.call(e.value());
                    }
                },
                onchange: move |e| {
                    if late {
                        on_set.call(e.value());
                    }
                },
            }
            if let Some(help) = help {
                p { class: FIELD_HELP, "{help}" }
            }
        }
    }
}

#[component]
pub(super) fn SeriesFields(
    series: Signal<Option<WebhookSeries>>,
    state: Option<SeriesState>,
) -> Element {
    let mut series = series;
    // What was typed comes back when the choice is made again.
    let mut left = use_signal(|| None::<WebhookSeries>);
    let tables =
        use_resource(move || async move { api::pipelines::tables("").await.unwrap_or_default() });
    let current = series();
    let keeps = current.is_none();
    rsx! {
        fieldset { class: "space-y-2",
            legend { class: FIELD_LABEL, {t!("pipe-series-choice")} }
            label { class: "flex items-start gap-2 text-sm text-ink",
                input {
                    r#type: "radio",
                    name: "conn-calls",
                    class: "mt-0.5",
                    checked: keeps,
                    onchange: move |_| {
                        let before = series();
                        left.set(before);
                        series.set(None);
                    },
                }
                {t!("pipe-series-keep")}
            }
            label { class: "flex items-start gap-2 text-sm text-ink",
                input {
                    r#type: "radio",
                    name: "conn-calls",
                    class: "mt-0.5",
                    checked: !keeps,
                    onchange: move |_| {
                        let back = left().unwrap_or_else(blank);
                        series.set(Some(back));
                    },
                }
                {t!("pipe-series-add-up")}
            }
        }
        if let Some(s) = current {
            if let Some(state) = state.clone() {
                SeriesNow { state }
            }
            datalist { id: "conn-series-tables",
                for d in tables.read().iter().flatten() {
                    option { key: "{d.id}", value: "{d.name}" }
                }
            }
            SeriesForm { s: s.clone(), series }
            DetectionFields {
                id: "conn-detect",
                by: s.subscription().by,
                value: s.detection,
                unseen: state.map(|s| s.unseen_fields).unwrap_or_default(),
                tables: "conn-series-tables",
                on_set: move |d| {
                    series
                        .with_mut(|s| {
                            if let Some(s) = s {
                                s.detection = d;
                            }
                        })
                },
            }
        }
    }
}

/// How far the rows came, and what stops them.
#[component]
fn SeriesNow(state: SeriesState) -> Element {
    let until = match &state.kept_until {
        Some(at) => t!("outposts-subs-until", at : date_label(at)),
        None => t!("outposts-subs-nothing"),
    };
    let error = state
        .error
        .as_ref()
        .map(|code| api::error_i18n::localize_code(code, None, code));
    rsx! {
        p { class: "text-sm text-slate", "{until}" }
        if let Some(error) = error {
            p { class: FIELD_ERROR, role: "alert", "{error}" }
        }
    }
}

#[component]
fn SeriesForm(s: WebhookSeries, series: Signal<Option<WebhookSeries>>) -> Element {
    let mut series = series;
    let mut set = move |change: &mut dyn FnMut(&mut WebhookSeries)| {
        series.with_mut(|s| {
            if let Some(s) = s {
                change(s);
            }
        });
    };
    let columns: Vec<&str> = SERIES_COLUMNS
        .into_iter()
        .chain(s.spec.by.iter().map(|p| p.name.as_str()))
        .chain(s.spec.measures.iter().map(|m| m.name.as_str()))
        .filter(|c| !c.is_empty())
        .collect();
    let columns = columns.join(", ");
    let unit = s.spec.time_unit;
    let (parts, measures) = (s.spec.by.len(), s.spec.measures.len());
    rsx! {
        div { class: "grid grid-cols-1 gap-3 sm:grid-cols-2",
            Field {
                id: "conn-series-name",
                label: t!("pipe-series-name").to_string(),
                value: s.name.clone(),
                help: t!("pipe-series-name-help").to_string(),
                on_set: move |v: String| set(&mut |s| s.name = v.trim().to_string()),
            }
            Field {
                id: "conn-series-env",
                label: t!("pipe-series-environment").to_string(),
                value: s.environment.clone(),
                help: t!("pipe-series-environment-help").to_string(),
                on_set: move |v: String| set(&mut |s| s.environment = v.trim().to_string()),
            }
            Field {
                id: "conn-series-time",
                label: t!("pipe-series-time").to_string(),
                value: s.spec.time.clone(),
                help: t!("pipe-series-field-help").to_string(),
                on_set: move |v: String| set(&mut |s| s.spec.time = v.trim().to_string()),
            }
            div { class: "min-w-0",
                label { class: FIELD_LABEL, r#for: "conn-series-unit", {t!("pipe-series-unit")} }
                select {
                    id: "conn-series-unit",
                    class: INPUT,
                    onchange: move |e| {
                        let picked = UNITS.into_iter().nth(e.value().parse().unwrap_or(0));
                        set(&mut |s| s.spec.time_unit = picked.unwrap_or_default());
                    },
                    for (i, u) in UNITS.into_iter().enumerate() {
                        option { key: "{i}", value: "{i}", selected: u == unit, "{unit_label(u)}" }
                    }
                }
            }
        }
        fieldset { class: "space-y-2",
            legend { class: FIELD_LABEL, {t!("pipe-series-entity")} }
            p { class: FIELD_HELP, {t!("pipe-series-entity-help")} }
            for (i, p) in s.spec.by.iter().cloned().enumerate() {
                div { key: "{i}", class: "flex items-end gap-2",
                    div { class: "grid min-w-0 flex-1 grid-cols-2 gap-2",
                        Field {
                            id: "conn-by-name-{i}",
                            label: t!("pipe-series-column").to_string(),
                            value: p.name.clone(),
                            on_set: move |v: String| { set(&mut |s| s.spec.by[i].name = v.trim().to_string()) },
                        }
                        Field {
                            id: "conn-by-field-{i}",
                            label: t!("pipe-series-field").to_string(),
                            value: p.field.clone(),
                            on_set: move |v: String| { set(&mut |s| s.spec.by[i].field = v.trim().to_string()) },
                        }
                    }
                    button {
                        r#type: "button",
                        class: BTN_SECONDARY_SM,
                        disabled: parts == 1,
                        onclick: move |_| {
                            set(
                                &mut |s| {
                                    s.spec.by.remove(i);
                                },
                            )
                        },
                        {t!("pipe-series-remove")}
                    }
                }
            }
            button {
                r#type: "button",
                class: BTN_SECONDARY_SM,
                onclick: move |_| set(&mut |s| s.spec.by.push(part())),
                {t!("pipe-series-add-part")}
            }
        }
        fieldset { class: "space-y-3",
            legend { class: FIELD_LABEL, {t!("pipe-series-measures")} }
            for (i, m) in s.spec.measures.iter().cloned().enumerate() {
                MeasureFields {
                    key: "{i}",
                    i,
                    m,
                    alone: measures == 1,
                    series,
                }
            }
            button {
                r#type: "button",
                class: BTN_SECONDARY_SM,
                onclick: move |_| set(&mut |s| s.spec.measures.push(measure())),
                {t!("pipe-series-add-measure")}
            }
        }
        div { class: "grid grid-cols-1 items-end gap-3 sm:grid-cols-3",
            Field {
                id: "conn-series-step",
                label: t!("pipe-series-step").to_string(),
                value: s.spec.step_secs.to_string(),
                number: true,
                on_set: move |v: String| set(&mut |s| s.spec.step_secs = v.parse().unwrap_or(0)),
            }
            Field {
                id: "conn-series-grace",
                label: t!("pipe-series-grace").to_string(),
                value: s.grace_secs.to_string(),
                number: true,
                on_set: move |v: String| set(&mut |s| s.grace_secs = v.parse().unwrap_or(0)),
            }
            Field {
                id: "conn-series-max",
                label: t!("pipe-series-max-entities").to_string(),
                value: s.spec.max_entities.to_string(),
                number: true,
                on_set: move |v: String| set(&mut |s| s.spec.max_entities = v.parse().unwrap_or(0)),
            }
        }
        Field {
            id: "conn-series-table",
            label: t!("pipe-series-table").to_string(),
            value: s.table.clone(),
            list: "conn-series-tables",
            help: t!("pipe-series-table-help", columns : columns).to_string(),
            on_set: move |v: String| set(&mut |s| s.table = v.clone()),
        }
    }
}

/// One number of the series, and which events it looks at.
#[component]
fn MeasureFields(
    i: usize,
    m: Measure,
    alone: bool,
    series: Signal<Option<WebhookSeries>>,
) -> Element {
    let mut series = series;
    let mut set = move |change: &mut dyn FnMut(&mut Measure)| {
        series.with_mut(|s| {
            if let Some(m) = s.as_mut().and_then(|s| s.spec.measures.get_mut(i)) {
                change(m);
            }
        });
    };
    let function = m.function;
    let filter = m.only.clone().unwrap_or(Filter {
        field: String::new(),
        values: Default::default(),
    });
    let values = filter.values.iter().cloned().collect::<Vec<_>>().join(", ");
    rsx! {
        div { class: "space-y-2 border-l-2 border-line pl-3",
            div { class: "grid grid-cols-1 items-end gap-2 sm:grid-cols-2",
                Field {
                    id: "conn-measure-name-{i}",
                    label: t!("pipe-series-column").to_string(),
                    value: m.name.clone(),
                    on_set: move |v: String| set(&mut |m| m.name = v.trim().to_string()),
                }
                div { class: "min-w-0",
                    label {
                        class: FIELD_LABEL,
                        r#for: "conn-measure-function-{i}",
                        {t!("pipe-series-function")}
                    }
                    select {
                        id: "conn-measure-function-{i}",
                        class: INPUT,
                        onchange: move |e| {
                            let picked = FUNCTIONS.into_iter().nth(e.value().parse().unwrap_or(0));
                            let picked = picked.unwrap_or(Function::Count);
                            set(
                                &mut |m| {
                                    m.function = picked;
                                    m.field = match picked {
                                        Function::Count => None,
                                        _ => Some(m.field.take().unwrap_or_default()),
                                    };
                                },
                            );
                        },
                        for (n, f) in FUNCTIONS.into_iter().enumerate() {
                            option {
                                key: "{n}",
                                value: "{n}",
                                selected: f == function,
                                "{function_label(f)}"
                            }
                        }
                    }
                }
                if let Some(field) = m.field.clone() {
                    Field {
                        id: "conn-measure-field-{i}",
                        label: t!("pipe-series-number").to_string(),
                        value: field,
                        on_set: move |v: String| set(&mut |m| m.field = Some(v.trim().to_string())),
                    }
                }
            }
            div { class: "flex items-end gap-2",
                div { class: "grid min-w-0 flex-1 grid-cols-2 items-end gap-2",
                    Field {
                        id: "conn-measure-only-{i}",
                        label: t!("pipe-series-only").to_string(),
                        value: filter.field.clone(),
                        on_set: move |v: String| {
                            set(
                                &mut |m| {
                                    let values = m.only.take().map(|f| f.values).unwrap_or_default();
                                    let field = v.trim().to_string();
                                    m.only = (!field.is_empty()).then_some(Filter { field, values });
                                },
                            )
                        },
                    }
                    if m.only.is_some() {
                        Field {
                            id: "conn-measure-values-{i}",
                            label: t!("pipe-series-only-values").to_string(),
                            value: values,
                            late: true,
                            on_set: move |v: String| {
                                set(
                                    &mut |m| {
                                        let values = v.split(',').map(|v| v.trim().to_string());
                                        if let Some(f) = &mut m.only {
                                            f.values = values.filter(|v| !v.is_empty()).collect();
                                        }
                                    },
                                )
                            },
                        }
                    }
                }
                button {
                    r#type: "button",
                    class: BTN_SECONDARY_SM,
                    disabled: alone,
                    onclick: move |_| {
                        series
                            .with_mut(|s| {
                                if let Some(s) = s {
                                    s.spec.measures.remove(i);
                                }
                            })
                    },
                    {t!("pipe-series-remove")}
                }
            }
        }
    }
}
