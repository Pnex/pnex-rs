//! What an admin says of a member (ontology-evolution.md D1442), compared by the row rights.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE organization_members ADD COLUMN attributes jsonb NOT NULL DEFAULT '{}'",
            )
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE organization_members DROP COLUMN attributes")
            .await
            .map(drop)
    }
}
