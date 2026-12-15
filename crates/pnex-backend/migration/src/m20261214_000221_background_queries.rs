//! Queries a flow sends (pipelines.md D1240): they yield to those a person waits for,
//! and one person's deployed flows may have several at once.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE analysis_queries ADD COLUMN background boolean NOT NULL DEFAULT false;
                 DROP INDEX analysis_queries_one_per_user;
                 CREATE UNIQUE INDEX analysis_queries_one_per_user ON analysis_queries (user_id)
                   WHERE state IN ('queued', 'running') AND NOT background;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DELETE FROM analysis_queries WHERE background;
                 DROP INDEX analysis_queries_one_per_user;
                 ALTER TABLE analysis_queries DROP COLUMN background;
                 CREATE UNIQUE INDEX analysis_queries_one_per_user ON analysis_queries (user_id)
                   WHERE state IN ('queued', 'running');",
            )
            .await?;
        Ok(())
    }
}
