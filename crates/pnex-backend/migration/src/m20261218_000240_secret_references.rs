//! A column that names a vault secret never outlives it (D114). The wipe of D1105 left
//! references to deleted secrets: the object read as "secret set", then failed at use.

use sea_orm_migration::prelude::*;

const REFERENCES: [(&str, &str); 10] = [
    ("llm_providers", "secret_id"),
    ("wifi_credentials", "secret_id"),
    ("media_streams", "secret_id"),
    ("geo_providers", "secret_id"),
    ("browser_endpoints", "secret_id"),
    ("web_search_providers", "secret_id"),
    ("mailboxes", "secret_id"),
    ("connectors", "secret_id"),
    ("image_registries", "read_secret_id"),
    ("image_registries", "write_secret_id"),
];

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for (table, column) in REFERENCES {
            m.get_connection()
                .execute_unprepared(&format!(
                    "UPDATE {table} t SET {column} = NULL WHERE {column} IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM org_secrets s WHERE s.id = t.{column});
                     ALTER TABLE {table} ADD CONSTRAINT fk_{table}_{column}
                       FOREIGN KEY ({column}) REFERENCES org_secrets(id) ON DELETE SET NULL;"
                ))
                .await?;
        }
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for (table, column) in REFERENCES {
            m.get_connection()
                .execute_unprepared(&format!(
                    "ALTER TABLE {table} DROP CONSTRAINT fk_{table}_{column};"
                ))
                .await?;
        }
        Ok(())
    }
}
