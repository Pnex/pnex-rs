//! LLM consumption (ai-assistant.md §3.2, D1110): tokens and estimated cost
//! of a node, a flow or a provider, read from the org's `llm_usage` stream.
//! A cost adds up per currency only.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::LlmUsageRow;

use crate::components::editor_shell::{Chip, StatusTone};

/// Days shown for a node and a flow.
pub const FLOW_DAYS: u32 = 7;
/// Days shown in the provider list.
pub const PROVIDER_DAYS: u32 = 30;

/// `12 345` → "12.3 k".
fn compact(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1} k", n as f64 / 1e3),
        _ => format!("{:.1} M", n as f64 / 1e6),
    }
}

/// Costs per currency, in the order met: "0.42 EUR + 1.10 USD".
fn costs(rows: &[&LlmUsageRow]) -> Option<String> {
    let mut sums: Vec<(String, f64)> = Vec::new();
    for r in rows {
        let (Some(cost), Some(cur)) = (r.cost, &r.currency) else {
            continue;
        };
        match sums.iter_mut().find(|(c, _)| c == cur) {
            Some((_, s)) => *s += cost,
            None => sums.push((cur.clone(), cost)),
        }
    }
    (!sums.is_empty()).then(|| {
        sums.iter()
            .map(|(c, s)| {
                // Small sums keep their cents of cents.
                let digits = if *s < 0.01 { 4 } else { 2 };
                format!("{s:.digits$} {c}")
            })
            .collect::<Vec<_>>()
            .join(" + ")
    })
}

/// One line for the rows: tokens, then the cost when a price is known.
/// `None` without any call.
pub fn usage_text<'a>(rows: impl IntoIterator<Item = &'a LlmUsageRow>) -> Option<String> {
    let rows: Vec<&LlmUsageRow> = rows.into_iter().collect();
    let calls: u64 = rows.iter().map(|r| r.calls).sum();
    if calls == 0 {
        return None;
    }
    let tokens = compact(rows.iter().map(|r| r.input_tokens + r.output_tokens).sum());
    Some(match costs(&rows) {
        Some(cost) => {
            t!("llm-usage-line-cost", calls : calls, tokens : tokens, cost : cost).to_string()
        }
        None => t!("llm-usage-line", calls : calls, tokens : tokens).to_string(),
    })
}

/// LLM consumption of one node over [`FLOW_DAYS`], under its provider field.
#[component]
pub fn NodeLlmUsage(flow_id: i64, node_id: String) -> Element {
    let node = node_id.clone();
    let usage = use_resource(move || {
        let node = node.clone();
        async move {
            crate::api::flows::llm_usage(flow_id, FLOW_DAYS)
                .await
                .map(|s| {
                    usage_text(
                        s.rows
                            .iter()
                            .filter(|r| r.node_id.as_deref() == Some(&node)),
                    )
                })
        }
    });
    let text = match &*usage.value().read() {
        Some(Ok(Some(text))) => text.clone(),
        Some(Ok(None)) => t!("llm-usage-none").to_string(),
        Some(Err(_)) => t!("llm-usage-unavailable").to_string(),
        None => return rsx! {},
    };
    rsx! {
        p { class: "text-xs text-gray-500",
            span { class: "font-medium text-gray-600", {t!("llm-usage-node", days : FLOW_DAYS)} }
            " "
            {text}
        }
    }
}

/// LLM consumption of a flow over [`FLOW_DAYS`], as a header chip; nothing
/// when the flow made no call.
#[component]
pub fn FlowLlmUsageChip(flow_id: i64) -> Element {
    let usage = use_resource(move || async move {
        crate::api::flows::llm_usage(flow_id, FLOW_DAYS)
            .await
            .ok()
            .and_then(|s| usage_text(&s.rows))
    });
    let Some(Some(text)) = usage.value().read().clone() else {
        return rsx! {};
    };
    rsx! {
        Chip {
            tone: StatusTone::Slate,
            label: t!("llm-usage-flow", days : FLOW_DAYS, usage : text).to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cost: Option<f64>, cur: Option<&str>) -> LlmUsageRow {
        LlmUsageRow {
            calls: 1,
            input_tokens: 600,
            output_tokens: 600,
            cost,
            currency: cur.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn costs_add_up_per_currency_only() {
        let rows = [
            row(Some(0.5), Some("EUR")),
            row(Some(1.0), Some("USD")),
            row(Some(0.25), Some("EUR")),
            row(None, None),
        ];
        let refs: Vec<&LlmUsageRow> = rows.iter().collect();
        assert_eq!(costs(&refs).as_deref(), Some("0.75 EUR + 1.00 USD"));
        assert_eq!(costs(&refs[3..]), None);
        assert_eq!(compact(1_200), "1.2 k");
        assert_eq!(compact(999), "999");
    }
}
