//! Tables become native ontology objects (catalog.md D1189): an identity row in `objects`,
//! kept by the triggers of `m20261011_000002_ontology`. An access team may name the
//! organizational unit it stands for (catalog.md D1190).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE datasets ADD COLUMN object_id uuid REFERENCES objects(id);
                 INSERT INTO objects (org_id, type_key, title, native_id, valid_from, created_at)
                     SELECT org_id, 'dataset', left(name, 255), id::text, created_at, created_at
                     FROM datasets;
                 UPDATE datasets t SET object_id = o.id FROM objects o
                     WHERE o.org_id = t.org_id AND o.type_key = 'dataset' AND o.native_id = t.id::text;
                 CREATE UNIQUE INDEX uniq_datasets_object_id ON datasets (object_id);
                 CREATE TRIGGER trg_datasets_object BEFORE INSERT OR UPDATE OF name ON datasets
                     FOR EACH ROW EXECUTE FUNCTION pnex_object_identity('dataset', 'name');
                 CREATE TRIGGER trg_datasets_object_close AFTER DELETE ON datasets
                     FOR EACH ROW EXECUTE FUNCTION pnex_object_close();
                 ALTER TABLE iam_teams ADD COLUMN unit_id uuid
                     REFERENCES objects(id) ON DELETE SET NULL;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE iam_teams DROP COLUMN unit_id;
                 DROP TRIGGER trg_datasets_object ON datasets;
                 DROP TRIGGER trg_datasets_object_close ON datasets;
                 DELETE FROM resource_edges WHERE source_kind = 'dataset' OR target_kind = 'dataset';
                 ALTER TABLE datasets DROP COLUMN object_id;
                 DELETE FROM objects WHERE type_key = 'dataset';",
            )
            .await?;
        Ok(())
    }
}
