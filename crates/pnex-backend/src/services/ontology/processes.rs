//! Processes of the org (business-automation.md D1480–D1482). A process is an enum property
//! that declares transitions: its states come from the type, what is kept here is the
//! setting of the org and what is read is where the objects are.

use std::collections::BTreeMap;

use pnex_core::ontology::api::{
    LateObject, ProcessDecision, ProcessInput, ProcessState, ProcessStatus, TransitionRules,
};
use pnex_core::ontology::{ObjectTypeDef, PropertyDef, PropertyKind};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait};
use uuid::Uuid;

use super::redact::Redaction;
use super::{invalid, links, transition_rules, OntologyError, OrgSchema, Result};

const LATE_MAX: usize = 50;
const TIMEOUT_MS: u32 = 5_000;

fn find<'a>(s: &'a OrgSchema, key: &str) -> Option<(&'a ObjectTypeDef, &'a PropertyDef)> {
    let (type_key, property) = key.split_once('.')?;
    let def = s.object_type(type_key)?;
    let d = def.properties.iter().find(|d| d.key == property)?;
    (!d.transitions.is_empty()).then_some((def, d))
}

fn settings(s: &OrgSchema, type_key: &str, property: &str) -> Option<ProcessInput> {
    let (_, held) = s.transition_rules.iter().find(|(k, _)| k == type_key)?;
    let decisions: Vec<ProcessDecision> = held
        .rules
        .iter()
        .filter(|r| r.property == property)
        .cloned()
        .map(|r| ProcessDecision {
            from: r.from,
            to: r.to,
            automatic: r.automatic,
            routing: r.routing,
        })
        .collect();
    let due_hours = held.due_hours.get(property).cloned().unwrap_or_default();
    (!decisions.is_empty() || !due_hours.is_empty()).then(|| ProcessInput {
        key: format!("{type_key}.{property}"),
        decisions,
        due_hours,
    })
}

