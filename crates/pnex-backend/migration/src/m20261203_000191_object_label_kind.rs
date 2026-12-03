//! Labels of an object outside the native tables move under the kind
//! `object:<type>` (security.md SEC-97): an org type `rule` no longer
//! shares the kind of the label-only `rules` table. A label row moves only
//! when its id is an object of that type in the same org.

use sea_orm_migration::prelude::*;

/// Native kinds keep their key (`pnex_core::resources::KINDS`).
const NATIVE: &str =
    "'device', 'media_asset', 'dashboard', 'tour', 'map_pin', 'flow', 'doc', 'folder'";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(&format!(
                "ALTER TABLE resource_labels ALTER COLUMN resource_kind TYPE varchar(80);
                 UPDATE resource_labels l SET resource_kind = 'object:' || l.resource_kind
                 FROM objects o
                 WHERE o.org_id = l.org_id AND o.type_key = l.resource_kind
                   AND o.native_id = l.resource_id AND l.resource_kind NOT IN ({NATIVE});"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "UPDATE resource_labels SET resource_kind = substr(resource_kind, 8)
                 WHERE resource_kind LIKE 'object:%';",
            )
            .await?;
        Ok(())
    }
}
