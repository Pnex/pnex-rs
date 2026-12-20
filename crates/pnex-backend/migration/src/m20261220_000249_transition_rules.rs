//! Who decides a transition made by an agent or a flow (business-automation.md D1412).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE transition_rules (
                   object_type_id uuid PRIMARY KEY REFERENCES object_types(id) ON DELETE CASCADE,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   rules jsonb NOT NULL,
                   updated_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   updated_at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE INDEX transition_rules_org ON transition_rules (org_id);
                 ALTER TABLE proposals
                   ADD COLUMN author_may_accept boolean NOT NULL DEFAULT false;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE proposals DROP COLUMN author_may_accept;
                 DROP TABLE transition_rules;",
            )
            .await?;
        Ok(())
    }
}
