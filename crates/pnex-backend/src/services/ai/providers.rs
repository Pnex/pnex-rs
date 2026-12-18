//! LLM providers (security.md D116, D119): CRUD of the org API
//! (`/api/v1/ai/providers`) and resolution of the provider an org runs on
//! — its own default. The platform provides no LLM: each org brings its own.

use pnex_core::{
    err_codes, LlmCallSettings, LlmCapabilities, LlmProvider, LlmProviderInput, LlmProviderTest,
    LlmReasoningEffort, LlmUsage,
};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DbErr,
    EntityTrait, QueryFilter, QueryOrder, Set, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::config::{ResolvedAiConfig, ANTHROPIC_BASE_URL};
use super::error::AiError;
use super::provider::{AiChatRequest, Msg, Provider};
use crate::models::_entities::llm_providers;
use crate::services::secrets::store::{self, StoreError, Writer};
use crate::services::secrets::{llm, Keyring};

const NAME_MAX: usize = 255;
const MODEL_MAX: usize = 200;
const BASE_URL_MAX: usize = 1024;

/// Rows of `org_id` (every provider belongs to an org: users bring
/// their own LLM, the platform provides none).
fn org_filter(org_id: i64) -> Condition {
    Condition::all().add(llm_providers::Column::OrgId.eq(org_id))
}

/// Who writes: the vault writer and whether a value may be typed.
#[derive(Clone, Copy, Debug)]
pub struct Author {
    pub user_id: Option<i64>,
    /// Owner/admin of the org (D117).
    pub can_write_secrets: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("invalid {field}: {token}")]
    Invalid { field: &'static str, token: String },
    #[error("LLM provider not found")]
    NotFound,
    #[error("LLM provider name taken")]
    NameTaken,
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<DbErr> for ProviderError {
    fn from(e: DbErr) -> Self {
        Self::Store(StoreError::Db(e))
    }
}

/// Checked fields of an input.
struct Clean {
    name: String,
    kind: Provider,
    base_url: Option<String>,
    model: String,
    timeout_secs: Option<i32>,
    caps: Caps,
    settings: Settings,
}

/// Stored form of [`LlmCallSettings`].
struct Settings {
    max_output_tokens: Option<i32>,
    reasoning_effort: Option<String>,
    assistant_max_calls: Option<i32>,
    assistant_history_messages: Option<i32>,
}

fn validate_settings(s: &LlmCallSettings, kind: Provider) -> Result<Settings, ProviderError> {
    let within = |field, v: Option<u32>, min: u32, max: u32| match v {
        None => Ok(None),
        Some(n) if (min..=max).contains(&n) => Ok(Some(n as i32)),
        Some(_) => Err(invalid(field, err_codes::FIELD_INVALID)),
    };
    // Anthropic has effort levels but none that turns the reasoning off on every model.
    if kind == Provider::Anthropic && s.reasoning_effort == Some(LlmReasoningEffort::Off) {
        return Err(invalid("reasoning_effort", err_codes::FIELD_INVALID));
    }
    Ok(Settings {
        max_output_tokens: within(
            "max_output_tokens",
            s.max_output_tokens,
            pnex_core::LLM_OUTPUT_TOKENS_MIN,
            pnex_core::LLM_OUTPUT_TOKENS_MAX,
        )?,
        reasoning_effort: s.reasoning_effort.map(|e| e.as_str().to_string()),
        assistant_max_calls: within(
            "assistant_max_calls",
            s.assistant_max_calls,
            pnex_core::LLM_ASSISTANT_CALLS_MIN,
            pnex_core::LLM_ASSISTANT_CALLS_MAX,
        )?,
        assistant_history_messages: within(
            "assistant_history_messages",
            s.assistant_history_messages,
            pnex_core::LLM_ASSISTANT_HISTORY_MIN,
            pnex_core::LLM_ASSISTANT_HISTORY_MAX,
        )?,
    })
}

fn settings_view(r: &llm_providers::Model) -> LlmCallSettings {
    let count = |n: Option<i32>| n.and_then(|n| u32::try_from(n).ok());
    LlmCallSettings {
        max_output_tokens: count(r.max_output_tokens),
        reasoning_effort: r
            .reasoning_effort
            .as_deref()
            .and_then(LlmReasoningEffort::parse),
        assistant_max_calls: count(r.assistant_max_calls),
        assistant_history_messages: count(r.assistant_history_messages),
    }
}

/// Stored form of [`LlmCapabilities`]: prices in millionths of the currency.
#[derive(Debug, Default, PartialEq)]
struct Caps {
    images: Option<bool>,
    context_tokens: Option<i32>,
    price_in_micros: Option<i64>,
    price_out_micros: Option<i64>,
    currency: Option<String>,
}

fn price_micros(field: &'static str, p: Option<f64>) -> Result<Option<i64>, ProviderError> {
    match p {
        None => Ok(None),
        Some(p) if p.is_finite() && (0.0..=pnex_core::LLM_PRICE_MAX).contains(&p) => {
            Ok(Some((p * 1e6).round() as i64))
        }
        Some(_) => Err(invalid(field, err_codes::FIELD_INVALID)),
    }
}

fn validate_caps(c: &LlmCapabilities) -> Result<Caps, ProviderError> {
    let context_tokens = match c.context_tokens {
        None => None,
        Some(n) if (1..=pnex_core::LLM_CONTEXT_MAX).contains(&n) => Some(n as i32),
        Some(_) => return Err(invalid("context_tokens", err_codes::FIELD_INVALID)),
    };
    let price_in_micros = price_micros("price_in", c.price_in)?;
    let price_out_micros = price_micros("price_out", c.price_out)?;
    let currency = c
        .currency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    if let Some(cur) = &currency {
        if cur.len() != 3 || !cur.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(invalid("currency", err_codes::FIELD_INVALID));
        }
    } else if price_in_micros.is_some() || price_out_micros.is_some() {
        return Err(invalid("currency", err_codes::FIELD_REQUIRED));
    }
    Ok(Caps {
        images: c.images,
        context_tokens,
        price_in_micros,
        price_out_micros,
        currency,
    })
}

