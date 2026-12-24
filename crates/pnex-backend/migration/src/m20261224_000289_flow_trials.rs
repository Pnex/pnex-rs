//! Trials of a branch flow in a scenario (ontology-evolution.md D1449): the graph the server
//! ran once, the nodes it blocked, and where the trial stands. A trial node names its row:
//! the server reads its config here, never from a deploy.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE flow_trials (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   scenario_id uuid NOT NULL REFERENCES scenarios(id) ON DELETE CASCADE,
                   flow_id bigint NOT NULL REFERENCES flows(id) ON DELETE CASCADE,
                   object_id uuid NOT NULL,
                   graph jsonb NOT NULL,
                   blocked jsonb NOT NULL DEFAULT '[]',
                   outputs jsonb NOT NULL DEFAULT '[]',
                   status text NOT NULL DEFAULT 'running',
                   created_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   ended_at timestamptz,
                   CONSTRAINT flow_trials_status CHECK (status IN ('running', 'done', 'failed'))
                 );
                 CREATE INDEX flow_trials_scenario ON flow_trials (org_id, scenario_id, created_at);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE flow_trials")
            .await?;
        Ok(())
    }
}
