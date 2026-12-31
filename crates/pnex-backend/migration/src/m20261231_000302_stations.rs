//! Stations (stations.md D1615-D1629): a permanent pod with a graphic app, its owner, and
//! the hash of the token its relay connects with.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE stations (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   -- Only the owner opens the view (D1617): the station goes with the person.
                   owner_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                   name text NOT NULL,
                   flavor text NOT NULL,
                   token_hash text NOT NULL UNIQUE,
                   last_seen_at timestamptz,
                   created_at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE INDEX stations_org ON stations (org_id, created_at);",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE stations;")
            .await?;
        Ok(())
    }
}
