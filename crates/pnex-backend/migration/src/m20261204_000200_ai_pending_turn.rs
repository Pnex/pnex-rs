//! Turn in progress of an assistant conversation (ai-assistant.md D1072): the traces
//! already done, readable while the turn runs and after a client reconnects.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
-- {started_at, tool_trace}; set with the lease, cleared at its release.
ALTER TABLE ai_conversations ADD COLUMN pending jsonb;
"#;

const DOWN: &str = "ALTER TABLE ai_conversations DROP COLUMN IF EXISTS pending;";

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