fn caps_view(r: &llm_providers::Model) -> LlmCapabilities {
    LlmCapabilities {
        images: r.images,
        context_tokens: r.context_tokens.and_then(|n| u32::try_from(n).ok()),
        price_in: r.price_in_micros.map(|m| m as f64 / 1e6),
        price_out: r.price_out_micros.map(|m| m as f64 / 1e6),
        currency: r.currency.clone(),
    }
}

fn invalid(field: &'static str, token: impl Into<String>) -> ProviderError {
    ProviderError::Invalid {
        field,
        token: token.into(),
    }
}

fn validate(input: &LlmProviderInput) -> Result<Clean, ProviderError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(invalid("name", err_codes::FIELD_REQUIRED));
    }
    if name.chars().count() > NAME_MAX {
        return Err(invalid(
            "name",
            format!("{}:{NAME_MAX}", err_codes::FIELD_MAX_LENGTH),
        ));
    }
    let kind = Provider::parse(input.kind.as_str());
    let model = input.model.trim();
    if model.is_empty() {
        return Err(invalid("model", err_codes::FIELD_REQUIRED));
    }
    if model.chars().count() > MODEL_MAX {
        return Err(invalid(
            "model",
            format!("{}:{MODEL_MAX}", err_codes::FIELD_MAX_LENGTH),
        ));
    }
    let base_url = input
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string);
    if let Some(url) = &base_url {
        if url.chars().count() > BASE_URL_MAX {
            return Err(invalid(
                "base_url",
                format!("{}:{BASE_URL_MAX}", err_codes::FIELD_MAX_LENGTH),
            ));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) || url.ends_with('/') {
            return Err(invalid("base_url", err_codes::FIELD_INVALID));
        }
    } else if kind == Provider::OpenAiCompat {
        // openai_compat: the version root is mandatory (no public default).
        return Err(invalid("base_url", err_codes::FIELD_REQUIRED));
    }
    let timeout_secs = match input.timeout_secs {
        None => None,
        Some(t)
            if (pnex_core::LLM_TIMEOUT_MIN_SECS..=pnex_core::LLM_TIMEOUT_MAX_SECS).contains(&t) =>
        {
            Some(t as i32)
        }
        Some(_) => return Err(invalid("timeout_secs", err_codes::FIELD_INVALID)),
    };
    let caps = validate_caps(&input.capabilities)?;
    let settings = validate_settings(&input.settings, kind)?;
    Ok(Clean {
        name: name.to_string(),
        kind,
        base_url,
        model: model.to_string(),
        timeout_secs,
        caps,
        settings,
    })
}

/// Providers of `org_id`, by name.
pub async fn list<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<Vec<llm_providers::Model>, DbErr> {
    llm_providers::Entity::find()
        .filter(org_filter(org_id))
        .order_by_asc(llm_providers::Column::Name)
        .all(db)
        .await
}

