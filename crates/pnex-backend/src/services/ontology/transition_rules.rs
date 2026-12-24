//! Who decides when an agent or a flow makes a declared transition: a setting of the org
//! (business-automation.md D1412), with the modes and the proposals of D563.

use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::api::{ProcessInput, TransitionRule, TransitionRules};
use pnex_core::ontology::conversion::{Conversion, ConversionOp};
use pnex_core::ontology::proposal::{AssigneeKind, Routing};
use pnex_core::ontology::schema::{Performer, Transition, DUE_HOURS_MAX};
use pnex_core::ontology::{ObjectTypeDef, PropertyDef, PropertyKind};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use serde_json::json;

use super::{invalid, proposal_routing, Actor, OntologyError, OrgSchema, Result};

/// Property → state → a setting of that state.
type ByState<T> = std::collections::BTreeMap<String, std::collections::BTreeMap<String, T>>;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The rules of every type of the org, by type key.
pub async fn load<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> std::result::Result<Vec<(String, TransitionRules)>, DbErr> {
    db.query_all_raw(stmt(
        "SELECT t.key, r.rules, r.due_hours, r.remind FROM transition_rules r \
         JOIN object_types t ON t.id = r.object_type_id AND t.org_id = r.org_id \
         WHERE r.org_id = $1",
        vec![org_id.into()],
    ))
    .await?
    .into_iter()
    .map(|r| Ok((r.try_get("", "key")?, stored(&r)?)))
    .collect()
}

fn stored(r: &QueryResult) -> std::result::Result<TransitionRules, DbErr> {
    let json = |e: serde_json::Error| DbErr::Json(e.to_string());
    Ok(TransitionRules {
        rules: serde_json::from_value(r.try_get("", "rules")?).map_err(json)?,
        due_hours: serde_json::from_value(r.try_get("", "due_hours")?).map_err(json)?,
        remind: serde_json::from_value(r.try_get("", "remind")?).map_err(json)?,
    })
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
    let rule = rule_of(s, type_key, property, t);
    if rule.is_some_and(|r| r.automatic) {
        return None;
    }
    let routing = rule.map(|r| r.routing.clone()).unwrap_or_default();
    match actor.performer {
        // A person makes the step in place of the machine. One who accepts what a machine
        // proposed is one approver: the steps of the org still count. A validator agent alone
        // stands for a person, never over one.
        Some(Performer::Human) => (actor.source_ref.starts_with("proposal:")
            && routing
                .approval
                .iter()
                .any(|s| s.who.kind != AssigneeKind::Agent))
        .then_some(routing),
        _ => Some(routing),
    }
}

fn rule_of<'a>(
    s: &'a OrgSchema,
    type_key: &str,
    property: &str,
    t: &Transition,
) -> Option<&'a TransitionRule> {
    s.transition_rules
        .iter()
        .find(|(k, _)| k == type_key)
        .and_then(|(_, r)| r.rules.iter().find(|r| is_for(r, property, t)))
}

/// The org named the agent or the flow that makes `t`, and `actor` is another machine
/// (business-automation.md D1411). A person may always make the step.
pub(super) fn named_other(
    s: &OrgSchema,
    type_key: &str,
    actor: &Actor,
    property: &str,
    t: &Transition,
) -> bool {
    let Some(rule) = rule_of(s, type_key, property, t) else {
        return false;
    };
    let who = &actor.source_ref;
    actor.performer != Some(Performer::Human)
        && (rule
            .agent_id
            .as_ref()
            .is_some_and(|a| *who != format!("agent:{a}"))
            || rule
                .flow_id
                .is_some_and(|f| !who.starts_with(&format!("flow:{f}@"))))
}

fn is_for(r: &TransitionRule, property: &str, t: &Transition) -> bool {
    r.property == property && r.from == t.from && r.to == t.to
}

fn declared<'a>(def: &'a ObjectTypeDef, r: &TransitionRule) -> Option<&'a Transition> {
    let d = def.properties.iter().find(|d| d.key == r.property)?;
    d.transitions.iter().find(|t| is_for(r, &d.key, t))
}

