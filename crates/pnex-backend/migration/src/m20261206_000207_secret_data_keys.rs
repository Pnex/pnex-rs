//! Envelope encryption of the vault (security.md §9.8, D1103): one data
//! key (DEK) per owner, wrapped by the master key (KEK).
//!
//! The old format (XChaCha20 under a keyring key) is not converted
//! (D1105): its values are deleted and must be entered again in
//! /secrets, and trained voice profiles go back to `draft`.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
CREATE TABLE secret_data_keys (
    id uuid PRIMARY KEY,
    org_id bigint REFERENCES organizations (id) ON DELETE CASCADE,
    wrapped bytea NOT NULL,
    nonce bytea NOT NULL,
    kek_id varchar(64) NOT NULL,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP
);
-- One data key per owner; NULL org = the platform.
CREATE UNIQUE INDEX secret_data_keys_owner ON secret_data_keys ((COALESCE(org_id, 0)));
CREATE INDEX secret_data_keys_kek ON secret_data_keys (kek_id);

DELETE FROM org_secrets;
DROP INDEX IF EXISTS idx_org_secrets_key_id;
ALTER TABLE org_secrets
    DROP COLUMN key_id,
    ADD COLUMN dek_id uuid NOT NULL REFERENCES secret_data_keys (id) ON DELETE CASCADE;

UPDATE voice_profiles
SET status = 'draft', centroid_ciphertext = NULL, centroid_nonce = NULL, dim = NULL,
    threshold = NULL, windows_used = 0, intra_mean = NULL, intra_std = NULL, trained_at = NULL
WHERE centroid_ciphertext IS NOT NULL;
ALTER TABLE voice_profiles
    DROP COLUMN centroid_key_id,
    ADD COLUMN centroid_dek_id uuid REFERENCES secret_data_keys (id) ON DELETE SET NULL;
"#;

// The deleted values cannot come back: down restores the shape only.
const DOWN: &str = r#"
ALTER TABLE voice_profiles DROP COLUMN IF EXISTS centroid_dek_id, ADD COLUMN centroid_key_id text;
DELETE FROM org_secrets;
ALTER TABLE org_secrets DROP COLUMN IF EXISTS dek_id, ADD COLUMN key_id varchar(32) NOT NULL;
CREATE INDEX idx_org_secrets_key_id ON org_secrets (key_id);
DROP TABLE IF EXISTS secret_data_keys;
"#;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
