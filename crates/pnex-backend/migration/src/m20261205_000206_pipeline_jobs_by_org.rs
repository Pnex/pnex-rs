//! The run queue orders orgs by their latest started run, on every claim
//! (audit 2026-12-05 #12): an index per org keeps that read short.

use sea_orm_migration::prelude::*;

const UP: &str =
    "CREATE INDEX pipeline_jobs_org_started ON pipeline_jobs (org_id, started_at DESC);";

const DOWN: &str = "DROP INDEX IF EXISTS pipeline_jobs_org_started;";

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
