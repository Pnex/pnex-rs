//! An object whose values a change of its type converted keeps every later state
//! (ontology-evolution.md D1437): its first recorded state holds what the conversion removed, and a
//! read at a past instant needs the ones that follow.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const PACK_HISTORY: &str = "EXISTS (SELECT 1 FROM object_types t
                  JOIN packs p ON p.org_id = t.org_id AND p.key = t.pack_key
                  WHERE t.org_id = NEW.org_id AND t.key = NEW.type_key
                    AND p.history)";

/// Body of `object_versions_capture` (m20261211_000214), recording when `when` holds.
fn capture(when: &str) -> String {
    format!(
        "CREATE OR REPLACE FUNCTION object_versions_capture() RETURNS trigger
 LANGUAGE plpgsql AS $$
 BEGIN
   IF (TG_OP = 'INSERT'
       OR NEW.properties IS DISTINCT FROM OLD.properties
       OR NEW.title IS DISTINCT FROM OLD.title)
      AND ({when}) THEN
     INSERT INTO object_versions (object_id, org_id, at, title, properties, source_ref,
                                  ai_generated, ai_model, ai_instruction, approved_by, approved_at)
     VALUES (NEW.id, NEW.org_id, now(), NEW.title, NEW.properties,
             COALESCE(NEW.source_ref, 'unknown'), NEW.ai_generated, NEW.ai_model, NEW.ai_instruction,
             NEW.approved_by, CASE WHEN NEW.approved_by IS NOT NULL THEN now() END)
     ON CONFLICT (object_id, at)
     DO UPDATE SET title = EXCLUDED.title, properties = EXCLUDED.properties,
                   source_ref = EXCLUDED.source_ref,
                   ai_generated = EXCLUDED.ai_generated, ai_model = EXCLUDED.ai_model,
                   ai_instruction = EXCLUDED.ai_instruction,
                   approved_by = EXCLUDED.approved_by,
                   approved_at = EXCLUDED.approved_at;
   END IF;
   RETURN NULL;
 END $$;"
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let recorded = "EXISTS (SELECT 1 FROM object_versions v WHERE v.object_id = NEW.id)";
        m.get_connection()
            .execute_unprepared(&capture(&format!("{PACK_HISTORY} OR {recorded}")))
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&capture(PACK_HISTORY))
            .await?;
        Ok(())
    }
}
