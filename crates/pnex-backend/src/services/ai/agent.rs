//! Bounded agent loop: messages → tool_calls → execution → … until
//! a final text answer or the iteration bound (in which case an answer
//! without tools is forced).
//!
//! Bounds: `MAX_ITERATIONS` LLM calls max per user turn (cost/latency
//! budget bounded by construction), `MAX_TOKENS` per call, HTTP timeout
//! per call. History is short (the front only sends the text of
//! previous turns), no context window management.

use std::time::Duration;

use super::config::ResolvedAiConfig;
use super::error::AiError;
use super::provider::{AiChatRequest, Msg, Provider, ToolSpec, Usage};
use super::tools::{self, ToolDeps, ToolError, ToolOutcome, ToolTrace};
use crate::services::agent_watch::{Doubt, Watch};

/// LLM calls per user turn, unless the provider sets its own bound (D1295).
pub const MAX_ITERATIONS: usize = 6;
/// max_tokens per LLM call, unless the provider sets its own budget (D1295).
pub const MAX_TOKENS: u32 = 4096;
/// Ceiling of ONE LLM call; each request sets its provider's own timeout
/// (`ResolvedAiConfig::timeout`), which overrides this one.
pub const REQUEST_TIMEOUT_SECS: u64 = pnex_core::LLM_TIMEOUT_MAX_SECS as u64;

/// Process-wide HTTP client of the agent loop (connection pool + TLS
/// session reuse across turns; cheap `Arc` clone).
pub fn shared_http() -> &'static reqwest::Client {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    HTTP.get_or_init(|| {
        // Egress guard (R8, SEC-14): internal addresses refused at
        // resolution.
        pnex_core::egress::guarded(reqwest::Client::builder())
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            // An LLM API never redirects: following one would let an org's
            // provider URL bounce the platform onto an internal host (R8).
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client")
    })
}

/// Process-wide HTTP client of the connector probe (short timeout).
pub fn shared_probe_http() -> &'static reqwest::Client {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    HTTP.get_or_init(|| {
        pnex_core::egress::guarded(reqwest::Client::builder())
            .timeout(Duration::from_secs(30))
            // An LLM API never redirects: following one would let an org's
            // provider URL bounce the platform onto an internal host (R8).
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client")
    })
}

/// Answer of a full user turn.
pub struct AgentReply {
    pub answer: String,
    /// Trace of the executed tools (for the collapsible UI bubble).
    pub tool_trace: Vec<ToolTrace>,
    /// Sum of the tokens of all the turn's calls.
    pub usage: Usage,
}

/// How a loop treats its tools and its model calls: the chat assistant ([`Chat`], the
/// behaviour of a user turn) or an internal agent (`services::internal_agents`, D785).
pub(crate) trait LoopPolicy {
    /// Why the policy ended the loop before its answer.
    type Stop;
    /// The tools the model is offered.
    fn specs(&self) -> Vec<ToolSpec>;
    /// A tool the model may call; any other is refused as unknown.
    fn allows(&self, name: &str) -> bool;
    /// Model calls of the loop, the last one forced without tools.
    fn max_calls(&self) -> usize;
    /// Before each model call: a spent budget or a stop ends the loop.
    async fn before_call(&mut self) -> Result<(), Self::Stop>;
    /// After each model call, with its usage and text.
    async fn after_call(&mut self, usage: &Usage, text: Option<&str>);
    /// Who the `llm_usage` events of the loop belong to (D1109).
    fn usage_source(&self) -> super::usage::Source;
    /// Before each tool call (`loop_guard`).
    fn before_tool(&mut self, name: &str, arguments: &serde_json::Value) -> Result<(), Self::Stop>;
    /// A call out of the scope of the run (business-automation.md D1419): refused and
    /// traced, the loop goes on.
    fn refuses(&mut self, _name: &str, _arguments: &serde_json::Value) -> Option<String> {
        None
    }
    /// Every write becomes a proposal (agents); else a write is held only once the loop
    /// read untrusted content (chat, SEC-71).
    fn proposes_writes(&self) -> bool;
    /// A write turned into a proposal: its trace entry and what the model reads. `doubt`:
    /// the loop read untrusted content before it (D840), or a rule found something (D1477).
    async fn propose(
        &mut self,
        name: &str,
        arguments: &serde_json::Value,
        doubt: &Doubt,
    ) -> (ToolTrace, String);
    /// A detection rule found something, or the rules could not be read (D1477).
    fn doubted(&mut self, _doubt: &Doubt) {}
    /// After each tool call, with its trace entry.
    async fn after_tool(&mut self, entry: &ToolTrace);
}

