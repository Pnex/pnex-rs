//! Processes of the org (business-automation.md D1480–D1482). A process is an enum property
//! that declares transitions: its states come from the type, what is kept here is the
//! setting of the org and what is read is where the objects are.

use std::collections::{BTreeMap, HashSet};

use pnex_core::ontology::api::{
    LateObject, ProcessDecision, ProcessInput, ProcessMove, ProcessState, ProcessStatus,
    TransitionRules,
};
use pnex_core::ontology::proposal::{Assignee, AssigneeKind};
use pnex_core::ontology::schema::name_in;
use pnex_core::ontology::{ObjectTypeDef, PropertyDef, PropertyKind};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait};
use uuid::Uuid;

use super::redact::Redaction;
use super::{invalid, links, proposal_routing, transition_rules, OntologyError, OrgSchema, Result};
use crate::services::{governance, notice_sends, notices};

const LATE_MAX: usize = 50;
const TIMEOUT_MS: u32 = 5_000;
/// Between two passes of the reminders: a delay is in hours.
const REMIND_EVERY: std::time::Duration = std::time::Duration::from_secs(600);
/// The notice of late objects.
const NOTICE: &str = "process_late";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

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
            agent_id: r.agent_id,
            flow_id: r.flow_id,
        })
        .collect();
    let due_hours = held.due_hours.get(property).cloned().unwrap_or_default();
    let remind = held.remind.get(property).cloned().unwrap_or_default();
    (!decisions.is_empty() || !due_hours.is_empty() || !remind.is_empty()).then(|| ProcessInput {
        key: format!("{type_key}.{property}"),
        decisions,
        due_hours,
        remind,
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
        if !new.remind.is_empty() {
            held.remind.insert(d.key.clone(), new.remind.clone());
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
    held.due_hours.contains_key(property)
        || held.remind.contains_key(property)
        || held.rules.iter().any(|r| r.property == property)
}

fn clear(held: &mut TransitionRules, property: &str) {
    held.rules.retain(|r| r.property != property);
    held.due_hours.remove(property);
    held.remind.remove(property);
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
    let own = settings(&s, &def.key, &d.key).unwrap_or_default().due_hours;
    let due = transition_rules::delays(d, &own);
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
    // The objects the reader may read, for both reads.
    let here = format!(
        "here AS ( \
           SELECT o.id, o.properties ->> $3 AS state, o.created_at FROM objects o \
           WHERE o.org_id = $1 AND o.type_key = $2 AND o.valid_to IS NULL \
             AND NOT o.id = ANY($4){rows})"
    );
    // The changes the trace kept (D1450): how long each object stayed in the state it left.
    let moves_sql = format!(
        "WITH {here}, \
         t AS (SELECT t.from_value, t.to_value, t.created_at, h.created_at AS born, \
                 lag(t.created_at) OVER (PARTITION BY t.object_id ORDER BY t.created_at, t.id) AS prev \
               FROM object_transition_trace t JOIN here h ON h.id = t.object_id \
               WHERE t.org_id = $1 AND t.property = $3) \
         SELECT from_value, to_value, count(*) AS n, \
           (percentile_cont(0.5) WITHIN GROUP ( \
              ORDER BY extract(epoch FROM created_at - coalesce(prev, born)) / 3600) \
            FILTER (WHERE from_value IS NOT NULL))::double precision AS hours \
         FROM t GROUP BY from_value, to_value"
    );
    let moves_bound = bound.clone();
    bound.push(serde_json::json!(due).into());
    let due_at = bound.len();
    let sql = format!(
        "WITH {here}, \
         hours AS (SELECT h.*, (${due_at}::jsonb ->> h.state)::int AS hours FROM here h), \
         timed AS ( \
           SELECT h.*, CASE WHEN h.hours IS NOT NULL THEN coalesce( \
             (SELECT max(t.created_at) FROM object_transition_trace t \
              WHERE t.org_id = $1 AND t.object_id = h.id AND t.property = $3), \
             h.created_at) END AS since \
           FROM hours h WHERE h.state IS NOT NULL) \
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
    let timeout = |e: sea_orm::DbErr| match e.to_string().contains("statement timeout") {
        true => OntologyError::AggregateTimeout,
        false => OntologyError::Db(e),
    };
    let rows = txn
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            bound,
        ))
        .await
        .map_err(timeout)?;
    let seen = txn
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            moves_sql,
            moves_bound,
        ))
        .await
        .map_err(timeout)?;
    txn.commit().await?;
    let seen = seen
        .iter()
        .map(|r| {
            Ok(ProcessMove {
                from: r.try_get("", "from_value")?,
                to: r.try_get("", "to_value")?,
                count: r.try_get("", "n")?,
                median_hours: r.try_get("", "hours")?,
                declared: false,
            })
        })
        .collect::<std::result::Result<Vec<_>, sea_orm::DbErr>>()?;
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
        moves: ProcessMove::merge(seen, &d.transitions),
    })
}

