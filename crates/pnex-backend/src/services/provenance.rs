//! Provenance of a version (ontology.md D1066): who wrote it, the AI mark and
//! the review, read from the five version columns.

use pnex_core::provenance::Provenance;
use sea_orm::{DbErr, QueryResult};

/// The provenance of a sea-orm version model (any model with the five
/// D1066 columns).
#[macro_export]
macro_rules! version_provenance {
    ($m:expr) => {
        pnex_core::provenance::Provenance {
            source_ref: $m.source_ref.clone(),
            ai_generated: $m.ai_generated,
            ai_model: $m.ai_model.clone(),
            approved_by: $m.approved_by,
            approved_at: $m.approved_at.map(|t| t.to_rfc3339()),
        }
    };
}

/// The provenance of a raw row that selects the five D1066 columns.
pub fn from_row(row: &QueryResult) -> Result<Provenance, DbErr> {
    Ok(Provenance {
        source_ref: row.try_get("", "source_ref")?,
        ai_generated: row.try_get("", "ai_generated")?,
        ai_model: row.try_get("", "ai_model")?,
        approved_by: row.try_get("", "approved_by")?,
        approved_at: row
            .try_get::<Option<chrono::DateTime<chrono::FixedOffset>>>("", "approved_at")?
            .map(|t| t.to_rfc3339()),
    })
}

/// The five D1066 columns, for a raw `SELECT`.
pub const COLUMNS: &str = "source_ref, ai_generated, ai_model, approved_by, approved_at";

/// Review instant to store with a new version: a write accepted by a person
/// (D367, D563) is reviewed when it is written.
pub fn approved_at(p: &Provenance) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    p.approved_by.map(|_| chrono::Utc::now().fixed_offset())
}

/// The values of [`COLUMNS`], in that order, for a raw `INSERT`.
pub fn values(p: &Provenance) -> [sea_orm::Value; 5] {
    [
        p.source_ref.clone().into(),
        p.ai_generated.into(),
        p.ai_model.clone().into(),
        p.approved_by.into(),
        approved_at(p).into(),
    ]
}
