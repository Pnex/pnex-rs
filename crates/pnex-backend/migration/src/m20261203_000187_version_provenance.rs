//! Provenance, AI mark and review on every version (D1066).
//!
//! Each versions table gets `source_ref` (D184 form), `ai_generated`,
//! `ai_model`, `approved_by` and `approved_at`. A known author is taken over
//! as `manual:<user id>`; any other old version is `unknown`. The old author
//! columns go: `source_ref` replaces them.

use sea_orm_migration::prelude::*;

/// Every versions table.
const TABLES: [&str; 16] = [
    "annotation_layer_versions",
    "dashboard_versions",
    "doc_versions",
    "flow_versions",
    "function_versions",
    "lab_dataset_versions",
    "media_versions",
    "object_type_versions",
    "taxonomy_versions",
    "tour_versions",
    "agent_skill_versions",
    "agent_versions",
    "environment_versions",
    "pipeline_versions",
    "object_versions",
    "link_versions",
];

/// (table, author column, SQL that gives the user id from that column).
const AUTHORS: [(&str, &str, &str); 12] = [
    ("annotation_layer_versions", "author", EMAIL),
    ("dashboard_versions", "author", EMAIL),
    ("flow_versions", "author", EMAIL),
    ("tour_versions", "author", EMAIL),
    ("doc_versions", "created_by", ID),
    ("object_type_versions", "created_by", ID),
    ("taxonomy_versions", "created_by", ID),
    ("agent_skill_versions", "created_by", ID),
    ("agent_versions", "created_by", ID),
    ("environment_versions", "created_by", ID),
    ("pipeline_versions", "author_id", ID),
    ("lab_dataset_versions", "created_by", TEXT_ID),
];

// The `{col}` placeholder is the author column of the row being updated.
const ID: &str = "t.{col}";
const EMAIL: &str = "(SELECT u.id FROM users u WHERE lower(u.email) = lower(t.{col}))";
const TEXT_ID: &str = "(CASE WHEN t.{col} ~ '^[0-9]+$' THEN t.{col}::bigint END)";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        // link_versions already has a nullable source_ref; doc_versions has the
        // AI mark and the review.
        db.execute_unprepared(
            "UPDATE link_versions SET source_ref = 'unknown' WHERE source_ref IS NULL;
             ALTER TABLE link_versions ALTER COLUMN source_ref SET NOT NULL;",
        )
        .await?;
        for t in TABLES {
            let mut sql = String::new();
            if t != "link_versions" {
                sql.push_str(&format!(
                    "ALTER TABLE {t} ADD COLUMN source_ref text NOT NULL DEFAULT 'unknown';"
                ));
            }
            if t != "doc_versions" {
                sql.push_str(&format!(
                    "ALTER TABLE {t} ADD COLUMN ai_generated boolean NOT NULL DEFAULT false,
                       ADD COLUMN approved_by bigint REFERENCES users(id) ON DELETE SET NULL,
                       ADD COLUMN approved_at timestamptz;"
                ));
            }
            sql.push_str(&format!("ALTER TABLE {t} ADD COLUMN ai_model text;"));
            db.execute_unprepared(&sql).await?;
        }
        // A pack wrote its flows as `pack:<key>`: that source stays as is.
        db.execute_unprepared(
            "UPDATE flow_versions SET source_ref = author WHERE author LIKE 'pack:%';",
        )
        .await?;
        for (t, col, user) in AUTHORS {
            let user = user.replace("{col}", col);
            db.execute_unprepared(&format!(
                "UPDATE {t} t SET source_ref = 'manual:' || {user} WHERE {user} IS NOT NULL;
                 ALTER TABLE {t} DROP COLUMN {col};"
            ))
            .await?;
        }
        // A media upload in parts knows its writer when it starts.
        db.execute_unprepared(
            "ALTER TABLE media_uploads ADD COLUMN source_ref text NOT NULL DEFAULT 'unknown';",
        )
        .await?;
        // Object and link versions are written by triggers: they copy the
        // source of the row.
        db.execute_unprepared(CAPTURE_SQL).await?;
        // The server always writes the source: no default hides a missing one.
        for t in TABLES {
            db.execute_unprepared(&format!(
                "ALTER TABLE {t} ALTER COLUMN source_ref DROP DEFAULT;"
            ))
            .await?;
        }
        Ok(())
    }

    /// Structural rollback: the author columns come back, filled from a `manual:<id>`
    /// source (an e-mail for the tables that kept one); any other source is lost.
    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        db.execute_unprepared(PREVIOUS_CAPTURE_SQL).await?;
        for (t, col, user) in AUTHORS {
            let (kind, value) = match user {
                EMAIL => (
                    "text",
                    "(SELECT u.email FROM users u WHERE 'manual:' || u.id = t.source_ref)",
                ),
                TEXT_ID => ("text", "substring(t.source_ref FROM '^manual:([0-9]+)$')"),
                _ => (
                    "bigint REFERENCES users(id) ON DELETE SET NULL",
                    "substring(t.source_ref FROM '^manual:([0-9]+)$')::bigint",
                ),
            };
            db.execute_unprepared(&format!(
                "ALTER TABLE {t} ADD COLUMN {col} {kind};
                 UPDATE {t} t SET {col} = {value};"
            ))
            .await?;
        }
        db.execute_unprepared(
            "UPDATE flow_versions SET author = source_ref WHERE source_ref LIKE 'pack:%';
             ALTER TABLE media_uploads DROP COLUMN source_ref;
             ALTER TABLE link_versions ALTER COLUMN source_ref DROP NOT NULL;",
        )
        .await?;
        for t in TABLES {
            let mut sql = format!("ALTER TABLE {t} DROP COLUMN ai_model;");
            if t != "doc_versions" {
                sql.push_str(&format!(
                    "ALTER TABLE {t} DROP COLUMN ai_generated, DROP COLUMN approved_by, \
                     DROP COLUMN approved_at;"
                ));
            }
            if t != "link_versions" {
                sql.push_str(&format!("ALTER TABLE {t} DROP COLUMN source_ref;"));
            }
            db.execute_unprepared(&sql).await?;
        }
        Ok(())
    }
}

