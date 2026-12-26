//! What an install of a kit chose and wrote (hub.md D1537): its slot bindings, its params and
//! the manifests as rendered. An update reuses the choices and shows what changed since.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE kit_installs
                   ADD COLUMN binds jsonb NOT NULL DEFAULT '{}',
                   ADD COLUMN sets jsonb NOT NULL DEFAULT '{}',
                   ADD COLUMN written jsonb NOT NULL DEFAULT '[]';",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE kit_installs DROP COLUMN binds, DROP COLUMN sets, DROP COLUMN written;",
            )
            .await?;
        Ok(())
    }
}
