//! The directory of an org (iam.md §17, D1573–D1577): its SCIM token, who decides on the
//! people it adds, and the people it sent. A person it adds joins the org once accepted,
//! at once when they already have an account, else at their first sign-in.

use sea_orm_migration::prelude::*;

const KINDS: &str = "'object_create', 'object_update', 'link_create', 'link_update', \
    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark', \
    'instruction_version', 'outpost_read', 'manifest_apply', 'detection_rule_update', \
    'detection_exception', 'action_run', 'type_change', 'scenario_merge', 'branch_change', \
    'flow_write'";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "CREATE TABLE iam_directories (
                   org_id bigint PRIMARY KEY REFERENCES organizations(id) ON DELETE CASCADE,
                   token_hash text UNIQUE,
                   automatic boolean NOT NULL DEFAULT false,
                   token_at timestamptz,
                   updated_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   updated_at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE TABLE directory_users (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   user_name text NOT NULL CHECK (user_name = lower(user_name)),
                   external_id text,
                   display_name text NOT NULL DEFAULT '',
                   active boolean NOT NULL DEFAULT true,
                   status text NOT NULL DEFAULT 'proposed',
                   proposal_id uuid REFERENCES proposals(id) ON DELETE SET NULL,
                   user_id bigint REFERENCES users(id) ON DELETE SET NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   updated_at timestamptz NOT NULL DEFAULT now(),
                   UNIQUE (org_id, user_name),
                   CONSTRAINT directory_users_status
                     CHECK (status IN ('proposed', 'granted', 'rejected'))
                 );
                 CREATE INDEX directory_users_waiting ON directory_users (user_name)
                   WHERE status = 'granted' AND active AND user_id IS NULL;
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind
                   CHECK (kind IN ({KINDS}, 'member_add'));"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "DROP TABLE directory_users;
                 DROP TABLE iam_directories;
                 DELETE FROM proposals WHERE kind = 'member_add';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN ({KINDS}));"
            ))
            .await?;
        Ok(())
    }
}
