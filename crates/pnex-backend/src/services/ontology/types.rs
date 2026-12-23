//! Org object types (D176): create, append-only versions with optimistic
//! concurrency (`expected_version` → 409), delete when unused.

use pnex_core::ontology::api::{ObjectTypeInput, ObjectTypeVersionView, ObjectTypeView};
use pnex_core::ontology::conversion::Conversion;
use pnex_core::ontology::schema::{performer_lifted, Performer};
use pnex_core::ontology::{ObjectTypeDef, PropertyDef};
use sea_orm::sea_query::Expr;
use sea_orm::TransactionSession;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set, TransactionTrait,
};
use uuid::Uuid;

use super::{schema, OntologyError, OrgSchema, Result};
use crate::models::_entities::{object_type_versions, object_types, objects};

/// Live object count per type key within `rules` (D1442), one grouped query.
async fn counts<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    rules: &[super::redact::RowRule],
) -> std::result::Result<std::collections::HashMap<String, i64>, sea_orm::DbErr> {
    let mut values: Vec<sea_orm::Value> = vec![org_id.into()];
    let within = match rules {
        [] => "TRUE".to_string(),
        _ => super::row_policies::within(rules, "objects", |v| {
            values.push(v);
            format!("${}", values.len())
        }),
    };
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            format!(
                "SELECT type_key, count(*)::bigint AS n FROM objects \
                 WHERE org_id = $1 AND valid_to IS NULL AND {within} GROUP BY type_key"
            ),
            values,
        ))
        .await?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            Some((
                r.try_get::<String>("", "type_key").ok()?,
                r.try_get::<i64>("", "n").ok()?,
            ))
        })
        .collect())
}

/// Live objects of one type.
pub(super) async fn live(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<i64> {
    Ok(counts(db, org_id, &[]).await?.remove(key).unwrap_or(0))
}

pub async fn list<C: ConnectionTrait>(db: &C, org_id: i64) -> Result<Vec<ObjectTypeView>> {
    list_for(db, org_id, &[]).await
}

/// [`list`], each type counting only the objects within `rules`.
pub async fn list_for<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    rules: &[super::redact::RowRule],
) -> Result<Vec<ObjectTypeView>> {
    let s = schema(db, org_id).await?;
    let n = counts(db, org_id, rules).await?;
    let mut locks = super::type_plan::locks(db, org_id).await?;
    Ok(s.types
        .into_iter()
        .map(|(def, version, pack_key)| ObjectTypeView {
            object_count: n.get(&def.key).copied().unwrap_or(0),
            lock: locks.remove(&def.key),
            def,
            version,
            pack_key,
        })
        .collect())
}

pub async fn get(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<ObjectTypeView> {
    list(db, org_id)
        .await?
        .into_iter()
        .find(|t| t.def.key == key)
        .ok_or(OntologyError::NotFound)
}

async fn find_row<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
) -> Result<object_types::Model> {
    object_types::Entity::find()
        .filter(object_types::Column::OrgId.eq(org_id))
        .filter(object_types::Column::Key.eq(key))
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)
}

