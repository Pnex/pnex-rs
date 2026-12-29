//! Taps of an organisation (hub.md §3.6, D1588): more Git repositories of kits, beside
//! the hub of the platform. The row named `hub` only says whether the org turned it off.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE kit_taps (
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   name text NOT NULL,
                   url text,
                   token_id uuid,
                   public_key text,
                   enabled boolean NOT NULL DEFAULT true,
                   created_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   PRIMARY KEY (org_id, name),
                   CHECK ((name = 'hub') = (url IS NULL))
                 );
                 ALTER TABLE kit_installs ADD COLUMN tap text NOT NULL DEFAULT 'hub';",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE kit_installs DROP COLUMN tap;
                 DROP TABLE kit_taps;",
            )
            .await?;
        Ok(())
    }
}
