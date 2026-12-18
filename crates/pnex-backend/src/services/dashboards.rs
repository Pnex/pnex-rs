//! Dashboards service (SCADA studio, D24/D40/D41) — single write point
//! for versioned documents, modelled on `services/flow.rs`.
//!
//! **D24** lifecycle: save = new version = live — no separate publish
//! in V1. `current_version_number` (on the parent) points at the version
//! rendered live; restore (media pattern) **re-points** that pointer
//! without creating a version. Versions are append-only, never purged.
//!
//! No runtime to acknowledge here (unlike flows): "deploying" a
//! dashboard = changing the version viewers read — a simple pointer
//! swap in the database.

use loco_rs::prelude::*;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect, Set,
    TransactionTrait,
};

use crate::models::_entities::{dashboard_versions, dashboards};
use pnex_core::{DashboardLayout, VizViolation};

/// Dashboard write errors — the controller maps them to HTTP
/// (400 field/violations, 409 conflict, 500).
#[derive(Debug)]
pub enum DashboardWriteError {
    /// `validate_layout` not satisfied.
    Violations(Vec<VizViolation>),
    /// Name empty after trim.
    NameRequired,
    /// Name > 255 characters (varchar(255) column).
    NameTooLong,
    /// Optimistic concurrency lost.
    Conflict { expected: i64, current: i64 },
    /// Version targeted by a restore does not exist.
    VersionUnknown,
    /// Database failure.
    Db,
}

/// Shared validation (name + layout) before any write.
fn validate_dashboard_write(
    name: &str,
    layout: &DashboardLayout,
) -> Result<(), DashboardWriteError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DashboardWriteError::NameRequired);
    }
    if name.chars().count() > 255 {
        return Err(DashboardWriteError::NameTooLong);
    }
    let violations = pnex_core::validate_layout(layout);
    if !violations.is_empty() {
        return Err(DashboardWriteError::Violations(violations));
    }
    Ok(())
}

/// The aggregate sources of a dashboard: a query the org's schema knows, never
/// a set, which only a screen of an application has (viz.md
/// D583). Checked without masks: the reader's rights apply at each read.
async fn check_objects_sources(
    db: &DatabaseConnection,
    org_id: i64,
    layout: &DashboardLayout,
) -> Result<(), DashboardWriteError> {
    use crate::services::ontology::{aggregate, redact::Redaction, schema};
    let sources: Vec<_> = layout
        .widgets
        .iter()
        .flat_map(|w| {
            w.source
                .iter()
                .filter_map(move |s| Some((w, s.objects.as_ref()?)))
        })
        .collect();
    if sources.is_empty() {
        return Ok(());
    }
    let s = schema(db, org_id)
        .await
        .map_err(|_| DashboardWriteError::Db)?;
    let mut v = Vec::new();
    for (w, o) in sources {
        if let Some(t) = &o.transitions {
            if let Err(e) = crate::services::ontology::transitions::validate(&s, t) {
                v.push(VizViolation::new(
                    Some(&w.id),
                    "objects_invalid",
                    e.to_string(),
                ));
            }
            continue;
        }
        match &o.query {
            None => v.push(VizViolation::new(
                Some(&w.id),
                "objects_selection",
                "a dashboard reads a query, not an object set",
            )),
            Some(q) => {
                if let Err(e) = aggregate::validate(&s, &o.request(q.clone()), Redaction::NONE) {
                    v.push(VizViolation::new(
                        Some(&w.id),
                        "objects_invalid",
                        e.to_string(),
                    ));
                }
            }
        }
    }
    if v.is_empty() {
        Ok(())
    } else {
        Err(DashboardWriteError::Violations(v))
    }
}

