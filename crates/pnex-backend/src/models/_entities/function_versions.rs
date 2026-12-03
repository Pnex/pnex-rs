//! `SeaORM` Entity — append-only version of a function (code + interface
//! extracted from the directives). `_entities/flow_versions.rs` pattern + denormalized
//! org_id (media_versions pattern).

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "function_versions")]
pub struct Model {
    pub created_at: DateTimeWithTimeZone,
    /// D184 source of the version (D1066).
    #[sea_orm(column_type = "Text")]
    pub source_ref: String,
    pub ai_generated: bool,
    #[sea_orm(column_type = "Text", nullable)]
    pub ai_model: Option<String>,
    pub approved_by: Option<i64>,
    pub approved_at: Option<DateTimeWithTimeZone>,
    pub updated_at: DateTimeWithTimeZone,
    #[sea_orm(primary_key)]
    pub id: i64,
    #[sea_orm(unique_key = "uniq_function_versions_function_number")]
    pub function_id: i64,
    /// Denormalized for direct scoping (media_versions pattern).
    pub org_id: i64,
    #[sea_orm(unique_key = "uniq_function_versions_function_number")]
    pub version_number: i64,
    #[sea_orm(column_type = "Text")]
    pub code: String,
    /// Declared interface (serialized `pnex_core::FunctionInput[]`).
    #[sea_orm(column_type = "JsonBinary")]
    pub inputs: Json,
    /// Declared interface (serialized `pnex_core::FunctionOutput[]`).
    #[sea_orm(column_type = "JsonBinary")]
    pub outputs: Json,
    #[sea_orm(column_type = "Text", nullable)]
    pub note: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::functions::Entity",
        from = "Column::FunctionId",
        to = "super::functions::Column::Id",
        on_update = "Cascade",
        on_delete = "Cascade"
    )]
    Functions,
    #[sea_orm(
        belongs_to = "super::organizations::Entity",
        from = "Column::OrgId",
        to = "super::organizations::Column::Id",
        on_update = "Cascade",
        on_delete = "Cascade"
    )]
    Organizations,
}

impl Related<super::functions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Functions.def()
    }
}

impl Related<super::organizations::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Organizations.def()
    }
}
