//! Skills learn from the revisions people make (proposals.md D1135–D1146): a draft an
//! agent writes is a `skill_version` proposal, a rejected version keeps its reason, and
//! a skill holds the evidence it asks of a learned rule.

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
                    'skill_version'));
                 ALTER TABLE agent_skill_versions
                   ADD COLUMN rejected_at timestamptz,
                   ADD COLUMN rejected_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   ADD COLUMN rejected_reason text;
                 ALTER TABLE agent_skills
                   ADD COLUMN min_revisions integer NOT NULL DEFAULT 3
                     CHECK (min_revisions BETWEEN 1 AND 100),
                   ADD COLUMN min_authors integer NOT NULL DEFAULT 2
                     CHECK (min_authors BETWEEN 1 AND 100);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE agent_skills DROP COLUMN min_revisions, DROP COLUMN min_authors;
                 ALTER TABLE agent_skill_versions DROP COLUMN rejected_at,
                   DROP COLUMN rejected_by, DROP COLUMN rejected_reason;
                 DELETE FROM proposals WHERE kind = 'skill_version';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN
                   ('object_create', 'object_update', 'link_create', 'link_update',
                    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark'));",
            )
            .await?;
        Ok(())
    }
}
