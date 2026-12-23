//! The stored values of a type that changes (ontology-evolution.md D1437): counted when the new
//! definition refuses them, converted in the transaction that writes the definition.
//!
//! Only live objects and open links are read: an archived object or a closed link is
//! history and keeps the values it had.

use pnex_core::ontology::conversion::{BreakReason, Breaking, Conversion, Plan, Refusals};
use pnex_core::ontology::{LinkTypeDef, ObjectTypeDef, PropertyDef, PropertyKind, TypeSet};
use pnex_core::provenance::Provenance;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Statement,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::changes::{self, Change};
use super::{objects::view, OrgSchema, Result};
use crate::models::_entities::{objects, resource_edges};

const CHUNK: u64 = 2_000;

/// Definitions whose references must be checked again: their target changed.
fn new_refs<'a>(plan: &Plan<'a>, old: &[PropertyDef], conv: &[Conversion]) -> Vec<&'a PropertyDef> {
    plan.touched_defs()
        .filter(|d| matches!(d.kind, PropertyKind::Ref { .. }))
        .filter(|d| {
            !old.iter().any(|o| o.key == d.key && o.kind == d.kind)
                || conv
                    .iter()
                    .any(|c| c.property == d.key || c.to.as_ref() == Some(&d.key))
        })
        .collect()
}

/// Adds the documents whose reference names no live object of the expected type.
async fn check_refs<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    refs: &[&PropertyDef],
    docs: &[(String, Map<String, Value>)],
    refused: &mut Refusals,
) -> Result<()> {
    for d in refs {
        let PropertyKind::Ref { to_type } = &d.kind else {
            continue;
        };
        let named = |p: &Map<String, Value>| {
            let id = p.get(&d.key).and_then(Value::as_str)?;
            Uuid::parse_str(id).ok()
        };
        let ids: Vec<Uuid> = docs.iter().filter_map(|(_, p)| named(p)).collect();
        if ids.is_empty() {
            continue;
        }
        let live: std::collections::HashSet<Uuid> = objects::Entity::find()
            .select_only()
            .column(objects::Column::Id)
            .filter(objects::Column::OrgId.eq(org_id))
            .filter(objects::Column::TypeKey.eq(to_type.as_str()))
            .filter(objects::Column::ValidTo.is_null())
            .filter(objects::Column::Id.is_in(ids))
            .into_tuple()
            .all(db)
            .await?
            .into_iter()
            .collect();
        for (id, p) in docs {
            if named(p).is_some_and(|r| !live.contains(&r)) {
                refused.add(&d.key, BreakReason::Invalid, 1, id.clone());
            }
        }
    }
    Ok(())
}

/// Reads every live object of the type and returns what blocks the change. With `write`
/// (the schema, the new type version and its author), the converted objects are written
/// as long as nothing blocks: the caller rolls back when the answer is not empty.
// shortcut: the rows read are locked, not the type: an object created meanwhile by a writer
// holding the previous definition is checked at its next write, as before D1437.
pub(super) async fn objects_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    old: &ObjectTypeDef,
    new: &ObjectTypeDef,
    conversions: &[Conversion],
    write: Option<(&OrgSchema, i32, &Provenance)>,
) -> Result<Vec<Breaking>> {
    let plan = Plan::new(&old.properties, &new.properties, conversions)?;
    let mut refused = Refusals::default();
    if plan.is_noop() {
        return Ok(Vec::new());
    }
    let refs = new_refs(&plan, &old.properties, conversions);
    let recurs = [old, new]
        .iter()
        .any(|d| !super::recurrence::recurrence_keys(d).is_empty());
    let mut last = Uuid::nil();
    loop {
        let mut q = objects::Entity::find()
            .filter(objects::Column::OrgId.eq(org_id))
            .filter(objects::Column::TypeKey.eq(new.key.as_str()))
            .filter(objects::Column::ValidTo.is_null())
            .filter(objects::Column::ErasedAt.is_null())
            .filter(objects::Column::Id.gt(last))
            .order_by_asc(objects::Column::Id)
            .limit(CHUNK);
        if write.is_some() {
            q = q.lock_exclusive();
        }
        let rows = q.all(db).await?;
        let Some(end) = rows.last() else { break };
        last = end.id;
        let mut docs = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut props = row.properties.as_object().cloned().unwrap_or_default();
            for (key, reason) in plan.apply(&mut props) {
                refused.add(&key, reason, 1, row.id.to_string());
            }
            docs.push((row.id.to_string(), props));
        }
        check_refs(db, org_id, &refs, &docs, &mut refused).await?;
        let (Some((s, version, prov)), true) = (write, refused.is_empty()) else {
            continue;
        };
        let changed: Vec<(objects::Model, Map<String, Value>)> = rows
            .into_iter()
            .zip(docs)
            .filter(|(row, (_, props))| row.properties.as_object() != Some(props))
            .map(|(row, (_, props))| (row, props))
            .collect();
        if changed.is_empty() {
            continue;
        }
        write_objects(db, org_id, s, new, version, prov, changed, recurs).await?;
    }
    Ok(refused.into_vec())
}

