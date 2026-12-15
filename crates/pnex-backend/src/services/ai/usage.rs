//! LLM usage (ai-assistant.md §3.2, D1109): one event per model call in the
//! org's O2 stream `llm_usage`, whatever the caller. Tokens and the cost at
//! the provider's declared price of that moment; never any content.

use loco_rs::app::AppContext;
use serde_json::{json, Value};

use super::config::ResolvedAiConfig;
use crate::services::openobserve::{ensure_org_credentials, Client, OpenobserveSettings};

pub const STREAM: &str = "llm_usage";

/// Who made the call, with the labels the reads group on.
#[derive(Debug, Clone)]
pub enum Source {
    Assistant,
    Flow { flow_id: i64, node_id: String },
    Agent { run_id: uuid::Uuid },
    MediaAnalysis,
    Pipeline { pipeline_id: String },
    MarketSummary,
}

impl Source {
    fn labels(&self) -> (&'static str, Value) {
        match self {
            Self::Assistant => ("assistant", json!({})),
            Self::Flow { flow_id, node_id } => {
                ("flow", json!({ "flow_id": flow_id, "node_id": node_id }))
            }
            Self::Agent { run_id } => ("agent", json!({ "run_id": run_id.to_string() })),
            Self::MediaAnalysis => ("media_analysis", json!({})),
            Self::Pipeline { pipeline_id } => ("pipeline", json!({ "pipeline_id": pipeline_id })),
            Self::MarketSummary => ("market_summary", json!({})),
        }
    }
}

/// Cost of a call in millionths of the currency: prices are per million
/// tokens, in millionths. `None` without any declared price.
pub fn cost_micros(cfg: &ResolvedAiConfig, input: u64, output: u64) -> Option<i64> {
    if cfg.price_in_micros.is_none() && cfg.price_out_micros.is_none() {
        return None;
    }
    let part = |tokens: u64, price: Option<i64>| {
        u128::from(tokens) * u128::try_from(price.unwrap_or(0)).unwrap_or(0)
    };
    let total = (part(input, cfg.price_in_micros) + part(output, cfg.price_out_micros)) / 1_000_000;
    Some(i64::try_from(total).unwrap_or(i64::MAX))
}

/// The event of one call (pure, for the tests).
pub fn event(cfg: &ResolvedAiConfig, source: &Source, input: u64, output: u64) -> Value {
    let (kind, labels) = source.labels();
    let mut e = json!({
        "_timestamp": chrono::Utc::now().timestamp_micros(),
        "source": kind,
        "provider_id": cfg.provider_id.to_string(),
        "provider": cfg.name,
        "model": cfg.model,
        "input_tokens": input,
        "output_tokens": output,
        "cost_micros": cost_micros(cfg, input, output),
        "currency": cfg.currency,
    });
    if let (Some(e), Value::Object(l)) = (e.as_object_mut(), labels) {
        e.extend(l);
    }
    e
}

/// Writes the event in the background: a lost event never fails the call.
pub fn record(
    ctx: &AppContext,
    org_id: i64,
    cfg: &ResolvedAiConfig,
    source: Source,
    input: u64,
    output: u64,
) {
    let Some(settings) = OpenobserveSettings::from_config(&ctx.config) else {
        return;
    };
    let event = event(cfg, &source, input, output);
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let client = Client::new(&settings);
        let written = async {
            let creds = ensure_org_credentials(&db, &client, org_id).await?;
            client
                .ingest_json(&creds.o2_org, STREAM, &[event], &creds.email_passcode)
                .await
        };
        if let Err(e) = written.await {
            tracing::warn!(error = %e, org_id, "LLM usage not recorded");
        }
    });
}

/// Days a read may cover.
pub const DAYS_MAX: u32 = 90;

/// Group-by query of the stream: per provider and currency, or per node,
/// provider and currency of one flow. `fields` = the stream's columns: a
/// field never written non-null (no price declared yet) has no column and
/// is left out of the query. `None` = a flow read on a stream without any
/// flow call.
fn summary_sql(flow_id: Option<i64>, fields: &[String]) -> Option<String> {
    let has = |f: &str| fields.iter().any(|x| x == f);
    let (node, filter) = match flow_id {
        Some(_) if !has("flow_id") => return None,
        Some(id) => (
            "node_id, ",
            format!(" WHERE source = 'flow' AND flow_id = {id}"),
        ),
        None => ("", String::new()),
    };
    let (currency, by_currency) = if has("currency") {
        ("currency, ", ", currency")
    } else {
        ("", "")
    };
    let cost = if has("cost_micros") {
        ", sum(cost_micros) AS cost_micros"
    } else {
        ""
    };
    Some(format!(
        "SELECT {node}provider_id, max(provider) AS provider, {currency}count(*) AS calls, \
         sum(input_tokens) AS input_tokens, sum(output_tokens) AS output_tokens{cost} \
         FROM \"{STREAM}\"{filter} GROUP BY {node}provider_id{by_currency}"
    ))
}

