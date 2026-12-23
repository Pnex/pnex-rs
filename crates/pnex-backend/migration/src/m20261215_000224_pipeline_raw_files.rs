//! Raw files of the pipelines (large-volume.md D1297, D1309): the bytes of a
//! source in the object store, as a run of parts. The rows let a collection
//! cut by a failure or a restart go on from the last part kept.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "CREATE TABLE pipeline_raw_objects (
                   id uuid PRIMARY KEY,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   pipeline text NOT NULL,
                   url text NOT NULL,
                   -- Strong ETag or date of the source, sent back as If-Range.
                   -- NULL: the collection cannot go on after a cut.
                   validator text,
                   part_bytes bigint NOT NULL,
                   state text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'done')),
                   -- Who collects it, until its beat stops.
                   holder uuid,
                   beat_at timestamptz NOT NULL DEFAULT now(),
                   created_at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE INDEX pipeline_raw_objects_open
                   ON pipeline_raw_objects (org_id, pipeline, url) WHERE state = 'open';
                 CREATE INDEX pipeline_raw_objects_beat ON pipeline_raw_objects (beat_at);
                 CREATE TABLE pipeline_raw_parts (
                   object_id uuid NOT NULL REFERENCES pipeline_raw_objects(id) ON DELETE CASCADE,
                   n integer NOT NULL,
                   bytes bigint NOT NULL,
                   sha256 text NOT NULL,
                   PRIMARY KEY (object_id, n)
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE pipeline_raw_parts; DROP TABLE pipeline_raw_objects;")
            .await?;
        Ok(())
    }
}
