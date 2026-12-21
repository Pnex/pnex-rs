//! Where a detection rule comes from (detection-rules.md D1471): the repository it follows,
//! the text the org took, and the newer one when a person has yet to choose.

use sea_orm_migration::prelude::*;

const KINDS: &str = "'object_create', 'object_update', 'link_create', 'link_update', \
    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark', \
    'instruction_version', 'outpost_read', 'manifest_apply'";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "ALTER TABLE detection_rules
                   ADD COLUMN text_sha text NOT NULL DEFAULT '',
                   ADD COLUMN upstream_repo text,
                   ADD COLUMN upstream_id text,
                   ADD COLUMN upstream_ref text,
                   ADD COLUMN upstream_path text,
                   ADD COLUMN upstream_by text,
                   ADD COLUMN upstream_sha text,
                   ADD COLUMN upstream_newer text,
                   ADD COLUMN upstream_newer_sha text,
                   ADD COLUMN upstream_gone boolean NOT NULL DEFAULT false;
                 CREATE UNIQUE INDEX detection_rules_upstream
                   ON detection_rules (org_id, upstream_repo, upstream_id);
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind
                   CHECK (kind IN ({KINDS}, 'detection_rule_update'));"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "DELETE FROM proposals WHERE kind = 'detection_rule_update';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN ({KINDS}));
                 DROP INDEX detection_rules_upstream;
                 ALTER TABLE detection_rules
                   DROP COLUMN text_sha, DROP COLUMN upstream_repo, DROP COLUMN upstream_id,
                   DROP COLUMN upstream_ref, DROP COLUMN upstream_path, DROP COLUMN upstream_by,
                   DROP COLUMN upstream_sha, DROP COLUMN upstream_newer,
                   DROP COLUMN upstream_newer_sha, DROP COLUMN upstream_gone;"
            ))
            .await?;
        Ok(())
    }
}