/// D302: a property made unique on a populated type must not already be
/// shared by two live objects (the first values are returned).
async fn check_new_unique<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    old: Option<&ObjectTypeDef>,
    new: &ObjectTypeDef,
) -> Result<()> {
    // Already held when the old key was as strict: unique on fewer parts.
    let was_unique = |n: &pnex_core::ontology::PropertyDef| {
        old.is_some_and(|o| {
            o.properties.iter().any(|p| {
                p.key == n.key
                    && p.unique
                    && p.unique_with.iter().all(|k| n.unique_with.contains(k))
            })
        })
    };
    for p in new.properties.iter().filter(|p| p.unique && !was_unique(p)) {
        // A key of several properties reads all its parts (NULL if one is missing).
        let sql = match pnex_core::ontology::schema::natural_key_sql(p) {
            None => "SELECT properties ->> $3 AS v FROM objects \
                 WHERE org_id = $1 AND type_key = $2 AND valid_to IS NULL AND properties ? $3 \
                 GROUP BY 1 HAVING count(*) > 1 ORDER BY 1 LIMIT 5"
                .to_string(),
            Some(e) => format!(
                "SELECT {e} AS v FROM objects \
                 WHERE org_id = $1 AND type_key = $2 AND valid_to IS NULL AND properties ? $3 \
                   AND {e} IS NOT NULL \
                 GROUP BY 1 HAVING count(*) > 1 ORDER BY 1 LIMIT 5"
            ),
        };
        let rows = db
            .query_all_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                sql,
                [org_id.into(), new.key.clone().into(), p.key.clone().into()],
            ))
            .await?;
        let values: Vec<String> = rows
            .iter()
            .filter_map(|r| r.try_get::<String>("", "v").ok())
            .collect();
        if !values.is_empty() {
            return Err(OntologyError::UniqueDuplicates {
                property: p.key.clone(),
                values,
            });
        }
    }
    Ok(())
}

/// Validates a definition against the org schema (the type itself counts
/// as known, so a type may contain or reference itself).
fn check(s: &OrgSchema, def: &ObjectTypeDef) -> Result<()> {
    let known = |k: &str| k == def.key || s.knows(k);
    def.check(&known)?;
    // A role names one type of the org (D441).
    if let Some(role) = def.role.as_deref() {
        if s.type_key(role).is_some_and(|k| k != def.key) {
            return Err(super::invalid("role", pnex_core::err_codes::FIELD_UNIQUE));
        }
    }
    Ok(())
}

/// The definition alone, before a new version of a type is planned or written.
pub(super) fn check_input(s: &OrgSchema, system: bool, def: &ObjectTypeDef) -> Result<()> {
    match system {
        true => Ok(pnex_core::ontology::schema::check_defs(
            &def.properties,
            "properties",
            &|k| s.knows(k),
        )?),
        false => check(s, def),
    }
}

/// Creates an org type at version 1. `pack_key` marks a pack install.
pub async fn create<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    org_id: i64,
    prov: &pnex_core::provenance::Provenance,
    def: &ObjectTypeDef,
    pack_key: Option<&str>,
) -> Result<ObjectTypeView> {
    let s = schema(db, org_id).await?;
    if s.knows(&def.key) {
        return Err(OntologyError::KeyTaken);
    }
    // A type made by hand starts as a draft; a pack's is published (D1447).
    let mut def = def.clone();
    if pack_key.is_none() && def.lifecycle.is_active() {
        def.lifecycle = pnex_core::ontology::lifecycle::Lifecycle::Experimental;
    }
    let def = &def;
    check(&s, def)?;
    let txn = db.begin().await?;
    let row = object_types::ActiveModel {
        id: Set(Uuid::new_v4()),
        org_id: Set(org_id),
        key: Set(def.key.clone()),
        current_version: Set(1),
        pack_key: Set(pack_key.map(str::to_string)),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|e| match e.sql_err() {
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => OntologyError::KeyTaken,
        _ => e.into(),
    })?;
    insert_version(&txn, org_id, row.id, 1, def, prov).await?;
    txn.commit().await?;
    Ok(ObjectTypeView {
        def: def.clone(),
        version: 1,
        pack_key: row.pack_key,
        object_count: 0,
        lock: None,
    })
}

async fn insert_version<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    type_id: Uuid,
    version: i32,
    def: &ObjectTypeDef,
    prov: &pnex_core::provenance::Provenance,
) -> Result<()> {
    object_type_versions::ActiveModel {
        id: Set(Uuid::new_v4()),
        org_id: Set(org_id),
        object_type_id: Set(type_id),
        version: Set(version),
        definition: Set(serde_json::to_value(def).unwrap_or_default()),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(prov)),
        ..Default::default()
    }
    .insert(db)
    .await?;
    Ok(())
}

