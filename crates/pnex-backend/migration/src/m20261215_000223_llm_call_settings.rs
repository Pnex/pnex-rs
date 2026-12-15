//! Call settings of an LLM provider (D1295): answer budget, reasoning level,
//! and the bounds of an assistant turn. Empty = the default.

use sea_orm_migration::prelude::*;

const UP: &str = r"ALTER TABLE llm_providers
    ADD COLUMN max_output_tokens integer CHECK (max_output_tokens > 0),
    ADD COLUMN reasoning_effort varchar(16)
        CHECK (reasoning_effort IN ('off', 'low', 'medium', 'high')),
    ADD COLUMN assistant_max_calls integer CHECK (assistant_max_calls > 0),
    ADD COLUMN assistant_history_messages integer CHECK (assistant_history_messages > 0);";

const DOWN: &str = r"ALTER TABLE llm_providers
    DROP COLUMN IF EXISTS max_output_tokens,
    DROP COLUMN IF EXISTS reasoning_effort,
    DROP COLUMN IF EXISTS assistant_max_calls,
    DROP COLUMN IF EXISTS assistant_history_messages;";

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
