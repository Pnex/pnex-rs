//! A running step of a pipeline says it is alive: a worker lost is replaced
//! (large-volume.md D1303), and a step may last as long as its file needs. A step
//! and a raw file say whose run they are: the run after a lost one takes them.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE pipeline_step_jobs \
                   ADD COLUMN heartbeat_at timestamptz NOT NULL DEFAULT now(), \
                   ADD COLUMN run_id uuid, \
                   ADD COLUMN reuse text; \
                 CREATE INDEX idx_pipeline_step_jobs_reuse ON pipeline_step_jobs (org_id, reuse) \
                   WHERE reuse IS NOT NULL; \
                 ALTER TABLE pipeline_raw_objects ADD COLUMN run_id uuid; \
                 ALTER TABLE pipeline_runs ADD COLUMN work jsonb;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE pipeline_runs DROP COLUMN work; \
                 ALTER TABLE pipeline_raw_objects DROP COLUMN run_id; \
                 ALTER TABLE pipeline_step_jobs DROP COLUMN reuse, DROP COLUMN run_id, \
                   DROP COLUMN heartbeat_at;",
            )
            .await?;
        Ok(())
    }
}
