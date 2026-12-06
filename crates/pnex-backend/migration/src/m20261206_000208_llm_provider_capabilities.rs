//! Capabilities of an LLM provider, declared by a person (D1107): image
//! input, context size, prices per million tokens. Empty = not declared.

use sea_orm_migration::prelude::*;

const UP: &str = r"ALTER TABLE llm_providers
    ADD COLUMN images boolean,
    ADD COLUMN context_tokens integer CHECK (context_tokens > 0),
    ADD COLUMN price_in_micros bigint CHECK (price_in_micros >= 0),
    ADD COLUMN price_out_micros bigint CHECK (price_out_micros >= 0),
    ADD COLUMN currency varchar(3),
    ADD CONSTRAINT llm_providers_price_currency CHECK (
        (price_in_micros IS NULL AND price_out_micros IS NULL) OR currency IS NOT NULL
    );";

const DOWN: &str = r"ALTER TABLE llm_providers
    DROP CONSTRAINT IF EXISTS llm_providers_price_currency,
    DROP COLUMN IF EXISTS images,
    DROP COLUMN IF EXISTS context_tokens,
    DROP COLUMN IF EXISTS price_in_micros,
    DROP COLUMN IF EXISTS price_out_micros,
    DROP COLUMN IF EXISTS currency;";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(UP).await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection().execute_unprepared(DOWN).await?;
        Ok(())
    }
}
