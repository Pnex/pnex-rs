//! DTOs of the `/api/v1` API, the single source shared by backend and
//! frontend. Timestamps travel as RFC 3339 strings (no chrono here, the core
//! stays serde-only). Closed sets (roles, theme, deployment mode...) are
//! lowercase enums on the wire.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Role of a user in an org (D2, D117). Lowercase on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum OrgRole {
    Owner,
    Admin,
    Member,
    Viewer,
}

impl OrgRole {
    pub const ALL: [OrgRole; 4] = [Self::Owner, Self::Admin, Self::Member, Self::Viewer];

    /// Wire form (`owner`, `admin`, `member`, `viewer`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
            Self::Viewer => "viewer",
        }
    }

    /// Parses the wire form; `None` for anything else.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == value)
    }
}

/// UI theme of a user profile. Lowercase on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UiTheme {
    #[default]
    Light,
    Dark,
    Auto,
}

impl UiTheme {
    /// Wire form (`light`, `dark`, `auto`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Auto => "auto",
        }
    }
}

/// Deployment mode of the server (`PNEX_DEPLOYMENT_MODE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    #[default]
    SelfHosted,
    Saas,
}

impl DeploymentMode {
    /// Wire form (`self_hosted`, `saas`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelfHosted => "self_hosted",
            Self::Saas => "saas",
        }
    }
}

/// Origin of an effective telemetry retention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RetentionSource {
    /// Per-org override set by a platform admin.
    Override,
    /// Platform default (self-hosted).
    Global,
    /// Subscription tier (SaaS).
    Tier,
    /// Server environment fallback.
    Env,
}

impl RetentionSource {
    /// Wire form (`override`, `global`, `tier`, `env`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Override => "override",
            Self::Global => "global",
            Self::Tier => "tier",
            Self::Env => "env",
        }
    }
}

/// Token response of the OAuth2 proxy, relayed from the identity provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(
        description = "Token response of the OAuth2 proxy (`/oauth2/token`, `/oauth2/refresh`), relayed from the identity provider."
    )
)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub token_type: String,
    /// Issued with `scope=openid`; needed for the end-session call (`id_token_hint`).
    #[serde(default)]
    pub id_token: Option<String>,
}

/// `GET /api/v1/user-info`: identity, profile, orgs and device count.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(
        description = "`GET /api/v1/user-info`: identity, profile, org memberships and device count."
    )
)]
pub struct UserInfo {
    pub id: i64,
    pub username: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub full_name: Option<String>,
    #[serde(default)]
    pub profile: Option<UserProfile>,
    #[serde(default)]
    pub orgs: Vec<OrgMembership>,
    pub device_count: DeviceCount,
    /// Platform administrator (D72): infra status + global retention.
    #[serde(default)]
    pub platform_admin: bool,
    /// Deployment mode of the server (`PNEX_DEPLOYMENT_MODE`).
    #[serde(default)]
    pub deployment_mode: DeploymentMode,
}

/// `profile` block of user-info (user preferences).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(
        description = "User preferences (`profile` block of user-info, body of `PATCH /api/v1/profile` answers)."
    )
)]
pub struct UserProfile {
    pub language: String,
    pub timezone: String,
    #[serde(default)]
    pub date_format: Option<String>,
    pub theme: UiTheme,
    #[serde(default)]
    pub preferences: Option<serde_json::Value>,
    #[serde(default)]
    pub grafana_url: Option<String>,
    /// Personal notices also go to the account e-mail (proposals.md D1063).
    #[serde(default = "notice_email_default")]
    pub notice_email: bool,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

fn notice_email_default() -> bool {
    true
}

/// Org membership of a user, as returned by user-info.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Org membership of the user as returned by user-info.")
)]
pub struct OrgMembership {
    pub id: i64,
    pub name: String,
    pub role: OrgRole,
    #[serde(default)]
    pub subscription_tier: Option<TierInfo>,
    /// The user's personal org, made for them at sign-up: nobody else
    /// receives what they share there.
    #[serde(default)]
    pub personal: bool,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// Subscription tier of an org (quotas).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Subscription tier of an org (device quotas).")
)]
pub struct TierInfo {
    pub name: String,
    pub max_sensor_devices: i64,
    pub max_actuator_devices: i64,
    pub max_mixed_devices: i64,
}

/// Device count aggregated over the orgs of the user.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Device count aggregated over the orgs of the user.")
)]
pub struct DeviceCount {
    pub total: u64,
    pub active: u64,
    #[serde(default)]
    pub by_type: HashMap<String, u64>,
}

