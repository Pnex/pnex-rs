//! Pipeline observation (pipeline-observation.md D1077, D1078): the run journal of both
//! kinds of pipelines, the progress a tracked run leaves, the partition and
//! period of each tracked item, and when a cursor last moved.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
CREATE TABLE pipeline_runs (
    id uuid PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    -- An org pipeline's id, or `<pack>/<key>`.
    pipeline text NOT NULL,
    -- The org version, or the version of the installed pack.
    version text NOT NULL,
    state text NOT NULL CHECK (state IN ('running', 'done', 'empty', 'throttled', 'failed', 'stopped', 'lost')),
    started_at timestamptz NOT NULL,
    heartbeat_at timestamptz NOT NULL,
    finished_at timestamptz,
    -- {label, partition: {axis: value}, period} of the item being read.
    current_item jsonb,
    items integer NOT NULL DEFAULT 0,
    done integer NOT NULL DEFAULT 0,
    empty integer NOT NULL DEFAULT 0,
    failed integer NOT NULL DEFAULT 0,
    rows bigint NOT NULL DEFAULT 0,
    bytes bigint NOT NULL DEFAULT 0,
    -- {host: push backs}: 429, 503 and dropped connections.
    pushbacks jsonb NOT NULL DEFAULT '{}'::jsonb,
    -- {step: milliseconds}.
    steps jsonb NOT NULL DEFAULT '{}'::jsonb,
    code text,
    args jsonb
);
CREATE INDEX pipeline_runs_by_pipeline ON pipeline_runs (org_id, pipeline, started_at DESC);
CREATE INDEX pipeline_runs_running ON pipeline_runs (state) WHERE state = 'running';

CREATE TABLE pipeline_progress (
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    pipeline text NOT NULL,
    -- Labels of the axes but the periods one, joined by `/`.
    partition text NOT NULL,
    -- {axis: value}.
    axes jsonb NOT NULL,
    -- Pick order of the partition's first item in the enumeration.
    ord integer NOT NULL,
    total integer NOT NULL,
    done integer NOT NULL,
    empty integer NOT NULL,
    failed integer NOT NULL,
    waiting integer NOT NULL,
    pending integer NOT NULL,
    complete_through text,
    last_done text,
    retired_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, pipeline, partition)
);

ALTER TABLE pipeline_items ADD COLUMN partition text, ADD COLUMN period text;
-- When a cursor last moved: `updated_at` also moves on a read with nothing new.
ALTER TABLE pipeline_cursors ADD COLUMN advanced_at timestamptz;
UPDATE pipeline_cursors SET advanced_at = updated_at;
CREATE INDEX pipeline_items_coverage ON pipeline_items (org_id, pipeline, partition, period);

-- The last run each pipeline kept in its '' row moves to the journal.
INSERT INTO pipeline_runs (id, org_id, pipeline, version, state, started_at, heartbeat_at,
                           finished_at, rows, code, args)
SELECT gen_random_uuid(), org_id, pipeline, '', state, updated_at, updated_at, updated_at,
       rows, code, args
FROM pipeline_items WHERE item = '';
DELETE FROM pipeline_items WHERE item = '';
"#;

const DOWN: &str = r#"
INSERT INTO pipeline_items (org_id, pipeline, item, state, code, args, rows, updated_at)
SELECT DISTINCT ON (org_id, pipeline) org_id, pipeline, '',
       CASE WHEN state IN ('done', 'empty') THEN state ELSE 'failed' END,
       code, args, rows, COALESCE(finished_at, started_at)
FROM pipeline_runs ORDER BY org_id, pipeline, started_at DESC
ON CONFLICT DO NOTHING;
DROP INDEX IF EXISTS pipeline_items_coverage;
ALTER TABLE pipeline_items DROP COLUMN IF EXISTS partition, DROP COLUMN IF EXISTS period;
ALTER TABLE pipeline_cursors DROP COLUMN IF EXISTS advanced_at;
DROP TABLE IF EXISTS pipeline_progress;
DROP TABLE IF EXISTS pipeline_runs;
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