pub async fn find<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
) -> Result<llm_providers::Model, ProviderError> {
    llm_providers::Entity::find_by_id(id)
        .filter(org_filter(org_id))
        .one(db)
        .await?
        .ok_or(ProviderError::NotFound)
}

async fn default_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<Option<llm_providers::Model>, DbErr> {
    llm_providers::Entity::find()
        .filter(org_filter(org_id))
        .filter(llm_providers::Column::IsDefault.eq(true))
        .one(db)
        .await
}

async fn name_taken<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    name: &str,
    except: Option<Uuid>,
) -> Result<bool, DbErr> {
    let mut q = llm_providers::Entity::find()
        .filter(org_filter(org_id))
        .filter(llm_providers::Column::Name.eq(name));
    if let Some(id) = except {
        q = q.filter(llm_providers::Column::Id.ne(id));
    }
    Ok(q.one(db).await?.is_some())
}

/// Clears the default flag of every other provider of `org_id` (one
/// default per org, enforced by a partial unique index).
async fn clear_default<C: ConnectionTrait>(db: &C, org_id: i64, except: Uuid) -> Result<(), DbErr> {
    llm_providers::Entity::update_many()
        .col_expr(llm_providers::Column::IsDefault, Expr::value(false))
        .filter(org_filter(org_id))
        .filter(llm_providers::Column::IsDefault.eq(true))
        .filter(llm_providers::Column::Id.ne(except))
        .exec(db)
        .await?;
    Ok(())
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DbBackend::Postgres, sql, values)
}

/// Routes exactly `usages` to provider `id` (D212): its other usages are
/// released, and a usage held by another provider moves here.
async fn set_usages<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
    usages: &[LlmUsage],
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "DELETE FROM llm_usages WHERE org_id = $1 AND provider_id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    for usage in usages {
        db.execute_raw(stmt(
            "INSERT INTO llm_usages (org_id, usage, provider_id) VALUES ($1, $2, $3)
             ON CONFLICT (org_id, usage) DO UPDATE SET provider_id = EXCLUDED.provider_id",
            vec![org_id.into(), usage.as_str().into(), id.into()],
        ))
        .await?;
    }
    Ok(())
}

/// `(usage, provider)` pairs of `org_id`.
async fn usages_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<Vec<(LlmUsage, Uuid)>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT usage, provider_id FROM llm_usages WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let usage: String = row.try_get("", "usage")?;
        let Some(usage) = LlmUsage::ALL.into_iter().find(|u| u.as_str() == usage) else {
            continue;
        };
        out.push((usage, row.try_get("", "provider_id")?));
    }
    Ok(out)
}

fn writer(org_id: i64, by: Author) -> Writer {
    Writer {
        org_id: Some(org_id),
        user_id: by.user_id,
    }
}

/// Creates a provider. The key is required; the first provider of an
/// org becomes its default.
pub async fn create(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    by: Author,
    input: &LlmProviderInput,
) -> Result<llm_providers::Model, ProviderError> {
    let clean = validate(input)?;
    let Some(key) = input.api_key.as_ref() else {
        return Err(invalid("api_key", err_codes::FIELD_REQUIRED));
    };
    let txn = db.begin().await?;
    if name_taken(&txn, org_id, &clean.name, None).await? {
        return Err(ProviderError::NameTaken);
    }
    let id = Uuid::new_v4();
    let is_default = input.is_default || default_of(&txn, org_id).await?.is_none();
    if is_default {
        clear_default(&txn, org_id, id).await?;
    }
    let secret = llm::save(
        &txn,
        ring,
        writer(org_id, by),
        by.can_write_secrets,
        id,
        &clean.name,
        None,
        None,
        Some(key),
    )
    .await?;
    let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
    let row = llm_providers::ActiveModel {
        id: Set(id),
        org_id: Set(org_id),
        name: Set(clean.name),
        kind: Set(clean.kind.as_str().to_string()),
        base_url: Set(clean.base_url),
        model: Set(clean.model),
        secret_id: Set(secret),
        is_default: Set(is_default),
        timeout_secs: Set(clean
            .timeout_secs
            .unwrap_or(pnex_core::LLM_TIMEOUT_DEFAULT_SECS as i32)),
        images: Set(clean.caps.images),
        context_tokens: Set(clean.caps.context_tokens),
        price_in_micros: Set(clean.caps.price_in_micros),
        price_out_micros: Set(clean.caps.price_out_micros),
        currency: Set(clean.caps.currency),
        max_output_tokens: Set(clean.settings.max_output_tokens),
        reasoning_effort: Set(clean.settings.reasoning_effort),
        assistant_max_calls: Set(clean.settings.assistant_max_calls),
        assistant_history_messages: Set(clean.settings.assistant_history_messages),
        created_by: Set(by.user_id),
        updated_by: Set(by.user_id),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&txn)
    .await?;
    set_usages(&txn, org_id, id, &input.usages).await?;
    txn.commit().await?;
    Ok(row)
}

