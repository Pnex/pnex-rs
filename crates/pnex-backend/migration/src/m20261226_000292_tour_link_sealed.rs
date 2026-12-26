//! The public link of a tour is no longer kept in clear (security.md SEC-47): its SHA-256 finds
//! the tour, a sealed copy shows it again to a writer. A link shared before keeps working; its
//! text is gone, so a new one is made to copy it.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE tours RENAME COLUMN share_token TO share_sha256;
                 UPDATE tours SET share_sha256 = encode(sha256(share_sha256::bytea), 'hex')
                   WHERE share_sha256 IS NOT NULL;
                 ALTER TABLE tours
                   ADD COLUMN share_ciphertext bytea,
                   ADD COLUMN share_nonce bytea,
                   ADD COLUMN share_dek_id uuid REFERENCES secret_data_keys (id) ON DELETE SET NULL;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // The clear links do not come back.
        m.get_connection()
            .execute_unprepared(
                "UPDATE tours SET share_sha256 = NULL;
                 ALTER TABLE tours DROP COLUMN share_ciphertext, DROP COLUMN share_nonce,
                   DROP COLUMN share_dek_id;
                 ALTER TABLE tours RENAME COLUMN share_sha256 TO share_token;",
            )
            .await?;
        Ok(())
    }
}
