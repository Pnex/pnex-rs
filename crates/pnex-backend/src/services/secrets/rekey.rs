//! Master key rotation (security.md lot S8, §9.7, §9.8).
//!
//! Procedure: put the new key first in `PNEX_SECRETS_KEYS`, restart every
//! pod, then run [`rekey`] (platform admin button in /admin/status, or the
//! `secrets_rekey` task). It rewraps every data key not under the wrap key;
//! once [`KeyStats::stale`] is zero the old key can leave the keyring.
//! Rewrapping before every pod knows the new key would make the data keys
//! unreadable on the lagging pods: hence a manual step, never a boot hook.
//!
//! A rekey re-encrypts no value: rows keep their ciphertext, `updated_at`
//! and `updated_by`.

use sea_orm::{ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait};

use super::crypto::Keyring;
use super::store::StoreError;
use crate::models::_entities::org_secrets;
use crate::services::db_lock::{ns, TenantLock};

/// Vault rows, and data keys by master key, as seen by the current keyring.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyStats {
    /// Vault rows.
    pub total: u64,
    /// Data keys under another key than the wrap key (rekey candidates).
    pub stale: u64,
    /// Data keys under a key absent from the keyring: their secrets are
    /// unreadable until that key comes back.
    pub unknown_key: u64,
}

/// Outcome of one [`rekey`] run, in data keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RekeyReport {
    pub rewritten: u64,
    /// Under a key absent from the keyring, or failing to unwrap: left
    /// untouched (ids are logged, never keys).
    pub unreadable: u64,
    /// Rewrapped by someone else meanwhile: nothing to do.
    pub skipped: u64,
}

/// Counts the vault rows, and the data keys per class: not under the wrap
/// key (rekey candidates), or under a key absent from the keyring.
pub async fn stats<C: ConnectionTrait>(db: &C, ring: &Keyring) -> Result<KeyStats, StoreError> {
    let total = org_secrets::Entity::find().count(db).await?;
    let (stale, unknown_key) = super::dek::stats(db, ring).await?;
    Ok(KeyStats {
        total,
        stale,
        unknown_key,
    })
}

/// Rewraps every data key under the wrap key (KEK rotation, §9.8): no
/// value is re-encrypted. Idempotent.
pub async fn rekey<C: ConnectionTrait>(db: &C, ring: &Keyring) -> Result<RekeyReport, StoreError> {
    let (rewritten, unreadable, skipped) = super::dek::rewrap(db, ring).await?;
    Ok(RekeyReport {
        rewritten,
        unreadable,
        skipped,
    })
}

/// [`rekey`] as a cluster-wide singleton: a second run waits for the first
/// (bounded), then finds nothing left to do.
pub async fn rekey_singleton(
    db: &DatabaseConnection,
    ring: &Keyring,
) -> Result<RekeyReport, StoreError> {
    let lock =
        TenantLock::acquire(db, ns::SECRETS_REKEY, 0, std::time::Duration::from_secs(30)).await?;
    let report = rekey(db, ring).await;
    lock.release().await;
    let report = report?;
    tracing::info!(
        rewritten = report.rewritten,
        unreadable = report.unreadable,
        skipped = report.skipped,
        write_key = %ring.primary_id(),
        "secrets rekey done"
    );
    Ok(report)
}
