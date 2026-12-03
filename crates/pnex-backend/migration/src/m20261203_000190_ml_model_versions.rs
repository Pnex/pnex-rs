//! Versions of a model (ontology.md D1066): `ml_models` keeps the source of
//! its last write, and a trigger records a version in `ml_model_versions`
//! each time the file or the inference settings change (a rename, a
//! description or a check is no version). Versions join the change journal
//! of `m20261203_000188_version_journal`.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(
            r#"
ALTER TABLE ml_models ADD COLUMN source_ref text NOT NULL DEFAULT 'unknown';
ALTER TABLE ml_models ALTER COLUMN source_ref DROP DEFAULT;

CREATE TABLE ml_model_versions (
    model_id uuid NOT NULL REFERENCES ml_models(id) ON DELETE CASCADE,
    number integer NOT NULL,
    org_id bigint NOT NULL,
    asset_id uuid NOT NULL,
    asset_version bigint,
    settings jsonb NOT NULL,
    source_ref text NOT NULL,
    ai_generated boolean NOT NULL DEFAULT false,
    ai_model text,
    approved_by bigint REFERENCES users(id) ON DELETE SET NULL,
    approved_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (model_id, number)
);

CREATE FUNCTION ml_model_versions_capture() RETURNS trigger AS $$
DECLARE
    settings jsonb := jsonb_build_object(
        'task', NEW.task, 'family', NEW.family,
        'input_width', NEW.input_width, 'input_height', NEW.input_height,
        'labels', NEW.labels, 'score_threshold', NEW.score_threshold,
        'nms_iou', NEW.nms_iou, 'audio_meta', NEW.audio_meta);
BEGIN
    IF TG_OP = 'UPDATE'
       AND NEW.asset_id IS NOT DISTINCT FROM OLD.asset_id
       AND NEW.asset_version IS NOT DISTINCT FROM OLD.asset_version
       AND settings IS NOT DISTINCT FROM jsonb_build_object(
           'task', OLD.task, 'family', OLD.family,
           'input_width', OLD.input_width, 'input_height', OLD.input_height,
           'labels', OLD.labels, 'score_threshold', OLD.score_threshold,
           'nms_iou', OLD.nms_iou, 'audio_meta', OLD.audio_meta) THEN
        RETURN NULL;
    END IF;
    INSERT INTO ml_model_versions (model_id, number, org_id, asset_id, asset_version, settings, source_ref)
    VALUES (NEW.id,
            COALESCE((SELECT max(number) FROM ml_model_versions WHERE model_id = NEW.id), 0) + 1,
            NEW.org_id, NEW.asset_id, NEW.asset_version, settings, NEW.source_ref);
    RETURN NULL;
END
$$ LANGUAGE plpgsql;

CREATE TRIGGER trg_ml_models_versions AFTER INSERT OR UPDATE ON ml_models
    FOR EACH ROW EXECUTE FUNCTION ml_model_versions_capture();

-- Existing models start with their current state as version 1.
INSERT INTO ml_model_versions (model_id, number, org_id, asset_id, asset_version, settings, source_ref)
SELECT id, 1, org_id, asset_id, asset_version,
       jsonb_build_object('task', task, 'family', family, 'input_width', input_width,
           'input_height', input_height, 'labels', labels, 'score_threshold', score_threshold,
           'nms_iou', nms_iou, 'audio_meta', audio_meta),
       'unknown'
FROM ml_models;

CREATE TRIGGER trg_ml_model_versions_journal AFTER INSERT OR UPDATE OF approved_at ON ml_model_versions
    FOR EACH ROW EXECUTE FUNCTION pnex_version_journal('ml_model', 'model_id', 'number', 'ml_models');
"#,
        )
        .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TRIGGER IF EXISTS trg_ml_models_versions ON ml_models;
                 DROP FUNCTION IF EXISTS ml_model_versions_capture();
                 DROP TABLE IF EXISTS ml_model_versions;
                 ALTER TABLE ml_models DROP COLUMN source_ref;",
            )
            .await?;
        Ok(())
    }
}
