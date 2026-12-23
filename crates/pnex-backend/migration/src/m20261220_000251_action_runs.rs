//! The runs of the actions that write by themselves (ontology-evolution.md D1438), for their undo
//! (D1439). A run holds ids and instants only: the previous values stay in
//! `object_versions`, where masking and erasure already apply.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE action_runs (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   object_id uuid NOT NULL REFERENCES objects(id) ON DELETE CASCADE,
                   type_key text NOT NULL,
                   action text NOT NULL,
                   user_id bigint REFERENCES users(id) ON DELETE SET NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   -- The recorded state to come back to; null when the properties kept.
                   before_at timestamptz,
                   object_version integer NOT NULL,
                   links_opened bigint[] NOT NULL DEFAULT '{}',
                   links_closed bigint[] NOT NULL DEFAULT '{}',
                   -- Last write of these links, as the run left them.
                   links_at timestamptz,
                   undone_at timestamptz
                 );
                 CREATE INDEX action_runs_object ON action_runs (object_id, created_at DESC);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE action_runs;")
            .await?;
        Ok(())
    }
}
