//! The property keys a pack wrote at its last install (ontology.md D368):
//! an upgrade compares them with the new version to retire what the pack
//! no longer ships. NULL: installed before, nothing is retired once.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE packs ADD COLUMN shipped_properties jsonb;")
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE packs DROP COLUMN shipped_properties;")
            .await?;
        Ok(())
    }
}
