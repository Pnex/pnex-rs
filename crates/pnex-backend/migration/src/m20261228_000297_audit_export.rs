//! Audit trail sent out (governance.md D1580–D1582): S3 and syslog connectors, and
//! the destinations a person chose.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE connectors DROP CONSTRAINT connectors_kind_check;
                 ALTER TABLE connectors ADD CONSTRAINT connectors_kind_check
                   CHECK (kind IN ('postgres', 'rest', 'webhook', 'mysql', 'git', 's3', 'syslog'));
                 CREATE TABLE audit_destinations (
                   id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   connector_id uuid NOT NULL REFERENCES connectors(id) ON DELETE CASCADE,
                   format text CHECK (format IN ('jsonl', 'splunk_hec', 'elastic_bulk')),
                   path text NOT NULL DEFAULT '',
                   position_us bigint NOT NULL,
                   sent bigint NOT NULL DEFAULT 0,
                   last_sent_at timestamptz,
                   last_error text,
                   claimed_until timestamptz,
                   created_by bigint NOT NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   UNIQUE (org_id, connector_id, path)
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TABLE audit_destinations;
                 DELETE FROM connectors WHERE kind IN ('s3', 'syslog');
                 ALTER TABLE connectors DROP CONSTRAINT connectors_kind_check;
                 ALTER TABLE connectors ADD CONSTRAINT connectors_kind_check
                   CHECK (kind IN ('postgres', 'rest', 'webhook', 'mysql', 'git'));",
            )
            .await?;
        Ok(())
    }
}