/// `GET /api/v1/orgs` row: an org the caller is a member of. `PartialEq`
/// is required by the CRUD component props.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "An org the user is a member of.")
)]
pub struct OrgSummary {
    pub id: i64,
    pub name: String,
    pub role: OrgRole,
    #[serde(default)]
    pub subscription_tier: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: Option<String>,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// `GET /api/v1/orgs/{id}`: detail with members.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Org detail with its members.")
)]
pub struct OrgDetail {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub subscription_tier_id: Option<i64>,
    /// Role of the caller in this org.
    pub role: OrgRole,
    pub members: Vec<OrgMember>,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// Member of an organisation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Member of an organisation.")
)]
#[derive(PartialEq)]
pub struct OrgMember {
    pub user_id: i64,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub full_name: Option<String>,
    pub role: OrgRole,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: Option<String>,
}

/// Body of `PATCH /api/v1/profile`: optional fields.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Body of `PATCH /api/v1/profile`: only the provided fields change.")
)]
pub struct ProfilePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_email: Option<bool>,
}

/// Body of `POST /api/v1/orgs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Body of `POST /api/v1/orgs`.")
)]
pub struct CreateOrg {
    pub name: String,
}

/// Body of `PATCH /api/v1/orgs/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Body of `PATCH /api/v1/orgs/{id}`.")
)]
pub struct UpdateOrg {
    pub name: String,
}

/// Body of `POST /api/v1/orgs/{id}/invitations`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Body of `POST /api/v1/orgs/{id}/invitations`.")
)]
pub struct InviteMember {
    pub email: String,
    /// Default `viewer`.
    pub role: Option<OrgRole>,
}

/// Pending invitation as the org sees it (`GET /api/v1/orgs/{id}/invitations`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Pending invitation of an organisation.")
)]
pub struct OrgInvitation {
    pub id: i64,
    /// Lowercased email the invitation waits for.
    pub email: String,
    pub role: OrgRole,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub expires_at: String,
}

/// Pending invitation as the invited user sees it (`GET /api/v1/invitations`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Invitation waiting for the caller's answer.")
)]
pub struct MyInvitation {
    pub id: i64,
    pub org_id: i64,
    pub org_name: String,
    pub role: OrgRole,
    /// Display name of the inviter, when still known.
    #[serde(default)]
    pub invited_by: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub expires_at: String,
}

/// Body of `PATCH /api/v1/orgs/{id}/members/{user_id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "openapi",
    schema(description = "Body of `PATCH /api/v1/orgs/{id}/members/{user_id}`.")
)]
pub struct UpdateMember {
    pub role: OrgRole,
}

// ─────────────────────────── Assistant IA ───────────────────────────

/// `GET /api/v1/ai/status` — assistant state (drives the UI visibility).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiStatus {
    pub enabled: bool,
    /// The org has a default provider (users bring their own LLM).
    pub configured: bool,
    /// Name of the effective provider.
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// LLM provider of an org (security.md D116, D119):
/// `GET /api/v1/ai/providers`. The API key is a vault reference, never a
/// value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LlmProvider {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "uuid"))]
    pub id: uuid::Uuid,
    pub name: String,
    pub kind: LlmProviderKind,
    #[serde(default)]
    pub base_url: Option<String>,
    pub model: String,
    /// Vault reference of the key.
    #[serde(default)]
    pub api_key: Option<crate::SecretFieldView>,
    /// Whether a key is set.
    #[serde(default)]
    pub api_key_set: bool,
    pub is_default: bool,
    /// Usages this provider serves instead of the default (D212).
    #[serde(default)]
    pub usages: Vec<LlmUsage>,
    /// Timeout of one LLM call, in seconds.
    #[serde(default = "llm_timeout_default")]
    pub timeout_secs: u32,
    /// What the model can do and costs, as declared (D1107).
    #[serde(default)]
    pub capabilities: LlmCapabilities,
    /// How PneX calls the model (D1295).
    #[serde(default)]
    pub settings: LlmCallSettings,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
}

/// How PneX calls a provider's model (D1295). Every field is optional;
/// `None` = the default of PneX or of the model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LlmCallSettings {
    /// Most tokens of one answer, the reasoning included (256–128000).
    /// Replaces the budget of every call: assistant, flows, agents, files.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// How much the model reasons before it answers.
    #[serde(default)]
    pub reasoning_effort: Option<LlmReasoningEffort>,
    /// Most model calls of one assistant message (2–20); `None` = 6.
    #[serde(default)]
    pub assistant_max_calls: Option<u32>,
    /// Past messages the assistant reads again (2–200); `None` = 24.
    #[serde(default)]
    pub assistant_history_messages: Option<u32>,
}