/// The reminders of late objects, every ten minutes.
pub fn spawn(ctx: &loco_rs::app::AppContext) {
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(REMIND_EVERY);
        loop {
            tick.tick().await;
            if let Err(e) = remind_late(&db).await {
                tracing::warn!(error = %e, "reminders of late objects stopped");
            }
        }
    });
}

/// Tells, once per entry in a state, whom the org named of the objects late there (D1483):
/// one notice per state and per pass. Returns how many objects were told of.
pub async fn remind_late(db: &DatabaseConnection) -> Result<usize> {
    let orgs = db
        .query_all_raw(stmt(
            "SELECT DISTINCT org_id FROM transition_rules WHERE remind <> '{}'::jsonb",
            vec![],
        ))
        .await?;
    let mut told = 0;
    for row in orgs {
        let org_id: i64 = row.try_get("", "org_id")?;
        let s = super::schema(db, org_id).await?;
        for (type_key, held) in &s.transition_rules {
            for (property, states) in &held.remind {
                let Some((def, d)) = find(&s, &format!("{type_key}.{property}")) else {
                    continue;
                };
                let own = held.due_hours.get(property).cloned().unwrap_or_default();
                let due = transition_rules::delays(d, &own);
                for (state, who) in states.iter().filter(|_| d.is_state()) {
                    let Some(hours) = due.get(state) else {
                        continue;
                    };
                    // The other states and orgs still get theirs; this one waits for a pass.
                    match remind_state(db, org_id, def, d, state, *hours, who).await {
                        Ok(n) => told += n,
                        Err(e) => {
                            tracing::warn!(org_id, r#type = %type_key, error = %e, "late objects not told");
                        }
                    }
                }
            }
        }
    }
    Ok(told)
}

async fn remind_state(
    db: &DatabaseConnection,
    org_id: i64,
    def: &ObjectTypeDef,
    d: &PropertyDef,
    state: &str,
    hours: u32,
    who: &Assignee,
) -> Result<usize> {
    let users = proposal_routing::users_of(db, org_id, who.kind, &who.reference).await?;
    let members = db
        .query_all_raw(stmt(
            "SELECT m.user_id, coalesce(p.language, 'en') AS lang FROM organization_members m \
             LEFT JOIN user_profiles p ON p.user_id = m.user_id \
             WHERE m.org_id = $1 AND m.user_id = ANY($2)",
            vec![org_id.into(), users.into()],
        ))
        .await?;
    // Nobody to tell: the objects wait until the org names someone else.
    if members.is_empty() {
        return Ok(0);
    }
    let txn = db.begin().await?;
    txn.execute_unprepared(&format!("SET LOCAL statement_timeout = {TIMEOUT_MS}"))
        .await?;
    let rows = txn
        .query_all_raw(stmt(
            "WITH late AS ( \
               SELECT x.id, x.title, x.since FROM ( \
                 SELECT o.id, o.title, coalesce( \
                   (SELECT max(t.created_at) FROM object_transition_trace t \
                    WHERE t.org_id = $1 AND t.object_id = o.id AND t.property = $3), \
                   o.created_at) AS since \
                 FROM objects o WHERE o.org_id = $1 AND o.type_key = $2 \
                   AND o.valid_to IS NULL AND o.properties ->> $3 = $4) x \
               WHERE x.since < now() - make_interval(hours => $5) AND NOT EXISTS ( \
                 SELECT 1 FROM process_reminders r \
                 WHERE r.object_id = x.id AND r.property = $3 AND r.since = x.since)), \
             told AS ( \
               INSERT INTO process_reminders (org_id, object_id, property, since) \
               SELECT $1, id, $3, since FROM late \
               ON CONFLICT (object_id, property) DO UPDATE SET since = excluded.since \
                 WHERE process_reminders.since <> excluded.since \
               RETURNING object_id) \
             SELECT l.id::text AS id, l.title FROM late l JOIN told ON told.object_id = l.id",
            vec![
                org_id.into(),
                def.key.clone().into(),
                d.key.clone().into(),
                state.into(),
                i32::try_from(hours).unwrap_or(i32::MAX).into(),
            ],
        ))
        .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let late: Vec<(String, String)> = rows
        .iter()
        .map(|r| Ok((r.try_get("", "id")?, r.try_get("", "title")?)))
        .collect::<std::result::Result<_, sea_orm::DbErr>>()?;
    let subject = format!("process:{}.{}", def.key, d.key);
    let notice = |hidden: &HashSet<String>, lang: &str| {
        let seen: Vec<_> = late.iter().filter(|(id, _)| !hidden.contains(id)).collect();
        let (id, title) = seen.first()?;
        // One object is named, unless its type says that a name is personal.
        let one = seen.len() == 1 && !def.title_classification.is_personal();
        let of = name_in(&def.names, lang).unwrap_or(&def.name);
        let mut args = serde_json::Map::new();
        args.insert("title".into(), if one { title } else { of }.into());
        args.insert("count".into(), seen.len().into());
        args.insert(
            "state".into(),
            d.label_of(state, lang).unwrap_or(state).into(),
        );
        let link = match one {
            true => format!("/ontology/object/{id}"),
            false => format!("/processes?id={}.{}", def.key, d.key),
        };
        Some((args, link))
    };
    let ids: HashSet<Uuid> = late
        .iter()
        .filter_map(|(id, _)| Uuid::parse_str(id).ok())
        .collect();
    // A channel has no clearance and no rows of its own: it hears of no marked object, and of
    // no row hidden from one of its members.
    let mut strict = governance::hidden_objects(&txn, org_id, 0).await?;
    for m in &members {
        let (user, lang): (i64, String) = (m.try_get("", "user_id")?, m.try_get("", "lang")?);
        let mut hidden = governance::hidden_objects(&txn, org_id, user).await?;
        let rules = super::row_policies::rules_of(&txn, org_id, user).await?;
        hidden.extend(super::row_policies::out_of_rows(&txn, org_id, &rules, ids.clone()).await?);
        strict.extend(hidden.iter().cloned());
        let Some((args, link)) = notice(&hidden, &lang) else {
            continue;
        };
        let (link, subject) = (Some(link.as_str()), Some(subject.as_str()));
        let told = notices::notify(&txn, org_id, &[user], NOTICE, &args, link, subject).await?;
        notice_sends::enqueue(&txn, org_id, &told, None, NOTICE, &args, link, subject).await?;
    }
    if let (AssigneeKind::Team, Ok(team)) = (who.kind, Uuid::parse_str(&who.reference)) {
        if let Some((args, link)) = notice(&strict, "en") {
            let (link, subject) = (Some(link.as_str()), Some(subject.as_str()));
            notice_sends::enqueue(&txn, org_id, &[], Some(team), NOTICE, &args, link, subject)
                .await?;
        }
    }
    txn.commit().await?;
    Ok(late.len())
}
