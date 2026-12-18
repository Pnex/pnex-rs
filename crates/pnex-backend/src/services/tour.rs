//! Tour writes (Studio) — the **single** entry point for tour versions:
//! the HTTP controller (`controllers/tours.rs`) goes through here, never a
//! direct write (`services/flow.rs` pattern).
//!
//! Semantics: append-only (save = new version), optimistic concurrency
//! (`expected_version_number` ≠ latest → 409). Validation has two
//! stages: pure structural (`pnex_core::validate_tour_doc`) then **in the
//! database** — each referenced asset must exist in the org with the
//! required kind (`panorama` for scenes, any image — `floorplan` or
//! `photo` — for plans: any image displays as a plan).

use pnex_core::{TourDoc, TourViolation};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect, Set,
    TransactionTrait,
};
use uuid::Uuid;

use crate::models::_entities::{media_assets, tour_versions, tours};

/// Tour write errors — the controller maps them to HTTP
/// (400 field/violations, 409 conflict, 500).
#[derive(Debug)]
pub enum TourWriteError {
    /// Empty name after trim.
    NameRequired,
    /// Name > 200 characters.
    NameTooLong,
    /// `validate_tour_doc` not satisfied (structural).
    Doc(Vec<TourViolation>),
    /// Referenced asset missing from the org (or non-UUID id).
    UnknownAsset { id: String },
    /// Referenced asset with a kind outside the list (`expected`: allowed kinds).
    BadAssetKind {
        id: String,
        expected: &'static [&'static str],
    },
    /// Optimistic concurrency lost.
    Conflict { expected: i64, current: i64 },
    /// Database failure.
    Db,
}

/// Common validation (name + structural document) before any write.
fn validate_tour_write(name: &str, doc: &TourDoc) -> Result<(), TourWriteError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(TourWriteError::NameRequired);
    }
    if name.chars().count() > 200 {
        return Err(TourWriteError::NameTooLong);
    }
    let violations = pnex_core::validate_tour_doc(doc);
    if !violations.is_empty() {
        return Err(TourWriteError::Doc(violations));
    }
    Ok(())
}

/// Allowed kinds per usage — a floor plan displays whatever its image kind
/// (`floorplan` or `photo`: any image will do), a scene requires a
/// panorama (equirectangular rendering).
const KINDS_PLAN: &[&str] = &["floorplan", "photo"];
const KINDS_SCENE: &[&str] = &["panorama"];

