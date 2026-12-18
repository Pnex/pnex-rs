//! A stable key, unique in the org, for the objects whose name is free text
//! (api.md D1350): what a YAML manifest calls them. A trigger makes it from the
//! name, so every way to create a row keeps working.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Table and the column its key is made from.
const TABLES: [(&str, &str); 9] = [
    ("flows", "name"),
    ("dashboards", "name"),
    ("functions", "name"),
    ("tours", "name"),
    ("firmware_projects", "name"),
    ("lab_projects", "name"),
    ("map_pins", "label"),
    ("resource_folders", "name"),
    ("extension_missions", "name"),
];

// english-guard: allow (accent table)
const ACCENTS: (&str, &str) = ("àâäáãåçéèêëíìîïñóòôöõúùûüýÿ", "aaaaaaceeeeiiiinooooouuuuyy"); // english-guard: allow (accent table)

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        let (from, to) = ACCENTS;
        db.execute_unprepared(&format!(
            "CREATE FUNCTION pnex_object_key() RETURNS trigger LANGUAGE plpgsql AS $f$ \
             DECLARE base text; candidate text; n int := 1; taken boolean; \
             BEGIN \
               IF NEW.key IS NOT NULL THEN RETURN NEW; END IF; \
               base := lower(to_jsonb(NEW) ->> TG_ARGV[0]); \
               base := translate(base, '{from}', '{to}'); \
               base := trim(both '_' from regexp_replace(base, '[^a-z0-9]+', '_', 'g')); \
               IF base !~ '^[a-z]' THEN base := trim(trailing '_' from 'x_' || base); END IF; \
               base := trim(trailing '_' from left(base, 56)); \
               candidate := base; \
               PERFORM pg_advisory_xact_lock(hashtext(TG_TABLE_NAME || '.key'), NEW.org_id::int); \
               LOOP \
                 EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.%I WHERE org_id = $1 AND key = $2)', \
                                TG_TABLE_SCHEMA, TG_TABLE_NAME) \
                   INTO taken USING NEW.org_id, candidate; \
                 EXIT WHEN NOT taken; \
                 n := n + 1; \
                 candidate := base || '_' || CASE WHEN n < 10 THEN n::text \
                   ELSE substr(md5(random()::text), 1, 7) END; \
               END LOOP; \
               NEW.key := candidate; \
               RETURN NEW; \
             END $f$;"
        ))
        .await?;
        for (table, source) in TABLES {
            // The same trigger fills the rows already there, oldest first; the index
            // comes before, each row looks its key up.
            db.execute_unprepared(&format!(
                "ALTER TABLE {table} ADD COLUMN key text; \
                 CREATE UNIQUE INDEX {table}_org_key ON {table} (org_id, key); \
                 CREATE TRIGGER {table}_key BEFORE INSERT OR UPDATE ON {table} \
                   FOR EACH ROW WHEN (NEW.key IS NULL) \
                   EXECUTE FUNCTION pnex_object_key('{source}'); \
                 DO $d$ DECLARE r record; BEGIN \
                   FOR r IN SELECT id FROM {table} ORDER BY created_at, id LOOP \
                     UPDATE {table} SET key = NULL WHERE id = r.id; \
                   END LOOP; \
                 END $d$; \
                 ALTER TABLE {table} ALTER COLUMN key SET NOT NULL;"
            ))
            .await?;
        }
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        for (table, _) in TABLES {
            db.execute_unprepared(&format!(
                "DROP TRIGGER {table}_key ON {table}; ALTER TABLE {table} DROP COLUMN key;"
            ))
            .await?;
        }
        db.execute_unprepared("DROP FUNCTION pnex_object_key();")
            .await?;
        Ok(())
    }
}
