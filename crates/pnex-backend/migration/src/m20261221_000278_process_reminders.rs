//! Who is told of a late object, and which entries in a state were told already
//! (business-automation.md D1483).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE transition_rules \
                   ADD COLUMN remind jsonb NOT NULL DEFAULT '{}'::jsonb; \
                 CREATE TABLE process_reminders ( \
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE, \
                   object_id uuid NOT NULL REFERENCES objects(id) ON DELETE CASCADE, \
                   property text NOT NULL, \
                   since timestamptz NOT NULL, \
                   PRIMARY KEY (object_id, property) \
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TABLE process_reminders; ALTER TABLE transition_rules DROP COLUMN remind;",
            )
            .await?;
        Ok(())
    }
}
