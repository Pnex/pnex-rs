//! Runs of exposed flows (business-automation.md §3.6, D1417, D1423).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE flow_runs ( \
                   id uuid PRIMARY KEY, \
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE, \
                   flow_id bigint NOT NULL REFERENCES flows(id) ON DELETE CASCADE, \
                   version bigint NOT NULL, \
                   node_id text NOT NULL, \
                   caller_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE, \
                   status text NOT NULL, \
                   input jsonb NOT NULL, \
                   output jsonb, \
                   error text, \
                   idempotency_key text, \
                   created_at timestamptz NOT NULL DEFAULT now(), \
                   finished_at timestamptz \
                 ); \
                 CREATE INDEX flow_runs_idempotency ON flow_runs (org_id, caller_id, idempotency_key, created_at) \
                   WHERE idempotency_key IS NOT NULL; \
                 CREATE INDEX flow_runs_flow ON flow_runs (flow_id, created_at); \
                 ALTER TABLE flow_events DROP CONSTRAINT flow_events_kind_check, \
                   ADD CONSTRAINT flow_events_kind_check \
                   CHECK (kind IN ('dataset', 'pipeline', 'agent_run', 'ontology', 'api_call'));",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DELETE FROM flow_events WHERE kind = 'api_call'; \
                 ALTER TABLE flow_events DROP CONSTRAINT flow_events_kind_check, \
                   ADD CONSTRAINT flow_events_kind_check \
                   CHECK (kind IN ('dataset', 'pipeline', 'agent_run', 'ontology')); \
                 DROP TABLE flow_runs;",
            )
            .await?;
        Ok(())
    }
}
