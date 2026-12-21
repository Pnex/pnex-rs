//! Where a validator agent reads a proposal (proposals.md D1064): its run and its answer
//! leave the values, which are the properties an object change writes.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE proposals ADD COLUMN validation jsonb; \
                 UPDATE proposals SET validation = vals->'validator', vals = vals - 'validator' \
                   WHERE kind IN ('tool_call', 'outpost_read', 'manifest_apply') \
                     AND vals ? 'validator'; \
                 CREATE INDEX proposals_validator_waits_idx ON proposals (created_at) \
                   WHERE status = 'proposed' AND approval->0->'who'->>'kind' = 'agent';",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP INDEX proposals_validator_waits_idx; \
                 UPDATE proposals SET vals = vals || jsonb_build_object('validator', validation) \
                   WHERE kind IN ('tool_call', 'outpost_read', 'manifest_apply') \
                     AND validation IS NOT NULL; \
                 ALTER TABLE proposals DROP COLUMN validation;",
            )
            .await?;
        Ok(())
    }
}
