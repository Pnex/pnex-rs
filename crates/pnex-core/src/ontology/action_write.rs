//! What an action writes by itself (ontology-evolution.md D1438): its conditions, then its declared
//! writes, resolved against the object and the parameters. Pure: the backend loads the
//! objects, applies every write in one transaction and journals it.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::api::{FilterOp, PropertyFilter};
use super::schema::{check_description, check_values, FieldError, FIELD_UNKNOWN};
use super::{ActionDef, Names, PropertyDef};
use crate::err_codes::{FIELD_INVALID, FIELD_REQUIRED};

/// Tells whether an action may run. Every group given must hold. A filter key names a
/// property of the object, or `$param`; a filter value may be `$param` too. The keys
/// `$me.role` and `$me.teams` name who runs the action.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ActionCondition {
    /// Every filter holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub all: Vec<PropertyFilter>,
    /// One filter at least holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub any: Vec<PropertyFilter>,
    /// No filter holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub none: Vec<PropertyFilter>,
    /// Shown when the condition does not hold, in English.
    pub message: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub messages: Names,
}

/// One declared write on the object of the action. Text values starting with `$` name a
/// parameter; `$$` writes a text that starts with one `$`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum ActionWrite {
    /// Properties to set; `null` empties one.
    Set {
        #[cfg_attr(feature = "openapi", schema(value_type = Object))]
        set: Map<String, Value>,
    },
    /// Opens a link of this type from the object to the target.
    Link {
        link: String,
        target: String,
        #[serde(default, skip_serializing_if = "Map::is_empty")]
        #[cfg_attr(feature = "openapi", schema(value_type = Object))]
        attributes: Map<String, Value>,
    },
    /// Closes the open links of this type from the object, to the target when given.
    Unlink {
        unlink: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
}

/// The message of a condition that does not hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ActionRefusal {
    pub message: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub messages: Names,
}

/// A dry run: what the action would do now. Nothing is written nor sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ActionCheck {
    /// Conditions that do not hold: the action would be refused.
    pub refused: Vec<ActionRefusal>,
    /// Properties it would set.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub set: Map<String, Value>,
    pub opens: Vec<PlannedLink>,
    /// Ids of the open links it would close.
    pub closes: Vec<i64>,
    /// Deployed flows that would run after the writes.
    pub flows: Vec<super::action::ActionListener>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PlannedLink {
    pub link_type: String,
    pub target_id: String,
}

/// Who runs an action, as its conditions read them.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    /// Managed role: `owner`, `admin`, `member` or `viewer`.
    pub role: String,
    /// Ids of their teams.
    pub teams: Vec<String>,
}

pub const ME_ROLE: &str = "$me.role";
pub const ME_TEAMS: &str = "$me.teams";
const ROLES: [&str; 4] = ["owner", "admin", "member", "viewer"];

/// The texts a filter on the caller accepts: one, or a list.
fn wanted(value: &Value) -> Option<Vec<&str>> {
    match value {
        Value::Array(list) => list.iter().map(Value::as_str).collect(),
        one => one.as_str().map(|t| vec![t]),
    }
}

impl Caller {
    /// `None` when `key` does not name the caller.
    fn matches(&self, f: &PropertyFilter) -> Option<bool> {
        let wanted = wanted(&f.value).unwrap_or_default();
        match f.key.as_str() {
            ME_ROLE => Some(wanted.contains(&self.role.as_str())),
            ME_TEAMS => Some(self.teams.iter().any(|t| wanted.contains(&t.as_str()))),
            _ => None,
        }
    }
}

/// The parameter a `$name` text designates.
pub fn param_of(text: &str) -> Option<&str> {
    text.strip_prefix('$').filter(|p| !p.starts_with('$'))
}

/// A declared value with its parameter replaced. A parameter left empty gives `null`.
pub fn resolve(value: &Value, params: &Map<String, Value>) -> Value {
    let Some(text) = value.as_str() else {
        return value.clone();
    };
    match param_of(text) {
        Some(p) => params.get(p).cloned().unwrap_or(Value::Null),
        None => Value::String(text.strip_prefix('$').unwrap_or(text).to_string()),
    }
}

