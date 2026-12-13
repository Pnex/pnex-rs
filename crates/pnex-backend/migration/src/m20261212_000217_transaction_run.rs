//! A transaction names the run that wrote it (catalog.md D1229). The purge of
//! old runs empties the column, the transaction stays.

use sea_orm_migration::prelude::*;

const UP: &str = "
ALTER TABLE dataset_transactions
  ADD COLUMN run_id uuid REFERENCES pipeline_runs(id) ON DELETE SET NULL;
CREATE INDEX dataset_transactions_of_run ON dataset_transactions (run_id) WHERE run_id IS NOT NULL;
";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE dataset_transactions DROP COLUMN run_id;")
            .await?;
        Ok(())
    }
}