/// Keeps the current state of these objects in their recorded states, and from then on every
/// state of them (migration 000250): the journal may drop a change (D184).
async fn record_states<C: ConnectionTrait>(db: &C, ids: Vec<Uuid>) -> Result<()> {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO object_versions (object_id, org_id, at, title, properties, source_ref, \
           ai_generated, ai_model, ai_instruction, approved_by) \
         SELECT o.id, o.org_id, o.updated_at, o.title, o.properties, \
           COALESCE(o.source_ref, 'unknown'), o.ai_generated, o.ai_model, o.ai_instruction, \
           o.approved_by \
         FROM objects o WHERE o.id = ANY($1) \
           AND NOT EXISTS (SELECT 1 FROM object_versions v WHERE v.object_id = o.id)",
        vec![ids.into()],
    ))
    .await?;
    Ok(())
}

/// [`record_states`] for one object about to be written; the instant of its current state.
pub(super) async fn keep_state<C: ConnectionTrait>(
    db: &C,
    id: Uuid,
) -> Result<sea_orm::prelude::DateTimeWithTimeZone> {
    record_states(db, vec![id]).await?;
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT max(at) AS at FROM object_versions WHERE object_id = $1",
            vec![id.into()],
        ))
        .await?
        .ok_or(super::OntologyError::NotFound)?;
    Ok(row.try_get("", "at")?)
}

#[allow(clippy::too_many_arguments)]
async fn write_objects<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    s: &OrgSchema,
    def: &ObjectTypeDef,
    version: i32,
    prov: &Provenance,
    changed: Vec<(objects::Model, Map<String, Value>)>,
    recurs: bool,
) -> Result<()> {
    let ids: Vec<Uuid> = changed.iter().map(|(r, _)| r.id).collect();
    record_states(db, ids).await?;
    let recs: Vec<Value> = changed
        .iter()
        .map(|(r, props)| json!({ "id": r.id, "properties": props }))
        .collect();
    let after: std::collections::HashMap<Uuid, objects::Model> = objects::Entity::find()
        .from_raw_sql(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE objects o SET properties = u.properties, type_version = $2, \
               source_ref = $3, ai_generated = $4, ai_model = $5, ai_instruction = NULL, \
               approved_by = $6, version = o.version + 1, updated_at = now() \
             FROM jsonb_to_recordset($7::jsonb) AS u(id uuid, properties jsonb) \
             WHERE o.org_id = $1 AND o.id = u.id RETURNING o.*",
            vec![
                org_id.into(),
                version.into(),
                prov.source_ref.clone().into(),
                prov.ai_generated.into(),
                prov.ai_model.clone().into(),
                prov.approved_by.into(),
                Value::Array(recs).into(),
            ],
        ))
        .all(db)
        .await?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let mut journal = Vec::with_capacity(changed.len());
    for (before, _) in &changed {
        let Some(row) = after.get(&before.id) else {
            continue;
        };
        if recurs {
            super::recurrence::refresh_row_logged(db, row, def).await;
        }
        journal.push(Change::object(
            org_id,
            "object.update",
            &prov.source_ref,
            serde_json::to_value(view(before, s)).unwrap_or_default(),
            &view(row, s),
        ));
    }
    changes::write(db, journal).await?;
    Ok(())
}