/// A chart names filters the dashboard declares (viz.md D1186). A chart the org does not
/// have is left alone: its widget says so.
async fn check_chart_filters(
    db: &DatabaseConnection,
    org_id: i64,
    layout: &DashboardLayout,
) -> Result<(), DashboardWriteError> {
    let charts = crate::services::charts::of_layout(db, org_id, layout)
        .await
        .map_err(|_| DashboardWriteError::Db)?;
    let mut v = Vec::new();
    for w in &layout.widgets {
        let Some(doc) = w.options.chart.as_ref().and_then(|k| charts.get(k)) else {
            continue;
        };
        let source = doc.spec.data.source.as_ref();
        if layout.object_type.is_none() && source.is_some_and(|s| s.reads_object()) {
            v.push(VizViolation::new(
                Some(&w.id),
                "object_source_without_type",
                "the chart reads the object shown: the dashboard needs an object type",
            ));
        }
        let objects = source.and_then(|s| s.objects.as_ref());
        if objects.is_some_and(|o| o.object_set.is_some()) {
            v.push(VizViolation::new(
                Some(&w.id),
                "app_widget_outside_app",
                "the chart reads an object set: it exists only on a screen of an application",
            ));
        }
        for name in doc.spec.filters() {
            if !layout.filters.iter().any(|f| f.name == name) {
                v.push(VizViolation::new(
                    Some(&w.id),
                    "chart_filter_missing",
                    format!("the chart reads the filter \"{name}\", which the dashboard does not declare"),
                ));
            }
        }
    }
    if v.is_empty() {
        Ok(())
    } else {
        Err(DashboardWriteError::Violations(v))
    }
}

/// The widgets of an application read its object sets: they have no meaning
/// on a dashboard of the org (app-builder.md D506).
fn refuse_app_widgets(layout: &DashboardLayout) -> Result<(), DashboardWriteError> {
    let v: Vec<VizViolation> = layout
        .widgets
        .iter()
        .filter(|w| {
            pnex_core::APP_WIDGET_TYPES.contains(&w.widget_type.as_str())
                // A bar writing a variable needs an application to hold it (D726).
                || w.options.app.as_ref().is_some_and(|a| a.variable.is_some())
        })
        .map(|w| {
            VizViolation::new(
                Some(&w.id),
                "app_widget_outside_app",
                "this widget exists only on a screen of an application",
            )
        })
        .collect();
    if v.is_empty() {
        Ok(())
    } else {
        Err(DashboardWriteError::Violations(v))
    }
}

/// Deletes a dashboard with what hangs on it: its labels and links (D42),
/// the controls its widgets declared (D131), then its versions (FK CASCADE).
pub async fn purge(
    ctx: &loco_rs::app::AppContext,
    org_id: i64,
    id: uuid::Uuid,
) -> Result<(), sea_orm::DbErr> {
    crate::services::resources::purge_for(
        &ctx.db,
        org_id,
        pnex_core::resources::KIND_DASHBOARD,
        &id.to_string(),
    )
    .await?;
    let released = crate::services::surface_controls::release_surface(
        &ctx.db,
        org_id,
        pnex_core::ui_control::ORIGIN_DASHBOARD,
        id,
    )
    .await
    .map_err(|_| sea_orm::DbErr::Custom("controls not released".into()))?;
    crate::services::surface_controls::forget_deleted(ctx, org_id, &released).await;
    dashboards::Entity::delete_many()
        .filter(dashboards::Column::OrgId.eq(org_id))
        .filter(dashboards::Column::Id.eq(id))
        .exec(&ctx.db)
        .await?;
    Ok(())
}

