//! The changed keys of the ontology feed (D1069) leave out `property_marks`: it is the
//! engine's own record of who wrote each property (proposals.md D1136), never a change
//! an outbox consumer reads.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

fn changed_keys(skipped: &str) -> String {
    format!(
        "CREATE OR REPLACE FUNCTION pnex_changed_keys(o jsonb, n jsonb) RETURNS text[] LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce(array_agg(DISTINCT k ORDER BY k), '{{}}') FROM (
        SELECT k FROM jsonb_object_keys(
            (o - 'properties' - 'updated_at' - 'version'{skipped}) || (n - 'properties' - 'updated_at' - 'version'{skipped})
        ) k WHERE o -> k IS DISTINCT FROM n -> k
        UNION ALL
        SELECT k FROM jsonb_object_keys(
            coalesce(o -> 'properties', '{{}}') || coalesce(n -> 'properties', '{{}}')
        ) k WHERE o -> 'properties' -> k IS DISTINCT FROM n -> 'properties' -> k
    ) s
$$"
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&changed_keys(" - 'property_marks'"))
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&changed_keys(""))
            .await?;
        Ok(())
    }
}
