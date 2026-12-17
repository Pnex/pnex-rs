//! What an org asks before a read leaves for an outpost, by read name, `*` for the others
//! (it-operations.md D1345): an approval the local policy does not want, and who gives it.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE outposts ADD COLUMN approvals jsonb NOT NULL DEFAULT '{}'::jsonb;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE outposts DROP COLUMN approvals;")
            .await?;
        Ok(())
    }
}
