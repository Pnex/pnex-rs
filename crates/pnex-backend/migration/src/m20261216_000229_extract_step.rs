//! The `extract` step runs in the pipeline worker (large-volume.md §3.18, D1298).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check; \
                 ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check \
                   CHECK (kind IN ('sql', 'call', 'compact', 'read', 'unpack', 'write', 'extract'));",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DELETE FROM pipeline_step_jobs WHERE kind = 'extract'; \
                 ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check; \
                 ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check \
                   CHECK (kind IN ('sql', 'call', 'compact', 'read', 'unpack', 'write'));",
            )
            .await?;
        Ok(())
    }
}
