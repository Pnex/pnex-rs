//! The journal of the calls to outside systems (connectors.md D1238), and the purge of the
//! labels of a deleted named request (`m20261015_000022_label_purge`).

use sea_orm_migration::prelude::*;

const UP: &str = "
CREATE TABLE external_calls (
  id uuid PRIMARY KEY,
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  at timestamptz NOT NULL DEFAULT now(),
  source text NOT NULL,
  system text NOT NULL,
  request text NOT NULL DEFAULT '',
  version integer,
  writes boolean NOT NULL,
  method text NOT NULL,
  status integer,
  error text,
  rows bigint,
  duration_ms bigint
);
CREATE INDEX external_calls_org ON external_calls (org_id, at DESC, id);
CREATE INDEX external_calls_at ON external_calls (at);
CREATE TRIGGER trg_named_requests_labels_purge AFTER DELETE ON named_requests
  FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('named_request');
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
            .execute_unprepared(
                "DROP TABLE external_calls; \
                 DROP TRIGGER trg_named_requests_labels_purge ON named_requests;",
            )
            .await?;
        Ok(())
    }
}
