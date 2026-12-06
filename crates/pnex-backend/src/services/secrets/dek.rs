//! Data keys of the vault (security.md §9.8, D1103): one AES-256 key per
//! owner (an org, or the platform for `org_id = NULL`), stored wrapped by
//! the master key in `secret_data_keys`.
//!
//! Every read goes through the caller's connection, never a cache: a data
//! key created inside a transaction that rolls back disappears with it, so
//! no value can be sealed under a key that was never stored.

use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, Value};
use uuid::Uuid;

use super::crypto::{random_key, Keyring, SecretCryptoError};

pub(super) struct DataKey {
    pub id: Uuid,
    pub key: [u8; 32],
}

const SELECT_OWNER: &str = "SELECT id, wrapped, nonce, kek_id FROM secret_data_keys \
     WHERE COALESCE(org_id, 0) = COALESCE($1, 0)";

fn stmt(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

async fn unwrap_row(
    ring: &Keyring,
    org_id: Option<i64>,
    row: &sea_orm::QueryResult,
) -> Result<DataKey, SecretCryptoError> {
    let id: Uuid = row.try_get("", "id")?;
    let wrapped: Vec<u8> = row.try_get("", "wrapped")?;
    let nonce: Vec<u8> = row.try_get("", "nonce")?;
    let kek_id: String = row.try_get("", "kek_id")?;
    let key = ring
        .unwrap_dek(&kek_id, org_id, id, &nonce, &wrapped)
        .await?;
    Ok(DataKey { id, key })
}

/// Data key of `org_id`, created on first use. Two writers racing on the
/// first secret of an owner end with the same key (unique owner index).
pub(super) async fn owner_key<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    org_id: Option<i64>,
) -> Result<DataKey, SecretCryptoError> {
    if let Some(row) = db
        .query_one_raw(stmt(SELECT_OWNER, vec![org_id.into()]))
        .await?
    {
        return unwrap_row(ring, org_id, &row).await;
    }
    let id = Uuid::new_v4();
    let (nonce, wrapped, kek_id) = ring.wrap_dek(org_id, id, &random_key()).await?;
    db.execute_raw(stmt(
        "INSERT INTO secret_data_keys (id, org_id, wrapped, nonce, kek_id) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT ((COALESCE(org_id, 0))) DO NOTHING",
        vec![
            id.into(),
            org_id.into(),
            wrapped.into(),
            nonce.into(),
            kek_id.into(),
        ],
    ))
    .await?;
    let row = db
        .query_one_raw(stmt(SELECT_OWNER, vec![org_id.into()]))
        .await?
        .ok_or(SecretCryptoError::UnknownDataKey)?;
    unwrap_row(ring, org_id, &row).await
}

/// Data key `id`, only if it belongs to `org_id`.
pub(super) async fn key_by_id<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    org_id: Option<i64>,
    id: Uuid,
) -> Result<DataKey, SecretCryptoError> {
    let row = db
        .query_one_raw(stmt(
            "SELECT id, wrapped, nonce, kek_id FROM secret_data_keys \
             WHERE id = $1 AND COALESCE(org_id, 0) = COALESCE($2, 0)",
            vec![id.into(), org_id.into()],
        ))
        .await?
        .ok_or(SecretCryptoError::UnknownDataKey)?;
    unwrap_row(ring, org_id, &row).await
}

/// Data keys per class, as seen by `ring`: `(not under the wrap key,
/// under a key absent from the keyring)`.
pub(super) async fn stats<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
) -> Result<(u64, u64), SecretCryptoError> {
    let wrap_id = ring.wrap_id().await?;
    let rows = db
        .query_all_raw(stmt(
            "SELECT kek_id, count(*) AS n FROM secret_data_keys GROUP BY kek_id",
            vec![],
        ))
        .await?;
    let (mut stale, mut unknown) = (0, 0);
    for row in rows {
        let kek_id: String = row.try_get("", "kek_id")?;
        let n: i64 = row.try_get("", "n")?;
        if kek_id != wrap_id {
            stale += n as u64;
        }
        if !ring.knows(&kek_id) {
            unknown += n as u64;
        }
    }
    Ok((stale, unknown))
}

/// Rewraps every data key not under the wrap key (KEK rotation): no value
/// is re-encrypted. Returns `(rewrapped, unreadable, skipped)`.
pub(super) async fn rewrap<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
) -> Result<(u64, u64, u64), SecretCryptoError> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT id, org_id, wrapped, nonce, kek_id FROM secret_data_keys WHERE kek_id <> $1",
            vec![ring.wrap_id().await?.into()],
        ))
        .await?;
    let (mut done, mut unreadable, mut skipped) = (0, 0, 0);
    for row in rows {
        let org_id: Option<i64> = row.try_get("", "org_id")?;
        let old_kek: String = row.try_get("", "kek_id")?;
        let dek = match unwrap_row(ring, org_id, &row).await {
            Ok(dek) => dek,
            Err(e) => {
                tracing::warn!(dek_id = ?row.try_get::<Uuid>("", "id").ok(), kek_id = %old_kek,
                    error = %e, "secrets rekey: data key left as is");
                unreadable += 1;
                continue;
            }
        };
        let (nonce, wrapped, kek_id) = ring.wrap_dek(org_id, dek.id, &dek.key).await?;
        let res = db
            .execute_raw(stmt(
                "UPDATE secret_data_keys SET wrapped = $1, nonce = $2, kek_id = $3 \
                 WHERE id = $4 AND kek_id = $5",
                vec![
                    wrapped.into(),
                    nonce.into(),
                    kek_id.into(),
                    dek.id.into(),
                    old_kek.into(),
                ],
            ))
            .await?;
        if res.rows_affected() == 1 {
            done += 1;
        } else {
            skipped += 1;
        }
    }
    Ok((done, unreadable, skipped))
}
