//! Org secrets vault (security.md D110–D118).

pub mod binding;
pub mod browser;
pub mod connector;
pub mod crypto;
pub mod dek;
pub mod flow;
pub mod geo;
pub mod image_registry;
pub mod llm;
pub mod mailbox;
pub mod media;
pub mod notify;
pub mod openbao;
pub mod rekey;
pub mod store;
pub mod web_search;
pub mod wifi;

pub use crypto::{Keyring, KeyringError, Sealed, SecretCryptoError};

use loco_rs::config::Config;

/// Boot guard (D112, same school as Valkey D108): a server without a valid
/// keyring, or whose master key provider does not answer, refuses to start
/// rather than storing secrets it cannot read (§9.8, requirement 1).
pub async fn boot_guard(config: &Config) -> Result<(), String> {
    let ring = Keyring::from_config(config).map_err(|e| e.to_string())?;
    ring.probe().await.map_err(|e| e.to_string())?;
    tracing::info!(
        write_key = %ring.primary_id(),
        local_keys = ring.key_ids().count(),
        "secrets keyring loaded"
    );
    Ok(())
}
