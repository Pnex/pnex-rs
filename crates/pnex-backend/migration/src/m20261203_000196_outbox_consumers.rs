//! Outbox consumers (ontology.md D1061, on the change feed D435): a named reader of the
//! org's changes, with the types it follows and its cursor kept by the server. Each
//! update row of the feed now carries the keys it changed.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
ALTER TABLE ontology_changes ADD COLUMN keys text[] NOT NULL DEFAULT '{}';

-- The columns and property keys whose value differs between two rows.
CREATE FUNCTION pnex_changed_keys(o jsonb, n jsonb) RETURNS text[] LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce(array_agg(DISTINCT k ORDER BY k), '{}') FROM (
        SELECT k FROM jsonb_object_keys(
            (o - 'properties' - 'updated_at' - 'version') || (n - 'properties' - 'updated_at' - 'version')
        ) k WHERE o -> k IS DISTINCT FROM n -> k
        UNION ALL
        SELECT k FROM jsonb_object_keys(
            coalesce(o -> 'properties', '{}') || coalesce(n -> 'properties', '{}')
        ) k WHERE o -> 'properties' -> k IS DISTINCT FROM n -> 'properties' -> k
    ) s
$$;

CREATE OR REPLACE FUNCTION pnex_objects_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'object', id::text, type_key, 'create' FROM new_rows;
    ELSIF TG_OP = 'UPDATE' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action, keys)
        SELECT n.org_id, 'object', n.id::text, n.type_key,
               CASE WHEN n.valid_to IS NOT NULL AND o.valid_to IS NULL THEN 'close' ELSE 'update' END,
               pnex_changed_keys(to_jsonb(o), to_jsonb(n))
        FROM new_rows n JOIN old_rows o ON o.id = n.id
        WHERE (o.*)::text IS DISTINCT FROM (n.*)::text;
    ELSE
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'object', id::text, type_key, 'delete' FROM old_rows;
    END IF;
    RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION pnex_edges_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'link', id::text, relation, 'create' FROM new_rows;
    ELSIF TG_OP = 'UPDATE' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action, keys)
        SELECT n.org_id, 'link', n.id::text, n.relation,
               CASE WHEN n.valid_to IS NOT NULL AND o.valid_to IS NULL THEN 'close' ELSE 'update' END,
               pnex_changed_keys(to_jsonb(o), to_jsonb(n))
        FROM new_rows n JOIN old_rows o ON o.id = n.id
        WHERE (o.*)::text IS DISTINCT FROM (n.*)::text;
    ELSE
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'link', id::text, relation, 'delete' FROM old_rows;
    END IF;
    RETURN NULL;
END $$;

CREATE TABLE ontology_outbox_consumers (
    org_id       bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    key          varchar(64) NOT NULL,
    object_types text[] NOT NULL DEFAULT '{}',
    link_types   text[] NOT NULL DEFAULT '{}',
    cursor       varchar(48) NOT NULL DEFAULT '0',
    -- A full copy is in progress: it reads from 0 without the purge mark.
    copying      boolean NOT NULL DEFAULT false,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, key)
);
"#;

/// The triggers as before: without the keys.
const DOWN: &str = r#"
DROP TABLE IF EXISTS ontology_outbox_consumers;
CREATE OR REPLACE FUNCTION pnex_objects_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'object', id::text, type_key, 'create' FROM new_rows;
    ELSIF TG_OP = 'UPDATE' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT n.org_id, 'object', n.id::text, n.type_key,
               CASE WHEN n.valid_to IS NOT NULL AND o.valid_to IS NULL THEN 'close' ELSE 'update' END
        FROM new_rows n JOIN old_rows o ON o.id = n.id
        WHERE (o.*)::text IS DISTINCT FROM (n.*)::text;
    ELSE
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'object', id::text, type_key, 'delete' FROM old_rows;
    END IF;
    RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION pnex_edges_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'link', id::text, relation, 'create' FROM new_rows;
    ELSIF TG_OP = 'UPDATE' THEN
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT n.org_id, 'link', n.id::text, n.relation,
               CASE WHEN n.valid_to IS NOT NULL AND o.valid_to IS NULL THEN 'close' ELSE 'update' END
        FROM new_rows n JOIN old_rows o ON o.id = n.id
        WHERE (o.*)::text IS DISTINCT FROM (n.*)::text;
    ELSE
        INSERT INTO ontology_changes (org_id, kind, id, type_key, action)
        SELECT org_id, 'link', id::text, relation, 'delete' FROM old_rows;
    END IF;
    RETURN NULL;
END $$;

DROP FUNCTION IF EXISTS pnex_changed_keys(jsonb, jsonb);
ALTER TABLE ontology_changes DROP COLUMN IF EXISTS keys;
"#;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
