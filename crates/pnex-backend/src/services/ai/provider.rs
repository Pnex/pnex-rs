//! LLM provider abstraction — a single normalized internal format
//! (`Msg`/`ToolCall`/`ToolSpec`/`AiTurn`); each provider maps
//! from/to its wire protocol. Zero new dependency: reqwest
//! (rustls + json, already in the tree).
//!
//! ## Native Anthropic
//! `POST {base}/v1/messages`, headers `x-api-key` +
//! `anthropic-version: 2023-06-01`. Consecutive `tool_result`s are
//! grouped into **one** `role=user` message (otherwise the API returns 400).
//!
//! ## OpenAI-compatible (OpenAI, Ollama, vLLM, OpenRouter…)
//! `POST {base}/chat/completions` where `base_url` points to the version
//! root (e.g. `https://api.openai.com/v1`). Tool_call `arguments`
//! is a **JSON string** to parse; each `tool_result` becomes a
//! `role=tool` message (order preserved).

use pnex_core::LlmReasoningEffort;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::config::ResolvedAiConfig;
use super::error::AiError;

/// LLM protocol; its name is also the stored value
/// (`llm_providers.kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    OpenAiCompat,
}

impl Provider {
    /// Lenient parsing (default `anthropic`, the DB default value).
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("openai_compat") {
            Provider::OpenAiCompat
        } else {
            Provider::Anthropic
        }
    }

    /// Stored value (`llm_providers.kind`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::OpenAiCompat => "openai_compat",
        }
    }
}

// ───────────────── Normalized types (the agent loop only sees these) ─────────────────

/// Conversation message, neutral internal format.
#[derive(Clone, Debug)]
pub enum Msg {
    User {
        text: String,
    },
    /// User turn with one JPEG image (base64), for vision-language models
    /// (vision_caption node, D195).
    UserImage {
        text: String,
        jpeg_b64: String,
    },
    Assistant {
        text: Option<String>,
        tool_calls: Vec<ToolCall>,
    },
    /// Tool result — re-represented by the provider's protocol.
    ToolResult {
        id: String,
        name: String,
        content: String,
        is_error: bool,
    },
}

/// Tool call requested by the model.
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// Tool declaration (JSON Schema of the body).
#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

/// Request of a conversation turn.
pub struct AiChatRequest<'a> {
    pub system: String,
    pub messages: &'a [Msg],
    pub tools: &'a [ToolSpec],
    pub max_tokens: u32,
}

/// Normalized stop reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Other(String),
}

/// Usage of one call.
#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// A model turn: text and/or tool calls.
#[derive(Clone, Debug, Default)]
pub struct AiTurn {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub stop_reason: Option<StopReason>,
    pub usage: Usage,
}

impl Provider {
    /// One conversation turn → one assistant block (text and/or tool_use).
    pub async fn chat(
        &self,
        http: &Client,
        cfg: &ResolvedAiConfig,
        req: &AiChatRequest<'_>,
    ) -> Result<AiTurn, AiError> {
        match self {
            Provider::Anthropic => anthropic_chat(http, cfg, req).await,
            Provider::OpenAiCompat => openai_chat(http, cfg, req).await,
        }
    }
}

// ─────────────────────────── Anthropic side ───────────────────────────

/// Blocks of the Anthropic response body (text | tool_use).
#[derive(Clone, Debug, Deserialize)]
struct AnthropicBlock {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    input: Option<Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct AnthropicResponse {
    #[serde(default)]
    content: Vec<AnthropicBlock>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Clone, Debug, Deserialize)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}
#[derive(Serialize)]
struct AnthropicTool<'a> {
    name: &'a str,
    description: &'a str,
    input_schema: &'a Value,
}

#[derive(Serialize)]
struct AnthropicMessage {
    role: &'static str,
    content: Value,
}

#[derive(Serialize)]
struct AnthropicRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: &'a str,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<AnthropicTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<Value>,
}

/// Answer budget of a call: the one set on the provider, else the caller's (D1295).
fn max_tokens(cfg: &ResolvedAiConfig, req: &AiChatRequest<'_>) -> u32 {
    cfg.settings.max_output_tokens.unwrap_or(req.max_tokens)
}

