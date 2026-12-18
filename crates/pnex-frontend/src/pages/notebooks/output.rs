//! What a run of a cell gave: its printed lines, its error, its tables and profiles.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::analysis::{AnalysisQuery, AnalysisState};
use pnex_core::notebook::document::CellRun;
use pnex_core::notebook::plan::{ColumnProfile, Computed, Mark, Plot, Profile, Rows, View};
use serde_json::{json, Value};

use crate::api;
use crate::api::error_i18n::{localize, localize_code};
use crate::components::echart::EChart;
use crate::state::toasts;

#[component]
pub(super) fn CellResult(run: CellRun) -> Element {
    rsx! {
        div { class: "space-y-3 p-3", "data-testid": "cell-result",
            if !run.prints.is_empty() {
                pre { class: "max-h-60 overflow-auto whitespace-pre-wrap break-words font-mono text-xs text-slate",
                    {run.prints.join("\n")}
                }
            }
            if let Some(e) = run.error {
                div { class: "text-sm text-alarm", role: "alert",
                    p { class: "font-medium",
                        match e.line {
                            Some(line) => t!("nb-error-at", cell : e.cell.clone(), line : line).to_string(),
                            None => t!("nb-error-in", cell : e.cell.clone()).to_string(),
                        }
                    }
                    // The sandbox's own words: a runtime diagnostic, shown as it is.
                    pre { class: "mt-1 whitespace-pre-wrap break-words font-mono text-xs",
                        "{e.message}"
                    }
                }
            }
            if let Some(q) = run.query {
                QueryResult { query: q }
            }
        }
    }
}

#[component]
fn QueryResult(query: AnalysisQuery) -> Element {
    let id = query.id.clone();
    match query.state {
        AnalysisState::Failed => {
            let code = query.code.clone().unwrap_or_default();
            let reason = query.args.get("reason").and_then(|r| r.as_str());
            rsx! {
                div { class: "text-sm text-alarm", role: "alert",
                    p { {localize_code(&code, Some(&query.args), &code)} }
                    if let Some(r) = reason {
                        pre { class: "mt-1 whitespace-pre-wrap break-words font-mono text-xs",
                            "{r}"
                        }
                    }
                }
            }
        }
        AnalysisState::Done if query.outputs.is_empty() => {
            let rows = Rows {
                types: Vec::new(),
                columns: query.columns,
                rows: query.rows,
                truncated: query.truncated,
            };
            rsx! {
                RowsTable { rows, source: (id, 0) }
            }
        }
        AnalysisState::Done => rsx! {
            for (i, o) in query.outputs.into_iter().enumerate() {
                match (o.view, o.result) {
                    (View::Plot(plot), Computed::Rows(rows)) => rsx! {
                        PlotView {
                            key: "{i}",
                            plot,
                            rows,
                            source: (id.clone(), i),
                        }
                    },
                    (_, Computed::Rows(rows)) => rsx! {
                        RowsTable { key: "{i}", rows, source: (id.clone(), i) }
                    },
                    (_, Computed::Profile(profile)) => rsx! {
                        ProfileTable { key: "{i}", profile }
                    },
                }
            }
        },
        _ => rsx! {},
    }
}

/// The rows of a plot, with the name of its series in each one.
const SERIES: &str = "$series";

