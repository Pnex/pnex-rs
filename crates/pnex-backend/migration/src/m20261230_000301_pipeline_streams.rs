//! Continuous pipelines (pipelines.md D1607-D1611): what Arroyo runs for each, and the
//! Tables whose rows go to a stream.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE pipeline_streams (
                   pipeline_id uuid PRIMARY KEY REFERENCES pipelines(id) ON DELETE CASCADE,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   version integer NOT NULL,
                   state text NOT NULL
                     CHECK (state IN ('starting', 'running', 'restarting', 'failed', 'stopped')),
                   -- Whose rights it reads and writes with.
                   started_by bigint NOT NULL,
                   arroyo_sql text NOT NULL,
                   -- [{name, type}] of the result.
                   columns jsonb NOT NULL,
                   -- Tables it follows.
                   sources uuid[] NOT NULL,
                   -- One state of Arroyo per epoch: another program starts from none.
                   epoch integer NOT NULL DEFAULT 0,
                   run_id uuid NOT NULL,
                   -- First result not in the Table yet.
                   result_offset bigint NOT NULL DEFAULT 0,
                   -- {table: {offset, at}}: what Arroyo had read at its last checkpoint.
                   read_to jsonb NOT NULL DEFAULT '{}'::jsonb,
                   rows bigint NOT NULL DEFAULT 0,
                   restarts integer NOT NULL DEFAULT 0,
                   code text,
                   args jsonb,
                   told boolean NOT NULL DEFAULT false,
                   worker uuid,
                   heartbeat_at timestamptz,
                   started_at timestamptz NOT NULL DEFAULT now(),
                   checkpoint_at timestamptz,
                   last_result_at timestamptz
                 );
                 CREATE INDEX pipeline_streams_org ON pipeline_streams (org_id);
                 -- Results already written: Arroyo gives some again after a restart.
                 CREATE TABLE pipeline_stream_keys (
                   pipeline_id uuid NOT NULL REFERENCES pipelines(id) ON DELETE CASCADE,
                   key text NOT NULL,
                   at timestamptz NOT NULL DEFAULT now(),
                   PRIMARY KEY (pipeline_id, key)
                 );
                 CREATE INDEX pipeline_stream_keys_at ON pipeline_stream_keys (pipeline_id, at);
                 CREATE TABLE dataset_streams (
                   dataset_id uuid PRIMARY KEY REFERENCES datasets(id) ON DELETE CASCADE,
                   -- Last write whose rows are all in the stream.
                   seq bigint NOT NULL,
                   -- Rows were erased from the Table: the stream starts again without them.
                   reset boolean NOT NULL DEFAULT false
                 );
                 -- States of Arroyo nobody reads any more, deleted from the store later.
                 CREATE TABLE pipeline_stream_leftovers (
                   prefix text PRIMARY KEY,
                   at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE FUNCTION pnex_pipeline_stream_left() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN
                   INSERT INTO pipeline_stream_leftovers (prefix)
                   VALUES (format('org_%s/pipeline-streams/%s/%s/', OLD.org_id, OLD.pipeline_id, OLD.epoch))
                   ON CONFLICT DO NOTHING;
                   RETURN NULL;
                 END $$;
                 CREATE TRIGGER pipeline_stream_deleted AFTER DELETE ON pipeline_streams
                   FOR EACH ROW EXECUTE FUNCTION pnex_pipeline_stream_left();
                 CREATE TRIGGER pipeline_stream_moved AFTER UPDATE ON pipeline_streams
                   FOR EACH ROW WHEN (OLD.epoch <> NEW.epoch)
                   EXECUTE FUNCTION pnex_pipeline_stream_left();
                 -- It never ends: neither the cap of runs nor an erasure waits for it.
                 ALTER TABLE pipeline_runs ADD COLUMN continuous boolean NOT NULL DEFAULT false;
                 ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
                 ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
                   CHECK (kind IN ('sql', 'call', 'compact', 'read', 'unpack', 'write', 'extract',
                     'stream_check'));
                 DO $$ BEGIN
                   IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'pnex_pipeline_worker') THEN
                     GRANT SELECT, UPDATE ON pipeline_streams TO pnex_pipeline_worker;
                     GRANT SELECT ON dataset_streams TO pnex_pipeline_worker;
                   END IF;
                 END $$;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DELETE FROM pipeline_step_jobs WHERE kind = 'stream_check';
                 ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
                 ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
                   CHECK (kind IN ('sql', 'call', 'compact', 'read', 'unpack', 'write', 'extract'));
                 ALTER TABLE pipeline_runs DROP COLUMN continuous;
                 DROP TABLE pipeline_stream_keys, pipeline_streams, dataset_streams,
                   pipeline_stream_leftovers;
                 DROP FUNCTION pnex_pipeline_stream_left();",
            )
            .await?;
        Ok(())
    }
}
