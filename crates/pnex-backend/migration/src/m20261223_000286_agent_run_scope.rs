//! The ontology types an agent run started by a flow node reads (business-automation.md D1419).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // NULL: no scope, every type the run's rights allow.
        m.get_connection()
            .execute_unprepared("ALTER TABLE agent_runs ADD COLUMN scope_types text[];")
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE agent_runs DROP COLUMN scope_types;")
            .await?;
        Ok(())
    }
}
