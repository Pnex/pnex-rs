//! What a change of an object type does before it is written (ontology-evolution.md D1510): the stored
//! values, and what reads or writes the type. Pure and deterministic, no LLM.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::conversion::{same_rules, Breaking, Conversion};
use super::{ObjectTypeDef, PropertyDef, PropertyKind};

/// Longest reason of a lock.
pub const LOCK_REASON_MAX: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    /// It names the type, nothing it reads changes.
    None,
    /// It still runs, on other rules or values: to read again.
    Changed,
    /// It names something the new definition no longer has.
    Broken,
}

/// A rule of the type that is not in the list of its properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TypeRule {
    /// The least role that writes its objects.
    WriteRole,
    Containment,
    /// Another one: dates, role of the type, classification of the title, links refused.
    Other,
    /// A step kept to a person may no longer be.
    PersonOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DependentKind {
    /// Its deployed version.
    Flow,
    Rule,
    Dashboard,
    /// Its live blocks.
    Page,
    App,
    Agent,
    /// A pipeline that reads or writes objects.
    Import,
    /// A saved filter or an object set.
    ObjectSet,
    /// The policy that limits which objects a member sees (D1442).
    RowPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Dependent {
    pub kind: DependentKind,
    pub id: String,
    pub name: String,
    pub effect: Effect,
    /// Properties and actions of the type behind the effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<String>,
}

/// Dependents the reader may not see, counted and never named.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HiddenDependents {
    pub broken: i64,
    pub changed: i64,
    pub none: i64,
}

/// The organization refuses any breaking change of the type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TypeLock {
    pub reason: String,
    /// Who set it; absent once they left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub at: String,
}

/// Body of `PUT /ontology/types/{key}/lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TypeLockInput {
    pub locked: bool,
    /// Why, to lock as to unlock.
    pub reason: String,
}

/// A locked type that stops a pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LockedType {
    pub type_key: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TypePlan {
    pub type_key: String,
    /// The version the change applies on.
    pub base_version: i32,
    /// Joined to the write as `plan`; another version, definition, conversion, dependent or
    /// lock gives another one. The number of objects does not count.
    pub fingerprint: String,
    pub effect: Effect,
    /// Only a person applies it.
    pub needs_person: bool,
    /// Live objects of the type.
    pub objects: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    /// Rules of the type the change touches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<TypeRule>,
    /// Stored values the new definition refuses: each asks for a conversion.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversions_needed: Vec<Breaking>,
    /// What stays wrong once the given conversions are applied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<Breaking>,
    /// What names the type, the worst effect first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependents: Vec<Dependent>,
    pub hidden: HiddenDependents,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<TypeLock>,
}

/// Where a document names an object type.
const TYPE_FIELDS: &[&str] = &[
    "type_key",
    "object_type",
    "object_types",
    "type_keys",
    "to_type",
    "types",
    "from_types",
    "to_types",
];
/// Text for people or for the engine: a property key found there says nothing.
const LABEL_FIELDS: &[&str] = &["id", "title", "label", "name", "names", "description"];

/// Objects whose keys are property keys; elsewhere a key belongs to the format.
const MAP_FIELDS: &[&str] = &["properties", "values", "attributes", "set", "defaults"];

/// What a new definition changes for those who read or write the type.
#[derive(Debug, Default)]
pub struct TypeDiff {
    pub key: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Same key, other rules.
    pub changed: Vec<String>,
    pub rules: Vec<TypeRule>,
    /// Keys whose mention breaks: removed or of another kind; removed actions.
    gone: BTreeSet<String>,
    /// Property → values taken out of its list.
    values: Vec<(String, Vec<String>)>,
    /// Now required and not before.
    required: Vec<String>,
    /// A rule of the whole type changes (who writes, containment, role, dates).
    whole: bool,
}

/// Effect found in one document, by its cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Touch {
    pub effect: Effect,
    pub properties: BTreeSet<String>,
}

impl Touch {
    fn none() -> Self {
        Self {
            effect: Effect::None,
            properties: BTreeSet::new(),
        }
    }

    fn add(&mut self, effect: Effect, property: &str) {
        self.effect = self.effect.max(effect);
        self.properties.insert(property.to_string());
    }
}

