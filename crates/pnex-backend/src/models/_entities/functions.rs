//! `SeaORM` Entity — function of the "Functions" registry (identity, no code).
//! "Hand-annotated codegen" style (`_entities/flows.rs` pattern).

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "functions")]
pub struct Model {
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
    #[sea_orm(primary_key)]
    pub id: i64,
    pub org_id: i64,
    pub name: String,
    pub key: String,
    /// `"js" | "starlark" | "luau"` — application-level VARCHAR (pnex_core::FunctionLanguage).
    pub language: String,
    pub description: Option<String>,
    pub current_version_id: Option<i64>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::function_versions::Entity",
        from = "Column::CurrentVersionId",
        to = "super::function_versions::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    FunctionVersions,
    #[sea_orm(
        belongs_to = "super::organizations::Entity",
        from = "Column::OrgId",
        to = "super::organizations::Column::Id",
        on_update = "Cascade",
        on_delete = "Cascade"
    )]
    Organizations,
}

impl Related<super::function_versions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::FunctionVersions.def()
    }
}

impl Related<super::organizations::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Organizations.def()
    }
}
