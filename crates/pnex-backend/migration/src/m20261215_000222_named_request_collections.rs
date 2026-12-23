//! Collections of named requests (connectors.md D1290–D1293): an org's requests live in one
//! of its collections, a pack's in the pack. A connector may serve one collection, and the
//! journal of outside calls keeps the request and the collection it played.

use sea_orm_migration::prelude::*;

const UP: &str = "
CREATE TABLE named_request_collections (
  id uuid PRIMARY KEY,
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  name text NOT NULL,
  description text NOT NULL DEFAULT '',
  created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX named_request_collections_name
  ON named_request_collections (org_id, lower(name));
ALTER TABLE named_requests
  ADD COLUMN collection_id uuid REFERENCES named_request_collections(id) ON DELETE RESTRICT;
-- The first level of the folder becomes the collection, else the connector, else the Tables.
CREATE TEMP TABLE nr_place ON COMMIT DROP AS
  SELECT q.id, q.org_id,
    CASE WHEN q.folder <> '' THEN split_part(q.folder, '/', 1)
         WHEN coalesce(v.definition->>'connector', '') <> '' THEN v.definition->>'connector'
         ELSE 'Tables' END AS collection,
    CASE WHEN strpos(q.folder, '/') > 0 THEN substr(q.folder, strpos(q.folder, '/') + 1)
         ELSE '' END AS folder
  FROM named_requests q
  JOIN named_request_versions v ON v.request_id = q.id AND v.version = q.version;
INSERT INTO named_request_collections (id, org_id, name)
  SELECT gen_random_uuid(), org_id, collection FROM nr_place
  GROUP BY org_id, lower(collection), collection
  ON CONFLICT DO NOTHING;
UPDATE named_requests q SET collection_id = c.id, folder = p.folder
  FROM nr_place p JOIN named_request_collections c
    ON c.org_id = p.org_id AND lower(c.name) = lower(p.collection)
  WHERE q.id = p.id;
ALTER TABLE named_requests ALTER COLUMN collection_id SET NOT NULL;
CREATE INDEX named_requests_collection ON named_requests (collection_id);
ALTER TABLE connectors ADD COLUMN collection text NOT NULL DEFAULT '';
ALTER TABLE external_calls
  ADD COLUMN request_id text NOT NULL DEFAULT '',
  ADD COLUMN collection text NOT NULL DEFAULT '';
CREATE TRIGGER trg_named_request_collections_labels_purge AFTER DELETE ON named_request_collections
  FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('named_request_collection');
";

const DOWN: &str = "
DROP TRIGGER trg_named_request_collections_labels_purge ON named_request_collections;
ALTER TABLE external_calls DROP COLUMN request_id, DROP COLUMN collection;
ALTER TABLE connectors DROP COLUMN collection;
UPDATE named_requests q SET folder = CASE WHEN q.folder = '' THEN c.name ELSE c.name || '/' || q.folder END
  FROM named_request_collections c WHERE c.id = q.collection_id;
ALTER TABLE named_requests DROP COLUMN collection_id;
DROP TABLE named_request_collections;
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
        m.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