pub const LLM_OUTPUT_TOKENS_MIN: u32 = 256;
pub const LLM_OUTPUT_TOKENS_MAX: u32 = 128_000;
pub const LLM_ASSISTANT_CALLS_MIN: u32 = 2;
pub const LLM_ASSISTANT_CALLS_MAX: u32 = 20;
pub const LLM_ASSISTANT_HISTORY_MIN: u32 = 2;
pub const LLM_ASSISTANT_HISTORY_MAX: u32 = 200;

/// Reasoning level asked of a model (D1295).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LlmReasoningEffort {
    /// No reasoning; OpenAI-compatible providers only.
    Off,
    Low,
    Medium,
    High,
}

impl LlmReasoningEffort {
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    /// Wire and stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }
}

/// Capabilities of a provider's model, declared by a person (D1107): PneX
/// keeps no model list. Every field is optional; `None` = not declared.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LlmCapabilities {
    /// The model reads images.
    #[serde(default)]
    pub images: Option<bool>,
    /// Context size of the model, in tokens.
    #[serde(default)]
    pub context_tokens: Option<u32>,
    /// Price of one million input tokens, in `currency`.
    #[serde(default)]
    pub price_in: Option<f64>,
    /// Price of one million output tokens, in `currency`.
    #[serde(default)]
    pub price_out: Option<f64>,
    /// ISO 4217 code of the prices; required when a price is set.
    #[serde(default)]
    pub currency: Option<String>,
}

/// LLM consumption over the last `days` (D1110), one row per provider
/// and currency, or per node, provider and currency for a flow.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LlmUsageSummary {
    pub days: u32,
    pub rows: Vec<LlmUsageRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LlmUsageRow {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "uuid"))]
    pub provider_id: uuid::Uuid,
    /// Provider name at the time of the last call.
    pub provider: String,
    /// Flow node of the calls (flow reads only).
    #[serde(default)]
    pub node_id: Option<String>,
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Estimated cost in `currency`; `None` when the provider had no price.
    #[serde(default)]
    pub cost: Option<f64>,
    #[serde(default)]
    pub currency: Option<String>,
}

/// Largest accepted price of one million tokens.
pub const LLM_PRICE_MAX: f64 = 100_000.0;
/// Largest accepted context size, in tokens.
pub const LLM_CONTEXT_MAX: u32 = 100_000_000;

/// Default timeout of one LLM call (hosted APIs answer well within it).
pub const LLM_TIMEOUT_DEFAULT_SECS: u32 = 90;
/// Accepted range of a provider's timeout; the upper bound covers a
/// CPU-only local model writing a long answer.
pub const LLM_TIMEOUT_MIN_SECS: u32 = 10;
pub const LLM_TIMEOUT_MAX_SECS: u32 = 900;

fn llm_timeout_default() -> u32 {
    LLM_TIMEOUT_DEFAULT_SECS
}

/// LLM protocol of a provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LlmProviderKind {
    #[default]
    Anthropic,
    /// Any OpenAI-compatible chat completions endpoint.
    OpenaiCompat,
}

impl LlmProviderKind {
    /// Wire and stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenaiCompat => "openai_compat",
        }
    }

    /// From the wire or stored value; unknown values read as `anthropic`.
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("openai_compat") {
            Self::OpenaiCompat
        } else {
            Self::Anthropic
        }
    }
}

/// What an LLM call is for (D212): each usage may run on its own provider,
/// so the assistant and the flows never have to share one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LlmUsage {
    /// The in-app assistant.
    Assistant,
    /// Text work of flows and file analyses: summaries, `llm_text`, fusion.
    Extraction,
    /// Image work: captions of camera frames and media.
    Vision,
    /// Hosted agents, through the gateway (D383).
    Agent,
}

impl LlmUsage {
    pub const ALL: [Self; 4] = [Self::Assistant, Self::Extraction, Self::Vision, Self::Agent];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assistant => "assistant",
            Self::Extraction => "extraction",
            Self::Vision => "vision",
            Self::Agent => "agent",
        }
    }
}

