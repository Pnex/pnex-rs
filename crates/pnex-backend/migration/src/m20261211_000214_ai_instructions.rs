//! Prompts and skills are two kinds of one versioned AI instruction (ai-instructions.md
//! D1171–D1177): the skill tables become `ai_instructions`, with a kind, and each version
//! keeps the typed parameters of its prompt text. The AI mark, the version journal, the label purge and the
//! learning proposal follow the new names.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Latest body of `object_versions_capture` (m20261210_000212) with the mark `{mark}`.
fn capture(mark: &str) -> String {
    format!(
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
                                  ai_generated, ai_model, {mark}, approved_by, approved_at)
     VALUES (NEW.id, NEW.org_id, now(), NEW.title, NEW.properties,
             COALESCE(NEW.source_ref, 'unknown'), NEW.ai_generated, NEW.ai_model, NEW.{mark},
             NEW.approved_by, CASE WHEN NEW.approved_by IS NOT NULL THEN now() END)
     ON CONFLICT (object_id, at)
     DO UPDATE SET title = EXCLUDED.title, properties = EXCLUDED.properties,
                   source_ref = EXCLUDED.source_ref,
                   ai_generated = EXCLUDED.ai_generated, ai_model = EXCLUDED.ai_model,
                   {mark} = EXCLUDED.{mark},
                   approved_by = EXCLUDED.approved_by,
                   approved_at = EXCLUDED.approved_at;
   END IF;
   RETURN NULL;
 END $$;"
    )
}

/// Latest body of `objects_property_marks` (m20261210_000212) with the mark `{mark}`.
fn marks(mark: &str) -> String {
    format!(
        "CREATE OR REPLACE FUNCTION objects_property_marks() RETURNS trigger
 LANGUAGE plpgsql AS $$
 DECLARE
   k text;
   mark jsonb := jsonb_strip_nulls(jsonb_build_object(
     'at', now(), 'source_ref', NEW.source_ref,
     'ai_model', CASE WHEN NEW.ai_generated THEN COALESCE(NEW.ai_model, '') END,
     '{mark}', CASE WHEN NEW.ai_generated THEN NEW.{mark} END));
 BEGIN
   IF TG_OP = 'INSERT' THEN
     NEW.property_marks := (SELECT COALESCE(jsonb_object_agg(e, mark), '{{}}')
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
 END $$;"
    )
}

/// Renames the mark key `{from}` to `{to}` inside every property mark.
fn move_marks(from: &str, to: &str) -> String {
    format!(
        "UPDATE objects SET property_marks = (
           SELECT jsonb_object_agg(k, CASE WHEN v ? '{from}'
                                       THEN (v - '{from}') || jsonb_build_object('{to}', v -> '{from}')
                                       ELSE v END)
           FROM jsonb_each(property_marks) e(k, v))
         WHERE property_marks::text LIKE '%\"{from}\"%';"
    )
}

/// The proposal kinds, the learning one named `{learn}`.
fn proposal_kinds(learn: &str) -> String {
    format!(
        "ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN
           ('object_create', 'object_update', 'link_create', 'link_update',
            'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark',
            '{learn}'));"
    )
}

/// Renames the learning proposal kind and the keys of its values.
fn move_proposals(from: &str, to: &str, from_key: &str, to_key: &str) -> String {
    format!(
        "ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
         UPDATE proposals SET kind = '{to}',
           vals = (vals - '{from_key}_id' - '{from_key}_name')
                  || jsonb_build_object('{to_key}_id', vals -> '{from_key}_id',
                                        '{to_key}_name', vals -> '{from_key}_name')
         WHERE kind = '{from}';
         {}",
        proposal_kinds(to)
    )
}

/// Renames the tools of the agent that learns in every agent record, so an agent a pack
/// created keeps working (agents.md D1149).
fn move_tools(pairs: [(&str, &str); 2]) -> String {
    let case: String = pairs
        .iter()
        .map(|(from, to)| format!("WHEN '{from}' THEN to_jsonb('{to}'::text) "))
        .collect();
    let olds: Vec<String> = pairs.iter().map(|(from, _)| format!("'{from}'")).collect();
    ["agents", "agent_versions"]
        .iter()
        .map(|table| {
            format!(
                "UPDATE {table} SET spec = jsonb_set(spec, '{{tools}}', (
                   SELECT jsonb_agg(CASE t #>> '{{}}' {case}ELSE t END)
                   FROM jsonb_array_elements(spec -> 'tools') t))
                 WHERE jsonb_typeof(spec -> 'tools') = 'array'
                   AND spec -> 'tools' ?| array[{}];",
                olds.join(", ")
            )
        })
        .collect()
}

