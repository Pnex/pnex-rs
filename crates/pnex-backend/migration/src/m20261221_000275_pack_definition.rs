//! The whole definition of a pack imported as YAML (ontology.md D190). NULL: the
//! server ships the pack, it is read from the binary.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE packs ADD COLUMN definition jsonb;")
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE packs DROP COLUMN definition;")
            .await?;
        Ok(())
    }
}