/// Before a write of `def` asked by `performer`: only a person changes who makes a
/// transition, or a machine would lift the rule, write, then put it back (D1411).
pub async fn check_performers<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    performer: Option<Performer>,
    def: &ObjectTypeDef,
) -> Result<()> {
    if performer == Some(Performer::Human) {
        return Ok(());
    }
    let s = schema(db, org_id).await?;
    let held = s.object_type(&def.key).map(|t| t.properties.as_slice());
    match performer_lifted(held.unwrap_or_default(), &def.properties) {
        None => Ok(()),
        Some((d, t, _)) => Err(OntologyError::TransitionPerformer {
            property: d.key.clone(),
            to: t.to.clone(),
            by: Performer::Human,
        }),
    }
}

/// In the transaction that wrote version `version` of the type: converts the stored
/// values, or refuses when one would become wrong (D1437).
async fn convert_values<C: ConnectionTrait>(
    txn: &C,
    org_id: i64,
    s: &OrgSchema,
    def: &ObjectTypeDef,
    version: i32,
    prov: &pnex_core::provenance::Provenance,
    conversions: &[Conversion],
) -> Result<()> {
    let old = s.object_type(&def.key);
    if let Some(old) = old {
        let write = Some((s, version, prov));
        let breaking =
            super::convert::objects_of(txn, org_id, old, def, conversions, write).await?;
        if !breaking.is_empty() {
            return Err(OntologyError::TypeBreaking { breaking });
        }
    }
    super::transition_rules::convert(txn, org_id, def, conversions).await?;
    // Converted values may meet: every unique property is checked again.
    let held = old.filter(|_| conversions.is_empty());
    check_new_unique(txn, org_id, held, def).await
}

/// Appends a version on top of `expected_version` (409 otherwise). A change that makes a
/// stored value wrong is refused without a conversion (D1437).
/// Only a pack says what a type implements (D1443): a definition written by hand keeps
/// what is stored.
pub fn check_by_hand(def: &ObjectTypeDef, old: Option<&ObjectTypeDef>) -> Result<()> {
    let stored = old.map(|o| &o.implements);
    match def.implements.is_empty() && stored.is_none_or(|s| s.is_empty())
        || stored == Some(&def.implements)
    {
        true => Ok(()),
        false => Err(super::invalid(
            "def.implements",
            pnex_core::err_codes::FIELD_INVALID,
        )),
    }
}

/// The update body of the type `key`, each `lifecycle` it leaves out taken from the stored
/// definition (D1447): a client that does not know the field publishes no draft.
pub async fn input_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
    mut raw: serde_json::Value,
) -> Result<ObjectTypeInput> {
    if let (Some(def), Some(old)) = (
        raw.get_mut("def"),
        schema(db, org_id).await?.object_type(key),
    ) {
        let props: Vec<_> = old
            .properties
            .iter()
            .map(|p| (p.key.clone(), p.lifecycle.clone()))
            .collect();
        pnex_core::ontology::lifecycle::keep_stored(def, &old.lifecycle, &props);
        // What the pack says it implements stays when the body leaves it out (D1443).
        if let (Some(o), false) = (def.as_object_mut(), old.implements.is_empty()) {
            o.entry("implements")
                .or_insert_with(|| serde_json::to_value(&old.implements).unwrap_or_default());
        }
    }
    let input: ObjectTypeInput = serde_json::from_value(raw)
        .map_err(|_| super::invalid("def", pnex_core::err_codes::FIELD_INVALID))?;
    check_by_hand(&input.def, schema(db, org_id).await?.object_type(key))?;
    Ok(input)
}

pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    prov: &pnex_core::provenance::Provenance,
    input: &ObjectTypeInput,
) -> Result<ObjectTypeView> {
    super::changes::deferred(update_held(db, org_id, key, prov, input, None)).await
}

/// The proposal a write answers: accepted in the same transaction.
pub struct Accepts<'a> {
    pub id: Uuid,
    pub actor: &'a super::Actor,
    pub reason: Option<String>,
    /// The conversions the person gave in place of the proposed ones.
    pub correction: Option<serde_json::Value>,
}