/// Why a loop ended without an answer.
#[derive(Debug)]
pub(crate) enum LoopEnd<S> {
    Ai(AiError),
    Stop(S),
}

impl<S> From<AiError> for LoopEnd<S> {
    fn from(e: AiError) -> Self {
        Self::Ai(e)
    }
}

/// LLM calls of one user turn on this provider.
pub fn turn_calls(cfg: &ResolvedAiConfig) -> usize {
    cfg.settings
        .assistant_max_calls
        .map_or(MAX_ITERATIONS, |n| n as usize)
}

/// The chat assistant: every registry tool, [`turn_calls`] calls, writes held after
/// untrusted content.
pub(crate) struct Chat<'a> {
    /// Frozen conversation (D902): only the tools of `frozen::TOOLS`.
    pub frozen: bool,
    /// Conversation whose turn in progress shows each tool call (D1072).
    pub progress: (&'a sea_orm::DatabaseConnection, uuid::Uuid),
    pub max_calls: usize,
}

impl LoopPolicy for Chat<'_> {
    type Stop = std::convert::Infallible;
    fn specs(&self) -> Vec<ToolSpec> {
        tools::tool_specs()
            .into_iter()
            .filter(|s| !self.frozen || super::frozen::policy(s.name).is_some())
            .collect()
    }
    fn allows(&self, name: &str) -> bool {
        !self.frozen || super::frozen::policy(name).is_some()
    }
    fn max_calls(&self) -> usize {
        self.max_calls
    }
    async fn before_call(&mut self) -> Result<(), Self::Stop> {
        Ok(())
    }
    async fn after_call(&mut self, _usage: &Usage, _text: Option<&str>) {}
    fn usage_source(&self) -> super::usage::Source {
        super::usage::Source::Assistant
    }
    fn before_tool(&mut self, _: &str, _: &serde_json::Value) -> Result<(), Self::Stop> {
        Ok(())
    }
    fn proposes_writes(&self) -> bool {
        false
    }
    async fn propose(
        &mut self,
        name: &str,
        arguments: &serde_json::Value,
        doubt: &Doubt,
    ) -> (ToolTrace, String) {
        (held(name, arguments, doubt), HELD_NOTE.to_string())
    }
    async fn after_tool(&mut self, entry: &ToolTrace) {
        let (db, id) = self.progress;
        super::conversations::push_pending(db, id, &super::conversations::trace_dto(entry)).await;
    }
}

/// Runs a user turn: loops until a text answer or
/// the iteration bound (last call **without tools** to force the
/// conclusion).
pub async fn run_turn(
    deps: &ToolDeps<'_>,
    cfg: &ResolvedAiConfig,
    provider: Provider,
    system: String,
    history: Vec<Msg>,
    conversation: uuid::Uuid,
) -> Result<AgentReply, AiError> {
    run_loop(
        deps,
        cfg,
        provider,
        system,
        history,
        &mut Chat {
            frozen: deps.frozen_at.is_some(),
            progress: (deps.db, conversation),
            max_calls: turn_calls(cfg),
        },
    )
    .await
    .map_err(|e| match e {
        LoopEnd::Ai(e) => e,
        LoopEnd::Stop(never) => match never {},
    })
}

/// One `llm_usage` event per model call of the loop (D1109); none in unit
/// tests (no app context).
fn record_usage<P: LoopPolicy>(deps: &ToolDeps<'_>, cfg: &ResolvedAiConfig, policy: &P, u: &Usage) {
    if let Some(app) = deps.app {
        super::usage::record(
            app,
            deps.org_id,
            cfg,
            policy.usage_source(),
            u.input_tokens,
            u.output_tokens,
        );
    }
}

