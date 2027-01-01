//! A queued pipeline `call` may run a Luau function (pipelines.md D940).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const KINDS: &str =
    "'sql', 'call', 'compact', 'read', 'unpack', 'write', 'extract', 'stream_check'";

async fn allow(m: &SchemaManager<'_>, kinds: &str) -> Result<(), DbErr> {
    m.get_connection()
        .execute_unprepared(&format!(
            "ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
             ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
               CHECK (kind IN ({kinds}));"
        ))
        .await?;
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        allow(m, &format!("{KINDS}, 'call_luau'")).await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DELETE FROM pipeline_step_jobs WHERE kind = 'call_luau';")
            .await?;
        allow(m, KINDS).await
    }
}
