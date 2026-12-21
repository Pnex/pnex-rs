//! `SeaORM` Entity (hand-written on the generated shape).
//! Ontology core (docs/architecture/ontology.md D176–D191).

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

/// Pack installed in an org (D190).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "packs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub org_id: i64,
    pub key: String,
    pub version: String,
    /// The objects of its types keep every state (D914).
    pub history: bool,
    /// Property keys the pack wrote at its last install, `type:<key>` or
    /// `link:<key>` → keys (D368); `None` before the first such install.
    pub shipped_properties: Option<Json>,
    /// The pack as imported from YAML; `None` for a pack the server ships,
    /// read from the binary.
    pub definition: Option<Json>,
    pub installed_by: Option<i64>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::organizations::Entity",
        from = "Column::OrgId",
        to = "super::organizations::Column::Id",
        on_update = "Cascade",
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
