//! Charts as code (viz.md D1179): the YAML text of each version. Deleting a
//! chart drops its labels, with the trigger function of
//! `m20261015_000022_label_purge`.

use sea_orm_migration::prelude::*;

const UP: &str = "
CREATE TABLE charts (
  id uuid PRIMARY KEY,
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  key text NOT NULL,
  name text NOT NULL,
  current_version_number integer NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX charts_key ON charts (org_id, key);
CREATE TABLE chart_versions (
  chart_id uuid NOT NULL REFERENCES charts(id) ON DELETE CASCADE,
  version_number integer NOT NULL,
  doc text NOT NULL,
  source_ref text NOT NULL,
  ai_generated boolean NOT NULL DEFAULT false,
  ai_model text,
  approved_by bigint REFERENCES users(id) ON DELETE SET NULL,
  approved_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (chart_id, version_number)
);
CREATE TRIGGER trg_charts_labels_purge AFTER DELETE ON charts
  FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('chart');
CREATE TRIGGER trg_chart_versions_journal
  AFTER INSERT OR UPDATE OF approved_at ON chart_versions
  FOR EACH ROW EXECUTE FUNCTION
    pnex_version_journal('chart', 'chart_id', 'version_number', 'charts');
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
            .execute_unprepared("DROP TABLE chart_versions; DROP TABLE charts;")
            .await?;
        Ok(())
    }
}
