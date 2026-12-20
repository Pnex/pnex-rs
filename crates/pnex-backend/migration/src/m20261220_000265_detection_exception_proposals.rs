//! A machine proposes an exception to a detection rule from rejected findings
//! (detection-rules.md D1466): one more kind of proposal.

use sea_orm_migration::prelude::*;

const KINDS: &str = "'object_create', 'object_update', 'link_create', 'link_update', \
    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark', \
    'instruction_version', 'outpost_read', 'manifest_apply', 'detection_rule_update'";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind
                   CHECK (kind IN ({KINDS}, 'detection_exception'));"
            ))
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "DELETE FROM proposals WHERE kind = 'detection_exception';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN ({KINDS}));"
            ))
            .await
            .map(drop)
    }
}
