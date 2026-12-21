//! The state of the open chains of a stream at the end of each step it kept
//! (detection-rules.md D1463): a stream that starts again takes the state of its position.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE detection_chain_states (
                   subscription_id uuid NOT NULL REFERENCES series_subscriptions(id) ON DELETE CASCADE,
                   before bigint NOT NULL,
                   state jsonb NOT NULL,
                   PRIMARY KEY (subscription_id, before)
                 )",
            )
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE detection_chain_states")
            .await
            .map(drop)
    }
}
