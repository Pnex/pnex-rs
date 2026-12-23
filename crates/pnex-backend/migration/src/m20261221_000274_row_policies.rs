//! One row policy per object type (ontology-evolution.md D1442): a member reads the objects whose
//! property holds a value of their attribute. Kept outside the type, which a pack may own.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE row_policies (
                   object_type_id uuid PRIMARY KEY REFERENCES object_types(id) ON DELETE CASCADE,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   property varchar(64) NOT NULL,
                   attribute varchar(64) NOT NULL,
                   updated_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   updated_at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE INDEX row_policies_org ON row_policies (org_id);",
            )
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE row_policies")
            .await
            .map(drop)
    }
}