/// The part of a property that whoever reads its values depends on.
fn same_for_readers(a: &PropertyDef, b: &PropertyDef) -> bool {
    // Values added to a list leave the ones already read as they were.
    let optional = |p: &PropertyDef| PropertyDef {
        required: false,
        ..p.clone()
    };
    same_rules(&optional(a), &optional(b))
        && (a.required || !b.required)
        && a.unique == b.unique
        && a.unique_with == b.unique_with
        && a.classification == b.classification
        && a.transitions == b.transitions
}

impl TypeDiff {
    pub fn new(old: &ObjectTypeDef, new: &ObjectTypeDef) -> Self {
        let mut d = Self {
            key: new.key.clone(),
            ..Self::default()
        };
        for p in &new.properties {
            if !old.properties.iter().any(|o| o.key == p.key) {
                d.added.push(p.key.clone());
                if p.required {
                    d.required.push(p.key.clone());
                }
            }
        }
        for o in &old.properties {
            let Some(n) = new.properties.iter().find(|n| n.key == o.key) else {
                d.removed.push(o.key.clone());
                d.gone.insert(o.key.clone());
                continue;
            };
            if same_for_readers(o, n) {
                continue;
            }
            d.changed.push(o.key.clone());
            if n.required && !o.required {
                d.required.push(o.key.clone());
            }
            if let (PropertyKind::Enum { values: a }, PropertyKind::Enum { values: b }) =
                (&o.kind, &n.kind)
            {
                let lost = a.iter().filter(|v| !b.contains(v)).cloned().collect();
                d.values.push((o.key.clone(), lost));
            }
            let dates = o.kind.is_temporal() && n.kind.is_temporal();
            if !dates && std::mem::discriminant(&o.kind) != std::mem::discriminant(&n.kind) {
                d.gone.insert(o.key.clone());
            }
        }
        for a in &old.actions {
            match new.actions.iter().find(|n| n.key == a.key) {
                None => {
                    d.removed.push(a.key.clone());
                    d.gone.insert(a.key.clone());
                }
                Some(n) if n != a => d.changed.push(a.key.clone()),
                Some(_) => {}
            }
        }
        d.whole = rest(old) != rest(new);
        d.rules = rules(old, new);
        d
    }

    /// What the change does to a document cut in `parts`, each scanned alone: two parts of
    /// one flow may name two types that share a property key. `None`: it does not depend on
    /// the type. `sets`: the object sets of the type, and what the change does to them.
    ///
    /// Code is text: a property named there is « changed », never « broken ».
    pub fn touch(
        &self,
        kind: DependentKind,
        parts: &[Value],
        sets: &BTreeMap<String, Touch>,
    ) -> Option<Touch> {
        let mut out = Touch::none();
        let mut named = false;
        for part in parts {
            let used: Vec<&Touch> = sets
                .iter()
                .filter(|(key, _)| field_names(part, &["object_set"], key))
                .map(|(_, t)| t)
                .collect();
            let import = kind == DependentKind::Import;
            let typed = field_names(part, TYPE_FIELDS, &self.key)
                || (import && field_names(part, &["type"], &self.key));
            if !typed && used.is_empty() {
                continue;
            }
            named = true;
            for t in used {
                out.effect = out.effect.max(t.effect);
                out.properties.extend(t.properties.iter().cloned());
            }
            self.scan(part, &mut out);
            if import {
                self.scan_mapping(part, &mut out);
            }
        }
        // Prompts, functions, SQL: the type and a property it changes, as words.
        if named || parts.iter().any(|p| has_word(p, &self.key)) {
            for k in self.removed.iter().chain(&self.changed) {
                if parts.iter().any(|p| has_word(p, k)) {
                    out.add(Effect::Changed, k);
                    named = true;
                }
            }
        }
        if named && self.whole {
            out.effect = out.effect.max(Effect::Changed);
        }
        named.then_some(out)
    }

    fn scan(&self, part: &Value, out: &mut Touch) {
        for k in self.removed.iter().chain(&self.changed) {
            if !mentions(part, k) {
                continue;
            }
            let lost = self.values.iter().find(|(p, _)| p == k);
            let lost = lost.is_some_and(|(_, v)| v.iter().any(|v| mentions(part, v)));
            let effect = match self.gone.contains(k) || lost {
                true => Effect::Broken,
                false => Effect::Changed,
            };
            out.add(effect, k);
        }
    }