/// Capture triggers before this migration (000142, 000143), restored by its down.
const PREVIOUS_CAPTURE_SQL: &str =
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
                 INSERT INTO object_versions (object_id, org_id, at, title, properties)
                 VALUES (NEW.id, NEW.org_id, now(), NEW.title, NEW.properties)
                 ON CONFLICT (object_id, at)
                 DO UPDATE SET title = EXCLUDED.title, properties = EXCLUDED.properties;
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
                   (edge_id, org_id, at, valid_from, valid_to, attributes, source_ref)
                 VALUES (NEW.id, NEW.org_id, now(), NEW.valid_from, NEW.valid_to,
                         NEW.attributes, NEW.source_ref)
                 ON CONFLICT (edge_id, at) DO UPDATE SET
                   valid_from = EXCLUDED.valid_from, valid_to = EXCLUDED.valid_to,
                   attributes = EXCLUDED.attributes, source_ref = EXCLUDED.source_ref,
                   partial = false;
               END IF;
               RETURN NULL;
             END $$;
             CREATE OR REPLACE FUNCTION link_versions_erase() RETURNS trigger
             LANGUAGE plpgsql AS $$
             BEGIN
               UPDATE link_versions SET erased = true, attributes = '{}'::jsonb, source_ref = NULL
               WHERE edge_id = OLD.id;
               RETURN NULL;
             END $$;";

/// Capture triggers of object and link versions (restored by 000189 down).
pub(crate) const CAPTURE_SQL: &str =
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
                 INSERT INTO object_versions (object_id, org_id, at, title, properties, source_ref)
                 VALUES (NEW.id, NEW.org_id, now(), NEW.title, NEW.properties,
                         COALESCE(NEW.source_ref, 'unknown'))
                 ON CONFLICT (object_id, at)
                 DO UPDATE SET title = EXCLUDED.title, properties = EXCLUDED.properties,
                               source_ref = EXCLUDED.source_ref;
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
                   (edge_id, org_id, at, valid_from, valid_to, attributes, source_ref)
                 VALUES (NEW.id, NEW.org_id, now(), NEW.valid_from, NEW.valid_to,
                         NEW.attributes, COALESCE(NEW.source_ref, 'unknown'))
                 ON CONFLICT (edge_id, at) DO UPDATE SET
                   valid_from = EXCLUDED.valid_from, valid_to = EXCLUDED.valid_to,
                   attributes = EXCLUDED.attributes, source_ref = EXCLUDED.source_ref,
                   partial = false;
               END IF;
               RETURN NULL;
             END $$;
             CREATE OR REPLACE FUNCTION link_versions_erase() RETURNS trigger
             LANGUAGE plpgsql AS $$
             BEGIN
               UPDATE link_versions SET erased = true, attributes = '{}'::jsonb,
                 source_ref = 'unknown', ai_model = NULL
               WHERE edge_id = OLD.id;
               RETURN NULL;
             END $$;";
