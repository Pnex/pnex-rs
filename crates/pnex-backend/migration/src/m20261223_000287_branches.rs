//! Branches (ontology-evolution.md D1449): definitions changed together, kept as the
//! `branch_change` proposals of the branch, each one decided, all merged at once. A scenario
//! may play over a branch.

use sea_orm_migration::prelude::*;

const KINDS: &str = "'object_create', 'object_update', 'link_create', 'link_update', \
    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark', \
    'instruction_version', 'outpost_read', 'manifest_apply', 'detection_rule_update', \
    'detection_exception', 'action_run', 'type_change', 'scenario_merge'";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "CREATE TABLE branches (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   name text NOT NULL,
                   status text NOT NULL DEFAULT 'open',
                   created_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   expires_at timestamptz NOT NULL,
                   CONSTRAINT branches_status CHECK
                     (status IN ('open', 'submitted', 'merged', 'discarded'))
                 );
                 CREATE INDEX branches_org_idx ON branches (org_id, created_at DESC);
                 ALTER TABLE proposals
                   ADD COLUMN branch_id uuid REFERENCES branches(id) ON DELETE CASCADE;
                 CREATE INDEX proposals_branch_idx ON proposals (branch_id, created_at)
                   WHERE branch_id IS NOT NULL;
                 ALTER TABLE scenarios
                   ADD COLUMN branch_id uuid REFERENCES branches(id) ON DELETE SET NULL;
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind
                   CHECK (kind IN ({KINDS}, 'branch_change'));"
            ))
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "DELETE FROM proposals WHERE branch_id IS NOT NULL OR kind = 'branch_change';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN ({KINDS}));
                 ALTER TABLE scenarios DROP COLUMN branch_id;
                 ALTER TABLE proposals DROP COLUMN branch_id;
                 DROP TABLE branches;"
            ))
            .await
            .map(drop)
    }
}
