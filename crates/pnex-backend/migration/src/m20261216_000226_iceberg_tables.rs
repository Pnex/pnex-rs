//! Tables become Iceberg tables (pipelines.md D1311–D1313). `datasets.metadata`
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

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "the former catalogue is gone: restore the backup taken before".into(),
        ))
    }
}
