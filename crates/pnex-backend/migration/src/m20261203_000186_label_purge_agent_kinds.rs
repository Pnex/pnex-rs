//! Labels on six more label-only kinds (D218): pipelines, agent skills,
//! agents, environments, applications and rules. Deleting a row drops its
//! labels, with the trigger function of `m20261015_000022_label_purge`.

use sea_orm_migration::prelude::*;

/// (table, label kind) — kinds of `pnex_core::resources::LABEL_ONLY_KINDS`.
const TABLES: [(&str, &str); 6] = [
    ("pipelines", "pipeline"),
    ("agent_skills", "agent_skill"),
    ("agents", "agent"),
    ("environments", "environment"),
    ("apps", "app"),
    ("rules", "rule"),
];

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        for (table, kind) in TABLES {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER trg_{table}_labels_purge AFTER DELETE ON {table} \
                 FOR EACH ROW EXECUTE FUNCTION pnex_labels_purge('{kind}');"
            ))
            .await?;
        }
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        let db = m.get_connection();
        for (table, _) in TABLES {
            db.execute_unprepared(&format!(
                "DROP TRIGGER IF EXISTS trg_{table}_labels_purge ON {table};"
            ))
            .await?;
        }
        Ok(())
    }
}
