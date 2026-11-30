//! A trading account is keyed by `platform` and `account_id` (pack
//! `trading_accounts` 2.0.0): the composite `<platform>:<id>` text is split
//! in `account_trades`, in the `trading_account` objects and in the payload
//! of entry-timing proposals.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                r#"ALTER TABLE account_trades RENAME COLUMN account_ref TO account_id;
                UPDATE account_trades SET account_id = substr(account_id, length(platform) + 2)
                  WHERE account_id LIKE platform || ':%';
                UPDATE objects SET properties = (properties - 'account_ref')
                    || jsonb_build_object('account_id', split_part(properties ->> 'account_ref', ':', 2))
                  WHERE type_key = 'trading_account' AND properties ? 'account_ref';
                UPDATE proposals SET vals = jsonb_set(vals, '{payload}', ((vals -> 'payload') - 'account_ref')
                    || jsonb_build_object(
                         'platform', split_part(vals #>> '{payload,account_ref}', ':', 1),
                         'account_id', split_part(vals #>> '{payload,account_ref}', ':', 2)))
                  WHERE vals ->> 'detector' = 'entry_timing@1' AND vals #> '{payload,account_ref}' IS NOT NULL;"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                r#"UPDATE account_trades SET account_id = platform || ':' || account_id;
                ALTER TABLE account_trades RENAME COLUMN account_id TO account_ref;
                UPDATE objects SET properties = (properties - 'account_id')
                    || jsonb_build_object('account_ref', (properties ->> 'platform') || ':' || (properties ->> 'account_id'))
                  WHERE type_key = 'trading_account' AND properties ? 'account_id';
                UPDATE proposals SET vals = jsonb_set(vals, '{payload}', ((vals -> 'payload') - 'platform' - 'account_id')
                    || jsonb_build_object('account_ref',
                         (vals #>> '{payload,platform}') || ':' || (vals #>> '{payload,account_id}')))
                  WHERE vals ->> 'detector' = 'entry_timing@1' AND vals #> '{payload,account_id}' IS NOT NULL;"#,
            )
            .await?;
        Ok(())
    }
}
