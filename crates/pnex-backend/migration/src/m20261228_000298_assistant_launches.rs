//! Manifests the assistant writes for a person (business-automation.md D1583): a launch
//! without a service account, filed by the person who described the task.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE manifest_launches ALTER COLUMN service_account_id DROP NOT NULL;
                 ALTER TABLE manifest_launches ALTER COLUMN key_id DROP NOT NULL;
                 ALTER TABLE manifest_launches ADD COLUMN requested_by bigint;
                 ALTER TABLE manifest_launches ADD CONSTRAINT manifest_launches_author
                   CHECK ((service_account_id IS NULL) = (key_id IS NULL)
                      AND (service_account_id IS NULL) = (requested_by IS NOT NULL));",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DELETE FROM manifest_launches WHERE service_account_id IS NULL;
                 ALTER TABLE manifest_launches DROP CONSTRAINT manifest_launches_author;
                 ALTER TABLE manifest_launches DROP COLUMN requested_by;
                 ALTER TABLE manifest_launches ALTER COLUMN key_id SET NOT NULL;
                 ALTER TABLE manifest_launches ALTER COLUMN service_account_id SET NOT NULL;",
            )
            .await?;
        Ok(())
    }
}
