//! Display choices of the Story view of a case, saved next to the graph
//! positions and shared by the team (cases.md D1134).

use sea_orm_migration::prelude::*;

const UP: &str = "ALTER TABLE case_layouts ADD COLUMN story jsonb NOT NULL DEFAULT '{}'::jsonb;";

const DOWN: &str = "ALTER TABLE case_layouts DROP COLUMN IF EXISTS story;";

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
