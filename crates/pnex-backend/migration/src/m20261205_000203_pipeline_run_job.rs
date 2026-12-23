//! The run journal names the job that carried an org pipeline's run
//! (pipeline-observation.md D1077): the journal lists runs, the job keeps their steps.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
ALTER TABLE pipeline_runs ADD COLUMN job_id uuid REFERENCES pipeline_jobs(id) ON DELETE SET NULL;
CREATE INDEX pipeline_runs_job ON pipeline_runs (job_id) WHERE job_id IS NOT NULL;
"#;

const DOWN: &str = r#"
DROP INDEX IF EXISTS pipeline_runs_job;
ALTER TABLE pipeline_runs DROP COLUMN IF EXISTS job_id;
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