fn row_of(h: &Value, flow: bool) -> Option<pnex_core::LlmUsageRow> {
    let n = |k: &str| h.get(k).and_then(Value::as_f64).unwrap_or(0.0) as u64;
    let s = |k: &str| h.get(k).and_then(Value::as_str).map(str::to_string);
    Some(pnex_core::LlmUsageRow {
        provider_id: s("provider_id")?.parse().ok()?,
        provider: s("provider").unwrap_or_default(),
        node_id: if flow { s("node_id") } else { None },
        calls: n("calls"),
        input_tokens: n("input_tokens"),
        output_tokens: n("output_tokens"),
        cost: h
            .get("cost_micros")
            .and_then(Value::as_f64)
            .map(|m| m / 1e6),
        currency: s("currency"),
    })
}

/// Consumption of `org_id` over the last `days`; `None` = no O2 for this
/// org (the route answers 503).
pub async fn summary(
    ctx: &AppContext,
    org_id: i64,
    days: u32,
    flow_id: Option<i64>,
) -> Result<Option<pnex_core::LlmUsageSummary>, String> {
    use crate::services::openobserve::provisioned_credentials;
    let Some(settings) = OpenobserveSettings::from_config(&ctx.config) else {
        return Ok(None);
    };
    let Some(creds) = provisioned_credentials(&ctx.db, org_id).await? else {
        return Ok(None);
    };
    let days = days.clamp(1, DAYS_MAX);
    let end = chrono::Utc::now().timestamp_micros();
    let start = end - i64::from(days) * 86_400 * 1_000_000;
    let client = Client::new(&settings);
    let fields = match client
        .log_stream_fields(&creds.o2_org, STREAM, &creds.email_passcode)
        .await
    {
        Ok(f) => f,
        // No call yet: the stream does not exist.
        Err(e) if e.contains("not found") => Vec::new(),
        Err(e) => return Err(e),
    };
    let sql = summary_sql(flow_id, &fields).filter(|_| !fields.is_empty());
    let hits = match sql {
        None => Vec::new(),
        Some(sql) => {
            client
                .search_logs(
                    &creds.o2_org,
                    &sql,
                    start,
                    end,
                    0,
                    1000,
                    &creds.email_passcode,
                )
                .await?
                .hits
        }
    };
    Ok(Some(pnex_core::LlmUsageSummary {
        days,
        rows: hits
            .iter()
            .filter_map(|h| row_of(h, flow_id.is_some()))
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(price_in: Option<i64>, price_out: Option<i64>) -> ResolvedAiConfig {
        ResolvedAiConfig {
            provider: super::super::Provider::Anthropic,
            name: "main".into(),
            base_url: String::new(),
            api_key: "secret".into(),
            model: "m".into(),
            timeout: std::time::Duration::from_secs(90),
            provider_id: uuid::Uuid::nil(),
            images: None,
            price_in_micros: price_in,
            price_out_micros: price_out,
            currency: Some("USD".into()),
            settings: Default::default(),
        }
    }

    #[test]
    fn cost_is_tokens_times_price_per_million() {
        // 3 USD / Mtok in, 15 USD / Mtok out.
        let c = cfg(Some(3_000_000), Some(15_000_000));
        assert_eq!(cost_micros(&c, 1_000, 2_000), Some(3_000 + 30_000));
        assert_eq!(cost_micros(&cfg(None, None), 1_000, 1_000), None);
        assert_eq!(cost_micros(&cfg(Some(1_000_000), None), 0, 5_000), Some(0));
    }

    #[test]
    fn event_carries_labels_and_no_secret() {
        let e = event(
            &cfg(Some(1), None),
            &Source::Flow {
                flow_id: 7,
                node_id: "n1".into(),
            },
            10,
            20,
        );
        assert_eq!(e["source"], "flow");
        assert_eq!(e["flow_id"], 7);
        assert_eq!(e["node_id"], "n1");
        assert_eq!(e["output_tokens"], 20);
        assert!(!e.to_string().contains("secret"));
    }

    #[test]
    fn summary_groups_by_node_only_for_a_flow() {
        let all: Vec<String> = ["flow_id", "node_id", "currency", "cost_micros"]
            .map(String::from)
            .to_vec();
        let org = summary_sql(None, &all).expect("sql");
        assert!(!org.contains("node_id") && !org.contains("WHERE"));
        let flow = summary_sql(Some(42), &all).expect("sql");
        assert!(flow.contains("flow_id = 42") && flow.contains("GROUP BY node_id, provider_id"));
        // No price ever declared: O2 has no currency nor cost column.
        let free = summary_sql(Some(42), &all[..2]).expect("sql");
        assert!(!free.contains("currency") && !free.contains("cost_micros"));
        // Only assistant calls so far: no flow column, nothing to read.
        assert!(summary_sql(Some(42), &[]).is_none());
        let row = row_of(
            &json!({"provider_id": uuid::Uuid::nil().to_string(), "provider": "p", "node_id": "n",
                    "calls": 2, "input_tokens": 10, "output_tokens": 5, "cost_micros": 1_500_000,
                    "currency": "EUR"}),
            true,
        )
        .expect("row");
        assert_eq!(row.cost, Some(1.5));
        assert_eq!(row.node_id.as_deref(), Some("n"));
        assert!(row_of(&json!({"provider_id": "bad"}), false).is_none());
    }
}