    /// A mapping that creates objects without a property that becomes required.
    fn scan_mapping(&self, part: &Value, out: &mut Touch) {
        let Some(filled) = part.get("properties").and_then(Value::as_object) else {
            return;
        };
        for k in self.required.iter().filter(|k| !filled.contains_key(*k)) {
            out.add(Effect::Broken, k);
        }
    }
}

fn rules(old: &ObjectTypeDef, new: &ObjectTypeDef) -> Vec<TypeRule> {
    let other = |d: &ObjectTypeDef| ObjectTypeDef {
        write_role: old.write_role,
        may_contain: None,
        may_be_contained_in: None,
        ..rest(d)
    };
    let contains = old.may_contain != new.may_contain;
    let person = super::schema::performer_lifted(&old.properties, &new.properties);
    [
        (old.write_role != new.write_role, TypeRule::WriteRole),
        (
            contains || old.may_be_contained_in != new.may_be_contained_in,
            TypeRule::Containment,
        ),
        (other(old) != other(new), TypeRule::Other),
        (person.is_some(), TypeRule::PersonOnly),
    ]
    .into_iter()
    .filter_map(|(touched, rule)| touched.then_some(rule))
    .collect()
}

/// The definition without what is compared apart, nor what only people read.
fn rest(d: &ObjectTypeDef) -> ObjectTypeDef {
    ObjectTypeDef {
        name: String::new(),
        names: Default::default(),
        description: String::new(),
        descriptions: Default::default(),
        icon: String::new(),
        color: None,
        // The lifecycle changes no value: deploys and forms warn of it (D1447).
        lifecycle: Default::default(),
        // Derived values are computed at read, never stored (D1444).
        derived: Vec::new(),
        implements: Default::default(),
        properties: Vec::new(),
        actions: Vec::new(),
        clues: Vec::new(),
        ..d.clone()
    }
}

/// Does one of `fields`, at any depth, hold `name` (alone or in a list)?
fn field_names(v: &Value, fields: &[&str], name: &str) -> bool {
    let holds = |v: &Value| match v {
        Value::String(s) => s == name,
        Value::Array(a) => a.iter().any(|e| e.as_str() == Some(name)),
        _ => false,
    };
    match v {
        Value::Object(m) => m.iter().any(|(k, v)| {
            (fields.contains(&k.as_str()) && holds(v)) || field_names(v, fields, name)
        }),
        Value::Array(a) => a.iter().any(|v| field_names(v, fields, name)),
        _ => false,
    }
}

/// Is `key` a string, an object key or a step of a path (`properties.<key>`) of `v`?
pub(crate) fn mentions(v: &Value, key: &str) -> bool {
    match v {
        Value::String(s) => {
            s == key || (!s.contains(char::is_whitespace) && s.split('.').any(|p| p == key))
        }
        Value::Array(a) => a.iter().any(|v| mentions(v, key)),
        Value::Object(m) => m.iter().any(|(k, v)| {
            let map = MAP_FIELDS.contains(&k.as_str());
            (map && v.get(key).is_some())
                || (!LABEL_FIELDS.contains(&k.as_str()) && mentions(v, key))
        }),
        _ => false,
    }
}

/// Is `word` a whole word of a text of `v`?
fn has_word(v: &Value, word: &str) -> bool {
    let inside = |c: char| c.is_alphanumeric() || c == '_';
    match v {
        Value::String(s) => s
            .match_indices(word)
            .any(|(i, _)| !s[..i].ends_with(inside) && !s[i + word.len()..].starts_with(inside)),
        Value::Array(a) => a.iter().any(|v| has_word(v, word)),
        Value::Object(m) => m
            .iter()
            .any(|(k, v)| !LABEL_FIELDS.contains(&k.as_str()) && has_word(v, word)),
        _ => false,
    }
}

