//! Where PneX reads the outpost's own journal, and how far it compared it with its own
//! (it-operations.md D1325).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE outposts ADD COLUMN journal_stream text, \
                 ADD COLUMN journal_checked_until timestamptz;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE outposts DROP COLUMN journal_stream, \
                 DROP COLUMN journal_checked_until;",
            )
            .await?;
        Ok(())
    }
}
