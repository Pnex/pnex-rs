//! The ends of a link hold the key of a type, 64 characters like the key itself.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE resource_edges ALTER COLUMN source_kind TYPE varchar(64), \
                   ALTER COLUMN target_kind TYPE varchar(64)",
            )
            .await
            .map(drop)
    }

    /// Nothing to undo: a shorter column would refuse the links written since.
    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Ok(())
    }
}
