//! Saved arrangement of the case graph (cases.md K31): when the
//! team moves nodes for a clearer picture, the positions are kept for
//! everyone who opens the case; "Re-layout" clears them and the automatic
//! layout takes over again. Layout coordinates, never screen pixels.
//! The display choices of the Story view live in the same row (D1134):
//! a re-layout sends them back unchanged, so they outlive it.

use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::api::{CaseLayout, StoryLayout};
use pnex_core::ontology::schema::valid_key;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

use super::super::{invalid, Actor, Result};
use super::case_of;

/// Positions kept at most: the Sigma graph draws 2 000 nodes, expansions
/// included (graph.rs SIGMA_CAP).
const MAX_NODES: usize = 2_000;
/// Far beyond any layout: a position past it is a client bug, not a layout.
const MAX_COORD: f64 = 1.0e6;
/// Type keys hidden at most in the Story view: far beyond any schema.
const MAX_HIDDEN: usize = 200;

pub async fn layout(db: &DatabaseConnection, org_id: i64, case_id: Uuid) -> Result<CaseLayout> {
    case_of(db, org_id, case_id).await?;
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT positions, story FROM case_layouts WHERE org_id = $1 AND case_id = $2",
            [org_id.into(), case_id.into()],
        ))
        .await?;
    let column = |name: &str| {
        row.as_ref()
            .and_then(|r| r.try_get::<serde_json::Value>("", name).ok())
    };
    let positions: std::collections::BTreeMap<String, (f64, f64)> = column("positions")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let story: StoryLayout = column("story")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    Ok(CaseLayout {
        revision: crate::services::item_revision::of(&(&positions, &story)),
        positions,
        story,
    })
}

/// Bounds of the Story choices (cases.md D1134): ids and type keys as the
/// API writes them, no more entries than nodes a case draws.
fn check_story(story: &StoryLayout) -> Result<()> {
    let id_ok = |k: &str| !k.is_empty() && k.len() <= 64;
    if story.closed.len() > MAX_NODES || !story.closed.iter().all(|k| id_ok(k)) {
        return Err(invalid("story.closed", FIELD_INVALID));
    }
    if story.pins.len() > MAX_NODES || !story.pins.iter().all(|(k, v)| id_ok(k) && id_ok(v)) {
        return Err(invalid("story.pins", FIELD_INVALID));
    }
    if story.hidden.len() > MAX_HIDDEN || !story.hidden.iter().all(|k| valid_key(k)) {
        return Err(invalid("story.hidden", FIELD_INVALID));
    }
    Ok(())
}

/// Replaces the saved positions; none = back to the automatic layout.
pub async fn save_layout(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    case_id: Uuid,
    input: &CaseLayout,
) -> Result<CaseLayout> {
    case_of(db, org_id, case_id).await?;
    if input.positions.len() > MAX_NODES {
        return Err(invalid("positions", format!("max_items:{MAX_NODES}")));
    }
    let sane = |v: f64| v.is_finite() && v.abs() <= MAX_COORD;
    if input
        .positions
        .iter()
        .any(|(k, (x, y))| k.len() > 64 || !sane(*x) || !sane(*y))
    {
        return Err(invalid("positions", FIELD_INVALID));
    }
    check_story(&input.story)?;
    if input.positions.is_empty() && input.story == StoryLayout::default() {
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM case_layouts WHERE org_id = $1 AND case_id = $2",
            [org_id.into(), case_id.into()],
        ))
        .await?;
        return layout(db, org_id, case_id).await;
    }
    let json = serde_json::to_value(&input.positions).unwrap_or_default();
    let story = serde_json::to_value(&input.story).unwrap_or_default();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO case_layouts (case_id, org_id, positions, story, updated_by) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (case_id) DO UPDATE SET positions = $3, story = $4, updated_by = $5, updated_at = now()",
        [case_id.into(), org_id.into(), json.into(), story.into(), actor.user_id.into()],
    ))
    .await?;
    layout(db, org_id, case_id).await
}
