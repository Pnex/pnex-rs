//! Consumption of a flow (flow-engine.md §3.9, D1100, D1110): one header
//! chip that opens a panel with the CPU time of all nodes, the memory peak
//! of the functions, two hourly curves, and the LLM tokens and cost.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{FlowUsage, FlowUsagePoint, FlowUsageTotals};

use crate::components::llm_usage::{costs, usage_text, FLOW_DAYS};

/// `42.6` with the decimal mark of the UI language.
fn decimal(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    if crate::i18n::current_tag().starts_with("fr") {
        s.replace('.', ",")
    } else {
        s
    }
}

/// CPU seconds: "42,6 s", "18 min 4 s", "312 h 4 min".
pub fn cpu_text(seconds: f64) -> String {
    let s = seconds.max(0.0);
    if s < 60.0 {
        return format!("{} s", decimal(s, 1));
    }
    let total = s.round() as u64;
    if total < 3600 {
        format!("{} min {} s", total / 60, total % 60)
    } else {
        format!("{} h {} min", total / 3600, (total % 3600) / 60)
    }
}

/// Bytes in binary units, through the locale's unit names.
pub fn bytes_text(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    let (v, key) = if b >= 1024.0 * 1024.0 * 1024.0 {
        (b / (1024.0 * 1024.0 * 1024.0), "gib")
    } else if b >= 1024.0 * 1024.0 {
        (b / (1024.0 * 1024.0), "mib")
    } else {
        (b / 1024.0, "kib")
    };
    let n = decimal(v, 1);
    match key {
        "gib" => t!("flow-usage-gib", n : n).to_string(),
        "mib" => t!("flow-usage-mib", n : n).to_string(),
        _ => t!("flow-usage-kib", n : n).to_string(),
    }
}

/// Percent of one core, with enough digits to show a small flow.
fn core_text(percent: f64) -> String {
    let digits = if percent >= 1.0 {
        1
    } else if percent >= 0.01 {
        3
    } else {
        5
    };
    t!("flow-usage-core", n : decimal(percent, digits)).to_string()
}

/// Hover text of a list cell: percent of one core and function memory.
pub fn usage_hint(u: &FlowUsageTotals) -> String {
    let mem = match u.mem_peak_bytes {
        Some(m) => format!("{} {}", bytes_text(m), t!("flow-usage-mem-label")),
        None => t!("flow-usage-mem-none").to_string(),
    };
    format!("{}. {mem}", core_text(u.core_percent))
}

/// SVG path of hourly values on a `w`×`h` box; `area` closes it to the base.
fn spark_path(values: &[f64], w: f64, h: f64, area: bool) -> String {
    if values.is_empty() {
        return String::new();
    }
    let max = values.iter().cloned().fold(0.0_f64, f64::max);
    let max = if max > 0.0 { max } else { 1.0 };
    let step = if values.len() > 1 {
        w / (values.len() - 1) as f64
    } else {
        0.0
    };
    let mut d = String::new();
    for (i, v) in values.iter().enumerate() {
        let x = i as f64 * step;
        let y = h - 2.0 - (v / max) * (h - 6.0);
        d.push_str(&format!("{}{x:.1} {y:.1} ", if i == 0 { "M" } else { "L" }));
    }
    if area {
        d.push_str(&format!(
            "L{:.1} {h} L0 {h} Z",
            (values.len() - 1) as f64 * step
        ));
    }
    d
}

/// Short chip text: CPU, memory if measured, LLM cost if any.
fn chip_text(t: &FlowUsageTotals, llm_cost: Option<&str>) -> String {
    let mut parts = vec![
        t!("flow-usage-days", days : FLOW_DAYS).to_string(),
        t!("flow-usage-cpu", value : cpu_text(t.cpu_seconds)).to_string(),
    ];
    if let Some(m) = t.mem_peak_bytes {
        parts.push(bytes_text(m));
    }
    if let Some(c) = llm_cost {
        parts.push(c.to_string());
    }
    parts.join("  ")
}

const SPARK_W: f64 = 360.0;
const SPARK_H: f64 = 40.0;

