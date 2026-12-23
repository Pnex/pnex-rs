//! A locked object type, and the change of a type a machine asks for (ontology-evolution.md D1510).

use sea_orm_migration::prelude::*;

const KINDS: &str = "'object_create', 'object_update', 'link_create', 'link_update', \
    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark', \
    'instruction_version', 'outpost_read', 'manifest_apply', 'detection_rule_update', \
    'detection_exception', 'action_run'";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "ALTER TABLE object_types
                   ADD COLUMN lock_reason text,
                   ADD COLUMN locked_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   ADD COLUMN locked_at timestamptz,
                   ADD CONSTRAINT object_types_lock
                     CHECK ((lock_reason IS NULL) = (locked_at IS NULL));
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind
                   CHECK (kind IN ({KINDS}, 'type_change'));"
            ))
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "DELETE FROM proposals WHERE kind = 'type_change';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN ({KINDS}));
                 ALTER TABLE object_types DROP COLUMN lock_reason, DROP COLUMN locked_by,
                   DROP COLUMN locked_at;"
            ))
            .await
            .map(drop)
    }
}