/// [`objects_of`] for the open links of a link type: its attributes, then its cardinality
/// and its ends, which no conversion repairs (a person closes the links).
pub(super) async fn links_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    old: &LinkTypeDef,
    new: &LinkTypeDef,
    conversions: &[Conversion],
    write: Option<&str>,
) -> Result<Vec<Breaking>> {
    let plan = Plan::new(&old.attributes, &new.attributes, conversions)?;
    let mut refused = Refusals::default();
    check_shape(db, org_id, old, new, &mut refused).await?;
    if plan.is_noop() {
        return Ok(refused.into_vec());
    }
    let refs = new_refs(&plan, &old.attributes, conversions);
    let mut last = 0i64;
    loop {
        let mut q = resource_edges::Entity::find()
            .filter(resource_edges::Column::OrgId.eq(org_id))
            .filter(resource_edges::Column::Relation.eq(new.key.as_str()))
            .filter(resource_edges::Column::ValidTo.is_null())
            .filter(resource_edges::Column::Id.gt(last))
            .order_by_asc(resource_edges::Column::Id)
            .limit(CHUNK);
        if write.is_some() {
            q = q.lock_exclusive();
        }
        let rows = q.all(db).await?;
        let Some(end) = rows.last() else { break };
        last = end.id;
        let mut docs = Vec::with_capacity(rows.len());
        for row in &rows {
            let source = row
                .source_object_id
                .map_or(String::new(), |i| i.to_string());
            let mut attrs = row.attributes.as_object().cloned().unwrap_or_default();
            for (key, reason) in plan.apply(&mut attrs) {
                refused.add(&key, reason, 1, source.clone());
            }
            docs.push((source, attrs));
        }
        check_refs(db, org_id, &refs, &docs, &mut refused).await?;
        let (Some(source_ref), true) = (write, refused.is_empty()) else {
            continue;
        };
        let (mut before, mut recs) = (Vec::new(), Vec::new());
        for (row, (_, attrs)) in rows.into_iter().zip(docs) {
            if row.attributes.as_object() != Some(&attrs) {
                recs.push(json!({ "id": row.id, "attributes": attrs }));
                before.push(row);
            }
        }
        if recs.is_empty() {
            continue;
        }
        // The trigger of the links records every state of them.
        let after = resource_edges::Entity::find()
            .from_raw_sql(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE resource_edges e SET attributes = u.attributes, updated_at = now() \
                 FROM jsonb_to_recordset($2::jsonb) AS u(id bigint, attributes jsonb) \
                 WHERE e.org_id = $1 AND e.id = u.id RETURNING e.*",
                vec![org_id.into(), Value::Array(recs).into()],
            ))
            .all(db)
            .await?;
        let was: std::collections::HashMap<i64, Value> = super::links::views(db, org_id, &before)
            .await?
            .into_iter()
            .map(|v| (v.id, serde_json::to_value(&v).unwrap_or_default()))
            .collect();
        let mut journal = Vec::with_capacity(after.len() * 2);
        for v in super::links::views(db, org_id, &after).await? {
            for mut c in Change::link(org_id, "link.update", source_ref, &v) {
                c.before = was.get(&v.id).cloned().unwrap_or_default().into();
                journal.push(c);
            }
        }
        changes::write(db, journal).await?;
    }
    Ok(refused.into_vec())
}

/// Open links a stricter cardinality or a narrower end would make wrong.
async fn check_shape<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    old: &LinkTypeDef,
    new: &LinkTypeDef,
    refused: &mut Refusals,
) -> Result<()> {
    let mut checks: Vec<(&str, BreakReason, &str, Vec<String>)> = Vec::new();
    // Counts the links past the first of each end.
    if new.one_target && !old.one_target {
        checks.push((
            "one_target",
            BreakReason::Cardinality,
            "SELECT min(source_object_id::text) AS id, count(*) - 1 AS n FROM resource_edges \
             WHERE org_id = $1 AND relation = $2 AND valid_to IS NULL AND $3::text[] IS NOT NULL \
             GROUP BY source_kind, source_id HAVING count(*) > 1",
            Vec::new(),
        ));
    }
    if new.one_source && !old.one_source {
        checks.push((
            "one_source",
            BreakReason::Cardinality,
            "SELECT min(target_object_id::text) AS id, count(*) - 1 AS n FROM resource_edges \
             WHERE org_id = $1 AND relation = $2 AND valid_to IS NULL AND $3::text[] IS NOT NULL \
             GROUP BY target_kind, target_id HAVING count(*) > 1",
            Vec::new(),
        ));
    }
    if let (true, TypeSet::Only(keys)) = (new.from_types != old.from_types, &new.from_types) {
        checks.push((
            "from_types",
            BreakReason::Ends,
            "SELECT source_object_id::text AS id, 1::bigint AS n FROM resource_edges \
             WHERE org_id = $1 AND relation = $2 AND valid_to IS NULL \
               AND source_kind <> ALL($3::text[])",
            keys.clone(),
        ));
    }
    if let (true, TypeSet::Only(keys)) = (new.to_types != old.to_types, &new.to_types) {
        checks.push((
            "to_types",
            BreakReason::Ends,
            "SELECT source_object_id::text AS id, 1::bigint AS n FROM resource_edges \
             WHERE org_id = $1 AND relation = $2 AND valid_to IS NULL \
               AND target_kind <> ALL($3::text[])",
            keys.clone(),
        ));
    }
    for (key, reason, sql, keys) in checks {
        let rows = db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                vec![org_id.into(), new.key.clone().into(), keys.into()],
            ))
            .await?;
        for r in rows {
            let id: Option<String> = r.try_get("", "id")?;
            refused.add(key, reason, r.try_get("", "n")?, id.unwrap_or_default());
        }
    }
    Ok(())
}