fn add(total: Usage, turn: &Usage) -> Usage {
    Usage {
        input_tokens: total.input_tokens + turn.input_tokens,
        output_tokens: total.output_tokens + turn.output_tokens,
    }
}

/// The bounded loop under a policy.
pub(crate) async fn run_loop<P: LoopPolicy>(
    deps: &ToolDeps<'_>,
    cfg: &ResolvedAiConfig,
    provider: Provider,
    system: String,
    history: Vec<Msg>,
    policy: &mut P,
) -> Result<AgentReply, LoopEnd<P::Stop>> {
    let http = shared_http();
    let specs = policy.specs();
    let mut messages = history;
    let mut trace: Vec<ToolTrace> = Vec::new();
    let mut usage_total = Usage::default();
    // Told once the turn read untrusted outside content (SEC-71), or a rule found something.
    let mut doubt = Doubt::default();
    let watch = Watch::new(deps.db, deps.org_id, &mut doubt).await;
    if policy.proposes_writes() {
        // The task of an agent may quote a third party; in the chat, a person writes.
        for m in &messages {
            if let Msg::User { text } = m {
                watch.task(text, &mut doubt).await;
            }
        }
    }
    let mut told = 0;

    // Tool-enabled calls; the forced final answer below is the last of the
    // `max_calls` calls (O48).
    for _iteration in 0..policy.max_calls().saturating_sub(1) {
        policy.before_call().await.map_err(LoopEnd::Stop)?;
        let req = AiChatRequest {
            system: system.clone(),
            messages: &messages,
            tools: &specs,
            max_tokens: MAX_TOKENS,
        };
        let turn = provider.chat(http, cfg, &req).await?;
        usage_total = add(usage_total, &turn.usage);
        record_usage(deps, cfg, policy, &turn.usage);
        policy.after_call(&turn.usage, turn.text.as_deref()).await;

        // Final text answer → turn done.
        if turn.tool_calls.is_empty() {
            let text = turn.text.unwrap_or_default();
            // A call the server could not parse (malformed JSON) comes back as text:
            // ask again, never show it as the answer.
            if text.contains("<tool_call>") {
                tracing::warn!("assistant tool call left in text, asked again");
                messages.push(Msg::User {
                    text: format!("{MALFORMED_CALL}\n{text}"),
                });
                continue;
            }
            // Qwen3 may stop with nothing to say (its reasoning spent the
            // budget, or the lookups found nothing): ask for the answer.
            if text.trim().is_empty() {
                tracing::warn!("assistant answer empty, asked again");
                messages.push(Msg::User {
                    text: EMPTY_ANSWER.into(),
                });
                continue;
            }
            return Ok(AgentReply {
                answer: answer_of(Some(text)),
                tool_trace: trace,
                usage: usage_total,
            });
        }

        // ── Sequential execution of the requested tools ──
        messages.push(Msg::Assistant {
            text: turn.text.clone(),
            tool_calls: turn.tool_calls.clone(),
        });
        for call in turn.tool_calls {
            policy
                .before_tool(&call.name, &call.arguments)
                .map_err(LoopEnd::Stop)?;
            let out_of_scope = policy.refuses(&call.name, &call.arguments);
            if !policy.allows(&call.name) || out_of_scope.is_some() {
                let refused: Result<ToolOutcome, ToolError> = Err(out_of_scope
                    .unwrap_or_else(|| {
                        format!(
                    "unknown tool: {} — only the tools listed in this conversation are available",
                    call.name
                )
                    })
                    .into());
                let (entry, content) = traced(&call.name, &call.arguments, refused);
                policy.after_tool(&entry).await;
                trace.push(entry);
                messages.push(Msg::ToolResult {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    content,
                    is_error: true,
                });
                continue;
            }
            watch.call(&call.name, &call.arguments, &mut doubt).await;
            tell(policy, &doubt, &mut told);
            let waits = doubt.tainted || doubt.found();
            if is_write_tool(&call.name) && (waits || policy.proposes_writes()) {
                // Held or proposed, not run: a human decides (SEC-71, D785).
                // A refused permission is still reported as a refusal.
                if let Err(err) = tools::authorize_tool(deps, &call.name) {
                    let (entry, content) = traced(&call.name, &call.arguments, Err(err));
                    policy.after_tool(&entry).await;
                    trace.push(entry);
                    messages.push(Msg::ToolResult {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        content,
                        is_error: true,
                    });
                    continue;
                }
                tracing::info!(tool = %call.name, "assistant write held for a human decision");
                let (entry, content) = policy.propose(&call.name, &call.arguments, &doubt).await;
                policy.after_tool(&entry).await;
                trace.push(entry);
                messages.push(Msg::ToolResult {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    content,
                    is_error: false,
                });
                continue;
            }
            // Tainted as soon as it is called: even its error may carry
            // outside content.
            doubt.tainted |= UNTRUSTED_TOOLS.contains(&call.name.as_str());
            let outcome = tools::execute(deps, &call.name, &call.arguments).await;
            let is_error = outcome.is_err();
            let (entry, content) = traced(&call.name, &call.arguments, outcome);
            watch.answer(&call.name, &content, &mut doubt).await;
            tell(policy, &doubt, &mut told);
            policy.after_tool(&entry).await;
            trace.push(entry);
            messages.push(Msg::ToolResult {
                id: call.id.clone(),
                name: call.name.clone(),
                content,
                is_error,
            });
        }
    }

    // Iteration bound reached: last call WITHOUT tools to force
    // a text conclusion (the agent budget stays bounded).
    messages.push(Msg::User {
        text: "(tool limit reached for this turn — answer the user now without calling a tool)"
            .into(),
    });
    policy.before_call().await.map_err(LoopEnd::Stop)?;
    let req = AiChatRequest {
        system,
        messages: &messages,
        tools: &[],
        max_tokens: MAX_TOKENS,
    };
    let turn = provider.chat(http, cfg, &req).await?;
    usage_total = add(usage_total, &turn.usage);
    record_usage(deps, cfg, policy, &turn.usage);
    policy.after_call(&turn.usage, turn.text.as_deref()).await;
    Ok(AgentReply {
        answer: answer_of(turn.text),
        tool_trace: trace,
        usage: usage_total,
    })
}