/// Consumption of a flow over [`FLOW_DAYS`]: header chip, panel on click.
#[component]
pub fn FlowUsageChip(flow_id: i64) -> Element {
    // Panel anchor `(left, top)` in viewport pixels; `None` = closed. The
    // panel is `fixed`: the editor header scrolls (overflow) and clips it.
    let mut open = use_signal(|| None::<(f64, f64)>);
    let mut chip = use_signal(|| None::<std::rc::Rc<MountedData>>);
    // Read once per editor opening: the server writes a point a minute.
    let usage = use_resource(move || async move { crate::api::flows::usage(flow_id).await.ok() });
    let llm = use_resource(move || async move {
        crate::api::flows::llm_usage(flow_id, FLOW_DAYS)
            .await
            .ok()
            .map(|s| s.rows)
    });
    let Some(usage) = usage.value().read().clone() else {
        return rsx! {};
    };
    // `None` = still loading, `Some(None)` = the telemetry store did not answer.
    let llm_state = llm.value().read().clone();
    let llm_rows = llm_state.clone().flatten().unwrap_or_default();
    let llm_line = match llm_state {
        Some(None) => Some(t!("flow-usage-llm-unavailable").to_string()),
        _ => usage_text(&llm_rows),
    };
    let llm_cost = costs(&llm_rows.iter().collect::<Vec<_>>());
    let FlowUsage { totals, points, .. } = usage.unwrap_or(FlowUsage {
        window_days: FLOW_DAYS as i32,
        totals: None,
        points: Vec::new(),
    });
    let Some(totals) = totals else {
        return rsx! {
            span {
                class: "inline-flex items-center rounded-full border border-line px-2.5 py-0.5 text-xs text-gray-600",
                title: t!("flow-usage-none-help"),
                {t!("flow-usage-none")}
            }
        };
    };
    let label = chip_text(&totals, llm_cost.as_deref());
    let cpu: Vec<f64> = points
        .iter()
        .map(|p: &FlowUsagePoint| p.cpu_seconds)
        .collect();
    let mem: Vec<f64> = points
        .iter()
        .map(|p| p.mem_peak_bytes.unwrap_or(0) as f64)
        .collect();
    let cpu_path = spark_path(&cpu, SPARK_W, SPARK_H, true);
    let mem_path = spark_path(&mem, SPARK_W, SPARK_H, false);
    let is_open = open().is_some();
    let chip_class = if is_open {
        "inline-flex items-center gap-1.5 rounded-full border border-signal bg-signal-soft px-2.5 py-0.5 text-xs font-medium text-gray-900 active:scale-[0.97] transition-transform"
    } else {
        "inline-flex items-center gap-1.5 rounded-full border border-line bg-white px-2.5 py-0.5 text-xs font-medium text-gray-700 hover:bg-gray-50 active:scale-[0.97] transition-transform"
    };
    let calls = totals.calls;
    rsx! {
        div {
            button {
                class: "{chip_class}",
                aria_expanded: if is_open { "true" } else { "false" },
                aria_label: t!("flow-usage-open"),
                onmounted: move |e| chip.set(Some(e.data())),
                onclick: move |_| async move {
                    if open().is_some() {
                        open.set(None);
                        return;
                    }
                    let Some(m) = chip.cloned() else {
                        return;
                    };
                    if let Ok(r) = m.get_client_rect().await {
                        open.set(Some((r.origin.x, r.origin.y + r.size.height + 6.0)));
                    }
                },
                {label}
            }
            if let Some((left, top)) = open() {
                section {
                    class: "fixed z-50 w-[24rem] max-w-[90vw] rounded-lg border border-line bg-white p-4 shadow-lg flex flex-col gap-4 text-gray-900",
                    style: "left: min({left}px, calc(100vw - min(24rem, 90vw) - 8px)); top: {top}px;",
                    aria_label: t!("flow-usage-title", days : FLOW_DAYS),
                    h2 { class: "text-sm font-semibold", {t!("flow-usage-title", days : FLOW_DAYS)} }
                    div { class: "flex flex-col gap-1.5",
                        div { class: "flex items-baseline justify-between gap-2",
                            p {
                                span { class: "text-lg font-semibold", {cpu_text(totals.cpu_seconds)} }
                                " "
                                span { class: "text-xs text-gray-600", {t!("flow-usage-cpu-label")} }
                            }
                            span { class: "text-xs text-gray-600", {core_text(totals.core_percent)} }
                        }
                        svg {
                            width: "100%",
                            height: "{SPARK_H}",
                            view_box: "0 0 {SPARK_W} {SPARK_H}",
                            preserve_aspect_ratio: "none",
                            role: "img",
                            "aria-label": t!("flow-usage-cpu-curve"),
                            path {
                                d: "{cpu_path}",
                                class: "fill-signal-soft stroke-signal",
                                stroke_width: "1.5",
                            }
                        }
                    }
                    div { class: "flex flex-col gap-1.5",
                        div { class: "flex items-baseline justify-between gap-2",
                            if let Some(m) = totals.mem_peak_bytes {
                                p {
                                    span { class: "text-lg font-semibold", {bytes_text(m)} }
                                    " "
                                    span { class: "text-xs text-gray-600",
                                        {t!("flow-usage-mem-label")}
                                    }
                                }
                            } else {
                                p { class: "text-xs text-gray-600", {t!("flow-usage-mem-none")} }
                            }
                            span { class: "text-xs text-gray-600", {t!("flow-usage-calls", n : calls)} }
                        }
                        if totals.mem_peak_bytes.is_some() {
                            svg {
                                width: "100%",
                                height: "{SPARK_H}",
                                view_box: "0 0 {SPARK_W} {SPARK_H}",
                                preserve_aspect_ratio: "none",
                                role: "img",
                                "aria-label": t!("flow-usage-mem-curve"),
                                path {
                                    d: "{mem_path}",
                                    class: "fill-none stroke-gray-500",
                                    stroke_width: "1.5",
                                }
                            }
                        }
                    }
                    div { class: "border-t border-line pt-3 text-xs text-gray-600",
                        {llm_line.unwrap_or_else(|| t!("flow-usage-llm-none").to_string())}
                    }
                    p { class: "text-xs text-gray-600", {t!("flow-usage-note")} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_reads_in_minutes_or_hours_past_a_minute() {
        assert_eq!(cpu_text(1084.0), "18 min 4 s");
        assert_eq!(cpu_text(1_123_440.0), "312 h 4 min");
    }

    #[test]
    fn spark_path_scales_to_the_box() {
        assert_eq!(spark_path(&[], 10.0, 10.0, true), "");
        let d = spark_path(&[0.0, 2.0], 10.0, 10.0, true);
        assert!(d.starts_with("M0.0 8.0 L10.0 4.0"), "{d}");
        assert!(d.ends_with("Z"));
        assert!(spark_path(&[0.0, 0.0], 10.0, 10.0, false).contains("8.0"));
    }
}