/// The ECharts option of a plot and its rows (viz.md D1181: the option holds no row).
fn drawn(plot: &Plot, found: &Rows, none: &str) -> (Value, Vec<Value>) {
    let mut rows = pnex_core::named_query::typed_rows(&json!(found));
    let mut names: Vec<String> = Vec::new();
    if let Some(color) = &plot.color {
        for row in &mut rows {
            let name = match &row[color] {
                Value::Null => none.to_string(),
                Value::String(s) => s.clone(),
                v => v.to_string(),
            };
            if !names.contains(&name) {
                names.push(name.clone());
            }
            row[SERIES] = name.into();
        }
    }
    names.sort();
    let x = found.columns.iter().position(|c| *c == plot.x);
    let axis = match x.and_then(|i| found.types.get(i)).map(String::as_str) {
        _ if plot.mark == Mark::Bar => "category",
        Some("integer" | "number") => "value",
        Some("date" | "timestamp") => "time",
        _ => "category",
    };
    let mut one = json!({
        "type": match plot.mark {
            Mark::Line | Mark::Area => "line",
            Mark::Bar => "bar",
            Mark::Scatter => "scatter",
        },
        "encode": { "x": plot.x, "y": plot.y },
        // Past this, the marks of the points hide the line.
        "showSymbol": rows.len() <= 60,
    });
    if plot.mark == Mark::Area {
        one["areaStyle"] = json!({ "opacity": 0.25 });
    }
    let mut datasets = vec![json!({})];
    let mut series = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let filter = json!({ "dimension": SERIES, "=": name });
        datasets.push(json!({ "transform": { "type": "filter", "config": filter } }));
        let mut s = one.clone();
        s["name"] = json!(name);
        s["datasetIndex"] = json!(i + 1);
        series.push(s);
    }
    if plot.color.is_none() {
        one["name"] = json!(plot.y);
        series.push(one);
    }
    let trigger = if plot.mark == Mark::Scatter {
        "item"
    } else {
        "axis"
    };
    let option = json!({
        "dataset": datasets,
        "tooltip": { "trigger": trigger },
        "legend": { "type": "scroll", "show": !names.is_empty() },
        "grid": { "left": 8, "right": 24, "top": 40, "bottom": 28, "containLabel": true },
        "xAxis": { "type": axis, "name": plot.x, "nameLocation": "middle", "nameGap": 28 },
        "yAxis": { "type": "value", "name": plot.y, "scale": plot.mark != Mark::Bar && plot.mark != Mark::Area },
        "series": series,
    });
    (option, rows)
}

#[component]
fn PlotView(plot: Plot, rows: Rows, source: (String, usize)) -> Element {
    let (option, data) = drawn(&plot, &rows, &t!("nb-null").to_string());
    rsx! {
        div { class: "h-80",
            EChart { option, rows: data }
        }
        details {
            summary { class: "cursor-pointer text-xs text-slate", {t!("nb-plot-rows")} }
            div { class: "pt-2",
                RowsTable { rows, source }
            }
        }
    }
}

const TH: &str =
    "sticky top-0 border-b border-line bg-surface px-2 py-1.5 text-left font-medium text-ink";
const TD: &str = "border-b border-line px-2 py-1 text-ink";

