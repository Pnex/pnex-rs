//! Webhooks whose events are added up on receipt (live-monitoring.md D1393): the same
//! subscriptions as the outposts', and the steps still open.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE outpost_subscriptions RENAME TO series_subscriptions;
                 ALTER TABLE series_subscriptions
                   ALTER COLUMN outpost_id DROP NOT NULL,
                   ADD COLUMN connector_id uuid UNIQUE REFERENCES connectors(id) ON DELETE CASCADE,
                   -- Webhooks: an event of a step before this one comes too late.
                   ADD COLUMN closed_until bigint NOT NULL DEFAULT 0,
                   ADD CHECK (num_nonnulls(outpost_id, connector_id) = 1);
                 CREATE TABLE webhook_sums (
                   subscription_id uuid NOT NULL
                     REFERENCES series_subscriptions(id) ON DELETE CASCADE,
                   at bigint NOT NULL,
                   -- SHA-256 of the entity: its text may pass what an index holds.
                   key text NOT NULL,
                   entity jsonb NOT NULL,
                   counts float8[] NOT NULL,
                   sums float8[] NOT NULL,
                   mins float8[] NOT NULL,
                   maxs float8[] NOT NULL,
                   PRIMARY KEY (subscription_id, at, key)
                 );
                 -- A call sent again counts once, as long as one of its steps is open.
                 CREATE TABLE webhook_calls (
                   subscription_id uuid NOT NULL
                     REFERENCES series_subscriptions(id) ON DELETE CASCADE,
                   digest bytea NOT NULL,
                   until bigint NOT NULL,
                   PRIMARY KEY (subscription_id, digest)
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TABLE webhook_calls; DROP TABLE webhook_sums;
                 DELETE FROM series_subscriptions WHERE outpost_id IS NULL;
                 ALTER TABLE series_subscriptions DROP COLUMN connector_id,
                   DROP COLUMN closed_until, ALTER COLUMN outpost_id SET NOT NULL;
                 ALTER TABLE series_subscriptions RENAME TO outpost_subscriptions;",
            )
            .await?;
        Ok(())
    }
}
