//! Installs of kits from the hub (hub.md D1518): which kit, from which commit, by whom,
//! and the objects it wrote. The `origin` of those objects, for every kind.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE kit_installs (
                   id bigserial PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   kit text NOT NULL,
                   version text NOT NULL,
                   source text NOT NULL,
                   commit_id text NOT NULL,
                   installed_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   installed_at timestamptz NOT NULL DEFAULT now(),
                   objects jsonb NOT NULL DEFAULT '[]'
                 );
                 CREATE INDEX kit_installs_org ON kit_installs (org_id, installed_at);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE kit_installs;")
            .await?;
        Ok(())
    }
}