/// D131: provisions the controls declared by the control widgets (inside
/// the save transaction) and returns the layout with every control widget
/// bound to its control — the version stored and returned to the editor.
async fn bind_surface_controls<C: sea_orm::ConnectionTrait>(
    db: &C,
    org_id: i64,
    dashboard_id: uuid::Uuid,
    layout: &DashboardLayout,
) -> Result<DashboardLayout, DashboardWriteError> {
    use crate::services::surface_controls::{sync_surface, DeclaredControl};
    use pnex_core::ui_control::{ControlKind, ControlRef, ORIGIN_DASHBOARD};
    let mut items: Vec<DeclaredControl> = layout
        .widgets
        .iter()
        .filter_map(|w| {
            let kind = ControlKind::ALL
                .into_iter()
                .find(|k| k.widget_type() == w.widget_type)?;
            Some(DeclaredControl {
                item_id: w.id.clone(),
                kind: Some(kind),
                label: w.title.clone(),
                current: w.options.control.as_ref().map(|c| c.control_id),
                spec: w.options.control_spec.clone(),
            })
        })
        .collect();
    // Home cards (D138): one control per active role, item `{widget}.{role}`.
    for w in &layout.widgets {
        let Some(home) = &w.options.home else {
            continue;
        };
        let title = if w.title.trim().is_empty() {
            w.id.as_str()
        } else {
            w.title.trim()
        };
        // Room = title of the mobile section holding the card.
        let room = layout
            .sections
            .iter()
            .find(|s| s.items.contains(&w.id))
            .map(|s| s.title.as_str())
            .unwrap_or_default();
        for r in home.active_roles() {
            items.push(DeclaredControl {
                item_id: pnex_core::home::role_item_id(&w.id, r.role),
                kind: Some(r.kind),
                label: pnex_core::home::role_control_label(room, title, r.role),
                current: home.control_of(r.role),
                spec: home.spec_of(r.role),
            });
        }
    }
    let outcome = sync_surface(db, org_id, ORIGIN_DASHBOARD, dashboard_id, &items, None)
        .await
        .map_err(|_| DashboardWriteError::Db)?;
    let mut bound = layout.clone();
    for w in &mut bound.widgets {
        if let Some(id) = outcome.bound.get(&w.id) {
            w.options.control = Some(ControlRef { control_id: *id });
        }
        let wid = w.id.clone();
        if let Some(home) = w.options.home.as_mut() {
            let active: Vec<&'static str> = home.active_roles().iter().map(|r| r.role).collect();
            home.controls
                .retain(|role, _| active.contains(&role.as_str()));
            for role in active {
                let item = pnex_core::home::role_item_id(&wid, role);
                if let Some(id) = outcome.bound.get(&item) {
                    home.controls
                        .insert(role.to_string(), ControlRef { control_id: *id });
                }
            }
        }
    }
    Ok(bound)
}

/// Creates a dashboard **and its version 1** (one transaction). The layout
/// may be absent (default canvas set by the front on the first
/// save).
#[allow(clippy::too_many_arguments)]
pub async fn create_dashboard(
    db: &DatabaseConnection,
    org_id: i64,
    key: Option<&str>,
    name: &str,
    description: Option<String>,
    layout: Option<&DashboardLayout>,
    prov: &pnex_core::provenance::Provenance,
) -> Result<(dashboards::Model, i64), DashboardWriteError> {
    let default_layout = DashboardLayout {
        canvas: pnex_core::CanvasSpec {
            width: 1600,
            height: 900,
            // None follows the UI theme (light or dark ground).
            background: None,
        },
        widgets: vec![],
        wires: vec![],
        ..Default::default()
    };
    let layout = layout.unwrap_or(&default_layout);
    validate_dashboard_write(name, layout)?;
    refuse_app_widgets(layout)?;
    check_objects_sources(db, org_id, layout).await?;
    check_chart_filters(db, org_id, layout).await?;
    insert_dashboard(db, org_id, key, name, description, layout, prov, None).await
}

/// A screen of an application as a pack ships it (app-builder.md D513): the
/// application checked what its widgets name.
pub async fn create_screen(
    db: &DatabaseConnection,
    org_id: i64,
    app_id: uuid::Uuid,
    name: &str,
    layout: &DashboardLayout,
    prov: &pnex_core::provenance::Provenance,
) -> Result<(dashboards::Model, i64), DashboardWriteError> {
    validate_dashboard_write(name, layout)?;
    insert_dashboard(db, org_id, None, name, None, layout, prov, Some(app_id)).await
}