/// Updates a provider; `api_key: None` keeps the current key.
pub async fn update(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    by: Author,
    id: Uuid,
    input: &LlmProviderInput,
) -> Result<llm_providers::Model, ProviderError> {
    let clean = validate(input)?;
    let txn = db.begin().await?;
    let row = find(&txn, org_id, id).await?;
    if name_taken(&txn, org_id, &clean.name, Some(id)).await? {
        return Err(ProviderError::NameTaken);
    }
    if input.is_default && !row.is_default {
        clear_default(&txn, org_id, id).await?;
    }
    let address = |u: &Option<String>| pnex_core::destination_key(u.as_deref().unwrap_or_default());
    let moved =
        row.kind != clean.kind.as_str() || address(&row.base_url) != address(&clean.base_url);
    store::keep_destination(
        by.can_write_secrets,
        "api_key",
        row.secret_id,
        input.api_key.as_ref(),
        moved,
    )?;
    let secret = llm::save(
        &txn,
        ring,
        writer(org_id, by),
        by.can_write_secrets,
        id,
        &clean.name,
        Some(&row.name),
        row.secret_id,
        input.api_key.as_ref(),
    )
    .await?;
    let mut am: llm_providers::ActiveModel = row.into();
    am.name = Set(clean.name);
    am.kind = Set(clean.kind.as_str().to_string());
    am.base_url = Set(clean.base_url);
    am.model = Set(clean.model);
    am.secret_id = Set(secret);
    am.is_default = Set(input.is_default);
    if let Some(t) = clean.timeout_secs {
        am.timeout_secs = Set(t);
    }
    am.images = Set(clean.caps.images);
    am.context_tokens = Set(clean.caps.context_tokens);
    am.price_in_micros = Set(clean.caps.price_in_micros);
    am.price_out_micros = Set(clean.caps.price_out_micros);
    am.currency = Set(clean.caps.currency);
    am.max_output_tokens = Set(clean.settings.max_output_tokens);
    am.reasoning_effort = Set(clean.settings.reasoning_effort);
    am.assistant_max_calls = Set(clean.settings.assistant_max_calls);
    am.assistant_history_messages = Set(clean.settings.assistant_history_messages);
    am.updated_by = Set(by.user_id);
    let row = am.update(&txn).await?;
    set_usages(&txn, org_id, id, &input.usages).await?;
    txn.commit().await?;
    Ok(row)
}

/// Deletes a provider and its dedicated key.
pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), ProviderError> {
    let txn = db.begin().await?;
    let row = find(&txn, org_id, id).await?;
    llm::release(&txn, Some(org_id), id, &row.name).await?;
    llm_providers::Entity::delete_by_id(id).exec(&txn).await?;
    txn.commit().await?;
    Ok(())
}

/// Read models of `org_id`'s providers (key = reference, never a value).
pub async fn views<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    rows: &[llm_providers::Model],
) -> Result<Vec<LlmProvider>, StoreError> {
    let ids: Vec<Uuid> = rows.iter().filter_map(|r| r.secret_id).collect();
    let names = store::names_of(db, Some(org_id), &ids).await?;
    let usages = usages_of(db, org_id).await.map_err(StoreError::Db)?;
    Ok(rows
        .iter()
        .map(|r| {
            let api_key = r.secret_id.and_then(|id| {
                Some(pnex_core::SecretFieldView {
                    secret_id: id,
                    name: names.get(&id)?.clone(),
                })
            });
            let mine = usages
                .iter()
                .filter(|(_, p)| *p == r.id)
                .map(|(u, _)| *u)
                .collect();
            view(r, api_key, mine)
        })
        .collect())
}

