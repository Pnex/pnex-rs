//! Versions in the change journal (ontology.md D1066): a new version, and
//! its approval, of the versioned kinds outside the ontology queue a row
//! in `version_journal`. The backend drains it into the O2 `object_changes`
//! stream, with `type_key` = the kind and `object_id` = the versioned row.
//! One trigger catches every writer, SQL included.

use sea_orm_migration::prelude::*;

/// (versions table, kind, parent column, number column, parents table):
/// the map of `services::provenance::VERSIONED`.
const TABLES: [(&str, &str, &str, &str, &str); 14] = [
    (
        "flow_versions",
        "flow",
        "flow_id",
        "version_number",
        "flows",
    ),
    (
        "function_versions",
        "function",
        "function_id",
        "version_number",
        "functions",
    ),
    (
        "dashboard_versions",
        "dashboard",
        "dashboard_id",
        "version_number",
        "dashboards",
    ),
    (
        "tour_versions",
        "tour",
        "tour_id",
        "version_number",
        "tours",
    ),
    (
        "annotation_layer_versions",
        "annotation_layer",
        "layer_id",
        "version_number",
        "annotation_layers",
    ),
    (
        "media_versions",
        "media_asset",
        "asset_id",
        "version_number",
        "media_assets",
    ),
    ("doc_versions", "doc", "doc_id", "version_number", "docs"),
    (
        "object_type_versions",
        "object_type",
        "object_type_id",
        "version",
        "object_types",
    ),
    (
        "taxonomy_versions",
        "taxonomy",
        "taxonomy_id",
        "version",
        "taxonomies",
    ),
    (
        "lab_dataset_versions",
        "lab_project",
        "project_id",
        "version",
        "lab_projects",
    ),
    (
        "agent_skill_versions",
        "agent_skill",
        "skill_id",
        "number",
        "agent_skills",
    ),
    ("agent_versions", "agent", "agent_id", "number", "agents"),
    (
        "environment_versions",
        "environment",
        "environment_id",
        "number",
        "environments",
    ),
    (
        "pipeline_versions",
        "pipeline",
        "pipeline_id",
        "version",
        "pipelines",
    ),
];

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(
            r#"
CREATE TABLE version_journal (
    seq bigserial PRIMARY KEY,
    org_id bigint NOT NULL,
    kind text NOT NULL,
    object_id text NOT NULL,
    action text NOT NULL,
    source_ref text NOT NULL,
    after jsonb NOT NULL,
    at timestamptz NOT NULL DEFAULT now()
);

-- Args: kind, parent column, number column, parents table.
CREATE FUNCTION pnex_version_journal() RETURNS trigger AS $$
DECLARE
    v jsonb := to_jsonb(NEW);
    parent text := v ->> TG_ARGV[1];
    org bigint;
BEGIN
    IF TG_OP = 'UPDATE' AND (OLD.approved_at IS NOT NULL OR NEW.approved_at IS NULL) THEN
        RETURN NULL;
    END IF;
    EXECUTE format('SELECT org_id FROM %I WHERE id::text = $1', TG_ARGV[3]) INTO org USING parent;
    IF org IS NULL THEN
        RETURN NULL;
    END IF;
    INSERT INTO version_journal (org_id, kind, object_id, action, source_ref, after)
    VALUES (
        org, TG_ARGV[0], parent,
        CASE TG_OP WHEN 'INSERT' THEN 'version.create' ELSE 'version.approve' END,
        CASE TG_OP WHEN 'INSERT' THEN NEW.source_ref ELSE 'manual:' || NEW.approved_by END,
        jsonb_build_object(
            'number', (v ->> TG_ARGV[2])::bigint,
            'source_ref', NEW.source_ref,
            'ai_generated', NEW.ai_generated,
            'ai_model', NEW.ai_model,
            'approved_by', NEW.approved_by,
            'approved_at', NEW.approved_at
        )
    );
    RETURN NULL;
END
$$ LANGUAGE plpgsql;
"#,
        )
        .await?;
        for (table, kind, parent, number, parents) in TABLES {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER trg_{table}_journal AFTER INSERT OR UPDATE OF approved_at ON {table} \
                 FOR EACH ROW EXECUTE FUNCTION pnex_version_journal('{kind}', '{parent}', '{number}', '{parents}');"
            ))
            .await?;
        }
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        for (table, ..) in TABLES {
            db.execute_unprepared(&format!(
                "DROP TRIGGER IF EXISTS trg_{table}_journal ON {table};"
            ))
            .await?;
        }
        db.execute_unprepared(
            "DROP FUNCTION IF EXISTS pnex_version_journal(); DROP TABLE IF EXISTS version_journal;",
        )
        .await?;
        Ok(())
    }
}