/// [`update`] asked by someone: the plan of the change says what it needs (D1510).
/// `person`: a person asks, not an agent nor an access key.
pub async fn change(
    db: &DatabaseConnection,
    org_id: i64,
    who: &super::type_plan::Reader<'_>,
    person: bool,
    key: &str,
    prov: &pnex_core::provenance::Provenance,
    input: &ObjectTypeInput,
    accepts: Option<Accepts<'_>>,
) -> Result<ObjectTypeView> {
    use pnex_core::ontology::type_plan::Effect;
    if input.expected_version.is_none() && !pnex_core::ontology::is_system_key(key) {
        return Err(super::invalid(
            "expected_version",
            pnex_core::err_codes::FIELD_REQUIRED,
        ));
    }
    let plan = super::type_plan::plan(db, org_id, who, key, input).await?;
    super::type_plan::check_lock(&plan, input)?;
    // After the lock: a locked type says so first.
    super::type_plan::check_life(db, org_id, key, input).await?;
    if !plan.unresolved.is_empty() {
        return Err(OntologyError::TypeBreaking {
            breaking: plan.unresolved,
        });
    }
    if plan.needs_person && !person {
        return Err(OntologyError::TypePerson);
    }
    match &input.plan {
        None if plan.effect != Effect::None => return Err(OntologyError::TypePlanRequired),
        Some(read) if *read != plan.fingerprint => return Err(OntologyError::TypePlanStale),
        _ => {}
    }
    // The plan was made on this version: another one meanwhile is refused.
    let input = ObjectTypeInput {
        expected_version: Some(plan.base_version),
        ..input.clone()
    };
    super::changes::deferred(update_held(db, org_id, key, prov, &input, accepts)).await
}

async fn accept<C: ConnectionTrait>(
    txn: &C,
    org_id: i64,
    key: &str,
    accepts: Option<Accepts<'_>>,
) -> Result<()> {
    let Some(a) = accepts else { return Ok(()) };
    super::proposals::accept_open(txn, org_id, a.actor, a.id, key, a.reason, a.correction).await
}

async fn update_held(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    prov: &pnex_core::provenance::Provenance,
    input: &ObjectTypeInput,
    accepts: Option<Accepts<'_>>,
) -> Result<ObjectTypeView> {
    let written = write_in(db, org_id, key, prov, input, accepts).await?;
    shown(db, org_id, key, &written).await?;
    get(db, org_id, key).await
}

/// After the commit of [`write_in`]: what a pack shows of the type follows the change.
pub(super) async fn shown(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    (def, owner, system): &(ObjectTypeDef, Option<String>, bool),
) -> Result<()> {
    let scope = format!("type:{key}");
    // A system type keeps its own look.
    let look = (!system).then_some(def);
    super::packs::record_display(
        db,
        org_id,
        &scope,
        owner.as_deref(),
        (&def.description, &def.descriptions),
        look,
        &def.properties,
    )
    .await
}

/// The stored part of a change: the new version and its converted values, committed on
/// `db` (a savepoint inside a transaction). Gives the definition shown, its pack and
/// whether it extends a system type.
pub(super) async fn write_in<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
    prov: &pnex_core::provenance::Provenance,
    input: &ObjectTypeInput,
    accepts: Option<Accepts<'_>>,
) -> Result<(ObjectTypeDef, Option<String>, bool)> {
    if input.def.key != key {
        return Err(super::invalid("key", pnex_core::err_codes::FIELD_INVALID));
    }
    let s = schema(db, org_id).await?;
    if let Some(sys) = s.object_type(key).filter(|t| t.system) {
        let def = extend_system(db, org_id, sys.clone(), &s, prov, input, accepts).await?;
        return Ok((def, None, true));
    }
    check(&s, &input.def)?;
    let Some(expected) = input.expected_version else {
        return Err(super::invalid(
            "expected_version",
            pnex_core::err_codes::FIELD_REQUIRED,
        ));
    };
    let txn = db.begin().await?;
    let row = find_row(&txn, org_id, key).await?;
    let next = expected + 1;
    let bumped = object_types::Entity::update_many()
        .col_expr(object_types::Column::CurrentVersion, Expr::value(next))
        .col_expr(
            object_types::Column::UpdatedAt,
            Expr::value(sea_orm::prelude::DateTimeWithTimeZone::from(
                chrono::Utc::now(),
            )),
        )
        .filter(object_types::Column::Id.eq(row.id))
        .filter(object_types::Column::CurrentVersion.eq(expected))
        .exec(&txn)
        .await?;
    if bumped.rows_affected != 1 {
        return Err(OntologyError::VersionConflict {
            current: row.current_version,
        });
    }
    insert_version(&txn, org_id, row.id, next, &input.def, prov).await?;
    convert_values(&txn, org_id, &s, &input.def, next, prov, &input.conversions).await?;
    accept(&txn, org_id, key, accepts).await?;
    txn.commit().await?;
    super::changes::flush();
    let owner = s
        .types
        .iter()
        .find(|(d, _, _)| d.key == key)
        .and_then(|(_, _, p)| p.clone());
    Ok((input.def.clone(), owner, false))
}