fn view(
    r: &llm_providers::Model,
    api_key: Option<pnex_core::SecretFieldView>,
    usages: Vec<LlmUsage>,
) -> LlmProvider {
    LlmProvider {
        id: r.id,
        name: r.name.clone(),
        kind: pnex_core::LlmProviderKind::parse(&r.kind),
        base_url: r.base_url.clone(),
        model: r.model.clone(),
        api_key,
        api_key_set: r.secret_id.is_some(),
        is_default: r.is_default,
        usages,
        timeout_secs: u32::try_from(r.timeout_secs).unwrap_or(pnex_core::LLM_TIMEOUT_DEFAULT_SECS),
        capabilities: caps_view(r),
        settings: settings_view(r),
        updated_at: r.updated_at.to_rfc3339(),
    }
}

/// The provider `org_id` runs `usage` on: the one routed to it, else its
/// default (no platform fallback).
pub async fn effective<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    usage: LlmUsage,
) -> Result<Option<llm_providers::Model>, DbErr> {
    let routed = usages_of(db, org_id)
        .await?
        .into_iter()
        .find(|(u, _)| *u == usage);
    if let Some((_, id)) = routed {
        if let Some(row) = llm_providers::Entity::find_by_id(id)
            .filter(org_filter(org_id))
            .one(db)
            .await?
        {
            return Ok(Some(row));
        }
    }
    default_of(db, org_id).await
}

/// Ready-to-call configuration of a provider: the key is decrypted in
/// memory. `None` when it has no key.
pub async fn resolved<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    row: &llm_providers::Model,
) -> Result<Option<ResolvedAiConfig>, StoreError> {
    let Some(secret) = row.secret_id else {
        return Ok(None);
    };
    let api_key = store::reveal(db, ring, Some(row.org_id), secret).await?;
    let provider = Provider::parse(&row.kind);
    let base_url = match (&row.base_url, provider) {
        (Some(url), _) => url.clone(),
        (None, Provider::Anthropic) => ANTHROPIC_BASE_URL.into(),
        (None, Provider::OpenAiCompat) => return Ok(None),
    };
    Ok(Some(ResolvedAiConfig {
        provider,
        name: row.name.clone(),
        base_url,
        api_key,
        model: row.model.clone(),
        timeout: std::time::Duration::from_secs(
            u64::try_from(row.timeout_secs).unwrap_or(pnex_core::LLM_TIMEOUT_DEFAULT_SECS.into()),
        ),
        provider_id: row.id,
        images: row.images,
        price_in_micros: row.price_in_micros,
        price_out_micros: row.price_out_micros,
        currency: row.currency.clone(),
        settings: settings_view(row),
    }))
}

