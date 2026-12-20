//! Detection rules (detection-rules.md D1460, D1461): the YAML text of each version, and
//! what a list filters on.

use sea_orm_migration::prelude::*;

const UP: &str = "
CREATE TABLE detection_rules (
  id uuid PRIMARY KEY,
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  key text NOT NULL,
  name text NOT NULL,
  enabled boolean NOT NULL,
  level text NOT NULL,
  author text NOT NULL,
  source text NOT NULL,
  tags text[] NOT NULL,
  current_version_number integer NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX detection_rules_key ON detection_rules (org_id, key);
CREATE TABLE detection_rule_versions (
  rule_id uuid NOT NULL REFERENCES detection_rules(id) ON DELETE CASCADE,
  version_number integer NOT NULL,
  doc text NOT NULL,
  source_ref text NOT NULL,
  ai_generated boolean NOT NULL DEFAULT false,
  ai_model text,
  approved_by bigint REFERENCES users(id) ON DELETE SET NULL,
  approved_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (rule_id, version_number)
);
CREATE TRIGGER trg_detection_rules_labels_purge AFTER DELETE ON detection_rules
  FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('detection_rule');
CREATE TRIGGER trg_detection_rule_versions_journal
  AFTER INSERT OR UPDATE OF approved_at ON detection_rule_versions
  FOR EACH ROW EXECUTE FUNCTION
    pnex_version_journal('detection_rule', 'rule_id', 'version_number', 'detection_rules');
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
            .execute_unprepared("DROP TABLE detection_rule_versions; DROP TABLE detection_rules;")
            .await?;
        Ok(())
    }
}
