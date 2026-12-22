//! How a geo provider authenticates (geo-layers.md L33).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE geo_providers \
                   ADD COLUMN auth varchar(16) DEFAULT 'query' NOT NULL, \
                   ADD COLUMN username varchar(255) DEFAULT '' NOT NULL",
            )
            .await
            .map(drop)
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE geo_providers DROP COLUMN auth, DROP COLUMN username")
            .await
            .map(drop)
    }
}