fn approvals(r: &TransitionRule) -> u32 {
    r.routing.approval.iter().map(|s| s.count).sum()
}

/// The rules once the type is `def` and its values are converted (D1437). A rule follows a
/// moved property and a renamed value; one that names no declared transition goes. A
/// converted property keeps no automatic rule: it was chosen for other values.
fn follow(
    rules: Vec<TransitionRule>,
    conversions: &[Conversion],
    def: &ObjectTypeDef,
) -> Vec<TransitionRule> {
    let accepts = |key: &str, v: &str| {
        def.properties.iter().any(|d| {
            d.key == key
                && matches!(&d.kind, PropertyKind::Enum { values } if values.iter().any(|x| x == v))
        })
    };
    let mut out: Vec<TransitionRule> = Vec::new();
    for mut r in rules {
        let mut converted = false;
        for c in conversions {
            if c.op == ConversionOp::Move && c.to.as_deref() == Some(r.property.as_str()) {
                converted = true;
            }
            if c.property != r.property {
                continue;
            }
            match (c.op, &c.to, &c.values) {
                (ConversionOp::Move, Some(to), _) => {
                    r.property = to.clone();
                    converted = true;
                }
                (ConversionOp::Map, _, Some(values)) => {
                    for v in r.from.iter_mut().chain([&mut r.to]) {
                        if let Some(new) = values.get(v).filter(|_| !accepts(&r.property, v)) {
                            *v = new.clone();
                        }
                    }
                    converted = true;
                }
                (ConversionOp::Cast | ConversionOp::Fill, ..) => converted = true,
                _ => {}
            }
        }
        if (converted && r.automatic) || !declared(def, &r).is_some_and(Transition::gated) {
            continue;
        }
        let same =
            |o: &&mut TransitionRule| o.property == r.property && o.from == r.from && o.to == r.to;
        match out.iter_mut().find(same) {
            // Two values became one: the rule that asks for more approvals stays.
            Some(o) if approvals(o) < approvals(&r) => *o = r,
            Some(_) => {}
            None => out.push(r),
        }
    }
    out
}

/// The settings of states after the same conversions: each follows its property and its state,
/// and goes when the process has that state no more.
fn follow_states<T>(
    held: ByState<T>,
    conversions: &[Conversion],
    def: &ObjectTypeDef,
) -> ByState<T> {
    let mut out = ByState::<T>::new();
    for (property, states) in held {
        for (mut state, value) in states {
            for c in conversions.iter().filter(|c| c.property == property) {
                if let (ConversionOp::Map, Some(new)) =
                    (c.op, c.values.as_ref().and_then(|v| v.get(&state)))
                {
                    state = new.clone();
                }
            }
            let moved = conversions
                .iter()
                .find(|c| c.op == ConversionOp::Move && c.property == property)
                .and_then(|c| c.to.clone());
            let key = moved.unwrap_or_else(|| property.clone());
            if has_state(def, &key, &state) {
                out.entry(key).or_default().insert(state, value);
            }
        }
    }
    out
}

fn has_state(def: &ObjectTypeDef, property: &str, state: &str) -> bool {
    let d = def.properties.iter().find(|d| d.key == property);
    d.is_some_and(|d| d.transitions.iter().any(|t| t.to == state))
}

/// The delays in force: those of the pack, then those of the org over them.
pub(super) fn delays(
    d: &PropertyDef,
    own: &std::collections::BTreeMap<String, u32>,
) -> std::collections::BTreeMap<String, u32> {
    let mut due = d.due_hours.clone();
    due.extend(own.iter().map(|(k, v)| (k.clone(), *v)));
    due.retain(|_, hours| *hours > 0);
    due
}

