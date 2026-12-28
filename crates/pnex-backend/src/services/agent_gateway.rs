//! LLM gateway of hosted agents (agents.md D385, D732).
//! A sandbox speaks the Anthropic or the OpenAI protocol to PneX with its run token; PneX
//! calls the provider the org routes to the `agent` usage, with a key that never enters the
//! sandbox. Each call is counted against the run and the org, and journaled in O2 with the
//! fingerprints of its request and answer, never their content (D709).

use std::time::Instant;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::Utc;
use loco_rs::app::AppContext;
use pnex_core::agent_runs::LlmUsageCount;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
use crate::services::agent_runs::{self, RunPrincipal};
use crate::services::ai::config::ResolvedAiConfig;
use crate::services::ai::provider::Provider;
use crate::services::ai::tools::{self, ToolDeps, ToolError};
use crate::services::ontology::{Actor, AiMark};
use crate::services::openobserve::{ensure_org_credentials, Client, OpenobserveSettings};

pub const CALLS_STREAM: &str = "agent_llm_calls";
const TOOLS_STREAM: &str = "agent_tool_calls";
const AGENT_DAILY_CALLS: u64 = 5000;
const ANSWER_MAX: usize = 32 * 1024 * 1024;
const LINE_MAX: usize = 1024 * 1024;
/// Request headers an engine may need passed on; anything else, its key first, stays here.
const FORWARDED: [&str; 2] = ["anthropic-version", "anthropic-beta"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Anthropic,
    OpenAi,
}

impl Protocol {
    fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
        }
    }
}

#[derive(Debug)]
pub enum GatewayError {
    /// No provider for the `agent` usage, or AI switched off.
    NotConfigured,
    /// The provider speaks the other protocol.
    ProtocolMismatch,
    /// The run spent its calls.
    RunBudget,
    /// The org spent its daily calls for agents.
    OrgQuota(u64),
    Invalid,
    Upstream(String),
    /// The record of the agent does not give this tool.
    ToolDenied,
    Tool(ToolError),
}