const EMPTY_ANSWER: &str = "(your last answer was empty — answer the user now from what the tools returned; say plainly what was not found)";

const MALFORMED_CALL: &str = "(your last tool call was not valid JSON and did not run — call the tool again with valid JSON arguments, or answer the user)";

/// Tells the policy what is new in `doubt`; `told`: what it knows already.
fn tell<P: LoopPolicy>(policy: &mut P, doubt: &Doubt, told: &mut usize) {
    let now = doubt.rules.len() + usize::from(doubt.unread);
    if now > *told {
        policy.doubted(doubt);
        *told = now;
    }
}

/// The answer shown to the user: without any tool call the model wrote as text.
fn answer_of(text: Option<String>) -> String {
    let mut text = text.unwrap_or_default();
    while let Some(start) = text.find("<tool_call>") {
        let end = text[start..]
            .find("</tool_call>")
            .map_or(text.len(), |e| start + e + "</tool_call>".len());
        text.replace_range(start..end, "");
    }
    if text.trim().is_empty() {
        "(the model returned an empty answer)".to_string()
    } else {
        text.trim().to_string()
    }
}

/// Tools whose output carries content from outside the platform: mail
/// bodies and subjects, website pages and extracts, uploaded documents.
/// Once one ran, the turn is tainted: its write tools wait for the human
/// (SEC-71).
pub const UNTRUSTED_TOOLS: &[&str] = &[
    "instruction_revisions",
    "list_mails",
    "read_mail",
    "ask_outpost_read",
    "case_outpost_reads",
    "try_site_recipe",
    "get_site_recipe_run",
    "search_docs",
    "read_chunk",
    "open_page",
    "read_note",
    "query_code",
];