/// `reasoning_effort` of the OpenAI protocol, where `none` turns the reasoning off.
pub fn openai_effort(effort: LlmReasoningEffort) -> &'static str {
    match effort {
        LlmReasoningEffort::Off => "none",
        e => e.as_str(),
    }
}

/// Builds the Anthropic wire messages. Consecutive `ToolResult`s are
/// grouped into **one** `role=user` message (API contract: two
/// user messages in a row or an isolated tool_result outside a group = 400).
fn build_anthropic_messages(msgs: &[Msg]) -> Vec<AnthropicMessage> {
    let mut out: Vec<AnthropicMessage> = Vec::new();
    let mut i = 0;
    while i < msgs.len() {
        match &msgs[i] {
            Msg::User { text } => {
                out.push(AnthropicMessage {
                    role: "user",
                    content: json!(text),
                });
                i += 1;
            }
            Msg::UserImage { text, jpeg_b64 } => {
                out.push(AnthropicMessage {
                    role: "user",
                    content: json!([
                        {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": jpeg_b64}},
                        {"type": "text", "text": text},
                    ]),
                });
                i += 1;
            }
            Msg::Assistant { text, tool_calls } => {
                let mut blocks: Vec<Value> = Vec::new();
                if let Some(t) = text {
                    if !t.is_empty() {
                        blocks.push(json!({ "type": "text", "text": t }));
                    }
                }
                for call in tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.name,
                        "input": call.arguments,
                    }));
                }
                out.push(AnthropicMessage {
                    role: "assistant",
                    content: json!(blocks),
                });
                i += 1;
            }
            Msg::ToolResult { .. } => {
                let mut blocks: Vec<Value> = Vec::new();
                while let Some(Msg::ToolResult {
                    id,
                    content,
                    is_error,
                    ..
                }) = msgs.get(i)
                {
                    blocks.push(json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": content,
                        "is_error": is_error,
                    }));
                    i += 1;
                }
                out.push(AnthropicMessage {
                    role: "user",
                    content: json!(blocks),
                });
            }
        }
    }
    out
}

/// Anthropic turn: request, HTTP call, response mapping → `AiTurn`.
async fn anthropic_chat(
    http: &Client,
    cfg: &ResolvedAiConfig,
    req: &AiChatRequest<'_>,
) -> Result<AiTurn, AiError> {
    let body = AnthropicRequest {
        model: &cfg.model,
        max_tokens: max_tokens(cfg, req),
        output_config: cfg
            .settings
            .reasoning_effort
            .map(|e| json!({ "effort": e.as_str() })),
        system: &req.system,
        messages: build_anthropic_messages(req.messages),
        tools: req
            .tools
            .iter()
            .map(|t| AnthropicTool {
                name: t.name,
                description: t.description,
                input_schema: &t.input_schema,
            })
            .collect(),
    };
    let url = format!("{}/v1/messages", anthropic_base(&cfg.base_url));
    egress_check(&url)?;
    let resp = http
        .post(&url)
        .timeout(cfg.timeout)
        .header("x-api-key", &cfg.api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(anthropic_request_error)?;
    let status = resp.status();
    let retry_after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(map_http_error(status.as_u16(), &text, retry_after));
    }
    let parsed: AnthropicResponse = resp
        .json()
        .await
        .map_err(|e| AiError::Deserialize(e.to_string()))?;
    let mut turn = AiTurn {
        usage: Usage {
            input_tokens: parsed.usage.as_ref().map_or(0, |u| u.input_tokens),
            output_tokens: parsed.usage.as_ref().map_or(0, |u| u.output_tokens),
        },
        stop_reason: parsed.stop_reason.as_deref().map(|r| match r {
            "end_turn" => StopReason::EndTurn,
            "tool_use" => StopReason::ToolUse,
            "max_tokens" => StopReason::MaxTokens,
            other => StopReason::Other(other.into()),
        }),
        ..Default::default()
    };
    for block in parsed.content {
        match block.kind.as_str() {
            "text" => {
                if !block.text.as_deref().unwrap_or_default().is_empty() {
                    turn.text = Some(block.text.unwrap_or_default());
                }
            }
            "tool_use" => {
                if let (Some(id), Some(name)) = (block.id.clone(), block.name.clone()) {
                    turn.tool_calls.push(ToolCall {
                        id,
                        name,
                        arguments: block.input.unwrap_or_else(|| json!({})),
                    });
                }
            }
            _ => {}
        }
    }
    Ok(turn)
}

