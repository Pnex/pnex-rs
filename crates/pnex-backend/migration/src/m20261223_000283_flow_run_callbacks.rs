//! Each state of a run has its own callback tries (business-automation.md D1425): a caller
//! whose address was down while the run waited still hears how it ended.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                r#"
CREATE FUNCTION pnex_flow_run_new_state() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.callback_attempts := 0;
    NEW.callback_next_at := NULL;
    RETURN NEW;
END $$;
CREATE TRIGGER trg_flow_runs_new_state BEFORE UPDATE OF status ON flow_runs
    FOR EACH ROW WHEN (NEW.status IS DISTINCT FROM OLD.status)
    EXECUTE FUNCTION pnex_flow_run_new_state();
CREATE INDEX flow_runs_finished ON flow_runs (finished_at);
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP INDEX flow_runs_finished; \
                 DROP TRIGGER trg_flow_runs_new_state ON flow_runs; \
                 DROP FUNCTION pnex_flow_run_new_state();",
            )
            .await?;
        Ok(())
    }
}