#[allow(clippy::too_many_arguments)]
async fn insert_dashboard(
    db: &DatabaseConnection,
    org_id: i64,
    key: Option<&str>,
    name: &str,
    description: Option<String>,
    layout: &DashboardLayout,
    prov: &pnex_core::provenance::Provenance,
    app_id: Option<uuid::Uuid>,
) -> Result<(dashboards::Model, i64), DashboardWriteError> {
    let txn = db.begin().await.map_err(|_| DashboardWriteError::Db)?;
    let dashboard = dashboards::ActiveModel {
        name: Set(name.trim().to_string()),
        key: super::object_keys::value(key),
        description: Set(description),
        current_version_number: Set(1),
        org_id: Set(org_id),
        app_id: Set(app_id),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|_| DashboardWriteError::Db)?;
    let layout = bind_surface_controls(&txn, org_id, dashboard.id, layout).await?;
    dashboard_versions::ActiveModel {
        dashboard_id: Set(dashboard.id),
        version_number: Set(1),
        layout: Set(serde_json::to_value(&layout).map_err(|_| DashboardWriteError::Db)?),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(prov)),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|_| DashboardWriteError::Db)?;
    txn.commit().await.map_err(|_| DashboardWriteError::Db)?;
    tracing::info!(dashboard_id = %dashboard.id, org_id, "dashboard created (v1)");
    Ok((dashboard, 1))
}

/// Number of a dashboard's latest version (0 if none — must not
/// happen: creation always sets v1).
pub async fn latest_version_number<C: sea_orm::ConnectionTrait>(
    db: &C,
    dashboard_id: uuid::Uuid,
) -> Result<i64, DashboardWriteError> {
    Ok(dashboard_versions::Entity::find()
        .filter(dashboard_versions::Column::DashboardId.eq(dashboard_id))
        .select_only()
        .column_as(dashboard_versions::Column::VersionNumber.max(), "latest")
        .into_tuple::<Option<i64>>()
        .one(db)
        .await
        .map_err(|_| DashboardWriteError::Db)?
        .flatten()
        .unwrap_or(0))
}