/// **Database** validation: each referenced `media_asset_id` (plans and
/// scenes) must exist in the org with an allowed kind — **per usage**: the
/// same asset cited as plan AND as scene is rejected (no kinds list can
/// satisfy both). Single bulk query (no N+1).
async fn validate_doc_assets(
    db: &DatabaseConnection,
    org_id: i64,
    doc: &TourDoc,
) -> Result<(), TourWriteError> {
    // Usages in document order (plans first, then scenes) —
    // the error reports the first faulty usage.
    let mut usages: Vec<(Uuid, &'static [&'static str])> = Vec::new();
    for f in &doc.floors {
        if let Some(plan) = &f.plan {
            match Uuid::parse_str(&plan.media_asset_id) {
                Ok(id) => usages.push((id, KINDS_PLAN)),
                Err(_) => {
                    return Err(TourWriteError::UnknownAsset {
                        id: plan.media_asset_id.clone(),
                    })
                }
            }
        }
    }
    for s in &doc.scenes {
        match Uuid::parse_str(&s.media_asset_id) {
            Ok(id) => usages.push((id, KINDS_SCENE)),
            Err(_) => {
                return Err(TourWriteError::UnknownAsset {
                    id: s.media_asset_id.clone(),
                })
            }
        }
    }
    if usages.is_empty() {
        return Ok(());
    }

    let ids: Vec<Uuid> = {
        let mut ids: Vec<Uuid> = usages.iter().map(|(id, _)| *id).collect();
        ids.sort();
        ids.dedup();
        ids
    };
    let rows = media_assets::Entity::find()
        .filter(media_assets::Column::OrgId.eq(org_id))
        .filter(media_assets::Column::Id.is_in(ids))
        .all(db)
        .await
        .map_err(|_| TourWriteError::Db)?;
    let kinds: std::collections::HashMap<Uuid, String> =
        rows.into_iter().map(|a| (a.id, a.kind)).collect();

    for (id, want) in &usages {
        match kinds.get(id) {
            None => return Err(TourWriteError::UnknownAsset { id: id.to_string() }),
            Some(kind) if !want.contains(&kind.as_str()) => {
                return Err(TourWriteError::BadAssetKind {
                    id: id.to_string(),
                    expected: want,
                })
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Number of the latest version of a tour (0 if none — should not
/// happen: creation always sets v1).
pub async fn latest_version_number<C: sea_orm::ConnectionTrait>(
    db: &C,
    tour_id: Uuid,
) -> Result<i64, TourWriteError> {
    Ok(tour_versions::Entity::find()
        .filter(tour_versions::Column::TourId.eq(tour_id))
        .select_only()
        .column_as(tour_versions::Column::VersionNumber.max(), "latest")
        .into_tuple::<Option<i64>>()
        .one(db)
        .await
        .map_err(|_| TourWriteError::Db)?
        .flatten()
        .unwrap_or(0))
}

/// Creates a tour **and its version 1** (one transaction) — minimal document
/// (one "RDC" floor, no scene). No publication effect.
pub async fn create_tour(
    db: &DatabaseConnection,
    org_id: i64,
    key: Option<&str>,
    name: &str,
    description: Option<String>,
    prov: &pnex_core::provenance::Provenance,
    note: Option<String>,
) -> Result<(tours::Model, i64), TourWriteError> {
    validate_tour_write(name, &TourDoc::minimal())?;
    let txn = db.begin().await.map_err(|_| TourWriteError::Db)?;
    let tour = tours::ActiveModel {
        id: Set(Uuid::new_v4()),
        org_id: Set(org_id),
        name: Set(name.trim().to_string()),
        key: super::object_keys::value(key),
        description: Set(description),
        mode: Set("panorama".to_string()),
        share_token: Set(None),
        published_version_id: Set(None),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|_| TourWriteError::Db)?;
    tour_versions::ActiveModel {
        id: Set(Uuid::new_v4()),
        tour_id: Set(tour.id),
        version_number: Set(1),
        doc: Set(serde_json::to_value(TourDoc::minimal()).map_err(|_| TourWriteError::Db)?),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(prov)),
        note: Set(note),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|_| TourWriteError::Db)?;
    txn.commit().await.map_err(|_| TourWriteError::Db)?;
    tracing::info!(
        tour_id = tour.id.to_string().as_str(),
        org_id,
        "tour created (v1)"
    );
    Ok((tour, 1))
}

/// Saves a **new version** (append-only) with optimistic concurrency:
/// `expected_version_number` must be the current version
/// (the latest — the flows' `append_version` pattern).
#[allow(clippy::too_many_arguments)]
pub async fn append_tour_version(
    db: &DatabaseConnection,
    tour: &tours::Model,
    expected_version_number: i64,
    doc: &TourDoc,
    new_name: Option<String>,
    prov: &pnex_core::provenance::Provenance,
    note: Option<String>,
) -> Result<(tours::Model, i64), TourWriteError> {
    let name_for_validation = new_name.as_deref().unwrap_or(&tour.name);
    validate_tour_write(name_for_validation, doc)?;
    validate_doc_assets(db, tour.org_id, doc).await?;
    let txn = db.begin().await.map_err(|_| TourWriteError::Db)?;
    // Serialize concurrent saves of this tour: a no-op UPDATE takes the
    // parent row lock (Postgres), so the latest version read below is the
    // committed one and two saves can never both pass the optimistic check
    // (the loser gets a 409, never a 500 on the version unique index).
    let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
    tours::Entity::update_many()
        .col_expr(
            tours::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now),
        )
        .filter(tours::Column::Id.eq(tour.id))
        .exec(&txn)
        .await
        .map_err(|_| TourWriteError::Db)?;
    let latest = latest_version_number(&txn, tour.id).await?;
    if expected_version_number != latest {
        return Err(TourWriteError::Conflict {
            expected: expected_version_number,
            current: latest,
        });
    }
    let mut active: tours::ActiveModel = tour.clone().into();
    if let Some(name) = new_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        active.name = Set(name.to_string());
    }
    let tour = active.update(&txn).await.map_err(|_| TourWriteError::Db)?;
    let new_version = tour_versions::ActiveModel {
        id: Set(Uuid::new_v4()),
        tour_id: Set(tour.id),
        version_number: Set(latest + 1),
        doc: Set(serde_json::to_value(doc).map_err(|_| TourWriteError::Db)?),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(prov)),
        note: Set(note),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|e| {
        if crate::services::db_lock::is_unique_violation(&e) {
            TourWriteError::Conflict {
                expected: expected_version_number,
                current: latest + 1,
            }
        } else {
            TourWriteError::Db
        }
    })?;
    txn.commit().await.map_err(|_| TourWriteError::Db)?;
    tracing::info!(
        tour_id = tour.id.to_string().as_str(),
        version = new_version.version_number,
        "tour saved (new version)"
    );
    Ok((tour, new_version.version_number))
}
