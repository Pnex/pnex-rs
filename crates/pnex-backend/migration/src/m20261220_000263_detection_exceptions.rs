//! The last days of the exceptions of a detection rule (detection-rules.md D1475): the rules
//! of a stream are read again when one ends.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE detection_rules ADD COLUMN exception_ends date[] NOT NULL DEFAULT '{}'",
            )
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE detection_rules DROP COLUMN exception_ends")
            .await
            .map(drop)
    }
}
