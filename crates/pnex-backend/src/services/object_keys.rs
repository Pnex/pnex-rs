//! Stable key of the objects whose name is free text (api.md D1350): unique in
//! the org, given at creation, never changed. Without one, the trigger of
//! migration 000237 makes it from the name.

use pnex_core::named_query::name_ok;
use sea_orm::{ActiveValue, ConnectionTrait, DatabaseBackend, DbErr, Statement};

pub enum KeyRefusal {
    Invalid,
    Taken,
}

/// The column of an insert: left to the trigger when no key is given.
pub fn value(key: Option<&str>) -> ActiveValue<String> {
    key.map_or(ActiveValue::NotSet, |k| ActiveValue::Set(k.to_string()))
}

/// Why this key cannot be given to a new row of `table`.
pub async fn refusal<C: ConnectionTrait>(
    db: &C,
    table: &'static str,
    org_id: i64,
    key: Option<&str>,
) -> Result<Option<KeyRefusal>, DbErr> {
    let Some(key) = key else {
        return Ok(None);
    };
    if !name_ok(key) {
        return Ok(Some(KeyRefusal::Invalid));
    }
    // shortcut: two creations of one key at the same instant, the index refuses
    // the second with a 500; map its error if that ever shows.
    let taken = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!("SELECT 1 AS one FROM {table} WHERE org_id = $1 AND key = $2"),
            [org_id.into(), key.into()],
        ))
        .await?;
    Ok(taken.map(|_| KeyRefusal::Taken))
}
