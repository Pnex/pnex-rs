//! The delay of each state, as the org set it (business-automation.md D1482).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE transition_rules \
                   ADD COLUMN due_hours jsonb NOT NULL DEFAULT '{}'::jsonb;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE transition_rules DROP COLUMN due_hours;")
            .await?;
        Ok(())
    }
}
