//! An agent run started by an exposed flow answers its caller (business-automation.md D1419).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // No foreign keys: a purged flow run or a deleted caller leaves the ids, and the run
        // then holds no right instead of the agent's alone.
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE agent_runs ADD COLUMN flow_run_id uuid, ADD COLUMN acts_for bigint;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE agent_runs DROP COLUMN flow_run_id, DROP COLUMN acts_for;",
            )
            .await?;
        Ok(())
    }
}
