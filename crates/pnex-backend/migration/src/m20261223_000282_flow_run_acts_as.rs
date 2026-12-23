//! A run of an exposed flow may act as a service account (business-automation.md D1422).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // No foreign key: a deleted account leaves the id, and the next node is refused
        // instead of falling back on the rights of the caller.
        m.get_connection()
            .execute_unprepared("ALTER TABLE flow_runs ADD COLUMN acts_as bigint;")
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE flow_runs DROP COLUMN acts_as;")
            .await?;
        Ok(())
    }
}
