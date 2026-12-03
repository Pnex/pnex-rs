//! In-app notices of a member in an org (notifications.md D1067).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE user_notices (
                    id         uuid PRIMARY KEY,
                    org_id     bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                    user_id    bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    kind       text NOT NULL,
                    args       jsonb NOT NULL DEFAULT '{}',
                    link       text,
                    subject    text,
                    created_at timestamptz NOT NULL DEFAULT now(),
                    read_at    timestamptz
                 );
                 CREATE INDEX user_notices_inbox ON user_notices (user_id, org_id, created_at DESC);
                 CREATE INDEX user_notices_unread ON user_notices (user_id, org_id)
                   WHERE read_at IS NULL;
                 CREATE INDEX user_notices_subject ON user_notices (org_id, subject)
                   WHERE subject IS NOT NULL;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE IF EXISTS user_notices")
            .await?;
        Ok(())
    }
}
