//! A transaction keeps the pipeline that wrote it and its version
//! (pipeline-observation.md D1085); an item enumerated and never asked is `pending` (D1081);
//! progress events wait in `pipeline_events` until published (D1082).

use sea_orm_migration::prelude::*;

const UP: &str = r#"
ALTER TABLE dataset_transactions ADD COLUMN pipeline_ref text, ADD COLUMN pipeline_version text;
ALTER TABLE pipeline_items DROP CONSTRAINT pipeline_items_state_check,
  ADD CONSTRAINT pipeline_items_state_check
    CHECK (state IN ('done', 'empty', 'failed', 'waiting', 'pending'));
CREATE TABLE pipeline_events (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    pipeline text NOT NULL,
    event text NOT NULL,
    payload jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX pipeline_events_order ON pipeline_events (created_at);
-- Whether the source had something left after the run: `caught_up` fires once.
ALTER TABLE pipeline_runs ADD COLUMN source_left boolean;
"#;

const DOWN: &str = r#"
ALTER TABLE pipeline_runs DROP COLUMN source_left;
DROP TABLE pipeline_events;
DELETE FROM pipeline_items WHERE state = 'pending';
ALTER TABLE pipeline_items DROP CONSTRAINT pipeline_items_state_check,
  ADD CONSTRAINT pipeline_items_state_check
    CHECK (state IN ('done', 'empty', 'failed', 'waiting'));
ALTER TABLE dataset_transactions DROP COLUMN pipeline_ref, DROP COLUMN pipeline_version;
"#;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
