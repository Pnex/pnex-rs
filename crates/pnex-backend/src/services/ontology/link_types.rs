//! Org link types (D179): create, update on `expected_version`, delete
//! when no link of the type exists (open or closed: history is kept).

use pnex_core::ontology::api::{LinkTypeInput, LinkTypeView};
use pnex_core::ontology::LinkTypeDef;
use sea_orm::sea_query::Expr;
use sea_orm::TransactionSession;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    Set, TransactionTrait,
};
use uuid::Uuid;

use super::{schema, OntologyError, Result};
use crate::models::_entities::{link_types, resource_edges};

pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<LinkTypeView>> {
    Ok(schema(db, org_id)
        .await?
        .links
        .into_iter()
        .map(|(def, version, pack_key)| LinkTypeView {
            def,
            version,
            pack_key,
        })
        .collect())
}

/// A role names one link type of the org (D441).
fn role_free(s: &super::OrgSchema, def: &LinkTypeDef) -> Result<()> {
    match def.role.as_deref() {
        Some(role) if s.link_key(role).is_some_and(|k| k != def.key) => {
            Err(super::invalid("role", pnex_core::err_codes::FIELD_UNIQUE))
        }
        _ => Ok(()),
    }
}

pub async fn create<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    def: &LinkTypeDef,
    pack_key: Option<&str>,
) -> Result<LinkTypeView> {
    let s = schema(db, org_id).await?;
    if s.link_type(&def.key).is_some() {
        return Err(OntologyError::KeyTaken);
    }
    // A link type made by hand starts as a draft; a pack's is published (D1447).
    let mut def = def.clone();
    if pack_key.is_none() && def.lifecycle.is_active() {
        def.lifecycle = pnex_core::ontology::lifecycle::Lifecycle::Experimental;
    }
    let def = &def;
    def.check(&|k| s.knows(k) || s.is_interface(k))?;
    super::composed::check_path(def, |k| s.link_type(k).cloned())?;
    role_free(&s, def)?;
    link_types::ActiveModel {
        id: Set(Uuid::new_v4()),
        org_id: Set(org_id),
        key: Set(def.key.clone()),
        definition: Set(serde_json::to_value(def).unwrap_or_default()),
        version: Set(1),
        pack_key: Set(pack_key.map(str::to_string)),
        ..Default::default()
    }
    .insert(db)
    .await
    .map_err(|e| match e.sql_err() {
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => OntologyError::KeyTaken,
        _ => e.into(),
    })?;
    Ok(LinkTypeView {
        def: def.clone(),
        version: 1,
        pack_key: pack_key.map(str::to_string),
    })
}

async fn find_row<C: ConnectionTrait>(db: &C, org_id: i64, key: &str) -> Result<link_types::Model> {
    link_types::Entity::find()
        .filter(link_types::Column::OrgId.eq(org_id))
        .filter(link_types::Column::Key.eq(key))
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)
}

/// Writes the definition on top of `expected_version` (409 otherwise). A change that makes
/// an open link wrong is refused (D1437): its attributes take conversions, its ends and its
/// cardinality do not.
/// The update body of the link type `key`, a `lifecycle` left out taken from the stored one
/// (D1447).
pub async fn input_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
    mut raw: serde_json::Value,
) -> Result<LinkTypeInput> {
    if let (Some(def), Some(old)) = (raw.get_mut("def"), schema(db, org_id).await?.link_type(key)) {
        pnex_core::ontology::lifecycle::keep_stored(def, &old.lifecycle, &[]);
    }
    serde_json::from_value(raw)
        .map_err(|_| super::invalid("def", pnex_core::err_codes::FIELD_INVALID))
}

pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    source_ref: &str,
    input: &LinkTypeInput,
) -> Result<LinkTypeView> {
    super::changes::deferred(update_held(db, org_id, key, source_ref, input)).await
}

async fn update_held(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    source_ref: &str,
    input: &LinkTypeInput,
) -> Result<LinkTypeView> {
    let row = write_in(db, org_id, key, source_ref, input).await?;
    shown(db, org_id, key, input, row.pack_key.as_deref()).await?;
    Ok(LinkTypeView {
        def: input.def.clone(),
        version: row.version + 1,
        pack_key: row.pack_key,
    })
}

