//! External identity (ontology-identity.md D369): per org, the id an object or a
//! link carries in an outside system. One identity per target and system;
//! one target per org, system, external id and kind of target.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE external_ids (
                   id bigserial PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   object_id uuid REFERENCES objects(id) ON DELETE CASCADE,
                   edge_id bigint REFERENCES resource_edges(id) ON DELETE CASCADE,
                   system varchar(64) NOT NULL,
                   external_id varchar(255) NOT NULL,
                   version varchar(128),
                   direction varchar(8) NOT NULL CHECK (direction IN ('in', 'out', 'both')),
                   synced_at timestamptz NOT NULL DEFAULT now(),
                   created_at timestamptz NOT NULL DEFAULT now(),
                   updated_at timestamptz NOT NULL DEFAULT now(),
                   CHECK ((object_id IS NULL) <> (edge_id IS NULL)),
                   UNIQUE (object_id, system),
                   UNIQUE (edge_id, system)
                 );
                 CREATE UNIQUE INDEX external_ids_object_key ON external_ids (org_id, system, external_id)
                   WHERE object_id IS NOT NULL;
                 CREATE UNIQUE INDEX external_ids_edge_key ON external_ids (org_id, system, external_id)
                   WHERE edge_id IS NOT NULL;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE external_ids;")
            .await?;
        Ok(())
    }
}
