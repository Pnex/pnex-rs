//! Series an outpost adds up at the client, and the Table a person chose for each
//! (live-monitoring.md D1392, D1393).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE outpost_subscriptions (
                   id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
                   outpost_id uuid NOT NULL REFERENCES outposts(id) ON DELETE CASCADE,
                   name text NOT NULL,
                   spec jsonb NOT NULL,
                   announced boolean NOT NULL DEFAULT true,
                   dataset_id uuid REFERENCES datasets(id) ON DELETE SET NULL,
                   -- End of the last step kept: written with the rows, so once.
                   kept_until timestamptz,
                   error text,
                   UNIQUE (outpost_id, name)
                 );
                 CREATE INDEX ON outpost_subscriptions (dataset_id);
                 -- Turns an entity into the identifier the metrics carry.
                 CREATE TABLE series_keys (
                   org_id bigint PRIMARY KEY REFERENCES organizations(id) ON DELETE CASCADE,
                   key text NOT NULL
                     DEFAULT gen_random_uuid()::text || gen_random_uuid()::text
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE outpost_subscriptions; DROP TABLE series_keys;")
            .await?;
        Ok(())
    }
}