/// The processes the org set something on, by key.
pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<ProcessInput>> {
    let s = super::schema(db, org_id).await?;
    let mut out: Vec<ProcessInput> = s
        .types
        .iter()
        .flat_map(|(t, _, _)| t.properties.iter().map(move |d| (t, d)))
        .filter_map(|(t, d)| settings(&s, &t.key, &d.key))
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

pub async fn get(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<ProcessInput> {
    let s = super::schema(db, org_id).await?;
    let (type_key, property) = key.split_once('.').ok_or(OntologyError::NotFound)?;
    settings(&s, type_key, property).ok_or(OntologyError::NotFound)
}

/// Writes the settings of one process, for the changes to come: the proposals that wait keep
/// their steps. `create`: they must not exist yet, else they must.
pub async fn save(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    new: &ProcessInput,
    create: bool,
) -> Result<ProcessInput> {
    let s = super::schema(db, org_id).await?;
    let (def, d) = find(&s, &new.key).ok_or_else(|| match create {
        true => invalid("key", pnex_core::err_codes::FIELD_INVALID),
        false => OntologyError::NotFound,
    })?;
    let rules = transition_rules::check(db, org_id, def, &d.key, new).await?;
    transition_rules::change(db, org_id, user_id, &def.key, |held| {
        match (create, is_set(held, &d.key)) {
            (true, true) => return Err(OntologyError::KeyTaken),
            (false, false) => return Err(OntologyError::NotFound),
            _ => {}
        }
        clear(held, &d.key);
        held.rules.extend(rules);
        if !new.due_hours.is_empty() {
            held.due_hours.insert(d.key.clone(), new.due_hours.clone());
        }
        Ok(())
    })
    .await?;
    Ok(new.clone())
}

/// Back to what the pack says: one person decides, with its delays.
pub async fn delete(db: &DatabaseConnection, org_id: i64, user_id: i64, key: &str) -> Result<()> {
    let (type_key, property) = key.split_once('.').ok_or(OntologyError::NotFound)?;
    transition_rules::change(db, org_id, user_id, type_key, |held| {
        if !is_set(held, property) {
            return Err(OntologyError::NotFound);
        }
        clear(held, property);
        Ok(())
    })
    .await
}

fn is_set(held: &TransitionRules, property: &str) -> bool {
    held.due_hours.contains_key(property) || held.rules.iter().any(|r| r.property == property)
}

fn clear(held: &mut TransitionRules, property: &str) {
    held.rules.retain(|r| r.property != property);
    held.due_hours.remove(property);
}

/// How many objects are in each state, and which are late. An object the caller may not read
/// is not counted.
pub async fn status(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    hide: &Redaction,
) -> Result<ProcessStatus> {
    let s = super::schema(db, org_id).await?;
    let (def, d) = find(&s, key).ok_or(OntologyError::NotFound)?;
    let PropertyKind::Enum { values } = &d.kind else {
        return Err(OntologyError::NotFound);
    };
    if hide.hides(d.classification) {
        return Err(OntologyError::AggregateHidden {
            property: d.key.clone(),
        });
    }
    let mut due: BTreeMap<String, u32> = d.due_hours.clone();
    due.extend(settings(&s, &def.key, &d.key).unwrap_or_default().due_hours);
    due.retain(|_, hours| *hours > 0);
    let hidden: Vec<Uuid> = hide
        .objects
        .iter()
        .flat_map(|o| o.iter())
        .filter_map(|id| Uuid::parse_str(id).ok())
        .collect();
    // Only the states with a delay read the trace. An object older than the trace counts
    // from its creation.
    let mut bound: Vec<sea_orm::Value> = vec![
        org_id.into(),
        def.key.clone().into(),
        d.key.clone().into(),
        serde_json::json!(due).into(),
        hidden.into(),
    ];
    let rows = match hide.rules() {
        [] => String::new(),
        rules => {
            let sql = super::row_policies::within(rules, "o", |v| {
                bound.push(v);
                format!("${}", bound.len())
            });
            format!(" AND {sql}")
        }
    };
    let sql = format!(
        "WITH here AS ( \
           SELECT o.id, o.properties ->> $3 AS state, o.created_at, \
                  ($4::jsonb ->> (o.properties ->> $3))::int AS hours \
           FROM objects o \
           WHERE o.org_id = $1 AND o.type_key = $2 AND o.valid_to IS NULL \
             AND NOT o.id = ANY($5){rows}), \
         timed AS ( \
           SELECT h.*, CASE WHEN h.hours IS NOT NULL THEN coalesce( \
             (SELECT max(t.created_at) FROM object_transition_trace t \
              WHERE t.org_id = $1 AND t.object_id = h.id AND t.property = $3), \
             h.created_at) END AS since \
           FROM here h WHERE h.state IS NOT NULL) \
         SELECT id, state, since, \
           count(*) OVER (PARTITION BY state) AS n, \
           count(*) FILTER (WHERE late) OVER (PARTITION BY state) AS n_late, late \
         FROM (SELECT *, coalesce(since < now() - make_interval(hours => hours), false) AS late \
               FROM timed) x"
    );
    let sql = format!(
        "SELECT * FROM (SELECT y.*, row_number() OVER (PARTITION BY state) AS i, \
           row_number() OVER (PARTITION BY late ORDER BY since) AS r FROM ({sql}) y) z \
         WHERE i = 1 OR (late AND r <= {LATE_MAX}) ORDER BY since"
    );
    let txn = db.begin().await?;
    txn.execute_unprepared(&format!(
        "SET TRANSACTION READ ONLY; SET LOCAL statement_timeout = {TIMEOUT_MS}"
    ))
    .await?;
    let rows = txn
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            bound,
        ))
        .await
        .map_err(|e| match e.to_string().contains("statement timeout") {
            true => OntologyError::AggregateTimeout,
            false => OntologyError::Db(e),
        })?;
    txn.commit().await?;
    let mut counts: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    let mut late: Vec<(Uuid, String, String)> = Vec::new();
    for r in &rows {
        let state: String = r.try_get("", "state")?;
        counts.insert(
            state.clone(),
            (r.try_get("", "n")?, r.try_get("", "n_late")?),
        );
        if r.try_get("", "late")? && late.len() < LATE_MAX {
            let since: sea_orm::prelude::DateTimeWithTimeZone = r.try_get("", "since")?;
            late.push((r.try_get("", "id")?, state, since.to_rfc3339()));
        }
    }
    let found = links::refs(db, org_id, late.iter().map(|(id, _, _)| *id)).await?;
    Ok(ProcessStatus {
        key: key.into(),
        states: values
            .iter()
            .map(|v| {
                let (count, late) = counts.get(v).copied().unwrap_or_default();
                ProcessState {
                    state: v.clone(),
                    count,
                    late,
                    due_hours: due.get(v).copied(),
                }
            })
            .collect(),
        late: late
            .into_iter()
            .filter_map(|(id, state, since)| {
                let mut object = links::object_ref(found.get(&id)?);
                hide.object_ref(&s, &mut object);
                Some(LateObject {
                    object,
                    state,
                    since,
                })
            })
            .collect(),
    })
}