/// Create / update body of a provider. `api_key: None` keeps the current
/// key on update.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LlmProviderInput {
    pub name: String,
    pub kind: LlmProviderKind,
    #[serde(default)]
    pub base_url: Option<String>,
    pub model: String,
    #[serde(default)]
    pub api_key: Option<crate::SecretFieldInput>,
    #[serde(default)]
    pub is_default: bool,
    /// Usages to route to this provider; taken away from any other one.
    #[serde(default)]
    pub usages: Vec<LlmUsage>,
    /// Timeout of one LLM call in seconds (10–900); `None` = 90 on create,
    /// unchanged on update.
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    /// Declared capabilities; replaced as a whole on update (D1107).
    #[serde(default)]
    pub capabilities: LlmCapabilities,
    /// Call settings; replaced as a whole on update (D1295).
    #[serde(default)]
    pub settings: LlmCallSettings,
}

/// `POST …/providers/{id}/test` — one-shot ping of a provider.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LlmProviderTest {
    pub ok: bool,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub latency_ms: Option<u64>,
    /// Canonical English description of the failure (verbatim fallback).
    #[serde(default)]
    pub error: Option<String>,
    /// Machine code of the failure (`err_codes`), rendered as `err-<code>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Interpolation data of `code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<serde_json::Value>,
}

/// Page the user is on when asking (current route and opened entity).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiPageContext {
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub flow_id: Option<i64>,
    #[serde(default)]
    pub device_id: Option<i64>,
    /// Ontology object open in the client (a company, a meeting...);
    /// read with the caller's rights (D1074).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>, format = "uuid"))]
    pub object_id: Option<uuid::Uuid>,
}

/// Trace of one tool call shown in the chat (collapsible bubble, deep link to the flow).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiToolTrace {
    pub name: String,
    pub arguments: serde_json::Value,
    pub ok: bool,
    pub summary: String,
    /// Flow the tool touched: drives the "Open in the editor" button.
    #[serde(default)]
    pub flow_id: Option<i64>,
    /// Fluent key of a successful call's summary (`ai-trace-*`), rendered
    /// with `args`; absent on traces stored before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_key: Option<String>,
    /// Machine code of a coded refusal (`err_codes`), resolved by the UI
    /// as `err-<code>`; `summary` stays the verbatim fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Interpolation data of `code` (refusal) or `summary_key` (success).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<serde_json::Value>,
}

/// One conversation of the current user in the current org (D145); list
/// rows never carry messages nor tool traces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiConversation {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "uuid"))]
    pub id: uuid::Uuid,
    pub title: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub last_message_at: String,
    /// The instant the conversation is frozen at (markets-research.md
    /// D902): every tool answers as of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub frozen_at: Option<String>,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// One stored message of a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiMessage {
    pub seq: i32,
    pub role: AiRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_trace: Vec<AiToolTrace>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
}

/// Author of a stored assistant message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiRole {
    User,
    Assistant,
}

/// `GET /api/v1/ai/conversations/{id}` — resume a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiConversationDetail {
    pub conversation: AiConversation,
    pub messages: Vec<AiMessage>,
    /// Turn still running (D1072): poll until it is gone, then its answer is
    /// the last message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<AiPendingTurn>,
}

/// A turn in progress: the tool calls already done.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiPendingTurn {
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub started_at: String,
    pub tool_trace: Vec<AiToolTrace>,
}

/// `POST /api/v1/ai/conversations` (title optional) and `PATCH` (rename).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiConversationWrite {
    #[serde(default)]
    pub title: Option<String>,
    /// At creation only (RFC 3339, not in the future): freezes the
    /// conversation at this instant (D902). Ignored by a rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub frozen_at: Option<String>,
}

/// `POST /api/v1/ai/conversations/{id}/messages` — only the new message:
/// the history is rebuilt by the server.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiSendMessage {
    pub content: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub page: Option<AiPageContext>,
    /// Confirms the held write at this index of the latest answer's
    /// `tool_trace` (code `ai-confirm-required`): it runs as is, without an
    /// LLM call; `content` is the user's confirmation text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<u32>,
    /// Skill of the org (`/instructions`) whose active text guides this
    /// turn (D1071).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>, format = "uuid"))]
    pub skill_id: Option<uuid::Uuid>,
    /// Prompt of the org (`/instructions`, ai-instructions.md D1174) whose active text,
    /// rendered with `params`, is this message; `content` then adds to it and may be empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>, format = "uuid"))]
    pub prompt_id: Option<uuid::Uuid>,
    /// Values of the parameters of `prompt_id`.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub params: serde_json::Map<String, serde_json::Value>,
}

