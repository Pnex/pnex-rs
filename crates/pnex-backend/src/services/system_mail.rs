//! The platform's system mail (proposals.md D1063): one `smtp` channel config in
//! `system_settings`, edited by a platform admin on the System page, its secrets in
//! the platform's vault (owner `None`). The default channel of every org's notices.

use pnex_core::SystemMail;
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, Statement};
use serde_json::Value;
use uuid::Uuid;

use super::secrets::{self, store::StoreError, Keyring};

/// Its channel kind.
pub const KIND: &str = "smtp";
/// Its consumer id in the vault's usages, as a channel id.
pub const CONSUMER: Uuid = Uuid::nil();
/// The name its dedicated secrets are filed under (`notify/system-mail/<field>`).
pub const NAME: &str = "system-mail";
/// Its `system_settings` key; the value is `{"config", "enabled"}`.
const KEY: &str = "system_mail";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The stored config and whether it sends; `None` until saved once.
pub async fn stored<C: ConnectionTrait>(db: &C) -> Result<Option<(Value, bool)>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT value FROM system_settings WHERE key = $1",
            vec![KEY.into()],
        ))
        .await?;
    Ok(row
        .and_then(|r| r.try_get::<String>("", "value").ok())
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .map(|v| {
            let enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            (v.get("config").cloned().unwrap_or_default(), enabled)
        }))
}

/// What the System page shows: secrets masked, with their vault names.
pub async fn view<C: ConnectionTrait>(db: &C) -> Result<SystemMail, StoreError> {
    let Some((config, enabled)) = stored(db).await? else {
        return Ok(SystemMail {
            configured: false,
            enabled: false,
            config: Value::Object(Default::default()),
            secrets_set: Vec::new(),
            secrets: Default::default(),
        });
    };
    Ok(SystemMail {
        configured: true,
        enabled,
        config: pnex_notify::mask_config(KIND, &config),
        secrets_set: pnex_notify::secrets_set(KIND, &config),
        secrets: secrets::notify::views(db, None, KIND, &config).await?,
    })
}

/// Writes the config (references already committed to the vault).
pub async fn put<C: ConnectionTrait>(
    db: &C,
    config: &Value,
    enabled: bool,
    user_id: i64,
) -> Result<(), DbErr> {
    let value = serde_json::json!({ "config": config, "enabled": enabled }).to_string();
    db.execute_raw(stmt(
        "INSERT INTO system_settings (key, value, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_by = $3, updated_at = now()",
        vec![KEY.into(), value.into(), user_id.into()],
    ))
    .await?;
    Ok(())
}

/// Sends `msg` to `to` through the system mail, its secrets resolved in memory.
/// `Ok(false)` when it is not configured or turned off: nothing is sent.
pub async fn send<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    to: &str,
    msg: &pnex_notify::Message,
) -> Result<bool, String> {
    let Some((config, true)) = stored(db).await.map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let mut config = secrets::notify::sendable(db, ring, None, KIND, &config)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(c) = config.as_object_mut() {
        c.insert("to".into(), to.into());
    }
    let ch = pnex_notify::channel(KIND).ok_or("unknown channel kind")?;
    ch.send(&config, msg).await.map_err(|e| e.to_string())?;
    Ok(true)
}