/// One-shot ping of a provider (never persists anything; a real LLM
/// request).
pub async fn test(
    db: &DatabaseConnection,
    ring: &Keyring,
    row: &llm_providers::Model,
) -> LlmProviderTest {
    let cfg = match resolved(db, ring, row).await {
        // The reasoning level is sent, so a model that refuses it fails here; the ping stays small.
        Ok(Some(mut cfg)) => {
            cfg.settings.max_output_tokens = None;
            cfg
        }
        Ok(None) => {
            return LlmProviderTest {
                ok: false,
                provider: Some(row.kind.clone()),
                model: Some(row.model.clone()),
                latency_ms: None,
                error: Some("No API key set for this provider.".into()),
                code: Some(err_codes::LLM_PROVIDER_NO_KEY.into()),
                args: None,
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "LLM provider key could not be read");
            return LlmProviderTest {
                ok: false,
                provider: Some(row.kind.clone()),
                model: Some(row.model.clone()),
                latency_ms: None,
                error: Some("The API key could not be read from the vault.".into()),
                code: Some(err_codes::LLM_PROVIDER_KEY_UNREADABLE.into()),
                args: None,
            };
        }
    };
    let started = std::time::Instant::now();
    let http = super::agent::shared_probe_http();
    let messages = [Msg::User {
        text: "ping".into(),
    }];
    let req = AiChatRequest {
        system: "Connectivity test: answer \"pong\".".into(),
        messages: &messages,
        tools: &[],
        max_tokens: 16,
    };
    let result = cfg.provider.chat(http, &cfg, &req).await;
    let err = result.as_ref().err();
    LlmProviderTest {
        ok: result.is_ok(),
        provider: Some(cfg.provider.as_str().to_string()),
        model: Some(cfg.model.clone()),
        latency_ms: Some(started.elapsed().as_millis() as u64),
        error: err.map(AiError::user_message),
        code: err.map(|e| e.code().to_string()),
        args: err.and_then(AiError::args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(kind: &str, base_url: Option<&str>, model: &str) -> LlmProviderInput {
        LlmProviderInput {
            name: "main".into(),
            kind: pnex_core::LlmProviderKind::parse(kind),
            base_url: base_url.map(str::to_string),
            model: model.into(),
            api_key: None,
            is_default: false,
            usages: Vec::new(),
            timeout_secs: None,
            capabilities: LlmCapabilities::default(),
            settings: LlmCallSettings::default(),
        }
    }

    #[test]
    fn call_settings_are_bounded() {
        let mut i = input("openai_compat", Some("http://llm.example.com/v1"), "m");
        i.settings = LlmCallSettings {
            max_output_tokens: Some(16_384),
            reasoning_effort: Some(LlmReasoningEffort::Off),
            assistant_max_calls: Some(20),
            assistant_history_messages: Some(200),
        };
        assert!(validate(&i).is_ok());
        i.kind = pnex_core::LlmProviderKind::Anthropic;
        assert!(validate(&i).is_err(), "off is not an Anthropic level");
        for bad in [
            LlmCallSettings {
                max_output_tokens: Some(255),
                ..Default::default()
            },
            LlmCallSettings {
                assistant_max_calls: Some(21),
                ..Default::default()
            },
            LlmCallSettings {
                assistant_history_messages: Some(0),
                ..Default::default()
            },
        ] {
            i.settings = bad.clone();
            assert!(validate(&i).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn capabilities_are_checked_and_stored_in_micros() {
        let mut i = input("anthropic", None, "m");
        i.capabilities = LlmCapabilities {
            images: Some(true),
            context_tokens: Some(200_000),
            price_in: Some(3.0),
            price_out: Some(0.000_001),
            currency: Some(" usd ".into()),
        };
        let caps = validate(&i).expect("valid").caps;
        assert_eq!(caps.price_in_micros, Some(3_000_000));
        assert_eq!(caps.price_out_micros, Some(1));
        assert_eq!(caps.currency.as_deref(), Some("USD"));
        for bad in [
            LlmCapabilities {
                price_in: Some(1.0),
                ..Default::default()
            },
            LlmCapabilities {
                price_in: Some(-1.0),
                currency: Some("EUR".into()),
                ..Default::default()
            },
            LlmCapabilities {
                price_out: Some(f64::NAN),
                currency: Some("EUR".into()),
                ..Default::default()
            },
            LlmCapabilities {
                currency: Some("EURO".into()),
                ..Default::default()
            },
            LlmCapabilities {
                context_tokens: Some(0),
                ..Default::default()
            },
        ] {
            i.capabilities = bad.clone();
            assert!(validate(&i).is_err(), "{bad:?}");
        }
        i.capabilities = LlmCapabilities::default();
        assert_eq!(validate(&i).expect("empty").caps, Caps::default());
    }

    #[test]
    fn timeout_must_stay_in_range() {
        let mut i = input("anthropic", None, "m");
        for (t, ok) in [
            (None, true),
            (Some(10), true),
            (Some(900), true),
            (Some(9), false),
            (Some(901), false),
        ] {
            i.timeout_secs = t;
            assert_eq!(validate(&i).is_ok(), ok, "timeout {t:?}");
        }
    }

    #[test]
    fn validation_rejects_invalid_fields() {
        assert!(
            serde_json::from_value::<LlmProviderInput>(
                serde_json::json!({ "name": "m", "kind": "mistral", "model": "m" })
            )
            .is_err(),
            "unknown kind"
        );
        assert!(
            validate(&input("anthropic", None, "  ")).is_err(),
            "empty model"
        );
        assert!(
            validate(&input("openai_compat", None, "llama3")).is_err(),
            "openai_compat needs a base url"
        );
        assert!(
            validate(&input(
                "openai_compat",
                Some("http://localhost:11434/v1/"),
                "llama3"
            ))
            .is_err(),
            "trailing slash"
        );
        assert!(
            validate(&input(
                "openai_compat",
                Some("localhost:11434/v1"),
                "llama3"
            ))
            .is_err(),
            "scheme required"
        );
        assert!(
            validate(&input("anthropic", None, "claude-sonnet-4-5")).is_ok(),
            "anthropic without base url"
        );
        assert!(validate(&input(
            "openai_compat",
            Some("http://localhost:11434/v1"),
            "llama3"
        ))
        .is_ok());
    }
}
