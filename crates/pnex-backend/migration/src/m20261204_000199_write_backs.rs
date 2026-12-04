//! Write-back validated on PneX data (ontology.md D1069): a proposal keeps the values it
//! replaces, a consumer may carry a write mapping, and each accepted proposal leaves one
//! row per consumer to write, with its state.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
-- The values an update replaces, as the producer saw them (the inbox diff).
ALTER TABLE proposals ADD COLUMN before jsonb;
-- Connector, external system and per-type calls; NULL = the consumer only reads.
ALTER TABLE ontology_outbox_consumers ADD COLUMN write_back jsonb;

CREATE TABLE proposal_write_backs (
    id bigserial PRIMARY KEY,
    org_id bigint NOT NULL,
    proposal_id uuid NOT NULL REFERENCES proposals(id) ON DELETE CASCADE,
    consumer_key varchar(64) NOT NULL,
    system varchar(64) NOT NULL,
    object_id uuid NOT NULL,
    -- The accepted values, exactly as decided.
    vals jsonb NOT NULL,
    state varchar(16) NOT NULL DEFAULT 'waiting',
    reason varchar(64),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (org_id, consumer_key)
        REFERENCES ontology_outbox_consumers(org_id, key) ON DELETE CASCADE,
    UNIQUE (proposal_id, consumer_key)
);
CREATE INDEX proposal_write_backs_waiting_idx
    ON proposal_write_backs (id) WHERE state = 'waiting';
"#;

const DOWN: &str = "DROP TABLE IF EXISTS proposal_write_backs;
ALTER TABLE ontology_outbox_consumers DROP COLUMN IF EXISTS write_back;
ALTER TABLE proposals DROP COLUMN IF EXISTS before;";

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
