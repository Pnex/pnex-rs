//! Notices sent outside the app (proposals.md D1063): the member's e-mail and the
//! team's shared channel, each a durable send retried by the sweep.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE user_profiles ADD COLUMN notice_email boolean NOT NULL DEFAULT true;
                 ALTER TABLE organizations ADD COLUMN notice_channel_id uuid
                   REFERENCES notify_channels(id) ON DELETE SET NULL;
                 ALTER TABLE iam_teams ADD COLUMN channel_id uuid
                   REFERENCES notify_channels(id) ON DELETE SET NULL;
                 ALTER TABLE notify_templates ADD COLUMN purpose text;
                 CREATE UNIQUE INDEX notify_templates_purpose ON notify_templates (org_id, purpose)
                   WHERE purpose IS NOT NULL;
                 CREATE TABLE notice_sends (
                    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
                    org_id      bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                    user_id     bigint REFERENCES users(id) ON DELETE CASCADE,
                    team_id     uuid REFERENCES iam_teams(id) ON DELETE CASCADE,
                    kind        text NOT NULL,
                    args        jsonb NOT NULL DEFAULT '{}',
                    link        text,
                    subject     text,
                    state       text NOT NULL DEFAULT 'pending'
                                CHECK (state IN ('pending', 'sent', 'failed', 'off')),
                    attempts    smallint NOT NULL DEFAULT 0,
                    next_at     timestamptz NOT NULL DEFAULT now(),
                    error       text,
                    channel_id  uuid,
                    sent_at     timestamptz,
                    created_at  timestamptz NOT NULL DEFAULT now(),
                    CHECK ((user_id IS NULL) <> (team_id IS NULL))
                 );
                 CREATE INDEX notice_sends_due ON notice_sends (next_at) WHERE state = 'pending';
                 CREATE INDEX notice_sends_subject ON notice_sends (org_id, subject)
                   WHERE subject IS NOT NULL;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TABLE IF EXISTS notice_sends;
                 DROP INDEX IF EXISTS notify_templates_purpose;
                 ALTER TABLE notify_templates DROP COLUMN IF EXISTS purpose;
                 ALTER TABLE iam_teams DROP COLUMN IF EXISTS channel_id;
                 ALTER TABLE organizations DROP COLUMN IF EXISTS notice_channel_id;
                 ALTER TABLE user_profiles DROP COLUMN IF EXISTS notice_email;",
            )
            .await?;
        Ok(())
    }
}