/// Saves a **new version** (append-only) with optimistic
/// concurrency: `expected_version_number` must target the **current**
/// version (the live pointer — a restore moves it and must therefore
/// conflict). The new number = **latest + 1** (the unique index
/// `(dashboard_id, version_number)` requires it) then the pointer follows
/// (**save = live**, D24): viewers read it on the next poll.
pub async fn append_version(
    db: &DatabaseConnection,
    dashboard: &dashboards::Model,
    expected_version_number: i64,
    layout: &DashboardLayout,
    new_name: Option<String>,
    prov: &pnex_core::provenance::Provenance,
) -> Result<(dashboards::Model, i64), DashboardWriteError> {
    let name_for_validation = new_name.as_deref().unwrap_or(&dashboard.name);
    validate_dashboard_write(name_for_validation, layout)?;
    if expected_version_number != dashboard.current_version_number {
        return Err(DashboardWriteError::Conflict {
            expected: expected_version_number,
            current: dashboard.current_version_number,
        });
    }
    // D123: the format is chosen at creation and never changes (duplicate
    // the dashboard to switch).
    let current_format = dashboard_versions::Entity::find()
        .filter(dashboard_versions::Column::DashboardId.eq(dashboard.id))
        .filter(dashboard_versions::Column::VersionNumber.eq(dashboard.current_version_number))
        .one(db)
        .await
        .map_err(|_| DashboardWriteError::Db)?
        .and_then(|v| v.layout.get("format").cloned())
        .and_then(|f| serde_json::from_value::<pnex_core::DashboardFormat>(f).ok())
        .unwrap_or_default();
    if current_format != layout.format {
        return Err(DashboardWriteError::Violations(vec![
            pnex_core::VizViolation::new(
                None,
                "format_immutable",
                "the dashboard format is chosen at creation and never changes",
            ),
        ]));
    }
    match dashboard.app_id {
        None => {
            refuse_app_widgets(layout)?;
            check_objects_sources(db, dashboard.org_id, layout).await?;
            check_chart_filters(db, dashboard.org_id, layout).await?;
        }
        Some(app_id) => {
            let violations =
                crate::services::apps::check_screen_of(db, dashboard.org_id, app_id, layout)
                    .await
                    .map_err(|_| DashboardWriteError::Db)?;
            if !violations.is_empty() {
                return Err(DashboardWriteError::Violations(violations));
            }
        }
    }
    let txn = db.begin().await.map_err(|_| DashboardWriteError::Db)?;
    // The in-memory check above is only a fast path: a concurrent save or
    // restore (another pod) may have moved the pointer since the handler
    // read the row. The conditional UPDATE re-checks the LIVE pointer and
    // takes the row lock (Postgres) until commit, so the latest version
    // read below is the committed one and a restore is never overwritten.
    let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
    let claimed = dashboards::Entity::update_many()
        .col_expr(
            dashboards::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now),
        )
        .filter(dashboards::Column::Id.eq(dashboard.id))
        .filter(dashboards::Column::CurrentVersionNumber.eq(expected_version_number))
        .exec(&txn)
        .await
        .map_err(|_| DashboardWriteError::Db)?;
    if claimed.rows_affected == 0 {
        let current = dashboards::Entity::find_by_id(dashboard.id)
            .one(&txn)
            .await
            .map_err(|_| DashboardWriteError::Db)?
            .map(|d| d.current_version_number)
            .unwrap_or(0);
        return Err(DashboardWriteError::Conflict {
            expected: expected_version_number,
            current,
        });
    }
    let latest = latest_version_number(&txn, dashboard.id).await?;
    let layout = bind_surface_controls(&txn, dashboard.org_id, dashboard.id, layout).await?;
    let mut active: dashboards::ActiveModel = dashboard.clone().into();
    if let Some(name) = new_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        active.name = Set(name.to_string());
    }
    let dashboard = active
        .update(&txn)
        .await
        .map_err(|_| DashboardWriteError::Db)?;
    let new_version = dashboard_versions::ActiveModel {
        dashboard_id: Set(dashboard.id),
        version_number: Set(latest + 1),
        layout: Set(serde_json::to_value(&layout).map_err(|_| DashboardWriteError::Db)?),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(prov)),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|e| {
        if crate::services::db_lock::is_unique_violation(&e) {
            DashboardWriteError::Conflict {
                expected: expected_version_number,
                current: latest + 1,
            }
        } else {
            DashboardWriteError::Db
        }
    })?;
    let mut live: dashboards::ActiveModel = dashboard.clone().into();
    live.current_version_number = Set(new_version.version_number);
    let dashboard = live
        .update(&txn)
        .await
        .map_err(|_| DashboardWriteError::Db)?;
    txn.commit().await.map_err(|_| DashboardWriteError::Db)?;
    tracing::info!(
        dashboard_id = %dashboard.id,
        version = new_version.version_number,
        "dashboard saved (new live version)"
    );
    Ok((dashboard, new_version.version_number))
}

/// Restore (media pattern): **re-points** `current_version_number`
/// to an existing version — inserts nothing. The targeted version must
/// exist (404 otherwise).
pub async fn restore_version(
    db: &DatabaseConnection,
    dashboard: &dashboards::Model,
    version_number: i64,
) -> Result<dashboards::Model, DashboardWriteError> {
    let exists = dashboard_versions::Entity::find()
        .filter(dashboard_versions::Column::DashboardId.eq(dashboard.id))
        .filter(dashboard_versions::Column::VersionNumber.eq(version_number))
        .one(db)
        .await
        .map_err(|_| DashboardWriteError::Db)?
        .is_some();
    if !exists {
        return Err(DashboardWriteError::VersionUnknown);
    }
    let mut active: dashboards::ActiveModel = dashboard.clone().into();
    active.current_version_number = Set(version_number);
    let dashboard = active
        .update(db)
        .await
        .map_err(|_| DashboardWriteError::Db)?;
    tracing::info!(
        dashboard_id = %dashboard.id,
        version = version_number,
        "dashboard restored (pointer re-pointed)"
    );
    Ok(dashboard)
}
