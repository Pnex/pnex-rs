//! What each org pipeline reads and writes, kept at save for the lineage
//! (pipeline-observation.md D1089): a lineage call finds the neighbors of an object in
//! a few indexed queries, without reading every document. The step journal
//! takes pack runs too: `pipeline:<pack>/<key>` outgrows 64 characters.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
ALTER TABLE pipelines
  ADD COLUMN lineage_version integer,
  ADD COLUMN lineage_table_reads text[] NOT NULL DEFAULT '{}',
  ADD COLUMN lineage_table_writes text[] NOT NULL DEFAULT '{}',
  ADD COLUMN lineage_hosts text[] NOT NULL DEFAULT '{}',
  ADD COLUMN lineage_connectors text[] NOT NULL DEFAULT '{}',
  ADD COLUMN lineage_type_reads text[] NOT NULL DEFAULT '{}',
  ADD COLUMN lineage_type_writes text[] NOT NULL DEFAULT '{}';
CREATE INDEX pipelines_lineage_table_reads ON pipelines USING gin (lineage_table_reads);
CREATE INDEX pipelines_lineage_table_writes ON pipelines USING gin (lineage_table_writes);
CREATE INDEX pipelines_lineage_hosts ON pipelines USING gin (lineage_hosts);
CREATE INDEX pipelines_lineage_connectors ON pipelines USING gin (lineage_connectors);
CREATE INDEX pipelines_lineage_type_reads ON pipelines USING gin (lineage_type_reads);
CREATE INDEX pipelines_lineage_type_writes ON pipelines USING gin (lineage_type_writes);
ALTER TABLE ingest_steps ALTER COLUMN node_id TYPE varchar(160);
"#;

const DOWN: &str = r#"
DELETE FROM ingest_steps WHERE length(node_id) > 64;
ALTER TABLE ingest_steps ALTER COLUMN node_id TYPE varchar(64);
ALTER TABLE pipelines
  DROP COLUMN lineage_version,
  DROP COLUMN lineage_table_reads,
  DROP COLUMN lineage_table_writes,
  DROP COLUMN lineage_hosts,
  DROP COLUMN lineage_connectors,
  DROP COLUMN lineage_type_reads,
  DROP COLUMN lineage_type_writes;
"#;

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
