use sea_orm_migration::prelude::*;

/// The actions an internal run may ask for, from the flow node that started it
/// (business-automation.md D1419).
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE agent_runs ADD COLUMN scope_actions text[];")
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE agent_runs DROP COLUMN scope_actions;")
            .await?;
        Ok(())
    }
}
