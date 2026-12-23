//! Saved filters of a person and object sets of the org (ontology-evolution.md D1440, D1441).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE object_sets (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   author_id bigint REFERENCES users(id) ON DELETE SET NULL,
                   key text,
                   name text NOT NULL,
                   description text NOT NULL DEFAULT '',
                   query jsonb NOT NULL,
                   shared jsonb NOT NULL DEFAULT '[]'::jsonb,
                   version integer NOT NULL DEFAULT 1,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   updated_at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE UNIQUE INDEX object_sets_key ON object_sets (org_id, key);
                 CREATE INDEX object_sets_author ON object_sets (org_id, author_id);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE object_sets;")
            .await?;
        Ok(())
    }
}
