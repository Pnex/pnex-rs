//! Whether the LLM of the organization may see the rows an outpost read
//! (it-operations.md D1337, Q-IT7): closed until an admin opens it.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE outposts ADD COLUMN llm_rows boolean NOT NULL DEFAULT false;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("ALTER TABLE outposts DROP COLUMN llm_rows;")
            .await?;
        Ok(())
    }
}