/// Request-level error (network/timeout) — before any HTTP response.
/// Anthropic API root: tolerates a base URL pasted with `/v1` or the full
/// `/v1/messages` endpoint (both would otherwise 404 on `/v1/v1/messages`).
fn anthropic_base(base_url: &str) -> &str {
    let base = base_url.trim_end_matches('/');
    base.strip_suffix("/v1/messages")
        .or_else(|| base.strip_suffix("/v1"))
        .unwrap_or(base)
}

fn anthropic_request_error(e: reqwest::Error) -> AiError {
    request_error(e)
}

/// Egress guard of a provider URL (R8, SEC-14): an IP literal skips the
/// guarded resolver, so it is checked here.
fn egress_check(url: &str) -> Result<(), AiError> {
    let refused = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| pnex_core::egress::check_url(&u));
    match refused {
        Some(code) => Err(AiError::Network(code.to_string())),
        None => Ok(()),
    }
}

/// Shared network/timeout mapping → `AiError`.
fn request_error(e: reqwest::Error) -> AiError {
    if e.is_timeout() {
        AiError::Timeout
    } else {
        AiError::Network(e.to_string())
    }
}

/// Shared mapping of failed HTTP responses (401/403, 429, others).
fn map_http_error(status: u16, body: &str, retry_after: Option<u64>) -> AiError {
    let message = extract_error_message(body);
    match status {
        401 | 403 => AiError::AuthRejected(message),
        429 => AiError::RateLimited(retry_after),
        _ => AiError::Upstream(status, message),
    }
}

/// Extracts a readable error message from a provider JSON body —
/// Anthropic `{"error":{"message"}}`, OpenAI `{"error":{"message"|"code"}}`,
/// otherwise the truncated raw body.
fn extract_error_message(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "(empty body)".into();
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(msg) = v
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
        {
            return msg.to_string();
        }
        if let Some(msg) = v.get("message").and_then(Value::as_str) {
            return msg.to_string();
        }
    }
    trimmed.chars().take(300).collect()
}

// ─────────────────────── OpenAI-compatible side ───────────────────────

#[derive(Serialize)]
struct OpenAiMessage {
    role: &'static str,
    /// A string, or content parts when an image rides along.
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<OpenAiToolCallOut>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

#[derive(Serialize)]
struct OpenAiToolCallOut {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    function: OpenAiFunctionOut,
}

#[derive(Serialize)]
struct OpenAiFunctionOut {
    name: String,
    /// JSON string (OpenAI contract) — serialized from the Value arguments.
    arguments: String,
}

#[derive(Serialize)]
struct OpenAiTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: OpenAiToolDef<'a>,
}

#[derive(Serialize)]
struct OpenAiToolDef<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
}

#[derive(Deserialize)]
struct OpenAiResponse {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    #[serde(default)]
    message: Option<OpenAiMessageIn>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiMessageIn {
    #[serde(default)]
    content: Option<Value>,
    #[serde(default)]
    tool_calls: Option<Vec<OpenAiToolCallIn>>,
}

#[derive(Deserialize)]
struct OpenAiToolCallIn {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<OpenAiFunctionIn>,
}

#[derive(Deserialize)]
struct OpenAiFunctionIn {
    #[serde(default)]
    name: Option<String>,
    /// JSON string (OpenAI contract) — parsed into a Value, failure = clear error.
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
}

#[derive(Serialize)]
struct OpenAiRequest<'a> {
    model: &'a str,
    messages: Vec<OpenAiMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<OpenAiTool<'a>>,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
}

