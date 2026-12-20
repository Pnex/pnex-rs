//! Detection rules on the streams an outpost or a webhook follows (detection-rules.md
//! D1453, D1472), and the findings of the steps a webhook still has open.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE series_subscriptions
                   -- What the stream carries; none, no rule runs.
                   ADD COLUMN detection jsonb,
                   ADD COLUMN findings_dataset_id uuid REFERENCES datasets(id) ON DELETE SET NULL,
                   -- End of the last step whose findings are kept: written with them, so once.
                   ADD COLUMN findings_until timestamptz,
                   -- Fields the rules read that no event carried, for one set of rules.
                   ADD COLUMN unseen jsonb NOT NULL DEFAULT '[]',
                   ADD COLUMN unseen_for text;
                 CREATE INDEX ON series_subscriptions (findings_dataset_id);
                 CREATE TABLE webhook_findings (
                   subscription_id uuid NOT NULL
                     REFERENCES series_subscriptions(id) ON DELETE CASCADE,
                   at bigint NOT NULL,
                   -- <rule id>@<version>
                   rule text NOT NULL,
                   -- SHA-256 of the entity: its text may pass what an index holds.
                   key text NOT NULL,
                   entity jsonb NOT NULL,
                   count bigint NOT NULL,
                   PRIMARY KEY (subscription_id, at, rule, key)
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TABLE webhook_findings;
                 ALTER TABLE series_subscriptions DROP COLUMN detection,
                   DROP COLUMN findings_dataset_id, DROP COLUMN findings_until,
                   DROP COLUMN unseen, DROP COLUMN unseen_for;",
            )
            .await?;
        Ok(())
    }
}