/// The properties of the system type `key` extended with `properties`: the built-in ones
/// stay, named among them or not.
pub(super) fn with_built_in(key: &str, properties: &[PropertyDef]) -> Vec<PropertyDef> {
    let mut whole = pnex_core::ontology::system_object_types()
        .into_iter()
        .find(|t| t.key == key)
        .map(|t| t.properties)
        .unwrap_or_default();
    for p in properties {
        if !whole.iter().any(|b| b.key == p.key) {
            whole.push(p.clone());
        }
    }
    whole
}

/// A system type gains org properties (D176): only `properties` is taken
/// from the input, the rest of the definition stays the system one. The
/// extension is stored as an org type row under the system key.
async fn extend_system<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    org_id: i64,
    mut def: ObjectTypeDef,
    s: &OrgSchema,
    prov: &pnex_core::provenance::Provenance,
    input: &ObjectTypeInput,
    accepts: Option<Accepts<'_>>,
) -> Result<ObjectTypeDef> {
    check_input(s, true, &input.def)?;
    def.properties = input.def.properties.clone();
    let mut whole = def.clone();
    whole.properties = with_built_in(&def.key, &def.properties);
    let expected = input.expected_version.unwrap_or(0);
    let txn = db.begin().await?;
    match find_row(&txn, org_id, &def.key).await {
        Err(OntologyError::NotFound) if expected == 0 => {
            let row = object_types::ActiveModel {
                id: Set(Uuid::new_v4()),
                org_id: Set(org_id),
                key: Set(def.key.clone()),
                current_version: Set(1),
                ..Default::default()
            }
            .insert(&txn)
            .await?;
            insert_version(&txn, org_id, row.id, 1, &def, prov).await?;
        }
        Err(OntologyError::NotFound) => return Err(OntologyError::VersionConflict { current: 0 }),
        Err(e) => return Err(e),
        Ok(row) => {
            let bumped = object_types::Entity::update_many()
                .col_expr(
                    object_types::Column::CurrentVersion,
                    Expr::value(expected + 1),
                )
                .filter(object_types::Column::Id.eq(row.id))
                .filter(object_types::Column::CurrentVersion.eq(expected))
                .exec(&txn)
                .await?;
            if bumped.rows_affected != 1 {
                return Err(OntologyError::VersionConflict {
                    current: row.current_version,
                });
            }
            insert_version(&txn, org_id, row.id, expected + 1, &def, prov).await?;
        }
    }
    let conversions = &input.conversions;
    convert_values(&txn, org_id, s, &whole, expected + 1, prov, conversions).await?;
    accept(&txn, org_id, &def.key, accepts).await?;
    txn.commit().await?;
    super::changes::flush();
    Ok(def)
}

pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
) -> Result<Vec<ObjectTypeVersionView>> {
    let row = find_row(db, org_id, key).await?;
    Ok(object_type_versions::Entity::find()
        .filter(object_type_versions::Column::ObjectTypeId.eq(row.id))
        .order_by_desc(object_type_versions::Column::Version)
        .all(db)
        .await?
        .into_iter()
        .filter_map(|v| {
            Some(ObjectTypeVersionView {
                version: v.version,
                provenance: crate::version_provenance!(v),
                def: serde_json::from_value(v.definition).ok()?,
                created_at: v.created_at.to_rfc3339(),
            })
        })
        .collect())
}

/// Is `key` named by another org type (ref, containment) or a link type?
fn referenced(s: &OrgSchema, key: &str) -> bool {
    use pnex_core::ontology::{PropertyKind, TypeSet};
    let names =
        |set: &Option<TypeSet>| matches!(set, Some(TypeSet::Only(k)) if k.iter().any(|k| k == key));
    s.org_types().iter().filter(|t| t.key != key).any(|t| {
        names(&t.may_contain)
            || names(&t.may_be_contained_in)
            || t.properties
                .iter()
                .any(|p| matches!(&p.kind, PropertyKind::Ref { to_type } if to_type == key))
    }) || s
        .org_links()
        .iter()
        .any(|l| names(&Some(l.from_types.clone())) || names(&Some(l.to_types.clone())))
}

/// Deletes an org type without live objects (archived ones go with it).
pub async fn delete(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<()> {
    if pnex_core::ontology::is_system_key(key) {
        return Err(OntologyError::SystemReadOnly);
    }
    let row = find_row(db, org_id, key).await?;
    if let Some(reason) = row.lock_reason {
        return Err(OntologyError::TypeLocked {
            types: vec![pnex_core::ontology::type_plan::LockedType {
                type_key: row.key,
                reason,
            }],
        });
    }
    let s = schema(db, org_id).await?;
    let live = objects::Entity::find()
        .filter(objects::Column::OrgId.eq(org_id))
        .filter(objects::Column::TypeKey.eq(key))
        .filter(objects::Column::ValidTo.is_null())
        .one(db)
        .await?;
    if live.is_some() || referenced(&s, key) {
        return Err(OntologyError::TypeInUse);
    }
    // Objects first: they say what to do before the lifecycle does (D1447).
    if s.object_type(key)
        .is_some_and(|d| !d.lifecycle.deletable(chrono::Utc::now().date_naive()))
    {
        return Err(OntologyError::StillActive {
            kind: "type",
            key: key.to_string(),
        });
    }
    let txn = db.begin().await?;
    // Archived objects of the type and their links leave with it.
    txn.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        "DELETE FROM resource_edges WHERE org_id = $1 AND (source_kind = $2 OR target_kind = $2)",
        [org_id.into(), key.into()],
    ))
    .await?;
    for t in ["resource_labels", "resource_containments"] {
        let col = if t == "resource_labels" {
            "resource_kind"
        } else {
            "child_kind"
        };
        txn.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            // Labels of the type's objects are under `object:<key>` (SEC-97).
            format!("DELETE FROM {t} WHERE org_id = $1 AND {col} IN ($2, $3)"),
            [
                org_id.into(),
                key.into(),
                pnex_core::ontology::object_label_kind(key).into(),
            ],
        ))
        .await?;
    }
    objects::Entity::delete_many()
        .filter(objects::Column::OrgId.eq(org_id))
        .filter(objects::Column::TypeKey.eq(key))
        .exec(&txn)
        .await?;
    object_types::Entity::delete_by_id(row.id)
        .exec(&txn)
        .await?;
    txn.commit().await?;
    Ok(())
}

/// Gives a type over to another pack (`hands_over`, web-presence.md D363):
/// same key, same objects, a new owner.
pub async fn set_pack(
    db: &sea_orm::DatabaseConnection,
    org_id: i64,
    key: &str,
    pack_key: &str,
) -> Result<()> {
    object_types::Entity::update_many()
        .col_expr(object_types::Column::PackKey, Expr::value(pack_key))
        .filter(object_types::Column::OrgId.eq(org_id))
        .filter(object_types::Column::Key.eq(key))
        .exec(db)
        .await?;
    Ok(())
}
