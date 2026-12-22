//! A run of an exposed flow waits for a person, then resumes or fails, and tells its
//! caller (business-automation.md §3.6, D1424, D1425).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                r#"
ALTER TABLE flow_runs
    ADD COLUMN proposal_id uuid,
    ADD COLUMN callback_url text,
    ADD COLUMN callback_sent text,
    ADD COLUMN callback_attempts integer NOT NULL DEFAULT 0,
    ADD COLUMN callback_next_at timestamptz;
ALTER TABLE flows ADD COLUMN callback_secret_id uuid REFERENCES org_secrets(id) ON DELETE SET NULL;
CREATE INDEX flow_runs_waiting ON flow_runs (proposal_id) WHERE status = 'waiting_human';
CREATE INDEX flow_runs_callbacks ON flow_runs (callback_next_at)
    WHERE callback_url IS NOT NULL AND callback_sent IS DISTINCT FROM status;

-- Whatever path decides the proposal a run waits for, the run resumes or fails in the
-- same transaction: an accepted one gives the flow its call again, with the decision.
CREATE FUNCTION pnex_flow_runs_decided(ids uuid[]) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO flow_events (org_id, kind, payload)
    SELECT r.org_id, 'api_call', jsonb_build_object(
        'run_id', r.id::text, 'flow_id', r.flow_id, 'node_id', r.node_id, 'input', r.input,
        'decision', jsonb_build_object('proposal_id', p.id::text, 'status', p.status,
                                       'reason', p.reason))
    FROM flow_runs r JOIN proposals p ON p.id = r.proposal_id
    WHERE r.status = 'waiting_human' AND r.proposal_id = ANY(ids) AND p.status = 'accepted';
    UPDATE flow_runs r SET
        status = CASE WHEN p.status = 'accepted' THEN 'running' ELSE 'failed' END,
        error = CASE WHEN p.status = 'accepted' THEN NULL ELSE 'proposal ' || p.status END,
        finished_at = CASE WHEN p.status = 'accepted' THEN NULL ELSE now() END
    FROM proposals p
    WHERE p.id = r.proposal_id AND r.status = 'waiting_human' AND r.proposal_id = ANY(ids)
      AND p.status <> 'proposed';
END $$;
CREATE FUNCTION pnex_proposals_decided() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pnex_flow_runs_decided(ARRAY(SELECT id FROM new_rows WHERE status <> 'proposed'));
    RETURN NULL;
END $$;
CREATE TRIGGER trg_proposals_flow_runs AFTER UPDATE ON proposals
    REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION pnex_proposals_decided();
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TRIGGER trg_proposals_flow_runs ON proposals; \
                 DROP FUNCTION pnex_proposals_decided(); \
                 DROP FUNCTION pnex_flow_runs_decided(uuid[]); \
                 ALTER TABLE flows DROP COLUMN callback_secret_id; \
                 ALTER TABLE flow_runs DROP COLUMN proposal_id, DROP COLUMN callback_url, \
                   DROP COLUMN callback_sent, DROP COLUMN callback_attempts, \
                   DROP COLUMN callback_next_at;",
            )
            .await?;
        Ok(())
    }
}
