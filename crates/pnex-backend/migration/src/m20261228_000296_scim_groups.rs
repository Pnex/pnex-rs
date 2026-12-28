//! Groups of the directory of an org and the role each gives (iam.md D1577): a person
//! writes the role of a group, up to admin, and the directory only moves people between
//! groups.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE directory_groups (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   display_name text NOT NULL,
                   external_id text,
                   role text CHECK (role IN ('viewer', 'member', 'admin')),
                   role_by bigint REFERENCES users(id) ON DELETE SET NULL,
                   created_at timestamptz NOT NULL DEFAULT now(),
                   updated_at timestamptz NOT NULL DEFAULT now(),
                   UNIQUE (org_id, display_name)
                 );
                 CREATE TABLE directory_group_members (
                   group_id uuid NOT NULL REFERENCES directory_groups(id) ON DELETE CASCADE,
                   user_id uuid NOT NULL REFERENCES directory_users(id) ON DELETE CASCADE,
                   PRIMARY KEY (group_id, user_id)
                 );
                 CREATE INDEX directory_group_members_user ON directory_group_members (user_id);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE directory_group_members; DROP TABLE directory_groups;")
            .await?;
        Ok(())
    }
}
