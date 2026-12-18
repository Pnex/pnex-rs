//! Pages are searched by their text (doc-search.md) and kept linked to what they cite
//! (pages.md P6). `docs.indexed_at` is the `updated_at` of the content last read: a page is
//! due when they differ, whatever wrote it.

use sea_orm_migration::prelude::*;

const UP: &str = "
ALTER TABLE text_chunks ADD COLUMN doc_id uuid REFERENCES docs(id) ON DELETE CASCADE;
CREATE INDEX idx_text_chunks_doc ON text_chunks (doc_id, ord) WHERE doc_id IS NOT NULL;
ALTER TABLE docs ADD COLUMN indexed_at timestamptz;
CREATE INDEX idx_docs_index_due ON docs (updated_at) WHERE indexed_at IS DISTINCT FROM updated_at;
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
                "DELETE FROM text_chunks WHERE doc_id IS NOT NULL;
                 ALTER TABLE text_chunks DROP COLUMN doc_id;
                 DROP INDEX idx_docs_index_due;
                 ALTER TABLE docs DROP COLUMN indexed_at;",
            )
            .await?;
        Ok(())
    }
}
