//! Trino connectors (connectors.md D1634).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const KINDS: &str =
    "'postgres', 'rest', 'webhook', 'mysql', 'git', 's3', 'syslog', 'sqlserver', 'clickhouse', 'mongodb'";

async fn allow(m: &SchemaManager<'_>, kinds: &str) -> Result<(), DbErr> {
    m.get_connection()
        .execute_unprepared(&format!(
            "ALTER TABLE connectors DROP CONSTRAINT connectors_kind_check;
             ALTER TABLE connectors ADD CONSTRAINT connectors_kind_check
               CHECK (kind IN ({kinds}));"
        ))
        .await?;
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        allow(m, &format!("{KINDS}, 'trino'")).await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DELETE FROM connectors WHERE kind = 'trino';")
            .await?;
        allow(m, KINDS).await
    }
}