/// Builds the OpenAI wire messages: one `role=tool` message per
/// `ToolResult` (order preserved), `arguments` re-serialized as a JSON string.
fn build_openai_messages(msgs: &[Msg]) -> Vec<OpenAiMessage> {
    let mut out: Vec<OpenAiMessage> = Vec::new();
    for msg in msgs {
        match msg {
            Msg::User { text } => out.push(OpenAiMessage {
                role: "user",
                content: Some(json!(text)),
                tool_calls: None,
                tool_call_id: None,
            }),
            Msg::UserImage { text, jpeg_b64 } => out.push(OpenAiMessage {
                role: "user",
                content: Some(json!([
                    {"type": "text", "text": text},
                    {"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{jpeg_b64}")}},
                ])),
                tool_calls: None,
                tool_call_id: None,
            }),
            Msg::Assistant { text, tool_calls } => out.push(OpenAiMessage {
                role: "assistant",
                content: text.clone().map(Value::String),
                tool_calls: Some(
                    tool_calls
                        .iter()
                        .map(|c| OpenAiToolCallOut {
                            id: c.id.clone(),
                            kind: "function",
                            function: OpenAiFunctionOut {
                                name: c.name.clone(),
                                arguments: c.arguments.to_string(),
                            },
                        })
                        .collect(),
                ),
                tool_call_id: None,
            }),
            Msg::ToolResult { id, content, .. } => out.push(OpenAiMessage {
                role: "tool",
                content: Some(json!(content)),
                tool_calls: None,
                tool_call_id: Some(id.clone()),
            }),
        }
    }
    out
}

/// OpenAI-compatible turn: request, HTTP call, response mapping → `AiTurn`.
async fn openai_chat(
    http: &Client,
    cfg: &ResolvedAiConfig,
    req: &AiChatRequest<'_>,
) -> Result<AiTurn, AiError> {
    // The system prompt is the first message of the wire format.
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    if !req.system.is_empty() {
        messages.push(OpenAiMessage {
            role: "system",
            content: Some(json!(req.system)),
            tool_calls: None,
            tool_call_id: None,
        });
    }
    messages.extend(build_openai_messages(req.messages));
    let body = OpenAiRequest {
        model: &cfg.model,
        messages,
        tools: req
            .tools
            .iter()
            .map(|t| OpenAiTool {
                kind: "function",
                function: OpenAiToolDef {
                    name: t.name,
                    description: t.description,
                    parameters: &t.input_schema,
                },
            })
            .collect(),
        max_tokens: max_tokens(cfg, req),
        reasoning_effort: cfg.settings.reasoning_effort.map(openai_effort),
    };
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    egress_check(&url)?;
    let resp = http
        .post(&url)
        .timeout(cfg.timeout)
        .bearer_auth(&cfg.api_key)
        .json(&body)
        .send()
        .await
        .map_err(request_error)?;
    let status = resp.status();
    let retry_after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(map_http_error(status.as_u16(), &text, retry_after));
    }
    let parsed: OpenAiResponse = resp
        .json()
        .await
        .map_err(|e| AiError::Deserialize(e.to_string()))?;
    let Some(choice) = parsed.choices.into_iter().next() else {
        return Err(AiError::Deserialize("no choice in the response".into()));
    };
    let finish = choice.finish_reason.as_deref().unwrap_or("stop");
    let mut turn = AiTurn {
        usage: Usage {
            input_tokens: parsed.usage.as_ref().map_or(0, |u| u.prompt_tokens),
            output_tokens: parsed.usage.as_ref().map_or(0, |u| u.completion_tokens),
        },
        stop_reason: Some(match finish {
            "tool_calls" => StopReason::ToolUse,
            "length" => StopReason::MaxTokens,
            "stop" | "end_turn" => StopReason::EndTurn,
            other => StopReason::Other(other.into()),
        }),
        ..Default::default()
    };
    if let Some(message) = choice.message {
        if let Some(Value::String(text)) = message.content {
            let text = strip_think(&text);
            if !text.is_empty() {
                turn.text = Some(text.to_string());
            }
        }
        for call in message.tool_calls.unwrap_or_default() {
            let (Some(id), Some(function)) = (call.id, call.function) else {
                continue;
            };
            let (Some(name), Some(arguments)) = (function.name, function.arguments) else {
                continue;
            };
            let Ok(arguments) = serde_json::from_str(&arguments) else {
                // Left in the text, as some servers do: the loop asks for the call
                // again. None of the turn runs, its order would be lost.
                turn.text = Some(format!("<tool_call>{name} {arguments}</tool_call>"));
                turn.tool_calls.clear();
                break;
            };
            turn.tool_calls.push(ToolCall {
                id,
                name,
                arguments,
            });
        }
    }
    Ok(turn)
}

