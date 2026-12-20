//! Who decides when an agent or a flow makes a declared transition: a setting of the org
//! (business-automation.md D1412), with the modes and the proposals of D563.

use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::api::{TransitionRule, TransitionRules};
use pnex_core::ontology::proposal::Routing;
use pnex_core::ontology::schema::{Performer, Transition};
use pnex_core::ontology::ObjectTypeDef;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};
use serde_json::{json, Value};

use super::{invalid, proposal_routing, Actor, OntologyError, OrgSchema, Result};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The rules of every type of the org, by type key.
pub async fn load<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> std::result::Result<Vec<(String, TransitionRules)>, DbErr> {
    db.query_all_raw(stmt(
        "SELECT t.key, r.rules FROM transition_rules r \
         JOIN object_types t ON t.id = r.object_type_id AND t.org_id = r.org_id \
         WHERE r.org_id = $1",
        vec![org_id.into()],
    ))
    .await?
    .into_iter()
    .map(|r| {
        let rules: Value = r.try_get("", "rules")?;
        let rules = serde_json::from_value(rules).map_err(|e| DbErr::Json(e.to_string()))?;
        Ok((r.try_get("", "key")?, TransitionRules { rules }))
    })
    .collect()
}

/// The decision `actor` needs before it makes `t` on `property`; `None`: it writes at once.
pub(super) fn needs(
    s: &OrgSchema,
    type_key: &str,
    actor: &Actor,
    property: &str,
    t: &Transition,
) -> Option<Routing> {
    if !t.gated() {
        return None;
    }
    let rule = s
        .transition_rules
        .iter()
        .find(|(k, _)| k == type_key)
        .and_then(|(_, r)| r.rules.iter().find(|r| is_for(r, property, t)));
    if rule.is_some_and(|r| r.automatic) {
        return None;
    }
    let routing = rule.map(|r| r.routing.clone()).unwrap_or_default();
    match actor.performer {
        // A person makes the step in place of the machine. One who accepts what a machine
        // proposed is one approver: the steps of the org still count.
        Some(Performer::Human) => (actor.source_ref.starts_with("proposal:")
            && !routing.approval.is_empty())
        .then_some(routing),
        _ => Some(routing),
    }
}

fn is_for(r: &TransitionRule, property: &str, t: &Transition) -> bool {
    r.property == property && r.from == t.from && r.to == t.to
}

fn declared<'a>(def: &'a ObjectTypeDef, r: &TransitionRule) -> Option<&'a Transition> {
    let d = def.properties.iter().find(|d| d.key == r.property)?;
    d.transitions.iter().find(|t| is_for(r, &d.key, t))
}

/// The rules of type `key`.
pub async fn get(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<TransitionRules> {
    let s = super::schema(db, org_id).await?;
    if !s.knows(key) {
        return Err(OntologyError::NotFound);
    }
    let found = s.transition_rules.into_iter().find(|(k, _)| k == key);
    Ok(found.map(|(_, r)| r).unwrap_or_default())
}

/// Replaces the rules of type `key`, for the changes to come: the proposals that wait keep
/// their steps. Each rule names a declared transition of an agent or a flow, once.
pub async fn set(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    key: &str,
    new: &TransitionRules,
) -> Result<()> {
    let s = super::schema(db, org_id).await?;
    let def = s.object_type(key).ok_or(OntologyError::NotFound)?;
    for (i, r) in new.rules.iter().enumerate() {
        let twice = new.rules[..i]
            .iter()
            .any(|o| o.property == r.property && o.from == r.from && o.to == r.to);
        if twice || !declared(def, r).is_some_and(Transition::gated) {
            return Err(invalid(format!("rules.{i}"), FIELD_INVALID));
        }
        proposal_routing::check(db, org_id, &r.routing, false).await?;
    }
    let done = db
        .execute_raw(stmt(
            "INSERT INTO transition_rules (object_type_id, org_id, rules, updated_by) \
             SELECT id, org_id, $3, $4 FROM object_types WHERE org_id = $1 AND key = $2 \
             ON CONFLICT (object_type_id) DO UPDATE \
               SET rules = $3, updated_by = $4, updated_at = now()",
            vec![
                org_id.into(),
                key.into(),
                json!(new.rules).into(),
                user_id.into(),
            ],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(OntologyError::NotFound),
        _ => Ok(()),
    }
}