/// After the commit of [`write_in`]: what a pack shows of the link type follows the change.
pub(super) async fn shown(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    input: &LinkTypeInput,
    pack_key: Option<&str>,
) -> Result<()> {
    let scope = format!("link:{key}");
    super::packs::record_display(
        db,
        org_id,
        &scope,
        pack_key,
        (&input.def.description, &input.def.descriptions),
        None,
        &input.def.attributes,
    )
    .await
}

/// The stored part of a change, committed on `db` (a savepoint inside a transaction).
/// Gives the row as it was before.
pub(super) async fn write_in<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
    source_ref: &str,
    input: &LinkTypeInput,
) -> Result<link_types::Model> {
    if input.def.key != key {
        return Err(super::invalid("key", pnex_core::err_codes::FIELD_INVALID));
    }
    let s = schema(db, org_id).await?;
    if s.link_type(key).is_some_and(|l| l.system) {
        return Err(OntologyError::SystemReadOnly);
    }
    // A published link type never goes back to a draft (D1447).
    if s.link_type(key)
        .is_some_and(|l| !l.lifecycle.may_become(&input.def.lifecycle))
    {
        return Err(super::invalid(
            "def.lifecycle",
            pnex_core::err_codes::FIELD_INVALID,
        ));
    }
    input.def.check(&|k| s.knows(k) || s.is_interface(k))?;
    super::composed::check_path(&input.def, |k| s.link_type(k).cloned())?;
    role_free(&s, &input.def)?;
    let Some(expected) = input.expected_version else {
        return Err(super::invalid(
            "expected_version",
            pnex_core::err_codes::FIELD_REQUIRED,
        ));
    };
    let row = find_row(db, org_id, key).await?;
    let txn = db.begin().await?;
    let bumped = link_types::Entity::update_many()
        .col_expr(link_types::Column::Version, Expr::value(expected + 1))
        .col_expr(
            link_types::Column::Definition,
            Expr::value(serde_json::to_value(&input.def).unwrap_or_default()),
        )
        .col_expr(
            link_types::Column::UpdatedAt,
            Expr::value(sea_orm::prelude::DateTimeWithTimeZone::from(
                chrono::Utc::now(),
            )),
        )
        .filter(link_types::Column::Id.eq(row.id))
        .filter(link_types::Column::Version.eq(expected))
        .exec(&txn)
        .await?;
    if bumped.rows_affected != 1 {
        return Err(OntologyError::VersionConflict {
            current: row.version,
        });
    }
    if let Some(old) = s.link_type(key) {
        let (def, conversions) = (&input.def, &input.conversions);
        let write = Some(source_ref);
        let breaking = super::convert::links_of(&txn, org_id, old, def, conversions, write).await?;
        if !breaking.is_empty() {
            return Err(OntologyError::TypeBreaking { breaking });
        }
    }
    txn.commit().await?;
    super::changes::flush();
    Ok(row)
}

/// Moves a link type to another pack (a key handed over on upgrade).
pub async fn set_pack(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    pack_key: &str,
) -> Result<()> {
    link_types::Entity::update_many()
        .col_expr(link_types::Column::PackKey, Expr::value(pack_key))
        .filter(link_types::Column::OrgId.eq(org_id))
        .filter(link_types::Column::Key.eq(key))
        .exec(db)
        .await?;
    Ok(())
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<()> {
    if pnex_core::ontology::is_system_key(key) {
        return Err(OntologyError::SystemReadOnly);
    }
    let row = find_row(db, org_id, key).await?;
    let used = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::Relation.eq(key))
        .one(db)
        .await?;
    if used.is_some() {
        return Err(OntologyError::TypeInUse);
    }
    let def: LinkTypeDef =
        serde_json::from_value(row.definition.clone()).map_err(|_| OntologyError::NotFound)?;
    if !def.lifecycle.deletable(chrono::Utc::now().date_naive()) {
        return Err(OntologyError::StillActive {
            kind: "link_type",
            key: key.to_string(),
        });
    }
    link_types::Entity::delete_by_id(row.id).exec(db).await?;
    Ok(())
}
