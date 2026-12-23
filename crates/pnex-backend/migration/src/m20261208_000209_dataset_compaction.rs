//! Table compaction (large-volume.md §3.17, D1116–D1118) and the view of a
//! Table as one SQL function (`dataset_view`): every reader applies the same
//! rule, as-of reads included.

use sea_orm_migration::prelude::*;

const UP: &str = r"ALTER TABLE dataset_transactions DROP CONSTRAINT dataset_transactions_kind_check;
ALTER TABLE dataset_transactions ADD CONSTRAINT dataset_transactions_kind_check
  CHECK (kind IN ('snapshot', 'append', 'compact'));
ALTER TABLE dataset_transactions
  ADD COLUMN from_seq bigint,
  ADD COLUMN to_seq bigint,
  ADD CONSTRAINT dataset_transactions_compact_range CHECK (
    (kind = 'compact') = (from_seq IS NOT NULL AND to_seq IS NOT NULL AND from_seq <= to_seq));

-- A compaction must not block a pipeline (requirement 4.4.4).
DROP INDEX dataset_transactions_one_open;
CREATE UNIQUE INDEX dataset_transactions_one_open
  ON dataset_transactions (dataset_id) WHERE state = 'open' AND kind <> 'compact';
CREATE UNIQUE INDEX dataset_transactions_one_compaction
  ON dataset_transactions (dataset_id) WHERE state = 'open' AND kind = 'compact';

-- Ordered column names, or NULL (D1125).
ALTER TABLE datasets ADD COLUMN compact_sort jsonb;

ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
  CHECK (kind IN ('sql', 'call', 'compact'));
ALTER TABLE pipeline_step_jobs
  ADD COLUMN compaction_id uuid REFERENCES dataset_transactions(id) ON DELETE CASCADE,
  ADD COLUMN bytes bigint,
  ADD COLUMN sha256 text;
CREATE INDEX pipeline_step_jobs_compaction ON pipeline_step_jobs (compaction_id)
  WHERE compaction_id IS NOT NULL;

-- The transactions a read of the Table sees, now or at `as_of` (NULL = now):
-- the latest snapshot, what follows it, less what a compaction replaced.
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

const DOWN: &str = r"DROP FUNCTION IF EXISTS dataset_view(uuid, timestamptz);
DELETE FROM pipeline_step_jobs WHERE kind = 'compact';
DROP INDEX IF EXISTS pipeline_step_jobs_compaction;
ALTER TABLE pipeline_step_jobs
  DROP COLUMN IF EXISTS compaction_id,
  DROP COLUMN IF EXISTS bytes,
  DROP COLUMN IF EXISTS sha256;
ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
  CHECK (kind IN ('sql', 'call'));
ALTER TABLE datasets DROP COLUMN IF EXISTS compact_sort;
DELETE FROM dataset_transactions WHERE kind = 'compact';
DROP INDEX IF EXISTS dataset_transactions_one_compaction;
DROP INDEX dataset_transactions_one_open;
CREATE UNIQUE INDEX dataset_transactions_one_open
  ON dataset_transactions (dataset_id) WHERE state = 'open';
ALTER TABLE dataset_transactions
  DROP CONSTRAINT IF EXISTS dataset_transactions_compact_range,
  DROP COLUMN IF EXISTS from_seq,
  DROP COLUMN IF EXISTS to_seq;
ALTER TABLE dataset_transactions DROP CONSTRAINT dataset_transactions_kind_check;
ALTER TABLE dataset_transactions ADD CONSTRAINT dataset_transactions_kind_check
  CHECK (kind IN ('snapshot', 'append'));";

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
