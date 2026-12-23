//! Pipeline concurrency (pipeline-observation.md D1086): the lower value an org sets for
//! a pack pipeline, the items a run reserved, and org jobs no longer one at a
//! time per org (the org cap admits them instead).

use sea_orm_migration::prelude::*;

const UP: &str = r#"
CREATE TABLE pipeline_pack_concurrency (
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    -- `<pack>/<key>`.
    pipeline text NOT NULL,
    runs integer NOT NULL CHECK (runs >= 1),
    items integer NOT NULL CHECK (items >= 1),
    updated_by bigint REFERENCES users(id) ON DELETE SET NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, pipeline)
);

-- An item a run took: no other run reads it while that run lives.
CREATE TABLE pipeline_reservations (
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    pipeline text NOT NULL,
    item text NOT NULL,
    run_id uuid NOT NULL REFERENCES pipeline_runs(id) ON DELETE CASCADE,
    PRIMARY KEY (org_id, pipeline, item)
);
CREATE INDEX pipeline_reservations_of_run ON pipeline_reservations (run_id);

DROP INDEX IF EXISTS pipeline_jobs_one_running_per_org;
DROP INDEX IF EXISTS pipeline_jobs_one_active;
-- The last read of a cursor stopped at its cap: the next slice waits (D1090).
ALTER TABLE pipeline_cursors ADD COLUMN capped boolean NOT NULL DEFAULT false;
-- One run waits in the queue per pipeline; several may run (D1086).
CREATE UNIQUE INDEX pipeline_jobs_one_queued ON pipeline_jobs (pipeline_id) WHERE state = 'queued';
"#;

const DOWN: &str = r#"
ALTER TABLE pipeline_cursors DROP COLUMN IF EXISTS capped;
DROP INDEX IF EXISTS pipeline_jobs_one_queued;
CREATE UNIQUE INDEX pipeline_jobs_one_active
  ON pipeline_jobs (pipeline_id) WHERE state IN ('queued', 'running');
CREATE UNIQUE INDEX pipeline_jobs_one_running_per_org
  ON pipeline_jobs (org_id) WHERE state = 'running';
DROP TABLE IF EXISTS pipeline_reservations;
DROP TABLE IF EXISTS pipeline_pack_concurrency;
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
