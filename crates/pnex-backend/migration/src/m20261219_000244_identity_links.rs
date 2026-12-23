//! Reading the records of one entity follows `same_as` links only (ontology-identity.md D1404): without
//! these indexes, each record reads all of its links to find them.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE INDEX resource_edges_same_source ON resource_edges
                   (source_object_id, target_object_id) WHERE relation = 'same_as';
                 CREATE INDEX resource_edges_same_target ON resource_edges
                   (target_object_id, source_object_id) WHERE relation = 'same_as';",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP INDEX resource_edges_same_source;
                 DROP INDEX resource_edges_same_target;",
            )
            .await?;
        Ok(())
    }
}