/// What the plan depends on, for the server to hash. `dependents` holds every one of them,
/// so that two readers with other rights get the same fingerprint. No count: objects that
/// arrive meanwhile do not void a plan.
pub fn fingerprint_text(
    base_version: i32,
    def: &ObjectTypeDef,
    conversions: &[Conversion],
    breaking: &[Breaking],
    dependents: &[Dependent],
    lock: Option<&TypeLock>,
) -> String {
    let reasons: BTreeSet<_> = breaking.iter().map(|b| (&b.property, b.reason)).collect();
    let touched: BTreeSet<_> = dependents
        .iter()
        .map(|d| (d.kind, &d.id, d.effect))
        .collect();
    let lock = lock.map(|l| (&l.reason, &l.at));
    let parts = (base_version, def, conversions, reasons, touched, lock);
    serde_json::to_string(&parts).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(v: Value) -> ObjectTypeDef {
        serde_json::from_value(v).unwrap()
    }

    fn pump(properties: Value) -> ObjectTypeDef {
        def(json!({ "key": "pump", "name": "Pump", "properties": properties }))
    }

    fn touch(d: &TypeDiff, kind: DependentKind, parts: Value) -> Option<(Effect, Vec<String>)> {
        d.touch(kind, parts.as_array().unwrap(), &BTreeMap::new())
            .map(|t| (t.effect, t.properties.into_iter().collect()))
    }

    fn some(e: Effect, p: &[&str]) -> Option<(Effect, Vec<String>)> {
        Some((e, p.iter().map(|p| p.to_string()).collect()))
    }

    fn change() -> TypeDiff {
        let old = pump(json!([
            { "key": "hours", "kind": "number" },
            { "key": "phone", "kind": "text" },
            { "key": "state", "kind": "enum", "values": ["open", "late", "done"] },
            { "key": "site", "kind": "text" }
        ]));
        let new = pump(json!([
            { "key": "hours", "kind": "number", "max": 10.0 },
            { "key": "state", "kind": "enum", "values": ["open", "done", "new"] },
            { "key": "site", "kind": "text", "description": "Where it is" },
            { "key": "owner", "kind": "text", "required": true }
        ]));
        TypeDiff::new(&old, &new)
    }

    #[test]
    fn a_definition_only_people_read_changes_nothing() {
        let old = pump(json!([{ "key": "site", "kind": "text" }]));
        let mut new = pump(json!([
            // The constraint it cites is copied in (D1446): the citation alone changes nothing.
            { "key": "site", "kind": "text", "name": "Site", "description": "Where", "constraint": "place" },
            { "key": "note", "kind": "text" }
        ]));
        new.description = "A pump".into();
        // The look in a case graph (cases.md D1511) is read by people only.
        new.icon = "flag".into();
        new.color = Some("cat-3".into());
        let d = TypeDiff::new(&old, &new);
        assert_eq!((d.added.len(), d.removed.len(), d.changed.len()), (1, 0, 0));
        assert!(!d.whole && d.rules.is_empty(), "{:?}", d.rules);
        let flow = json!([{ "object_type": "pump", "filters": [{ "key": "site" }] }]);
        assert_eq!(
            touch(&d, DependentKind::Flow, flow),
            some(Effect::None, &[])
        );
    }

    #[test]
    fn a_removed_property_breaks_what_names_it() {
        let d = change();
        let k = DependentKind::Flow;
        let by = |key: &str| json!([{ "object_type": "pump", "filters": [{ "key": key }] }]);
        assert_eq!(touch(&d, k, by("phone")), some(Effect::Broken, &["phone"]));
        assert_eq!(
            touch(&d, k, by("properties.phone")),
            some(Effect::Broken, &["phone"])
        );
        assert_eq!(touch(&d, k, by("hours")), some(Effect::Changed, &["hours"]));
        assert_eq!(touch(&d, k, by("site")), some(Effect::None, &[]));
        // Another type with the same property key, and a label that looks like one.
        assert_eq!(
            touch(
                &d,
                k,
                json!([{ "object_type": "person", "keys": ["phone"] }])
            ),
            None
        );
        assert_eq!(
            touch(&d, k, json!([{ "object_type": "pump", "label": "phone" }])),
            some(Effect::None, &[])
        );
    }

    #[test]
    fn a_value_taken_out_of_a_list_breaks_only_who_names_it() {
        let d = change();
        let filter = |v: &str| json!([{ "type_key": "pump", "filters": [{ "key": "state", "value": [v] }] }]);
        let k = DependentKind::Rule;
        assert_eq!(
            touch(&d, k, filter("late")),
            some(Effect::Broken, &["state"])
        );
        assert_eq!(
            touch(&d, k, filter("open")),
            some(Effect::Changed, &["state"])
        );
    }

    #[test]
    fn code_that_names_a_property_is_to_read_again() {
        let d = change();
        let k = DependentKind::Flow;
        let parts = json!([{ "object_type": "pump" }, { "code": "return msg.phone + 1" }]);
        assert_eq!(touch(&d, k, parts), some(Effect::Changed, &["phone"]));
        let other = json!([{ "object_type": "pump" }, { "code": "return msg.phones" }]);
        assert_eq!(touch(&d, k, other), some(Effect::None, &[]));
        let prompt = json!(["Read the pump, then its phone."]);
        assert_eq!(
            touch(&d, DependentKind::Agent, prompt),
            some(Effect::Changed, &["phone"])
        );
        assert_eq!(
            touch(&d, DependentKind::Agent, json!(["Read the pump."])),
            None
        );
    }

    #[test]
    fn an_import_that_does_not_fill_a_required_property_breaks() {
        let d = change();
        let map = |p: Value| json!([{ "type": "pump", "key": "site", "properties": p }]);
        let k = DependentKind::Import;
        assert_eq!(
            touch(&d, k, map(json!({ "site": {} }))),
            some(Effect::Broken, &["owner"])
        );
        assert_eq!(
            touch(&d, k, map(json!({ "site": {}, "owner": {} }))),
            some(Effect::None, &[])
        );
    }

    #[test]
    fn who_reads_a_broken_set_breaks_with_it() {
        let d = change();
        let mut broken = Touch::none();
        broken.add(Effect::Broken, "phone");
        let sets = BTreeMap::from([("late_pumps".to_string(), broken.clone())]);
        let parts = [json!({ "object_set": "late_pumps" })];
        assert_eq!(d.touch(DependentKind::Rule, &parts, &sets), Some(broken));
        assert_eq!(
            d.touch(DependentKind::Rule, &[json!({ "object_set": "x" })], &sets),
            None
        );
    }

    #[test]
    fn a_removed_action_and_a_rule_of_the_whole_type_count() {
        let old = def(json!({ "key": "pump", "actions": [{ "key": "stop", "name": "Stop" }] }));
        let mut new = pump(json!([]));
        let part = json!([{ "object_type": "pump", "action": "stop" }]);
        let k = DependentKind::Flow;
        assert_eq!(
            touch(&TypeDiff::new(&old, &new), k, part.clone()),
            some(Effect::Broken, &["stop"])
        );
        new.actions = old.actions.clone();
        new.write_role = super::super::WriteRole::Admin;
        assert_eq!(
            touch(&TypeDiff::new(&old, &new), k, part),
            some(Effect::Changed, &[])
        );
    }

    #[test]
    fn the_fingerprint_ignores_counts_and_order() {
        let new = pump(json!([]));
        let b = |count| Breaking {
            property: "hours".into(),
            reason: super::super::conversion::BreakReason::Removed,
            count,
            examples: vec![],
        };
        let dep = |id: &str, effect| Dependent {
            kind: DependentKind::Flow,
            id: id.into(),
            name: "Night".into(),
            effect,
            properties: vec![],
        };
        let f = |v, b: &[Breaking], d: &[Dependent]| fingerprint_text(v, &new, &[], b, d, None);
        let two = [dep("1", Effect::None), dep("2", Effect::Broken)];
        let turned = [two[1].clone(), two[0].clone()];
        assert_eq!(f(1, &[b(3)], &two), f(1, &[b(9)], &turned));
        assert_ne!(f(1, &[b(3)], &two), f(2, &[b(3)], &two));
        assert_ne!(f(1, &[b(3)], &two), f(1, &[b(3)], &two[..1]));
    }

    #[test]
    fn a_plan_names_the_rules_a_change_touches() {
        let step = |by: Value| {
            def(
                json!({ "key": "pump", "name": "Pump", "write_role": "admin", "properties": [
                { "key": "state", "kind": "enum", "values": ["a", "b"],
                  "transitions": [{ "from": "a", "to": "b", "by": by }] }
            ] }),
            )
        };
        let old = step(json!("human"));
        let mut new = step(Value::Null);
        assert_eq!(TypeDiff::new(&old, &new).rules, [TypeRule::PersonOnly]);
        new.write_role = Default::default();
        new.role = Some("asset".into());
        let all = [TypeRule::WriteRole, TypeRule::Other, TypeRule::PersonOnly];
        assert_eq!(TypeDiff::new(&old, &new).rules, all);
        assert!(TypeDiff::new(&old, &old).rules.is_empty());
    }
}