impl ActionCondition {
    /// One of its filters names who runs the action.
    pub fn reads_caller(&self) -> bool {
        let mut all = self.all.iter().chain(&self.any).chain(&self.none);
        all.any(|f| [ME_ROLE, ME_TEAMS].contains(&f.key.as_str()))
    }

    /// A filter that names an empty parameter has no answer: the condition fails, or an
    /// empty field would lift it (`ne`, or a filter of `none`).
    pub fn holds(
        &self,
        object: &Map<String, Value>,
        params: &Map<String, Value>,
        caller: &Caller,
    ) -> bool {
        let matches = |f: &PropertyFilter| -> Option<bool> {
            if let Some(found) = caller.matches(f) {
                return Some(found);
            }
            let value = resolve(&f.value, params);
            if value.is_null() && !f.value.is_null() {
                return None;
            }
            let (key, read) = match param_of(&f.key) {
                Some(p) => (p.to_string(), params),
                None => (f.key.clone(), object),
            };
            let op = f.op;
            Some(crate::rules::filter_matches(
                &PropertyFilter { key, op, value },
                read,
            ))
        };
        self.all.iter().all(|f| matches(f) == Some(true))
            && (self.any.is_empty() || self.any.iter().any(|f| matches(f) == Some(true)))
            && self.none.iter().all(|f| matches(f) == Some(false))
    }
}

