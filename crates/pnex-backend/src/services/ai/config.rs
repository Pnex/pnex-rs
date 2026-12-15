//! Effective LLM configuration: kill-switch `settings.ai.enabled` (yaml)
//! and the provider an org runs on — its default provider (security.md
//! D116, D119: the platform provides no LLM). No provider configuration
//! comes from the environment: providers are managed in the UI.

use loco_rs::config::Config;
use sea_orm::DatabaseConnection;
use serde::Deserialize;

use super::provider::Provider;
use crate::services::secrets::Keyring;

/// Global switch (kill-switch) — `settings.ai.enabled`, default `true`.
#[derive(Clone, Copy, Debug)]
pub struct AiSettings {
    pub enabled: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Default, Deserialize)]
struct AiPartial {
    enabled: Option<bool>,
}

impl AiSettings {
    /// Optional `settings.ai` — field-by-field defaults.
    pub fn from_config(config: &Config) -> Self {
        let partial: AiPartial = config
            .settings
            .as_ref()
            .and_then(|s| s.get("ai"))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        Self {
            enabled: partial.enabled.unwrap_or(Self::default().enabled),
        }
    }
}

/// Effective configuration, ready to serve an LLM call.
#[derive(Clone)]
pub struct ResolvedAiConfig {
    pub provider: Provider,
    /// Name of the provider row.
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// Timeout of one call to this provider.
    pub timeout: std::time::Duration,
    /// Row of `llm_providers`, for the usage events (D1109).
    pub provider_id: uuid::Uuid,
    /// Declared image input (D1107); `None` = not declared.
    pub images: Option<bool>,
    /// Declared prices per million tokens, in millionths of `currency`.
    pub price_in_micros: Option<i64>,
    pub price_out_micros: Option<i64>,
    pub currency: Option<String>,
    /// How to call the model (D1295).
    pub settings: pnex_core::LlmCallSettings,
}

impl std::fmt::Debug for ResolvedAiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedAiConfig")
            .field("provider", &self.provider.as_str())
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("timeout", &self.timeout)
            .field("api_key", &"<secret>")
            .finish()
    }
}

/// Anthropic's default base URL (the field may stay empty in the
/// org connector).
pub const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";

/// Effective configuration of an org for `usage`: the provider routed to
/// it, else its default (D212); `None` = not configured (or kill-switch
/// off). The key is decrypted in memory for the call.
pub async fn resolve(
    db: &DatabaseConnection,
    config: &Config,
    org_id: i64,
    usage: pnex_core::LlmUsage,
) -> Option<ResolvedAiConfig> {
    if !AiSettings::from_config(config).enabled {
        return None;
    }
    let row = match super::providers::effective(db, org_id, usage).await {
        Ok(found) => found?,
        Err(e) => {
            tracing::error!(error = %e, "LLM provider lookup failed");
            return None;
        }
    };
    let ring = match Keyring::from_config(config) {
        Ok(ring) => ring,
        Err(e) => {
            tracing::error!(error = %e, "secrets keyring unavailable");
            return None;
        }
    };
    match super::providers::resolved(db, &ring, &row).await {
        Ok(cfg) => cfg,
        Err(e) => {
            tracing::error!(error = %e, provider = %row.id, "LLM provider key could not be read");
            None
        }
    }
}

/// Configuration of one provider of the org, named by id: the provider of its own an agent
/// was given (D710). `None` when absent, keyless, or AI is switched off.
pub async fn resolve_provider(
    db: &DatabaseConnection,
    config: &Config,
    org_id: i64,
    id: uuid::Uuid,
) -> Option<ResolvedAiConfig> {
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    if !AiSettings::from_config(config).enabled {
        return None;
    }
    let row = crate::models::_entities::llm_providers::Entity::find_by_id(id)
        .filter(crate::models::_entities::llm_providers::Column::OrgId.eq(org_id))
        .one(db)
        .await
        .ok()??;
    let ring = Keyring::from_config(config).ok()?;
    super::providers::resolved(db, &ring, &row).await.ok()?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Minimal Loco config (logger+server+database required by the deserializer).
    fn minimal_config(settings: Value) -> Config {
        serde_json::from_value(serde_json::json!({
            "logger": { "enable": false, "level": "info", "format": "compact" },
            "server": { "port": 5150, "host": "http://localhost" },
            "database": { "uri": "postgres://pnex:pnex@localhost:5432/pnex", "enable_logging": false, "auto_migrate": false, "connect_timeout": 500, "idle_timeout": 500, "min_connections": 1, "max_connections": 5 },
            "settings": settings
        }))
        .expect("deserializable config")
    }

    #[test]
    fn kill_switch_on_by_default_and_cuts_if_false() {
        let c = minimal_config(serde_json::json!({}));
        assert!(AiSettings::from_config(&c).enabled, "default: enabled");
        let c = minimal_config(serde_json::json!({ "ai": { "enabled": false } }));
        assert!(!AiSettings::from_config(&c).enabled, "explicit kill-switch");
    }
}