/// `settings.ai.agent_daily_calls`, else [`AGENT_DAILY_CALLS`].
pub(crate) fn daily_cap(ctx: &AppContext) -> u64 {
    ctx.config
        .settings
        .as_ref()
        .and_then(|s| s.get("ai"))
        .and_then(|ai| ai.get("agent_daily_calls"))
        .and_then(Value::as_u64)
        .unwrap_or(AGENT_DAILY_CALLS)
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// What one call leaves behind: counted on the run, one event in O2.
struct Record {
    ctx: AppContext,
    run: RunPrincipal,
    protocol: Protocol,
    /// Provider of the call, its key cleared: names and prices only.
    cfg: ResolvedAiConfig,
    status: u16,
    started: Instant,
    request_sha256: String,
}

impl Record {
    fn finish(self, usage: LlmUsageCount, response_sha256: String) {
        tokio::spawn(async move {
            if let Err(e) = agent_runs::add_tokens(&self.ctx.db, self.run, usage).await {
                tracing::warn!(error = %e, run = %self.run.id, "run tokens not counted");
            }
            crate::services::ai::usage::record(
                &self.ctx,
                self.run.org_id,
                &self.cfg,
                crate::services::ai::usage::Source::Agent {
                    run_id: self.run.id,
                },
                u64::try_from(usage.input).unwrap_or(0),
                u64::try_from(usage.output).unwrap_or(0),
            );
            let event = json!({
                "_timestamp": Utc::now().timestamp_micros(),
                "run_id": self.run.id.to_string(),
                "protocol": self.protocol.as_str(),
                "provider": self.cfg.name,
                "model": self.cfg.model,
                "status": self.status,
                "input_tokens": usage.input,
                "output_tokens": usage.output,
                "latency_ms": self.started.elapsed().as_millis() as u64,
                "request_sha256": self.request_sha256,
                "response_sha256": response_sha256,
            });
            journal(&self.ctx, self.run, CALLS_STREAM, event).await;
        });
    }
}

/// Keeps one event of a run in a stream of its org.
async fn journal(ctx: &AppContext, run: RunPrincipal, stream: &str, event: Value) {
    let Some(settings) = OpenobserveSettings::from_config(&ctx.config) else {
        return;
    };
    let client = Client::new(&settings);
    let written = async {
        let creds = ensure_org_credentials(&ctx.db, &client, run.org_id).await?;
        client
            .ingest_json(&creds.o2_org, stream, &[event], &creds.email_passcode)
            .await
    };
    if let Err(e) = written.await {
        tracing::warn!(error = %e, run = %run.id, "gateway call not journaled");
    }
}

/// Reads a streamed answer as it passes: its fingerprint and the usage of its events.
/// Dropped at the end of the stream or when the engine hangs up; either way the call is
/// recorded with what went through.
struct Tap {
    upstream: reqwest::Response,
    hasher: Sha256,
    usage: LlmUsageCount,
    line: Vec<u8>,
    record: Option<Record>,
}

impl Tap {
    fn observe(&mut self, chunk: &[u8]) {
        self.hasher.update(chunk);
        for &b in chunk {
            if b != b'\n' {
                // An event line is small; a longer one is not read, only passed on.
                if self.line.len() < LINE_MAX {
                    self.line.push(b);
                }
                continue;
            }
            let line = std::mem::take(&mut self.line);
            if let Some(data) = line.strip_prefix(b"data:") {
                if let Ok(event) = serde_json::from_slice::<Value>(data.trim_ascii()) {
                    self.usage.read_event(&event);
                }
            }
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        if let Some(record) = self.record.take() {
            let sha = format!(
                "sha256:{}",
                hex::encode(std::mem::take(&mut self.hasher).finalize())
            );
            record.finish(self.usage, sha);
        }
    }
}

/// The request as sent upstream: the org's model and call settings (D1295) in place of the
/// engine's, and the usage asked for in an OpenAI stream.
fn rewrite(
    protocol: Protocol,
    mut body: Value,
    model: &str,
    settings: &pnex_core::LlmCallSettings,
) -> Result<(Value, bool), GatewayError> {
    let Some(obj) = body.as_object_mut() else {
        return Err(GatewayError::Invalid);
    };
    obj.insert("model".into(), json!(model));
    if let Some(n) = settings.max_output_tokens {
        // Newer OpenAI models take `max_completion_tokens`: keep the engine's field.
        let field = if obj.contains_key("max_completion_tokens") {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        obj.insert(field.into(), json!(n));
    }
    if let Some(effort) = settings.reasoning_effort {
        match protocol {
            Protocol::OpenAi => {
                let effort = crate::services::ai::provider::openai_effort(effort);
                obj.insert("reasoning_effort".into(), json!(effort));
            }
            Protocol::Anthropic => {
                obj.entry("output_config")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .ok_or(GatewayError::Invalid)?
                    .insert("effort".into(), json!(effort.as_str()));
            }
        }
    }
    let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
    if stream && protocol == Protocol::OpenAi {
        obj.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    Ok((body, stream))
}

fn upstream_url(protocol: Protocol, cfg: &ResolvedAiConfig) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    match protocol {
        Protocol::Anthropic => {
            let root = base
                .strip_suffix("/v1/messages")
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base);
            format!("{root}/v1/messages")
        }
        Protocol::OpenAi => format!("{base}/chat/completions"),
    }
}

/// Counts one call against the run and the day of its org. A counter that fails refuses.
async fn charge(ctx: &AppContext, run: RunPrincipal) -> Result<(), GatewayError> {
    use crate::services::flow_ai::{count_daily, FlowAiError};
    if !agent_runs::take_call(&ctx.db, run)
        .await
        .map_err(|e| GatewayError::Upstream(e.to_string()))?
    {
        return Err(GatewayError::RunBudget);
    }
    match count_daily(ctx, "llm-agent", run.org_id, daily_cap(ctx)).await {
        Ok(()) => Ok(()),
        Err(FlowAiError::Quota(n)) => Err(GatewayError::OrgQuota(n)),
        Err(_) => Err(GatewayError::Upstream("the daily counter failed".into())),
    }
}

/// One call of a run through the gateway.
pub async fn forward(
    ctx: &AppContext,
    run: RunPrincipal,
    protocol: Protocol,
    headers: &HeaderMap,
    body: Bytes,
) -> Result<Response, GatewayError> {
    let cfg = match run.provider_id {
        Some(id) => {
            crate::services::ai::config::resolve_provider(&ctx.db, &ctx.config, run.org_id, id)
                .await
        }
        None => {
            crate::services::ai::config::resolve(
                &ctx.db,
                &ctx.config,
                run.org_id,
                pnex_core::LlmUsage::Agent,
            )
            .await
        }
    }
    .ok_or(GatewayError::NotConfigured)?;
    let speaks = match cfg.provider {
        Provider::Anthropic => Protocol::Anthropic,
        Provider::OpenAiCompat => Protocol::OpenAi,
    };
    if speaks != protocol {
        return Err(GatewayError::ProtocolMismatch);
    }
    let parsed: Value = serde_json::from_slice(&body).map_err(|_| GatewayError::Invalid)?;
    let (request, stream) = rewrite(protocol, parsed, &cfg.model, &cfg.settings)?;
    charge(ctx, run).await?;
    let mut call = crate::services::ai::agent::shared_http()
        .post(upstream_url(protocol, &cfg))
        .timeout(cfg.timeout)
        .json(&request);
    call = match protocol {
        Protocol::Anthropic => {
            let mut call = call.header("x-api-key", &cfg.api_key);
            for name in FORWARDED {
                if let Some(v) = headers.get(name) {
                    call = call.header(name, v);
                }
            }
            if !headers.contains_key("anthropic-version") {
                call = call.header("anthropic-version", "2023-06-01");
            }
            call
        }
        Protocol::OpenAi => call.bearer_auth(&cfg.api_key),
    };
    let started = Instant::now();
    let upstream = call
        .send()
        .await
        .map_err(|e| GatewayError::Upstream(e.without_url().to_string()))?;
    let status = upstream.status();
    let content_type = upstream
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .cloned();
    let record = Record {
        ctx: ctx.clone(),
        run,
        protocol,
        cfg: ResolvedAiConfig {
            api_key: String::new(),
            ..cfg.clone()
        },
        status: status.as_u16(),
        started,
        request_sha256: sha256(request.to_string().as_bytes()),
    };
    let mut response = if stream && status.is_success() {
        let tap = Tap {
            upstream,
            hasher: Sha256::new(),
            usage: LlmUsageCount::default(),
            line: Vec::new(),
            record: Some(record),
        };
        let chunks = futures_util::stream::unfold(Some(tap), |tap| async move {
            let mut tap = tap?;
            match tap.upstream.chunk().await {
                Ok(Some(chunk)) => {
                    tap.observe(&chunk);
                    Some((Ok::<Bytes, std::io::Error>(chunk), Some(tap)))
                }
                Ok(None) => None,
                Err(e) => Some((Err(std::io::Error::other(e.without_url())), None)),
            }
        });
        Response::new(Body::from_stream(chunks))
    } else {
        // The provider address is the org's: its answer is read within a bound.
        let mut upstream = upstream;
        let mut answer = Vec::new();
        while let Some(chunk) = upstream
            .chunk()
            .await
            .map_err(|e| GatewayError::Upstream(e.without_url().to_string()))?
        {
            if answer.len() + chunk.len() > ANSWER_MAX {
                return Err(GatewayError::Upstream("answer too large".into()));
            }
            answer.extend_from_slice(&chunk);
        }
        let usage = serde_json::from_slice::<Value>(&answer)
            .map(|v| LlmUsageCount::of_body(&v))
            .unwrap_or_default();
        record.finish(usage, sha256(&answer));
        Response::new(Body::from(answer))
    };
    *response.status_mut() =
        StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    if let Some(ct) = content_type {
        response
            .headers_mut()
            .insert(axum::http::header::CONTENT_TYPE, ct);
    }
    Ok(response.into_response())
}

/// One question of a run to PneX (code-map.md D1373): a tool its agent's record names, run
/// with the rights and the clearances of the service account of the agent.
pub async fn ask(
    ctx: &AppContext,
    run: RunPrincipal,
    name: &str,
    args: &Value,
) -> Result<Value, GatewayError> {
    let db = &ctx.db;
    let unread = |e: sea_orm::DbErr| GatewayError::Upstream(e.to_string());
    // A run started without an agent has no account, hence no right. A run that answers
    // an exposed flow has no hosted tool: none hides what its caller may not read yet
    // (business-automation.md D1419).
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT a.agent_id, a.created_by, g.role, s.user_id FROM agent_runs a \
             JOIN agents g ON g.id = a.agent_id AND g.org_id = a.org_id \
             JOIN agent_versions v ON v.agent_id = a.agent_id AND v.number = a.agent_version \
             JOIN iam_service_accounts s ON s.id = g.service_account_id AND s.org_id = a.org_id \
             WHERE a.org_id = $1 AND a.id = $2 AND a.flow_run_id IS NULL \
               AND v.spec->'tools' @> jsonb_build_array($3::text)",
            vec![run.org_id.into(), run.id.into(), name.into()],
        ))
        .await
        .map_err(unread)?
        .filter(|_| pnex_core::agents::HOSTED_TOOLS.contains(&name))
        .ok_or(GatewayError::ToolDenied)?;
    let agent_id: uuid::Uuid = row.try_get("", "agent_id").map_err(unread)?;
    let role: String = row.try_get("", "role").map_err(unread)?;
    let user: i64 = row.try_get("", "user_id").map_err(unread)?;
    let launcher: Option<i64> = row.try_get("", "created_by").map_err(unread)?;
    charge(ctx, run).await?;
    let grants = crate::services::iam::store::grants(db, run.org_id, user, None)
        .await
        .map_err(unread)?;
    // The run holds what both the agent and who started it hold (agents.md D757).
    let grants = match launcher {
        None => return Err(GatewayError::ToolDenied),
        Some(l) if l == user => grants,
        Some(l) => crate::services::flow_runs::held_by(db, run.org_id, &grants, l)
            .await
            .map_err(unread)?
            .ok_or(GatewayError::ToolDenied)?,
    };
    let source_ref = format!("agent:{agent_id}");
    let deps = ToolDeps {
        db,
        org_id: run.org_id,
        grants,
        prov: pnex_core::provenance::Provenance {
            source_ref: source_ref.clone(),
            ai_generated: true,
            ..Default::default()
        },
        o2: None,
        config: Some(&ctx.config),
        app: Some(ctx),
        actor: Some(Actor {
            source_dates: false,
            performer: Some(pnex_core::ontology::schema::Performer::Agent),
            transitions: Default::default(),
            user_id: Some(user),
            role: if role == "member" {
                OrgMemberRole::Member
            } else {
                OrgMemberRole::Viewer
            },
            source_ref,
            ai: AiMark {
                generated: true,
                ..Default::default()
            },
        }),
        frozen_at: None,
        caller: None,
        scope: None,
        headers: None,
    };
    let answer = match hidden_from(db, run.org_id, launcher, &args["params"]).await {
        Err(e) => Err(unread(e)),
        Ok(true) => Err(GatewayError::Tool(ToolError {
            message: "the person who started this run is not cleared for this Table".into(),
            code: Some(pnex_core::err_codes::MARKING_REQUIRED),
            args: None,
        })),
        Ok(false) => tools::execute(&deps, name, args)
            .await
            .map(|out| out.value)
            .map_err(GatewayError::Tool),
    };
    let status = match &answer {
        Ok(_) => "ok",
        Err(GatewayError::Tool(e)) => e.code.unwrap_or("refused"),
        Err(_) => "failed",
    };
    let event = json!({
        "_timestamp": Utc::now().timestamp_micros(),
        "run_id": run.id.to_string(),
        "agent_id": agent_id.to_string(),
        "tool": name,
        "question": args["question"].as_str().map(|q| q.chars().take(80).collect::<String>()),
        "status": status,
    });
    let ctx = ctx.clone();
    tokio::spawn(async move { journal(&ctx, run, TOOLS_STREAM, event).await });
    answer
}

