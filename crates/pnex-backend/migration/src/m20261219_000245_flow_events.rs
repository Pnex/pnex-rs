//! Flow events stay in the database until each trigger finished them
//! (flow-engine.md D1294). `flow_events` replaces `pipeline_events` and `dataset_syncs`.

use sea_orm_migration::prelude::*;

const UP: &str = r#"
CREATE SEQUENCE flow_event_position;
CREATE TABLE flow_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('dataset', 'pipeline', 'agent_run', 'ontology')),
    payload jsonb NOT NULL,
    -- Given under a lock of the org, after the commit of the row: a reader skips none.
    position bigint UNIQUE,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX flow_events_read ON flow_events (org_id, kind, position);
CREATE INDEX flow_events_waiting ON flow_events (org_id, id) WHERE position IS NULL;
CREATE INDEX flow_events_age ON flow_events (created_at);
CREATE TABLE flow_cursors (
    flow_id bigint NOT NULL REFERENCES flows(id) ON DELETE CASCADE,
    node_id text NOT NULL,
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    -- Type an ontology trigger follows: the changes of the others are not kept.
    object_type text,
    -- Every event up to here is finished.
    position bigint NOT NULL,
    -- Last position handed to the node.
    delivered bigint NOT NULL,
    -- Events up to here were unfinished at a stop: handed out one at a time.
    retry_until bigint NOT NULL,
    -- Stops seen while the event after `position` was unfinished.
    attempts int NOT NULL DEFAULT 0,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (flow_id, node_id)
);
CREATE INDEX flow_cursors_object_type ON flow_cursors (org_id, object_type);
INSERT INTO flow_events (org_id, kind, payload, created_at)
SELECT org_id, 'pipeline', jsonb_build_object('event', event, 'pipeline', pipeline,
         'payload', payload, 'ts_ms', (extract(epoch FROM created_at) * 1000)::bigint), created_at
FROM pipeline_events ORDER BY created_at;
INSERT INTO flow_events (org_id, kind, payload, created_at)
SELECT s.org_id, 'dataset', jsonb_build_object('event', 'dataset.synced', 'dataset_id', s.dataset_id,
         'dataset', d.name, 'reference', s.reference, 'counts', s.counts, 'changed', s.changed,
         'ts_ms', (extract(epoch FROM s.created_at) * 1000)::bigint), s.created_at
FROM dataset_syncs s JOIN datasets d ON d.id = s.dataset_id ORDER BY s.created_at;
DROP TABLE pipeline_events;
DROP TABLE dataset_syncs;
"#;

// The events that wait are lost: the old queues kept them for an hour only.
const DOWN: &str = r#"
DROP TABLE flow_cursors;
DROP TABLE flow_events;
DROP SEQUENCE flow_event_position;
CREATE TABLE pipeline_events (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    pipeline text NOT NULL,
    event text NOT NULL,
    payload jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX pipeline_events_order ON pipeline_events (created_at);
CREATE TABLE dataset_syncs (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    dataset_id uuid NOT NULL REFERENCES datasets(id) ON DELETE CASCADE,
    reference text NOT NULL,
    counts jsonb NOT NULL,
    changed jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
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
