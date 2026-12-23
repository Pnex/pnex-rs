//! Tables become Iceberg tables (large-volume.md D1311–D1313). `datasets.metadata`
//! points at the current metadata file, a transaction names the version it made.
//!
//! No file is converted: every Table starts again empty, and so does what the
//! pipelines remember of their items and cursors, or they would skip what they
//! have already read. The files of the former catalogue leave the store with the
//! sweep of orphans.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP: &str = r"DROP FUNCTION dataset_view(uuid, timestamptz);
DROP TABLE dataset_files;
DELETE FROM pipeline_step_jobs;
DELETE FROM dataset_transactions;
DELETE FROM pipeline_items;
DELETE FROM pipeline_cursors;

ALTER TABLE dataset_transactions
  DROP CONSTRAINT dataset_transactions_compact_range,
  DROP COLUMN from_seq,
  DROP COLUMN to_seq,
  ADD COLUMN snapshot_id bigint,
  ADD COLUMN sha256 text;

-- Counts of the current version, written with its pointer.
ALTER TABLE datasets
  ADD COLUMN metadata text,
  ADD COLUMN rows bigint NOT NULL DEFAULT 0,
  ADD COLUMN bytes bigint NOT NULL DEFAULT 0,
  ADD COLUMN files bigint NOT NULL DEFAULT 0,
  ADD COLUMN small_files bigint NOT NULL DEFAULT 0,
  -- Versions before this transaction have left.
  ADD COLUMN expired_seq bigint NOT NULL DEFAULT 0;
UPDATE datasets SET schema = '[]'::jsonb, detected_seq = 0;

-- `write`: the worker writes the files of a Table.
ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
  CHECK (kind IN ('sql', 'call', 'compact', 'read', 'unpack', 'write'));

-- The writes the current version is made of (lineage): the latest snapshot and
-- what follows it. A compaction writes no new row.
CREATE FUNCTION dataset_view(p_dataset uuid)
RETURNS SETOF dataset_transactions LANGUAGE sql STABLE AS $$
  SELECT t.* FROM dataset_transactions t
  WHERE t.dataset_id = p_dataset AND t.state = 'committed' AND t.kind <> 'compact'
    AND t.seq >= coalesce((
      SELECT max(s.seq) FROM dataset_transactions s
      WHERE s.dataset_id = p_dataset AND s.state = 'committed' AND s.kind = 'snapshot'), 0)
$$;";

/// The schema of the former catalogue, empty: its files are gone, the rows come
/// back from a backup or from the pipelines.
const DOWN: &str = r"DROP FUNCTION dataset_view(uuid);
DELETE FROM pipeline_step_jobs;
DELETE FROM dataset_transactions;
DELETE FROM pipeline_items;
DELETE FROM pipeline_cursors;
ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
  CHECK (kind IN ('sql', 'call', 'compact', 'read', 'unpack'));
ALTER TABLE datasets
  DROP COLUMN metadata,
  DROP COLUMN rows,
  DROP COLUMN bytes,
  DROP COLUMN files,
  DROP COLUMN small_files,
  DROP COLUMN expired_seq;
UPDATE datasets SET schema = '[]'::jsonb, detected_seq = 0;
ALTER TABLE dataset_transactions
  DROP COLUMN snapshot_id,
  DROP COLUMN sha256,
  ADD COLUMN from_seq bigint,
  ADD COLUMN to_seq bigint,
  ADD CONSTRAINT dataset_transactions_compact_range CHECK (
    (kind = 'compact') = (from_seq IS NOT NULL AND to_seq IS NOT NULL AND from_seq <= to_seq));
CREATE TABLE dataset_files (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  transaction_id uuid NOT NULL REFERENCES dataset_transactions(id) ON DELETE CASCADE,
  key text NOT NULL,
  bytes bigint NOT NULL,
  rows bigint NOT NULL,
  sha256 text NOT NULL
);
CREATE INDEX dataset_files_transaction ON dataset_files (transaction_id);
DO $$ BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'pnex_pipeline_worker') THEN
    GRANT SELECT, INSERT ON dataset_files TO pnex_pipeline_worker;
  END IF;
END $$;
CREATE FUNCTION dataset_view(p_dataset uuid, p_as_of timestamptz)
RETURNS SETOF dataset_transactions LANGUAGE sql STABLE AS $$
  SELECT t.* FROM dataset_transactions t
  WHERE t.dataset_id = p_dataset AND t.state = 'committed'
    AND (p_as_of IS NULL OR t.committed_at <= p_as_of)
    AND t.seq >= coalesce((
      SELECT max(s.seq) FROM dataset_transactions s
      WHERE s.dataset_id = p_dataset AND s.state = 'committed' AND s.kind = 'snapshot'
        AND (p_as_of IS NULL OR s.committed_at <= p_as_of)), 0)
    AND NOT EXISTS (
      SELECT 1 FROM dataset_transactions c
      WHERE c.dataset_id = p_dataset AND c.kind = 'compact' AND c.state = 'committed'
        AND t.seq BETWEEN c.from_seq AND c.to_seq
        AND (p_as_of IS NULL OR c.committed_at <= p_as_of))
$$;";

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