/// In the transaction that writes `def` and converts its values: its rules follow.
pub(super) async fn convert<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    def: &ObjectTypeDef,
    conversions: &[Conversion],
) -> Result<()> {
    let row = db
        .query_one_raw(stmt(
            "SELECT r.object_type_id, r.rules, r.due_hours, r.remind FROM transition_rules r \
             JOIN object_types t ON t.id = r.object_type_id AND t.org_id = r.org_id \
             WHERE r.org_id = $1 AND t.key = $2 FOR UPDATE OF r",
            vec![org_id.into(), def.key.clone().into()],
        ))
        .await?;
    let Some(row) = row else { return Ok(()) };
    let id: uuid::Uuid = row.try_get("", "object_type_id")?;
    let held = stored(&row)?;
    let new = TransitionRules {
        rules: follow(held.rules.clone(), conversions, def),
        due_hours: follow_states(held.due_hours.clone(), conversions, def),
        remind: follow_states(held.remind.clone(), conversions, def),
    };
    if new != held {
        write(db, id, &new, None).await?;
    }
    Ok(())
}

async fn write<C: ConnectionTrait>(
    db: &C,
    type_id: uuid::Uuid,
    new: &TransitionRules,
    user_id: Option<i64>,
) -> Result<()> {
    db.execute_raw(stmt(
        "UPDATE transition_rules SET rules = $2, due_hours = $3, remind = $5, \
           updated_by = coalesce($4, updated_by), updated_at = now() WHERE object_type_id = $1",
        vec![
            type_id.into(),
            json!(new.rules).into(),
            json!(new.due_hours).into(),
            user_id.into(),
            json!(new.remind).into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Checks the settings of one process: each decision names a declared transition of an agent
/// or a flow, once, each delay a state, and each reminder a state with a delay.
pub(super) async fn check(
    db: &DatabaseConnection,
    org_id: i64,
    def: &ObjectTypeDef,
    property: &str,
    new: &ProcessInput,
) -> Result<Vec<TransitionRule>> {
    if new.decisions.is_empty() && new.due_hours.is_empty() && new.remind.is_empty() {
        return Err(invalid("decisions", "required"));
    }
    let mut rules: Vec<TransitionRule> = Vec::new();
    for (i, d) in new.decisions.iter().enumerate() {
        let r = TransitionRule {
            property: property.into(),
            from: d.from.clone(),
            to: d.to.clone(),
            automatic: d.automatic,
            routing: d.routing.clone(),
            agent_id: d.agent_id.clone(),
            flow_id: d.flow_id,
        };
        let twice = rules.iter().any(|o| o.from == r.from && o.to == r.to);
        let Some(t) = declared(def, &r).filter(|t| t.gated()).filter(|_| !twice) else {
            return Err(invalid(format!("decisions.{i}"), FIELD_INVALID));
        };
        // An agent for a step of agents, a flow for a step of flows, of this org.
        if let Some(a) = &r.agent_id {
            let ok = t.by == Some(Performer::Agent) && exists(db, AGENT_OF_ORG, org_id, a).await?;
            if !ok {
                return Err(invalid(format!("decisions.{i}.agent_id"), FIELD_INVALID));
            }
        }
        if let Some(f) = r.flow_id {
            let ok = t.by == Some(Performer::Flow) && exists(db, FLOW_OF_ORG, org_id, f).await?;
            if !ok {
                return Err(invalid(format!("decisions.{i}.flow_id"), FIELD_INVALID));
            }
        }
        proposal_routing::check(db, org_id, &r.routing, true).await?;
        rules.push(r);
    }
    for (state, hours) in &new.due_hours {
        if !has_state(def, property, state) || *hours > DUE_HOURS_MAX {
            return Err(invalid(format!("due_hours.{state}"), FIELD_INVALID));
        }
    }
    let d = def.properties.iter().find(|d| d.key == property);
    for (state, who) in &new.remind {
        let field = format!("remind.{state}");
        // The notice names the state: a personal one would leave the masking of PNeX.
        let told = d.is_some_and(|d| {
            d.is_state()
                && has_state(def, property, state)
                && delays(d, &new.due_hours).contains_key(state)
        });
        if !told || who.kind == AssigneeKind::Agent {
            return Err(invalid(field, FIELD_INVALID));
        }
        proposal_routing::check_assignee(db, org_id, who, &field).await?;
    }
    Ok(rules)
}

const AGENT_OF_ORG: &str = "SELECT 1 AS x FROM agents WHERE org_id = $1 AND id::text = $2";
const FLOW_OF_ORG: &str = "SELECT 1 AS x FROM flows WHERE org_id = $1 AND id = $2";

async fn exists(
    db: &DatabaseConnection,
    sql: &str,
    org_id: i64,
    id: impl Into<sea_orm::Value>,
) -> Result<bool> {
    Ok(db
        .query_one_raw(stmt(sql, vec![org_id.into(), id.into()]))
        .await?
        .is_some())
}

/// Changes the settings of type `key` with `change`, one change at a time.
pub(super) async fn change(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    key: &str,
    change: impl FnOnce(&mut TransitionRules) -> Result<()>,
) -> Result<()> {
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO transition_rules (object_type_id, org_id, rules) \
         SELECT id, org_id, '[]'::jsonb FROM object_types WHERE org_id = $1 AND key = $2 \
         ON CONFLICT (object_type_id) DO NOTHING",
        vec![org_id.into(), key.into()],
    ))
    .await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT r.object_type_id, r.rules, r.due_hours, r.remind FROM transition_rules r \
             JOIN object_types t ON t.id = r.object_type_id AND t.org_id = r.org_id \
             WHERE r.org_id = $1 AND t.key = $2 FOR UPDATE OF r",
            vec![org_id.into(), key.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let mut held = stored(&row)?;
    change(&mut held)?;
    write(
        &txn,
        row.try_get("", "object_type_id")?,
        &held,
        Some(user_id),
    )
    .await?;
    txn.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn rules_follow_a_conversion_and_never_widen() {
        let def = |key: &str, open: &str| -> ObjectTypeDef {
            serde_json::from_value(json!({ "key": "t", "name": "T", "properties": [
                { "key": key, "kind": "enum", "values": [open, "sent", "done"], "transitions": [
                    { "from": open, "to": "sent", "by": "agent" },
                    { "from": "sent", "to": "done", "by": "agent" }
                ] }
            ] }))
            .unwrap()
        };
        let step = json!({ "who": { "kind": "role", "ref": "admin" } });
        let rules: Vec<TransitionRule> = serde_json::from_value(json!([
            { "property": "state", "from": "open", "to": "sent",
              "routing": { "approval": [step, step] } },
            { "property": "state", "from": "sent", "to": "done", "automatic": true }
        ]))
        .unwrap();
        let go = |def: &ObjectTypeDef, c: Value| {
            let c: Vec<Conversion> = serde_json::from_value(c).unwrap();
            follow(rules.clone(), &c, def)
        };
        // Nothing converted, the transitions stay: so do the rules.
        assert_eq!(go(&def("state", "open"), json!([])), rules);
        // A value leaves with its transition: its rule goes, the other stays.
        assert_eq!(go(&def("state", "new"), json!([])), rules[1..]);
        // A rename keeps the steps; the automatic rule goes back to a person.
        let map = json!([{ "property": "state", "op": "map", "values": { "open": "new" } }]);
        let out = go(&def("state", "new"), map);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].from.as_deref(), Some("new"));
        assert_eq!(out[0].routing, rules[0].routing);
        let mv = json!([{ "property": "state", "op": "move", "to": "phase" }]);
        let out = go(&def("phase", "open"), mv);
        assert_eq!((out.len(), out[0].property.as_str()), (1, "phase"));
        // The delay of a state follows its new name, and goes with a state that leaves.
        let due: ByState<u32> =
            serde_json::from_value(json!({ "state": { "open": 4, "sent": 8 } })).unwrap();
        let map: Vec<Conversion> = serde_json::from_value(
            json!([{ "property": "state", "op": "map", "values": { "sent": "done" } }]),
        )
        .unwrap();
        let kept = follow_states(due, &map, &def("state", "open"));
        assert_eq!(json!(kept), json!({ "state": { "done": 8 } }));
        // Values arriving from another property meet no automatic rule either.
        let into = json!([{ "property": "other", "op": "move", "to": "state" }]);
        assert_eq!(go(&def("state", "open"), into), rules[..1]);
    }
}
