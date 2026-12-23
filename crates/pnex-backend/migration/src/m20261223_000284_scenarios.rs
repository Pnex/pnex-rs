//! Scenarios (ontology-evolution.md D1448): actions played over the real data, kept as the `draft`
//! proposals of the scenario, merged as one agreement (a `scenario_merge` proposal).

use sea_orm_migration::prelude::*;

const KINDS: &str = "'object_create', 'object_update', 'link_create', 'link_update', \
    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark', \
    'instruction_version', 'outpost_read', 'manifest_apply', 'detection_rule_update', \
    'detection_exception', 'action_run', 'type_change'";
const STATUSES: &str = "'proposed', 'accepted', 'rejected', 'superseded', 'expired'";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "CREATE TABLE scenarios (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   name text NOT NULL,
                   status text NOT NULL DEFAULT 'open',
                   created_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   expires_at timestamptz NOT NULL,
                   proposal_id uuid,
                   CONSTRAINT scenarios_status CHECK
                     (status IN ('open', 'submitted', 'merged', 'discarded'))
                 );
                 CREATE INDEX scenarios_org_idx ON scenarios (org_id, created_at DESC);
                 ALTER TABLE proposals
                   ADD COLUMN scenario_id uuid REFERENCES scenarios(id) ON DELETE CASCADE;
                 CREATE INDEX proposals_scenario_idx ON proposals (scenario_id, created_at)
                   WHERE scenario_id IS NOT NULL;
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind
                   CHECK (kind IN ({KINDS}, 'scenario_merge'));
                 ALTER TABLE proposals DROP CONSTRAINT proposals_status;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_status
                   CHECK (status IN ({STATUSES}, 'draft'));"
            ))
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "DELETE FROM proposals WHERE scenario_id IS NOT NULL OR kind = 'scenario_merge';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_status;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_status CHECK (status IN ({STATUSES}));
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN ({KINDS}));
                 ALTER TABLE proposals DROP COLUMN scenario_id;
                 DROP TABLE scenarios;"
            ))
            .await
            .map(drop)
    }
}
