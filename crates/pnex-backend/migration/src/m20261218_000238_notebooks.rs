//! Notebooks (notebooks.md D1346): the text of each version, never a result. And the
//! plans a Starlark cell built (D1315), run by the queue of the read-only queries:
//! `analysis_queries.sql` then holds the code of the cell.

use sea_orm_migration::prelude::*;

const UP: &str = "
CREATE TABLE notebooks (
  id uuid PRIMARY KEY,
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  key text NOT NULL,
  name text NOT NULL,
  description text NOT NULL DEFAULT '',
  current_version_number integer NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX notebooks_key ON notebooks (org_id, key);
CREATE TABLE notebook_versions (
  notebook_id uuid NOT NULL REFERENCES notebooks(id) ON DELETE CASCADE,
  version_number integer NOT NULL,
  doc text NOT NULL,
  source_ref text NOT NULL,
  ai_generated boolean NOT NULL DEFAULT false,
  ai_model text,
  approved_by bigint REFERENCES users(id) ON DELETE SET NULL,
  approved_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (notebook_id, version_number)
);
CREATE TRIGGER trg_notebooks_labels_purge AFTER DELETE ON notebooks
  FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('notebook');
CREATE TRIGGER trg_notebook_versions_journal
  AFTER INSERT OR UPDATE OF approved_at ON notebook_versions
  FOR EACH ROW EXECUTE FUNCTION
    pnex_version_journal('notebook', 'notebook_id', 'version_number', 'notebooks');
ALTER TABLE analysis_queries ADD COLUMN job jsonb;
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
                "DELETE FROM analysis_queries WHERE job IS NOT NULL;
                 ALTER TABLE analysis_queries DROP COLUMN job;
                 DROP TABLE notebook_versions; DROP TABLE notebooks;",
            )
            .await?;
        Ok(())
    }
}