const OLD_TOOLS: [(&str, &str); 2] = [
    ("skill_revisions", "instruction_revisions"),
    ("propose_skill_version", "propose_instruction_version"),
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(
            "ALTER TABLE agent_skills RENAME TO ai_instructions;
             ALTER INDEX agent_skills_name RENAME TO ai_instructions_name;
             ALTER TABLE agent_skill_versions RENAME TO ai_instruction_versions;
             ALTER TABLE ai_instruction_versions RENAME COLUMN skill_id TO instruction_id;
             ALTER TABLE ai_instructions
               ADD COLUMN kind text NOT NULL DEFAULT 'skill'
                 CONSTRAINT ai_instructions_kind CHECK (kind IN ('prompt', 'skill'));
             ALTER TABLE ai_instruction_versions ADD COLUMN params jsonb NOT NULL DEFAULT '[]';
             DROP TRIGGER trg_agent_skill_versions_journal ON ai_instruction_versions;
             CREATE TRIGGER trg_ai_instruction_versions_journal
               AFTER INSERT OR UPDATE OF approved_at ON ai_instruction_versions
               FOR EACH ROW EXECUTE FUNCTION
                 pnex_version_journal('ai_instruction', 'instruction_id', 'number', 'ai_instructions');
             UPDATE version_journal SET kind = 'ai_instruction' WHERE kind = 'agent_skill';
             DROP TRIGGER trg_agent_skills_labels_purge ON ai_instructions;
             CREATE TRIGGER trg_ai_instructions_labels_purge AFTER DELETE ON ai_instructions
               FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('ai_instruction');
             UPDATE resource_labels SET resource_kind = 'ai_instruction'
               WHERE resource_kind = 'agent_skill';
             ALTER TABLE objects RENAME COLUMN ai_skill TO ai_instruction;
             ALTER TABLE object_versions RENAME COLUMN ai_skill TO ai_instruction;",
        )
        .await?;
        db.execute_unprepared(&marks("ai_instruction")).await?;
        db.execute_unprepared(&capture("ai_instruction")).await?;
        db.execute_unprepared(&move_marks("ai_skill", "ai_instruction"))
            .await?;
        db.execute_unprepared(&move_proposals(
            "skill_version",
            "instruction_version",
            "skill",
            "instruction",
        ))
        .await?;
        db.execute_unprepared(&move_tools(OLD_TOOLS)).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(&move_tools(OLD_TOOLS.map(|(a, b)| (b, a))))
            .await?;
        db.execute_unprepared(&move_proposals(
            "instruction_version",
            "skill_version",
            "instruction",
            "skill",
        ))
        .await?;
        db.execute_unprepared(&move_marks("ai_instruction", "ai_skill"))
            .await?;
        db.execute_unprepared(
            "ALTER TABLE objects RENAME COLUMN ai_instruction TO ai_skill;
             ALTER TABLE object_versions RENAME COLUMN ai_instruction TO ai_skill;",
        )
        .await?;
        db.execute_unprepared(&marks("ai_skill")).await?;
        db.execute_unprepared(&capture("ai_skill")).await?;
        db.execute_unprepared(
            "UPDATE resource_labels SET resource_kind = 'agent_skill'
               WHERE resource_kind = 'ai_instruction';
             DROP TRIGGER trg_ai_instructions_labels_purge ON ai_instructions;
             CREATE TRIGGER trg_agent_skills_labels_purge AFTER DELETE ON ai_instructions
               FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('agent_skill');
             UPDATE version_journal SET kind = 'agent_skill' WHERE kind = 'ai_instruction';
             DROP TRIGGER trg_ai_instruction_versions_journal ON ai_instruction_versions;
             CREATE TRIGGER trg_agent_skill_versions_journal
               AFTER INSERT OR UPDATE OF approved_at ON ai_instruction_versions
               FOR EACH ROW EXECUTE FUNCTION
                 pnex_version_journal('agent_skill', 'skill_id', 'number', 'agent_skills');
             DELETE FROM ai_instructions WHERE kind = 'prompt';
             ALTER TABLE ai_instructions DROP COLUMN kind;
             ALTER TABLE ai_instruction_versions DROP COLUMN params;
             ALTER TABLE ai_instruction_versions RENAME COLUMN instruction_id TO skill_id;
             ALTER TABLE ai_instruction_versions RENAME TO agent_skill_versions;
             ALTER INDEX ai_instructions_name RENAME TO agent_skills_name;
             ALTER TABLE ai_instructions RENAME TO agent_skills;",
        )
        .await?;
        Ok(())
    }
}
