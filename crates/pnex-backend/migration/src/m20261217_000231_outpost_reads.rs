//! The reads an outpost announces (it-operations.md D1334), and those of one case.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE outposts ADD COLUMN reads jsonb NOT NULL DEFAULT '[]'; \
                 CREATE INDEX outpost_actions_case ON outpost_actions (case_id, created_at DESC);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP INDEX outpost_actions_case; ALTER TABLE outposts DROP COLUMN reads;",
            )
            .await?;
        Ok(())
    }
}
