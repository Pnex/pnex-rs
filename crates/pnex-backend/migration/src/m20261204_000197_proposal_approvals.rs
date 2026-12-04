//! Approval steps of a proposal (proposals.md D1064): `approval` holds the steps, in order;
//! each approval given is a dated row. The validation gate of internal agents (D563) moves
//! from `vals.gate` / `vals.gate_stage` to steps: `validator` = [agent], `chain` =
//! [agent, role member].

use sea_orm_migration::prelude::*;

const UP: &str = r#"
ALTER TABLE proposals ADD COLUMN approval jsonb;

CREATE TABLE proposal_approvals (
    id bigserial PRIMARY KEY,
    proposal_id uuid NOT NULL REFERENCES proposals(id) ON DELETE CASCADE,
    step int NOT NULL,
    user_id bigint REFERENCES users(id) ON DELETE SET NULL,
    agent_id uuid,
    reason text,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (user_id IS NULL OR agent_id IS NULL)
);
CREATE UNIQUE INDEX proposal_approvals_user_idx ON proposal_approvals (proposal_id, user_id)
    WHERE user_id IS NOT NULL;
CREATE UNIQUE INDEX proposal_approvals_agent_idx ON proposal_approvals (proposal_id, agent_id)
    WHERE agent_id IS NOT NULL;

-- Open requests still with their validator become steps.
UPDATE proposals SET approval = CASE vals->>'gate'
        WHEN 'chain' THEN jsonb_build_array(
            jsonb_build_object('who', jsonb_build_object('kind', 'agent', 'ref', vals->'validator'->>'agent_id'), 'count', 1),
            jsonb_build_object('who', jsonb_build_object('kind', 'role', 'ref', 'member'), 'count', 1))
        ELSE jsonb_build_array(
            jsonb_build_object('who', jsonb_build_object('kind', 'agent', 'ref', vals->'validator'->>'agent_id'), 'count', 1))
    END
WHERE kind = 'tool_call' AND status = 'proposed' AND vals->>'gate_stage' = 'validator'
  AND vals->'validator' ? 'agent_id';

UPDATE proposals SET vals = vals - 'gate' - 'gate_stage'
WHERE kind = 'tool_call' AND (vals ? 'gate' OR vals ? 'gate_stage');
"#;

const DOWN: &str = r#"
DROP TABLE IF EXISTS proposal_approvals;
ALTER TABLE proposals DROP COLUMN IF EXISTS approval;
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
