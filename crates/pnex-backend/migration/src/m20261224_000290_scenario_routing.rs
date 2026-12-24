//! Who decides the merge of a scenario of the org (ontology-evolution.md D1448): a routing
//! (proposals.md D1063), a validator agent first if any; NULL leaves it to a person.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE organizations ADD COLUMN scenario_routing jsonb")
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE organizations DROP COLUMN scenario_routing")
            .await?;
        Ok(())
    }
}
