//! A read of a private source waits for an approval (it-operations.md D1336).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN
                   ('object_create', 'object_update', 'link_create', 'link_update',
                    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark',
                    'instruction_version', 'outpost_read'));
                 ALTER TABLE outpost_actions ADD COLUMN proposal_id uuid;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE outpost_actions DROP COLUMN proposal_id;
                 DELETE FROM proposals WHERE kind = 'outpost_read';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN
                   ('object_create', 'object_update', 'link_create', 'link_update',
                    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark',
                    'instruction_version'));",
            )
            .await?;
        Ok(())
    }
}
