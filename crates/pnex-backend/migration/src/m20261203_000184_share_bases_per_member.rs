//! A share's last base is per member (crm.md D999, Shan 2026-12-03): the
//! shared base of all members goes. The next run of each member writes
//! every pair again, which only adds.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DELETE FROM pipeline_object_bases WHERE pipeline LIKE 'share:%' AND step = 'share';",
            )
            .await?;
        Ok(())
    }

    // A base is a cache of the last write: nothing to restore.
    async fn down(&self, _m: &SchemaManager) -> Result<(), DbErr> {
        Ok(())
    }
}
