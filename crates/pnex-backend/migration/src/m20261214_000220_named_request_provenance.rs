//! Provenance and review of the versions of a named request (ontology.md D1066), and their
//! place in the change journal of `m20261203_000188_version_journal`.

use sea_orm_migration::prelude::*;

const UP: &str = "
ALTER TABLE named_request_versions
  ADD COLUMN source_ref text,
  ADD COLUMN ai_generated boolean NOT NULL DEFAULT false,
  ADD COLUMN ai_model text,
  ADD COLUMN approved_by bigint REFERENCES users(id) ON DELETE SET NULL,
  ADD COLUMN approved_at timestamptz;
UPDATE named_request_versions SET source_ref = COALESCE('manual:' || created_by, 'unknown');
ALTER TABLE named_request_versions
  ALTER COLUMN source_ref SET NOT NULL,
  DROP COLUMN created_by;
CREATE TRIGGER trg_named_request_versions_journal
  AFTER INSERT OR UPDATE OF approved_at ON named_request_versions
  FOR EACH ROW EXECUTE FUNCTION
    pnex_version_journal('named_request', 'request_id', 'version', 'named_requests');
";

const DOWN: &str = "
DROP TRIGGER trg_named_request_versions_journal ON named_request_versions;
ALTER TABLE named_request_versions
  ADD COLUMN created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  DROP COLUMN source_ref,
  DROP COLUMN ai_generated,
  DROP COLUMN ai_model,
  DROP COLUMN approved_by,
  DROP COLUMN approved_at;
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
        m.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
