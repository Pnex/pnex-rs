//! Who decides a proposal and by when (proposals.md D1063): an assignee, a due date,
//! an expiry, an escalation, and the `expired` status.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE proposals
                   ADD COLUMN assignee_kind text,
                   ADD COLUMN assignee_ref  text,
                   ADD COLUMN due_at        timestamptz,
                   ADD COLUMN expires_at    timestamptz,
                   ADD COLUMN remind_at     timestamptz,
                   ADD COLUMN reminded_at   timestamptz,
                   ADD COLUMN escalate_kind text,
                   ADD COLUMN escalate_ref  text,
                   ADD COLUMN escalated_at  timestamptz,
                   ADD CONSTRAINT proposals_assignee CHECK
                     ((assignee_kind IS NULL) = (assignee_ref IS NULL)
                      AND (assignee_kind IS NULL OR assignee_kind IN ('user', 'team', 'role'))),
                   ADD CONSTRAINT proposals_escalate CHECK
                     ((escalate_kind IS NULL) = (escalate_ref IS NULL)
                      AND (escalate_kind IS NULL OR escalate_kind IN ('user', 'team', 'role')));
                 ALTER TABLE proposals DROP CONSTRAINT proposals_status;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_status CHECK (status IN
                   ('proposed', 'accepted', 'rejected', 'superseded', 'expired'));
                 CREATE INDEX proposals_open_due ON proposals (due_at)
                   WHERE status = 'proposed' AND due_at IS NOT NULL;
                 CREATE INDEX proposals_open_expiry ON proposals (expires_at)
                   WHERE status = 'proposed' AND expires_at IS NOT NULL;
                 CREATE INDEX proposals_assignee_idx ON proposals (org_id, assignee_kind, assignee_ref)
                   WHERE status = 'proposed';",
            )
            .await?;
        Ok(())
    }

    // An expired proposal comes back as superseded: neither decided nor open.
    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "UPDATE proposals SET status = 'superseded' WHERE status = 'expired';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_status;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_status CHECK (status IN
                   ('proposed', 'accepted', 'rejected', 'superseded'));
                 DROP INDEX IF EXISTS proposals_open_due;
                 DROP INDEX IF EXISTS proposals_open_expiry;
                 DROP INDEX IF EXISTS proposals_assignee_idx;
                 ALTER TABLE proposals
                   DROP CONSTRAINT proposals_assignee,
                   DROP CONSTRAINT proposals_escalate,
                   DROP COLUMN assignee_kind, DROP COLUMN assignee_ref, DROP COLUMN due_at,
                   DROP COLUMN expires_at, DROP COLUMN escalate_kind, DROP COLUMN escalate_ref,
                   DROP COLUMN escalated_at, DROP COLUMN remind_at, DROP COLUMN reminded_at;",
            )
            .await?;
        Ok(())
    }
}