/// Whether `params` name a marked Table that the person who started the run may not read:
/// the outputs of the run go to that person.
async fn hidden_from(
    db: &sea_orm::DatabaseConnection,
    org_id: i64,
    launcher: Option<i64>,
    params: &Value,
) -> Result<bool, sea_orm::DbErr> {
    let names: Vec<&str> = params
        .as_object()
        .into_iter()
        .flat_map(|m| m.values().filter_map(Value::as_str))
        .collect();
    Ok(db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 AS ok FROM datasets d JOIN dataset_markings dm ON dm.dataset_id = d.id \
             WHERE d.org_id = $1 AND $2::jsonb ? d.name AND NOT EXISTS ( \
               SELECT 1 FROM clearances c WHERE c.marking_id = dm.marking_id \
                 AND c.user_id = $3 AND c.revoked_at IS NULL AND c.expires_at > now()) LIMIT 1",
            vec![org_id.into(), json!(names).into(), launcher.into()],
        ))
        .await?
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_org_model_replaces_the_engine_model() {
        let (body, stream) = rewrite(
            Protocol::Anthropic,
            json!({ "model": "whatever", "stream": true, "messages": [] }),
            "org-model",
            &Default::default(),
        )
        .unwrap();
        assert_eq!(body["model"], "org-model");
        assert!(stream);
        assert!(body.get("stream_options").is_none());
        let (body, _) = rewrite(
            Protocol::OpenAi,
            json!({ "model": "x", "stream": true }),
            "m",
            &Default::default(),
        )
        .unwrap();
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(rewrite(Protocol::OpenAi, json!([1]), "m", &Default::default()).is_err());
    }

    #[test]
    fn the_call_settings_replace_the_engine_values() {
        let settings = pnex_core::LlmCallSettings {
            max_output_tokens: Some(9000),
            reasoning_effort: Some(pnex_core::LlmReasoningEffort::Low),
            ..Default::default()
        };
        let sent = |protocol, body| rewrite(protocol, body, "m", &settings).unwrap().0;
        let body = sent(
            Protocol::Anthropic,
            json!({ "max_tokens": 10, "output_config": { "format": "f" } }),
        );
        assert_eq!(body["max_tokens"], 9000);
        assert_eq!(
            body["output_config"],
            json!({ "format": "f", "effort": "low" })
        );
        let body = sent(Protocol::OpenAi, json!({ "max_completion_tokens": 10 }));
        assert_eq!(body["max_completion_tokens"], 9000);
        assert!(body.get("max_tokens").is_none());
        assert_eq!(body["reasoning_effort"], "low");
    }
}
