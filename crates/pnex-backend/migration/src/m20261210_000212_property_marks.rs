//! Revisions (proposals.md D1136): the AI mark names the skill version that wrote
//! (`ai_skill`, `<uuid>@<number>`), and each object keeps, per property, who wrote its
//! current value and when (`property_marks`), so a later write to another property
//! does not lose who wrote the AI text.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const CAPTURE: &str = "CREATE OR REPLACE FUNCTION object_versions_capture() RETURNS trigger
 LANGUAGE plpgsql AS $$
 BEGIN
   IF (TG_OP = 'INSERT'
       OR NEW.properties IS DISTINCT FROM OLD.properties
       OR NEW.title IS DISTINCT FROM OLD.title)
      AND EXISTS (SELECT 1 FROM object_types t
                  JOIN packs p ON p.org_id = t.org_id AND p.key = t.pack_key
                  WHERE t.org_id = NEW.org_id AND t.key = NEW.type_key
                    AND p.history) THEN
     INSERT INTO object_versions (object_id, org_id, at, title, properties, source_ref,
                                  ai_generated, ai_model, ai_skill, approved_by, approved_at)
     VALUES (NEW.id, NEW.org_id, now(), NEW.title, NEW.properties,
             COALESCE(NEW.source_ref, 'unknown'), NEW.ai_generated, NEW.ai_model, NEW.ai_skill,
             NEW.approved_by, CASE WHEN NEW.approved_by IS NOT NULL THEN now() END)
     ON CONFLICT (object_id, at)
     DO UPDATE SET title = EXCLUDED.title, properties = EXCLUDED.properties,
                   source_ref = EXCLUDED.source_ref,
                   ai_generated = EXCLUDED.ai_generated, ai_model = EXCLUDED.ai_model,
                   ai_skill = EXCLUDED.ai_skill,
                   approved_by = EXCLUDED.approved_by,
                   approved_at = EXCLUDED.approved_at;
   END IF;
   RETURN NULL;
 END $$;";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(
            "ALTER TABLE objects ADD COLUMN ai_skill text,
               ADD COLUMN property_marks jsonb NOT NULL DEFAULT '{}';
             ALTER TABLE object_versions ADD COLUMN ai_skill text;
             CREATE OR REPLACE FUNCTION objects_property_marks() RETURNS trigger
             LANGUAGE plpgsql AS $$
             DECLARE
               k text;
               mark jsonb := jsonb_strip_nulls(jsonb_build_object(
                 'at', now(), 'source_ref', NEW.source_ref,
                 'ai_model', CASE WHEN NEW.ai_generated THEN COALESCE(NEW.ai_model, '') END,
                 'ai_skill', CASE WHEN NEW.ai_generated THEN NEW.ai_skill END));
             BEGIN
               IF TG_OP = 'INSERT' THEN
                 NEW.property_marks := (SELECT COALESCE(jsonb_object_agg(e, mark), '{}')
                                        FROM jsonb_object_keys(NEW.properties) e);
                 RETURN NEW;
               END IF;
               IF NEW.properties IS NOT DISTINCT FROM OLD.properties THEN
                 RETURN NEW;
               END IF;
               FOR k IN SELECT jsonb_object_keys(NEW.properties) LOOP
                 IF NEW.properties -> k IS DISTINCT FROM OLD.properties -> k THEN
                   NEW.property_marks := NEW.property_marks || jsonb_build_object(k, mark);
                 END IF;
               END LOOP;
               FOR k IN SELECT jsonb_object_keys(OLD.properties) LOOP
                 IF NOT NEW.properties ? k THEN
                   NEW.property_marks := NEW.property_marks - k;
                 END IF;
               END LOOP;
               RETURN NEW;
             END $$;
             CREATE TRIGGER trg_objects_property_marks BEFORE INSERT OR UPDATE ON objects
               FOR EACH ROW EXECUTE FUNCTION objects_property_marks();",
        )
        .await?;
        db.execute_unprepared(CAPTURE).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(
            &CAPTURE
                .replace(", ai_skill, approved_by", ", approved_by")
                .replace(" NEW.ai_skill,\n", "\n")
                .replace("                   ai_skill = EXCLUDED.ai_skill,\n", ""),
        )
        .await?;
        db.execute_unprepared(
            "DROP TRIGGER trg_objects_property_marks ON objects;
             DROP FUNCTION objects_property_marks();
             ALTER TABLE object_versions DROP COLUMN ai_skill;
             ALTER TABLE objects DROP COLUMN ai_skill, DROP COLUMN property_marks;",
        )
        .await?;
        Ok(())
    }
}