/// Answer of one agent turn.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiTurnResponse {
    pub answer: String,
    pub tool_trace: Vec<AiToolTrace>,
    /// Updated conversation (title set by the first message).
    pub conversation: AiConversation,
}

/// `GET /api/v1/ai/retention` — how long inactive assistant conversations
/// are kept in the current org (D145).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiRetention {
    /// Effective value (days): the org value, at most the platform one.
    pub days: u32,
    /// Platform value (days).
    pub platform_days: u32,
    /// Org value (days), when the org shortened it.
    #[serde(default)]
    pub org_days: Option<u32>,
    /// The caller may change the org value (owner/admin).
    #[serde(default)]
    pub editable: bool,
    /// The caller may change the platform value (platform admin).
    #[serde(default)]
    pub platform_editable: bool,
    /// To send back as `expected_revision` to change the org value (api.md D1569).
    #[serde(default)]
    pub revision: String,
    /// To send back as `expected_revision` to change the platform value (api.md D1569).
    #[serde(default)]
    pub platform_revision: String,
}

/// `GET /api/v1/ai/conversations/export` — portability export.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiConversationsExport {
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub exported_at: String,
    pub conversations: Vec<AiConversationDetail>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_info_minimal_deserialize() {
        // Minimal form returned by the backend (profile/orgs absent or empty).
        let json = r#"{
            "id": 1,
            "username": "alice",
            "email": null,
            "full_name": null,
            "profile": null,
            "orgs": [],
            "device_count": { "total": 0, "active": 0, "by_type": {} }
        }"#;
        let info: UserInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.username, "alice");
        assert!(info.orgs.is_empty());
    }

    #[test]
    fn orgs_shapes_deserialize() {
        let list = r#"[{
            "id": 3, "name": "Atelier Co", "role": "owner",
            "subscription_tier": "Free", "created_at": "2026-08-15T10:00:00+00:00"
        }]"#;
        let orgs: Vec<OrgSummary> = serde_json::from_str(list).unwrap();
        assert_eq!(orgs[0].subscription_tier.as_deref(), Some("Free"));

        let detail = r#"{
            "id": 3, "name": "Atelier Co", "subscription_tier_id": 1, "role": "owner",
            "members": [{ "user_id": 2, "email": "bob@example.com", "full_name": null,
                          "role": "viewer", "created_at": null }]
        }"#;
        let detail: OrgDetail = serde_json::from_str(detail).unwrap();
        assert_eq!(detail.members[0].role, OrgRole::Viewer);
    }

    #[test]
    fn profile_patch_skip_none() {
        let patch = ProfilePatch {
            language: Some("fr-FR".into()),
            ..Default::default()
        };
        let json = serde_json::to_string(&patch).unwrap();
        assert_eq!(json, r#"{"language":"fr-FR"}"#);
    }
}

// ─────────────────────────── System (D72) ───────────────────────────

/// `GET /api/v1/system/retention` — effective O2 retention of the org.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RetentionInfo {
    /// Effective retention in days (always >= 1, the O2 minimum).
    pub days: u32,
    /// Where `days` comes from.
    pub source: RetentionSource,
    /// The raw value was below 1 day and has been raised to 1.
    #[serde(default)]
    pub clamped: bool,
    pub deployment_mode: DeploymentMode,
    /// Per-org override (days), if any.
    #[serde(default)]
    pub org_override_days: Option<u32>,
    /// Platform default (days), self-hosted only.
    #[serde(default)]
    pub global_default_days: Option<u32>,
    /// Days the provenance journal of objects and links is kept (D350).
    #[serde(default)]
    pub history_days: u32,
    /// Subscription tier name and its retention (days, rounded up).
    #[serde(default)]
    pub tier_name: Option<String>,
    #[serde(default)]
    pub tier_days: Option<u32>,
    /// The caller may change the override / global default.
    #[serde(default)]
    pub editable: bool,
}

/// `PUT /api/v1/system/retention/{org,default}` — `None` clears the value.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RetentionUpdate {
    #[serde(default)]
    pub days: Option<u32>,
}

/// One O2 metrics stream of the org (`GET /api/v1/system/o2/streams`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct O2StreamInfo {
    pub name: String,
    #[serde(default)]
    pub doc_num: Option<i64>,
    /// Bytes (O2 reports MB, converted server-side).
    #[serde(default)]
    pub storage_bytes: Option<u64>,
    #[serde(default)]
    pub compressed_bytes: Option<u64>,
    /// RFC 3339 bounds of the stored data.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub time_min: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub time_max: Option<String>,
    /// Retention applied on the stream (0 = O2 instance default).
    pub retention_days: i64,
}

