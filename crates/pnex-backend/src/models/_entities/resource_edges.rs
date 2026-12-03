//! `SeaORM` Entity — cross-cutting organization layer (D42).
//!
//! Many-to-many edges with `placement` (opaque to the engine, structured
//! per relation). Absorbs `viz_links` (D39 → D42). Pair uniqueness
//! `(org, relation, source, target)` in the DB; symmetric purge of both
//! ends via `purge_for`.

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "resource_edges")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub org_id: i64,
    pub relation: String,
    pub source_kind: String,
    pub source_id: String,
    pub target_kind: String,
    pub target_id: String,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub placement: Option<Json>,
    /// Link attributes, validated by the link type (D179).
    #[sea_orm(column_type = "JsonBinary")]
    pub attributes: Json,
    /// Validity: a closed link (`valid_to` set) is history, never deleted.
    pub valid_from: DateTimeWithTimeZone,
    pub valid_to: Option<DateTimeWithTimeZone>,
    /// Provenance (D184).
    pub source_ref: Option<String>,
    /// AI mark and review of the last write (D1066).
    pub ai_generated: bool,
    pub ai_model: Option<String>,
    pub approved_by: Option<i64>,
    /// Identities of both ends, resolved by a trigger on insert.
    pub source_object_id: Option<Uuid>,
    pub target_object_id: Option<Uuid>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::organizations::Entity",
        from = "Column::OrgId",
        to = "super::organizations::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Organizations,
}

impl Related<super::organizations::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Organizations.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
