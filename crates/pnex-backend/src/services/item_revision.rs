//! Revision of an item without a version number (api.md D1569): a digest of what its
//! update can change. A read gives it, the update sends it back as `expected_revision`.
//! A change that a machine makes to another column does not alter it.

use loco_rs::prelude::*;
use sea_orm::{DatabaseBackend, DatabaseTransaction, Statement, TransactionTrait};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, SemaphorePermit};

use crate::controllers::{coded_error, db_error};
use pnex_core::err_codes;

/// Every holder keeps one connection of the pool while its update takes others: a few
/// at a time, or the holders would wait for each other.
static HOLDERS: Semaphore = Semaphore::const_new(2);

/// Digest of the values an update can change.
pub fn of(values: &impl serde::Serialize) -> String {
    let bytes = serde_json::to_vec(values).unwrap_or_default();
    hex::encode(&Sha256::digest(bytes)[..8])
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Expected {
    /// `revision` of the item as it was read. 409 `item-version-conflict` when someone
    /// changed it since: read it again.
    #[param(required = true, nullable = false)]
    #[serde(default)]
    expected_revision: Option<String>,
}

impl Expected {
    /// Holds the item until the answer: two updates of it never overlap. Read the item
    /// after this call, then `check` its revision.
    pub async fn hold(self, db: &DatabaseConnection, item: &str) -> Result<Held> {
        let Some(expected) = self.expected_revision.filter(|r| !r.is_empty()) else {
            return Err(coded_error(
                axum::http::StatusCode::BAD_REQUEST,
                err_codes::ITEM_REVISION_REQUIRED,
                "`expected_revision` is required: the `revision` of the item as it was read.",
                None,
            ));
        };
        let permit = HOLDERS
            .acquire()
            .await
            .map_err(|_| Error::InternalServerError)?;
        let lock = db.begin().await.map_err(db_error)?;
        lock.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))",
            [format!("item-revision:{item}").into()],
        ))
        .await
        .map_err(db_error)?;
        Ok(Held {
            expected,
            _lock: lock,
            _permit: permit,
        })
    }
}

/// The item is held; dropped with the handler.
pub struct Held {
    expected: String,
    _lock: DatabaseTransaction,
    _permit: SemaphorePermit<'static>,
}

impl Held {
    pub fn check(&self, current: &str) -> Result<()> {
        if self.expected == current {
            return Ok(());
        }
        Err(coded_error(
            axum::http::StatusCode::CONFLICT,
            err_codes::ITEM_VERSION_CONFLICT,
            "Someone changed this item since it was read. Read it again before writing.",
            None,
        ))
    }
}
