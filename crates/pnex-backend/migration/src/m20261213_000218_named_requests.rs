//! Named requests an org saves on its connectors (connectors.md D1160, D1163, D1233).

use sea_orm_migration::prelude::*;

const UP: &str = "
CREATE TABLE named_requests (
  id uuid PRIMARY KEY,
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  name text NOT NULL,
  folder text NOT NULL DEFAULT '',
  version integer NOT NULL DEFAULT 1,
  created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX named_requests_name ON named_requests (org_id, lower(name));
CREATE TABLE named_request_versions (
  request_id uuid NOT NULL REFERENCES named_requests(id) ON DELETE CASCADE,
  version integer NOT NULL,
  definition jsonb NOT NULL,
  created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (request_id, version)
);
";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE named_request_versions; DROP TABLE named_requests;")
            .await?;
        Ok(())
    }
}
