//! Outposts (it-operations.md D1018, D1029, D1325): one per environment, its client
//! certificates, and the named reads it plays. An action is claimed once and for all.

use sea_orm_migration::prelude::*;

const UP: &str = "
CREATE TABLE outposts (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  environment text NOT NULL,
  keep_rows_hours integer NOT NULL CHECK (keep_rows_hours BETWEEN 1 AND 720),
  code_hash text UNIQUE,
  code_expires_at timestamptz,
  policy_digest text,
  outpost_version text,
  last_seen_at timestamptz,
  revoked_at timestamptz,
  created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX outposts_environment ON outposts (org_id, environment)
  WHERE revoked_at IS NULL;
CREATE TABLE outpost_certificates (
  fingerprint_sha256 text PRIMARY KEY,
  outpost_id uuid NOT NULL REFERENCES outposts(id) ON DELETE CASCADE,
  not_after timestamptz NOT NULL,
  revoked_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX outpost_certificates_of ON outpost_certificates (outpost_id);
CREATE TABLE outpost_actions (
  id uuid PRIMARY KEY,
  org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  outpost_id uuid NOT NULL REFERENCES outposts(id) ON DELETE CASCADE,
  name text NOT NULL,
  version integer NOT NULL,
  params jsonb NOT NULL,
  requested_by text NOT NULL,
  case_id uuid NOT NULL,
  state text NOT NULL DEFAULT 'queued' CHECK (state IN
    ('queued', 'claimed', 'succeeded', 'refused', 'failed', 'expired', 'lost')),
  code text,
  rows jsonb,
  row_count integer,
  truncated boolean NOT NULL DEFAULT false,
  duration_ms bigint,
  expires_at timestamptz NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  finished_at timestamptz
);
CREATE INDEX outpost_actions_open ON outpost_actions (outpost_id, created_at)
  WHERE state IN ('queued', 'claimed');
CREATE INDEX outpost_actions_of ON outpost_actions (outpost_id, created_at DESC);
CREATE INDEX outpost_actions_rows ON outpost_actions (finished_at) WHERE rows IS NOT NULL;
CREATE INDEX outpost_actions_at ON outpost_actions (created_at);
";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TABLE outpost_actions; DROP TABLE outpost_certificates; DROP TABLE outposts;",
            )
            .await?;
        Ok(())
    }
}
