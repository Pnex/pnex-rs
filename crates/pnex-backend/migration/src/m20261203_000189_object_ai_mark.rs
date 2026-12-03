//! AI mark of objects and links (ontology.md D1066): `objects` and
//! `resource_edges` keep the mark and the reviewer of their last write, and
//! the capture triggers copy them into `object_versions` and `link_versions`.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        for t in ["objects", "resource_edges"] {
            db.execute_unprepared(&format!(
                "ALTER TABLE {t} ADD COLUMN ai_generated boolean NOT NULL DEFAULT false,
                   ADD COLUMN ai_model text,
                   ADD COLUMN approved_by bigint REFERENCES users(id) ON DELETE SET NULL;"
            ))
            .await?;
        }
        db.execute_unprepared(
            "CREATE OR REPLACE FUNCTION object_versions_capture() RETURNS trigger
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
                                              ai_generated, ai_model, approved_by, approved_at)
                 VALUES (NEW.id, NEW.org_id, now(), NEW.title, NEW.properties,
                         COALESCE(NEW.source_ref, 'unknown'), NEW.ai_generated, NEW.ai_model,
                         NEW.approved_by, CASE WHEN NEW.approved_by IS NOT NULL THEN now() END)
                 ON CONFLICT (object_id, at)
                 DO UPDATE SET title = EXCLUDED.title, properties = EXCLUDED.properties,
                               source_ref = EXCLUDED.source_ref,
                               ai_generated = EXCLUDED.ai_generated, ai_model = EXCLUDED.ai_model,
                               approved_by = EXCLUDED.approved_by,
                               approved_at = EXCLUDED.approved_at;
               END IF;
               RETURN NULL;
             END $$;
             CREATE OR REPLACE FUNCTION link_versions_capture() RETURNS trigger
             LANGUAGE plpgsql AS $$
             BEGIN
               IF TG_OP = 'INSERT'
                  OR NEW.valid_from IS DISTINCT FROM OLD.valid_from
                  OR NEW.valid_to IS DISTINCT FROM OLD.valid_to
                  OR NEW.attributes IS DISTINCT FROM OLD.attributes
                  OR NEW.source_ref IS DISTINCT FROM OLD.source_ref THEN
                 INSERT INTO link_versions
                   (edge_id, org_id, at, valid_from, valid_to, attributes, source_ref,
                    ai_generated, ai_model, approved_by, approved_at)
                 VALUES (NEW.id, NEW.org_id, now(), NEW.valid_from, NEW.valid_to,
                         NEW.attributes, COALESCE(NEW.source_ref, 'unknown'),
                         NEW.ai_generated, NEW.ai_model, NEW.approved_by,
                         CASE WHEN NEW.approved_by IS NOT NULL THEN now() END)
                 ON CONFLICT (edge_id, at) DO UPDATE SET
                   valid_from = EXCLUDED.valid_from, valid_to = EXCLUDED.valid_to,
                   attributes = EXCLUDED.attributes, source_ref = EXCLUDED.source_ref,
                   ai_generated = EXCLUDED.ai_generated, ai_model = EXCLUDED.ai_model,
                   approved_by = EXCLUDED.approved_by, approved_at = EXCLUDED.approved_at,
                   partial = false;
               END IF;
               RETURN NULL;
             END $$;",
        )
        .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(super::m20261203_000187_version_provenance::CAPTURE_SQL)
            .await?;
        for t in ["objects", "resource_edges"] {
            db.execute_unprepared(&format!(
                "ALTER TABLE {t} DROP COLUMN ai_generated, DROP COLUMN ai_model, \
                 DROP COLUMN approved_by;"
            ))
            .await?;
        }
        Ok(())
    }
}
