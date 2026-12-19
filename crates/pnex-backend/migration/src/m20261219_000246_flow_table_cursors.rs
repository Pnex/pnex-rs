//! Where each `table_consumer` node stands in its Table (pipelines.md D1241).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE flow_table_cursors (
                   flow_id bigint NOT NULL REFERENCES flows(id) ON DELETE CASCADE,
                   node_id text NOT NULL,
                   dataset_id uuid NOT NULL REFERENCES datasets(id) ON DELETE CASCADE,
                   -- The start the node asked when the cursor was placed.
                   start_from text NOT NULL,
                   -- Everything before this place is finished.
                   at jsonb NOT NULL,
                   -- The page handed out, and the place after it; none when it is finished.
                   page bigint NOT NULL DEFAULT 0,
                   next jsonb,
                   -- Starts of the runtime seen while that page was unfinished.
                   attempts int NOT NULL DEFAULT 0,
                   -- Why the reading stopped until a person deploys the flow again.
                   error text,
                   PRIMARY KEY (flow_id, node_id)
                 );
                 CREATE INDEX ON flow_table_cursors (dataset_id);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE flow_table_cursors;")
            .await?;
        Ok(())
    }
}
