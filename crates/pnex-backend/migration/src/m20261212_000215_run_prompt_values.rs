//! Values given at the launch of a run for the parameters its prompt pins leave open
//! (ai-instructions.md D1174): `[{prompt_id, params}]`.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE agent_runs ADD COLUMN IF NOT EXISTS prompts jsonb NOT NULL DEFAULT '[]'",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE agent_runs DROP COLUMN IF EXISTS prompts")
            .await?;
        Ok(())
    }
}
