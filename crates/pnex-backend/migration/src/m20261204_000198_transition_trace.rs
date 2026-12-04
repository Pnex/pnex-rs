//! Durable trace of declared transitions (proposals.md D1065): each change of an enum
//! property that declares transitions writes one row, in the transaction of the write.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
CREATE TABLE object_transition_trace (
    id bigserial PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    object_id uuid NOT NULL,
    property text NOT NULL,
    from_value text,
    to_value text,
    user_id bigint REFERENCES users(id) ON DELETE SET NULL,
    source_ref text NOT NULL,
    proposal_id uuid,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX object_transition_trace_object_idx
    ON object_transition_trace (org_id, object_id, created_at);
"#;

const DOWN: &str = "DROP TABLE IF EXISTS object_transition_trace;";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