/// `source`: the query the rows come from, and which of its outputs they are.
#[component]
fn RowsTable(rows: Rows, source: (String, usize)) -> Element {
    let save = move |_| {
        let (id, output) = source.clone();
        async move {
            match api::analysis::export(&id, output).await {
                Ok(csv) => crate::util::save_blob("query.csv", &csv),
                Err(e) => toasts::error(localize(&e)),
            }
        }
    };
    let number = |i: usize| {
        matches!(
            rows.types.get(i).map(String::as_str),
            Some("integer" | "number")
        )
    };
    let align = |i: usize| {
        if number(i) {
            "text-right tabular-nums"
        } else {
            ""
        }
    };
    let count = rows.rows.len();
    rsx! {
        div { class: "space-y-1.5",
            div { class: "max-h-96 overflow-auto rounded-md border border-line",
                table { class: "min-w-full text-xs",
                    thead {
                        tr {
                            for (i, c) in rows.columns.iter().enumerate() {
                                th { key: "{i}", class: "{TH} {align(i)}", "{c}" }
                            }
                        }
                    }
                    tbody {
                        for (i, row) in rows.rows.iter().enumerate() {
                            tr { key: "{i}",
                                for (j, v) in row.iter().enumerate() {
                                    td {
                                        key: "{j}",
                                        class: "{TD} max-w-xs truncate {align(j)}",
                                        title: v.clone().unwrap_or_default(),
                                        if let Some(v) = v {
                                            "{v}"
                                        } else {
                                            span { class: "text-slate", {t!("nb-null")} }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            p { class: "text-xs text-slate tabular-nums",
                {t!("pipe-query-rows", count : count)}
                if rows.truncated {
                    " "
                    {t!("pipe-query-truncated")}
                }
                button {
                    class: "ml-3 underline underline-offset-2 hover:text-ink",
                    r#type: "button",
                    onclick: save,
                    {t!("nb-export")}
                }
            }
        }
    }
}

#[component]
fn ProfileTable(profile: Profile) -> Element {
    let total = profile.rows;
    let heads = [
        t!("nb-profile-column"),
        t!("nb-profile-nulls"),
        t!("nb-profile-distinct"),
        t!("nb-profile-min"),
        t!("nb-profile-median"),
        t!("nb-profile-max"),
        t!("nb-profile-spread"),
    ];
    rsx! {
        div { class: "space-y-1.5",
            div { class: "max-h-96 overflow-auto rounded-md border border-line",
                table { class: "min-w-full text-xs",
                    thead {
                        tr {
                            for (i, h) in heads.iter().enumerate() {
                                th { key: "{i}", class: TH, "{h}" }
                            }
                        }
                    }
                    tbody {
                        for c in profile.columns {
                            ProfileRow { key: "{c.name}", column: c, total }
                        }
                    }
                }
            }
            p { class: "text-xs text-slate tabular-nums",
                {t!("nb-profile-rows", count : total)}
                if profile.truncated {
                    " "
                    {t!("nb-profile-truncated")}
                }
            }
        }
    }
}

#[component]
fn ProfileRow(column: ColumnProfile, total: u64) -> Element {
    let share = if total == 0 {
        0.0
    } else {
        column.nulls as f64 * 100.0 / total as f64
    };
    let text = |v: Option<String>| v.unwrap_or_default();
    let distinct = text(column.distinct.map(|d| d.to_string()));
    let median = text(column.quartiles.map(|q| {
        format!("{:.4}", q[1])
            .trim_end_matches(['0'])
            .trim_end_matches('.')
            .to_string()
    }));
    let (min, max) = (text(column.min.clone()), text(column.max.clone()));
    rsx! {
        tr {
            td { class: TD,
                span { class: "font-medium", "{column.name}" }
                " "
                span { class: "text-slate", "{column.kind}" }
            }
            td { class: "{TD} tabular-nums", "{share:.1} %" }
            td { class: "{TD} tabular-nums", "{distinct}" }
            td {
                class: "{TD} max-w-[10rem] truncate tabular-nums",
                title: "{min}",
                "{min}"
            }
            td { class: "{TD} tabular-nums", "{median}" }
            td {
                class: "{TD} max-w-[10rem] truncate tabular-nums",
                title: "{max}",
                "{max}"
            }
            td { class: TD,
                if let Some(steps) = column.histogram {
                    Histogram {
                        steps,
                        label: t!("nb-profile-spread-of", column : column.name.clone()).to_string(),
                    }
                }
            }
        }
    }
}

#[component]
fn Histogram(steps: Vec<u64>, label: String) -> Element {
    let top = steps.iter().copied().max().unwrap_or(0).max(1) as f64;
    let width = steps.len() * 5;
    rsx! {
        svg {
            class: "h-6 text-signal",
            width: "{width}",
            height: "24",
            view_box: "0 0 {width} 24",
            role: "img",
            "aria-label": label,
            for (i, n) in steps.iter().enumerate() {
                rect {
                    key: "{i}",
                    x: "{i * 5}",
                    y: "{24.0 - (*n as f64 / top * 24.0)}",
                    width: "4",
                    height: "{*n as f64 / top * 24.0}",
                    fill: "currentColor",
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plot_gets_one_series_per_color() {
        let text = |s: &str| Some(s.to_string());
        let rows = Rows {
            columns: vec!["ts".into(), "temp".into(), "room".into()],
            types: vec!["timestamp".into(), "number".into(), "text".into()],
            rows: vec![
                vec![text("2026-12-01T00:00:00"), text("3.5"), text("A")],
                vec![text("2026-12-01T01:00:00"), text("4"), None],
            ],
            truncated: false,
        };
        let mut plot = Plot {
            mark: Mark::Line,
            x: "ts".into(),
            y: "temp".into(),
            color: Some("room".into()),
        };
        let (option, data) = drawn(&plot, &rows, "empty");
        assert_eq!(option["xAxis"]["type"], "time");
        assert_eq!(option["dataset"].as_array().unwrap().len(), 3);
        assert_eq!(option["series"][0]["name"], "A");
        assert_eq!(option["series"][1]["name"], "empty");
        assert_eq!(option["series"][1]["datasetIndex"], 2);
        assert_eq!(data[0]["temp"], 3.5);
        assert_eq!(data[1][SERIES], "empty");

        plot.color = None;
        let (option, _) = drawn(&plot, &rows, "empty");
        assert_eq!(option["series"].as_array().unwrap().len(), 1);
        assert_eq!(option["dataset"].as_array().unwrap().len(), 1);
    }
}