/// `GET /api/v1/system/o2/streams` — streams + O2 availability.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct O2StreamList {
    /// O2 configured on the server.
    pub configured: bool,
    /// The org already has an O2 org (first telemetry ingested).
    pub provisioned: bool,
    #[serde(default)]
    pub streams: Vec<O2StreamInfo>,
    /// On-disk usage of the org (sum of O2 compressed sizes, bytes).
    #[serde(default)]
    pub used_bytes: u64,
    /// Subscription quota (bytes) — SaaS only; `None` = unlimited.
    #[serde(default)]
    pub quota_bytes: Option<u64>,
    /// Usage above the quota (informative: ingestion is never blocked).
    #[serde(default)]
    pub over_quota: bool,
}

/// One organization in the platform-admin overview
/// (`GET /api/v1/system/orgs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OrgSystemRow {
    pub org_id: i64,
    pub name: String,
    #[serde(default)]
    pub tier_id: Option<i64>,
    #[serde(default)]
    pub tier_name: Option<String>,
    /// Effective retention (days) and its source.
    pub retention_days: u32,
    pub retention_source: RetentionSource,
    #[serde(default)]
    pub org_override_days: Option<u32>,
    /// O2 space created (first telemetry ingested).
    pub provisioned: bool,
    /// On-disk O2 usage (bytes); `None` when O2 could not be reached.
    #[serde(default)]
    pub used_bytes: Option<u64>,
    #[serde(default)]
    pub stream_count: Option<usize>,
    /// Subscription quota (bytes) — SaaS only.
    #[serde(default)]
    pub quota_bytes: Option<u64>,
}

/// `GET /api/v1/system/tiers` — subscription tiers an org can be put on
/// (platform admin).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TierOption {
    pub id: i64,
    pub name: String,
}

/// `PUT /api/v1/system/orgs/{id}/tier` — platform admin; `None` removes
/// the tier (no quota).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OrgTierUpdate {
    #[serde(default)]
    pub tier_id: Option<i64>,
}

/// `POST /api/v1/system/o2/purge` — typed confirmation (org name).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct O2PurgeRequest {
    pub confirm: String,
}

/// `POST /api/v1/system/o2/streams/{name}/delete-range` — RFC 3339 bounds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct O2DeleteRangeRequest {
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub start: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub end: String,
}

/// Result of an O2 deletion (stream, purge or range).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct O2DeleteResult {
    /// Streams deleted (stream/purge) or targeted (range).
    #[serde(default)]
    pub streams: Vec<String>,
    /// Range deletion is asynchronous on O2 (compactor job).
    #[serde(default)]
    pub scheduled: bool,
    /// Effective bounds after alignment on full hours (range only).
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub start: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub end: Option<String>,
}

/// Health state of a platform component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ComponentState {
    Ok,
    Degraded,
    Down,
    NotConfigured,
}

impl ComponentState {
    /// Wire form (`ok`, `degraded`, `down`, `not_configured`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Degraded => "degraded",
            Self::Down => "down",
            Self::NotConfigured => "not_configured",
        }
    }
}

/// Unit of a status metric; the UI formats the value by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MetricUnit {
    Bytes,
    Count,
    Percent,
    Seconds,
    Text,
}

/// Health of one platform component (`GET /api/v1/system/status`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ComponentStatus {
    /// Stable machine key (`database`, `rauthy`, `openobserve`, ...).
    pub key: String,
    pub status: ComponentState,
    #[serde(default)]
    pub latency_ms: Option<u64>,
    /// Runtime diagnostic, verbatim (English, not translated).
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub metrics: Vec<StatusMetric>,
}

/// A labelled measure; the UI formats it by `unit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StatusMetric {
    /// Machine key, resolved by the UI to `system-metric-<key>`.
    pub key: String,
    pub unit: MetricUnit,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub text: Option<String>,
    /// Upper bound for gauges (bytes total for a disk, ...).
    #[serde(default)]
    pub total: Option<f64>,
    /// Free-form qualifier shown verbatim (path, table, org name, ...).
    #[serde(default)]
    pub label: Option<String>,
}

/// `GET /api/v1/system/status` — platform-wide status (platform admin).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SystemStatus {
    pub server_version: String,
    pub deployment_mode: DeploymentMode,
    /// RFC 3339 generation time.
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub generated_at: String,
    #[serde(default)]
    pub components: Vec<ComponentStatus>,
}