/// The answer without a leading `<think>…</think>` block (models that
/// reason inline, e.g. Qwen3 on OpenAI-compatible hosts). An unclosed block
/// (budget spent thinking) leaves no answer.
fn strip_think(text: &str) -> &str {
    let t = text.trim_start();
    let Some(rest) = t.strip_prefix("<think>") else {
        return text;
    };
    rest.split_once("</think>")
        .map_or("", |(_, answer)| answer.trim_start())
}

#[cfg(test)]
mod tests {
    #[test]
    fn inline_reasoning_is_not_the_answer() {
        assert_eq!(strip_think("<think>hmm</think>\n\nYes."), "Yes.");
        assert_eq!(strip_think("<think>cut by the budget"), "");
        assert_eq!(strip_think("Plain <think> answer"), "Plain <think> answer");
    }

    use super::*;

    fn user(text: &str) -> Msg {
        Msg::User { text: text.into() }
    }

    fn call(id: &str, name: &str, args: Value) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: args,
        }
    }

    #[test]
    fn anthropic_simple_tool_and_tool_result_grouping() {
        // user → assistant(tool_use ×2) → tool_result ×2: the Anthropic
        // contract requires ONE user message with the 2 tool_results.
        let msgs = vec![
            user("lis A0"),
            Msg::Assistant {
                text: Some("je regarde".into()),
                tool_calls: vec![
                    call("t1", "list_devices", json!({})),
                    call("t2", "get_flow", json!({"flow_id": 3})),
                ],
            },
            Msg::ToolResult {
                id: "t1".into(),
                name: "list_devices".into(),
                content: "{}".into(),
                is_error: false,
            },
            Msg::ToolResult {
                id: "t2".into(),
                name: "get_flow".into(),
                content: "{\"x\":1}".into(),
                is_error: false,
            },
        ];
        let wire = build_anthropic_messages(&msgs);
        assert_eq!(wire.len(), 3, "user, assistant, user(grouped tool_results)");
        assert_eq!(wire[0].role, "user");
        assert_eq!(wire[1].role, "assistant");
        assert_eq!(wire[2].role, "user");
        let blocks = wire[2].content.as_array().expect("content = tableau");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["type"], "tool_result");
        assert_eq!(blocks[0]["tool_use_id"], "t1");
        assert_eq!(blocks[1]["tool_use_id"], "t2");
    }

    #[test]
    fn anthropic_assistant_without_text_and_is_error_errors() {
        let msgs = vec![
            Msg::Assistant {
                text: None,
                tool_calls: vec![call("t9", "query_telemetry", json!({"metric": "a0"}))],
            },
            Msg::ToolResult {
                id: "t9".into(),
                name: "query_telemetry".into(),
                content: "unknown metric".into(),
                is_error: true,
            },
        ];
        let wire = build_anthropic_messages(&msgs);
        assert_eq!(wire.len(), 2);
        let blocks = wire[0].content.as_array().expect("assistant = blocks");
        assert_eq!(blocks.len(), 1, "no empty text block");
        assert_eq!(blocks[0]["type"], "tool_use");
        let results = wire[1].content.as_array().expect("tool_results");
        assert_eq!(results[0]["is_error"], true);
    }

    #[test]
    fn openai_tool_result_one_message_per_tool() {
        let msgs = vec![
            user("create the flow"),
            Msg::Assistant {
                text: None,
                tool_calls: vec![call("c1", "create_flow", json!({"name": "n"}))],
            },
            Msg::ToolResult {
                id: "c1".into(),
                name: "create_flow".into(),
                content: "{\"flow_id\":7}".into(),
                is_error: false,
            },
        ];
        let wire = build_openai_messages(&msgs);
        assert_eq!(wire.len(), 3);
        assert_eq!(wire[1].role, "assistant");
        assert_eq!(
            wire[1].tool_calls.as_ref().unwrap()[0].function.arguments,
            r#"{"name":"n"}"#
        );
        assert_eq!(wire[2].role, "tool");
        assert_eq!(wire[2].tool_call_id.as_deref(), Some("c1"));
    }

    #[test]
    fn image_turn_on_both_protocols() {
        let msgs = vec![Msg::UserImage {
            text: "what is this?".into(),
            jpeg_b64: "AAAA".into(),
        }];
        let a = build_anthropic_messages(&msgs);
        assert_eq!(a[0].content[0]["source"]["data"], "AAAA");
        assert_eq!(a[0].content[1]["text"], "what is this?");
        let o = build_openai_messages(&msgs);
        let parts = o[0].content.as_ref().expect("parts");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/jpeg;base64,AAAA");
    }

    #[test]
    fn anthropic_response_deserialized() {
        let raw = r#"{
            "content": [
                {"type": "text", "text": "voici le flow"},
                {"type": "tool_use", "id": "t1", "name": "create_flow", "input": {"name": "n"}}
            ],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 12, "output_tokens": 34}
        }"#;
        let parsed: AnthropicResponse = serde_json::from_str(raw).expect("deserializable");
        assert_eq!(parsed.stop_reason.as_deref(), Some("tool_use"));
        assert_eq!(parsed.content.len(), 2);
        assert_eq!(parsed.usage.unwrap().input_tokens, 12);
    }

    #[test]
    fn openai_response_arguments_json_string() {
        let raw = r#"{
            "choices": [{
                "message": {
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "validate_flow_graph", "arguments": "{\"graph\":{\"nodes\":[]}}"}
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 6}
        }"#;
        let parsed: OpenAiResponse = serde_json::from_str(raw).expect("deserializable");
        let choice = &parsed.choices[0];
        assert_eq!(choice.finish_reason.as_deref(), Some("tool_calls"));
        let f = choice
            .message
            .as_ref()
            .unwrap()
            .tool_calls
            .as_ref()
            .unwrap()[0]
            .function
            .as_ref()
            .unwrap();
        assert_eq!(f.name.as_deref(), Some("validate_flow_graph"));
        let args: Value =
            serde_json::from_str(f.arguments.as_deref().unwrap_or_default()).expect("valid JSON");
        assert_eq!(args["graph"]["nodes"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn anthropic_base_strips_version_suffix() {
        assert_eq!(
            anthropic_base("https://api.anthropic.com"),
            "https://api.anthropic.com"
        );
        assert_eq!(
            anthropic_base("https://api.anthropic.com/"),
            "https://api.anthropic.com"
        );
        assert_eq!(
            anthropic_base("https://api.anthropic.com/v1"),
            "https://api.anthropic.com"
        );
        assert_eq!(
            anthropic_base("https://api.anthropic.com/v1/"),
            "https://api.anthropic.com"
        );
        assert_eq!(
            anthropic_base("https://api.anthropic.com/v1/messages"),
            "https://api.anthropic.com"
        );
    }

    #[test]
    fn http_errors_mapped() {
        let e = map_http_error(401, r#"{"error":{"message":"invalid x-api-key"}}"#, None);
        assert!(matches!(e, AiError::AuthRejected(ref m) if m.contains("invalid x-api-key")));
        let e = map_http_error(429, "{}", Some(17));
        assert!(matches!(e, AiError::RateLimited(Some(17))));
        let e = map_http_error(529, r#"{"error":{"message":"overloaded"}}"#, None);
        assert!(matches!(e, AiError::Upstream(529, ref m) if m.contains("overloaded")));
        let e = map_http_error(500, "", None);
        assert!(matches!(e, AiError::Upstream(500, _)));
    }

    #[test]
    fn error_message_extracted_from_every_shape() {
        assert_eq!(
            extract_error_message(r#"{"error":{"message":"boom"}}"#),
            "boom"
        );
        assert_eq!(extract_error_message(r#"{"message":"plat"}"#), "plat");
        assert_eq!(extract_error_message("  "), "(empty body)");
        let brut = extract_error_message("not json");
        assert!(brut.contains("not json"));
    }

    #[test]
    fn provider_parse_and_db_names() {
        assert_eq!(Provider::parse("anthropic"), Provider::Anthropic);
        assert_eq!(Provider::parse("openai_compat"), Provider::OpenAiCompat);
        assert_eq!(Provider::parse("OPENAI_COMPAT"), Provider::OpenAiCompat);
        assert_eq!(
            Provider::parse("inconnu"),
            Provider::Anthropic,
            "default = anthropic (the DB default value)"
        );
        assert_eq!(Provider::Anthropic.as_str(), "anthropic");
        assert_eq!(Provider::OpenAiCompat.as_str(), "openai_compat");
    }
}