/// What the model reads instead of the result of a held write.
const HELD_NOTE: &str = "NOT RUN: this turn read untrusted outside content, or a detection rule found something in it, so this write waits for the user's confirmation. It is shown to the user with a Confirm button; tell the user what you prepared and ask them to check and confirm it. Do not retry it.";

/// A write tool: its registry permission writes. Proposals are not: they
/// run nothing, the human acts from their button.
pub fn is_write_tool(name: &str) -> bool {
    // A navigation acts on a site from a browser: held like a write.
    matches!(pnex_api_contract::iam::tool(name), Some(Some(p)) if p.ends_with(":write") || p == "browse:use")
        && !name.starts_with("propose_")
}

/// Trace entry of a held write: the full arguments are what the human
/// confirms (`conversations::pending_action`).
fn held(name: &str, arguments: &serde_json::Value, doubt: &Doubt) -> ToolTrace {
    let mut args = doubt.evidence();
    args["tool"] = name.into();
    ToolTrace {
        name: name.to_string(),
        arguments: arguments.clone(),
        ok: false,
        summary: format!("{name} not run: waiting for the user's confirmation"),
        summary_key: None,
        flow_id: None,
        code: Some(pnex_core::err_codes::AI_CONFIRM_REQUIRED),
        args: Some(args),
    }
}

/// Trace entry and model-facing content of one executed call.
fn traced(
    name: &str,
    arguments: &serde_json::Value,
    outcome: Result<ToolOutcome, ToolError>,
) -> (ToolTrace, String) {
    match outcome {
        Ok(outcome) => {
            tracing::info!(tool = %name, "assistant tool executed");
            let summary = tools::summarize(name, &outcome);
            let entry = ToolTrace {
                name: name.to_string(),
                arguments: arguments.clone(),
                ok: true,
                summary: summary.text,
                summary_key: Some(summary.key),
                flow_id: outcome.flow_id,
                code: None,
                args: Some(summary.args),
            };
            (entry, outcome.value.to_string())
        }
        Err(err) => {
            tracing::info!(tool = %name, error = %err.message, "assistant tool failed");
            let entry = ToolTrace {
                name: name.to_string(),
                arguments: arguments.clone(),
                ok: false,
                summary: err.message.clone(),
                summary_key: None,
                flow_id: None,
                code: err.code,
                args: err.args,
            };
            (entry, err.message)
        }
    }
}

/// Runs a held write the user confirmed, with the arguments the human saw:
/// the same `execute` path, so the caller's rights, the org scoping and
/// `expected_version` are checked again. No LLM call.
pub async fn run_confirmed(
    deps: &ToolDeps<'_>,
    name: &str,
    arguments: &serde_json::Value,
) -> AgentReply {
    let outcome = tools::execute(deps, name, arguments).await;
    let (entry, _) = traced(name, arguments, outcome);
    AgentReply {
        answer: String::new(),
        tool_trace: vec![entry],
        usage: Usage::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_call_written_as_text_is_not_shown() {
        let call = "<tool_call>\n{\"name\": \"query_ontology\", \"arguments\": {}}]}\n</tool_call>";
        assert_eq!(answer_of(Some(format!("Voici :\n{call}"))), "Voici :");
        assert_eq!(
            answer_of(Some(call.into())),
            "(the model returned an empty answer)"
        );
        assert_eq!(
            answer_of(Some("<tool_call>{".into())),
            "(the model returned an empty answer)"
        );
        assert_eq!(answer_of(Some("Bonjour".into())), "Bonjour");
    }

    #[test]
    fn writes_are_held_reads_and_proposals_are_not() {
        for name in [
            "update_flow",
            "create_object",
            "try_site_recipe",
            "update_notification_template",
        ] {
            assert!(is_write_tool(name), "{name}");
        }
        for name in [
            "read_mail",
            "get_flow",
            "propose_action",
            "propose_site_recipe",
            "unknown",
        ] {
            assert!(!is_write_tool(name), "{name}");
        }
        for name in UNTRUSTED_TOOLS {
            assert!(
                pnex_api_contract::iam::tool(name).is_some(),
                "{name} not a registry tool"
            );
        }
    }
}
