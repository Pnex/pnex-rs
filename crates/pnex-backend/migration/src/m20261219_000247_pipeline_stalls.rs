//! The pipelines that stopped reading and whose org was told (live-monitoring.md SV1b).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE pipeline_stalls (
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   -- An org pipeline's id, or `<pack>/<key>`.
                   pipeline text NOT NULL,
                   notified_at timestamptz NOT NULL DEFAULT now(),
                   PRIMARY KEY (org_id, pipeline)
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE pipeline_stalls;")
            .await?;
        Ok(())
    }
}
