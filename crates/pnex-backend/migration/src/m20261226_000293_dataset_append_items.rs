//! The tracked items an append holds (pipelines.md D1535): a run lost between its append and the
//! mark of its items does not append them again.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE dataset_transactions ADD COLUMN items text[]")
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE dataset_transactions DROP COLUMN items")
            .await?;
        Ok(())
    }
}