/// Checks the conditions and the writes of `a`, declared on a type with `properties`. The
/// link types are checked when the action runs: a pack writes its types before them.
pub(super) fn check(a: &ActionDef, properties: &[PropertyDef]) -> Result<(), FieldError> {
    let named = |p: &str| a.params.iter().any(|d| d.key == p);
    let value_ok = |v: &Value| v.as_str().and_then(param_of).is_none_or(named);
    for (i, c) in a.conditions.iter().enumerate() {
        let at = |f: &str| format!("conditions.{i}.{f}");
        if c.message.trim().is_empty() {
            return Err((at("message"), FIELD_REQUIRED.into()));
        }
        check_description(&at("message"), &c.message, &c.messages)?;
        let groups = [("all", &c.all), ("any", &c.any), ("none", &c.none)];
        if groups.iter().all(|(_, g)| g.is_empty()) {
            return Err((at("all"), FIELD_REQUIRED.into()));
        }
        for (group, filters) in groups {
            for (j, f) in filters.iter().enumerate() {
                if [ME_ROLE, ME_TEAMS].contains(&f.key.as_str()) {
                    // "Not in this team" would be true of a team nobody knows, and a
                    // parameter would let the caller choose the answer.
                    if group == "none" || !matches!(f.op, FilterOp::Eq | FilterOp::In) {
                        return Err((at(&format!("{group}.{j}.op")), FIELD_INVALID.into()));
                    }
                    let known = |v: &&str| match f.key == ME_ROLE {
                        true => ROLES.contains(v),
                        false => uuid::Uuid::parse_str(v).is_ok(),
                    };
                    let list = wanted(&f.value).filter(|l| !l.is_empty());
                    let shape = f.value.is_array() == (f.op == FilterOp::In);
                    if !shape || !list.is_some_and(|l| l.iter().all(known)) {
                        return Err((at(&format!("{group}.{j}.value")), FIELD_INVALID.into()));
                    }
                    continue;
                }
                let known = match param_of(&f.key) {
                    Some(p) => named(p),
                    None => properties.iter().any(|d| d.key == f.key),
                };
                if !known {
                    return Err((at(&format!("{group}.{j}.key")), FIELD_UNKNOWN.into()));
                }
                let unary = matches!(f.op, FilterOp::Exists | FilterOp::Missing);
                if !value_ok(&f.value) || (f.value.is_null() && !unary) {
                    return Err((at(&format!("{group}.{j}.value")), FIELD_INVALID.into()));
                }
            }
        }
    }
    for (i, w) in a.writes.iter().enumerate() {
        let at = |f: &str| format!("writes.{i}.{f}");
        let target_ok = |t: &str| param_of(t).is_some_and(named);
        match w {
            ActionWrite::Set { set } => {
                for (k, v) in set {
                    let Some(d) = properties.iter().find(|d| &d.key == k) else {
                        return Err((at(&format!("set.{k}")), FIELD_UNKNOWN.into()));
                    };
                    let invalid = || (at(&format!("set.{k}")), FIELD_INVALID.to_string());
                    if d.kind.is_temporal() || (d.required && v.is_null()) || !value_ok(v) {
                        return Err(invalid());
                    }
                    if v.as_str().and_then(param_of).is_some() || v.is_null() {
                        continue;
                    }
                    let one = Map::from_iter([(k.clone(), resolve(v, &Map::new()))]);
                    check_values(std::slice::from_ref(d), &one).map_err(|_| invalid())?;
                }
            }
            ActionWrite::Link {
                target, attributes, ..
            } => {
                if !target_ok(target) {
                    return Err((at("target"), FIELD_INVALID.into()));
                }
                if let Some((k, _)) = attributes.iter().find(|(_, v)| !value_ok(v)) {
                    return Err((at(&format!("attributes.{k}")), FIELD_INVALID.into()));
                }
            }
            ActionWrite::Unlink { target, .. } => {
                if target.as_deref().is_some_and(|t| !target_ok(t)) {
                    return Err((at("target"), FIELD_INVALID.into()));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_wrong_declaration_names_its_field() {
        let with = |action: Value| {
            let def = json!({ "key": "order", "name": "Order",
                "properties": [{ "key": "status", "kind": "enum", "values": ["open", "done"] },
                               { "key": "owner", "kind": "text", "required": true }],
                "actions": [{ "key": "go", "name": "Go",
                    "params": [{ "key": "who", "kind": "text" }],
                    "conditions": action["conditions"].as_array().cloned().unwrap_or_default(),
                    "writes": action["writes"].as_array().cloned().unwrap_or_default() }] });
            let def: super::super::ObjectTypeDef = serde_json::from_value(def).unwrap();
            def.check(&|_| true).map_err(|(f, _)| f)
        };
        let good = json!({
            "conditions": [{ "all": [{ "key": "status", "op": "eq", "value": "open" },
                                     { "key": "$who", "op": "exists" }], "message": "Closed." }],
            "writes": [{ "set": { "status": "done", "owner": "$who" } },
                       { "link": "held_by", "target": "$who" }] });
        assert_eq!(with(good), Ok(()));
        let wrong = [
            (
                json!({ "writes": [{ "set": { "nope": 1 } }] }),
                "writes.0.set.nope",
            ),
            (
                json!({ "writes": [{ "set": { "status": "lost" } }] }),
                "writes.0.set.status",
            ),
            (
                json!({ "writes": [{ "set": { "owner": null } }] }),
                "writes.0.set.owner",
            ),
            (
                json!({ "writes": [{ "set": { "owner": "$whom" } }] }),
                "writes.0.set.owner",
            ),
            (
                json!({ "writes": [{ "link": "a", "target": "b" }] }),
                "writes.0.target",
            ),
            (
                json!({ "conditions": [{ "message": "x" }] }),
                "conditions.0.all",
            ),
            (
                json!({ "conditions": [{ "all": [{ "key": "status", "op": "exists" }], "message": "" }] }),
                "conditions.0.message",
            ),
            (
                json!({ "conditions": [{ "any": [{ "key": "x", "op": "exists" }], "message": "m" }] }),
                "conditions.0.any.0.key",
            ),
        ];
        for (action, field) in wrong {
            assert_eq!(with(action), Err(format!("actions.0.{field}")));
        }
    }

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn condition(v: Value) -> ActionCondition {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn every_group_of_a_condition_holds() {
        let c = condition(json!({
            "all": [{ "key": "status", "op": "eq", "value": "open" }],
            "any": [{ "key": "hours", "op": "gt", "value": 10 }, { "key": "urgent", "op": "exists" }],
            "none": [{ "key": "owner", "op": "eq", "value": "$technician" }],
            "message": "no"
        }));
        let params = map(json!({ "technician": "t1" }));
        assert!(c.holds(
            &map(json!({ "status": "open", "hours": 12 })),
            &params,
            &Caller::default()
        ));
        assert!(!c.holds(
            &map(json!({ "status": "done", "hours": 12 })),
            &params,
            &Caller::default()
        ));
        assert!(!c.holds(
            &map(json!({ "status": "open", "hours": 2 })),
            &params,
            &Caller::default()
        ));
        let own = json!({ "status": "open", "hours": 12, "owner": "t1" });
        assert!(!c.holds(&map(own), &params, &Caller::default()));
    }

    #[test]
    fn an_empty_parameter_never_lifts_a_condition() {
        let object = map(json!({ "owner": "t1" }));
        for group in ["all", "none"] {
            let op = if group == "all" { "ne" } else { "eq" };
            let c = condition(json!({
                group: [{ "key": "owner", "op": op, "value": "$technician" }], "message": "no"
            }));
            assert!(
                !c.holds(&object, &Map::new(), &Caller::default()),
                "{group}"
            );
        }
        let c = condition(json!({
            "all": [{ "key": "$hours", "op": "gte", "value": 1 }], "message": "no"
        }));
        assert!(!c.holds(&object, &Map::new(), &Caller::default()));
        assert!(c.holds(&object, &map(json!({ "hours": 2 })), &Caller::default()));
    }

    #[test]
    fn a_condition_reads_who_runs_the_action() {
        const TEAM: &str = "6f3c2d10-0000-4000-8000-000000000001";
        let caller = |role: &str, teams: &[&str]| Caller {
            role: role.into(),
            teams: teams.iter().map(|t| t.to_string()).collect(),
        };
        let c = condition(json!({
            "any": [{ "key": "$me.role", "op": "in", "value": ["owner", "admin"] },
                    { "key": "$me.teams", "op": "eq", "value": TEAM }],
            "message": "no"
        }));
        let holds = |who: Caller| c.holds(&Map::new(), &Map::new(), &who);
        assert!(holds(caller("admin", &[])));
        assert!(holds(caller("member", &[TEAM])));
        assert!(!holds(caller("member", &["other"])));
        assert!(!holds(Caller::default()));
        for (group, filter, wrong) in [
            (
                "all",
                json!({ "key": "$me.role", "op": "eq", "value": "owner" }),
                None,
            ),
            (
                "all",
                json!({ "key": "$me.role", "op": "eq", "value": "boss" }),
                Some("value"),
            ),
            (
                "all",
                json!({ "key": "$me.role", "op": "eq", "value": "$who" }),
                Some("value"),
            ),
            (
                "all",
                json!({ "key": "$me.teams", "op": "in", "value": [] }),
                Some("value"),
            ),
            (
                "all",
                json!({ "key": "$me.teams", "op": "ne", "value": TEAM }),
                Some("op"),
            ),
            (
                "none",
                json!({ "key": "$me.teams", "op": "eq", "value": TEAM }),
                Some("op"),
            ),
            (
                "all",
                json!({ "key": "$me.email", "op": "exists" }),
                Some("key"),
            ),
        ] {
            let def = json!({ "key": "order", "name": "Order", "properties": [],
                "actions": [{ "key": "go", "name": "Go", "params": [{ "key": "who", "kind": "text" }],
                              "conditions": [{ group: [filter], "message": "no" }] }] });
            let def: super::super::ObjectTypeDef = serde_json::from_value(def).unwrap();
            let want = wrong.map(|w| format!("actions.0.conditions.0.{group}.0.{w}"));
            assert_eq!(def.check(&|_| true).map_err(|(f, _)| f).err(), want);
        }
    }

    #[test]
    fn writes_read_their_shape_and_their_parameters() {
        let writes: Vec<ActionWrite> = serde_json::from_value(json!([
            { "set": { "status": "assigned" } },
            { "link": "assigned_to", "target": "$technician" },
            { "unlink": "waits_for" }
        ]))
        .unwrap();
        assert!(matches!(&writes[0], ActionWrite::Set { .. }));
        assert!(matches!(&writes[1], ActionWrite::Link { link, .. } if link == "assigned_to"));
        assert!(matches!(
            &writes[2],
            ActionWrite::Unlink { target: None, .. }
        ));
        let both = json!({ "set": {}, "link": "a", "target": "b" });
        assert!(serde_json::from_value::<ActionWrite>(both).is_err());
        let params = map(json!({ "technician": "t1" }));
        assert_eq!(resolve(&json!("$technician"), &params), "t1");
        assert_eq!(resolve(&json!("$other"), &params), Value::Null);
        assert_eq!(resolve(&json!("$$5"), &params), "$5");
        assert_eq!(resolve(&json!(5), &params), 5);
    }
}
