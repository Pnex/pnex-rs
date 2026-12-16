//! The APIs of the catalogue an org added (connector-catalog.md D1324): the server ships their
//! requests, the org keeps only which ones it uses.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE api_services (
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   key text NOT NULL,
                   added_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   added_at timestamptz NOT NULL DEFAULT now(),
                   PRIMARY KEY (org_id, key)
                 )",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE api_services")
            .await?;
        Ok(())
    }
}
