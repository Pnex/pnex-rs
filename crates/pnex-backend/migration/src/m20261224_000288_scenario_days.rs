//! How long an open scenario of the org lives (ontology-evolution.md D1448); NULL keeps the
//! default of 31 days.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE organizations ADD COLUMN scenario_days integer \
                 CONSTRAINT organizations_scenario_days CHECK (scenario_days BETWEEN 1 AND 365)",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE organizations DROP COLUMN scenario_days")
            .await?;
        Ok(())
    }
}
