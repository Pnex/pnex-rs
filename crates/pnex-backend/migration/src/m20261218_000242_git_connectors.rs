//! Git connectors (code-map.md D1368).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE connectors DROP CONSTRAINT connectors_kind_check;
                 ALTER TABLE connectors ADD CONSTRAINT connectors_kind_check
                   CHECK (kind IN ('postgres', 'rest', 'webhook', 'mysql', 'git'));",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DELETE FROM connectors WHERE kind = 'git';
                 ALTER TABLE connectors DROP CONSTRAINT connectors_kind_check;
                 ALTER TABLE connectors ADD CONSTRAINT connectors_kind_check
                   CHECK (kind IN ('postgres', 'rest', 'webhook', 'mysql'));",
            )
            .await?;
        Ok(())
    }
}
