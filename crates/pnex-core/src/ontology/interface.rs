//! Interfaces (ontology-evolution.md D1443): what several types have in common. A pack declares an
//! interface and its fields; a type implements it and says which of its properties fills
//! each field. A query and the ends of a link accept an interface in the place of a type.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::action_write::{ActionCondition, ActionWrite};
use super::schema::{self, FieldError, PropertyKind};
use super::{ActionDef, Names, ObjectTypeDef, PropertyDef};
use crate::err_codes::{FIELD_INVALID, FIELD_REQUIRED};

/// Interface key → field → the property of the type that fills it.
pub type Implements = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct InterfaceDef {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub names: Names,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub descriptions: Names,
    /// The interfaces this one adds to: a type that implements it implements them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extends: Vec<String>,
    /// What an implementing type must have: a key and a kind each.
    #[serde(default)]
    pub fields: Vec<PropertyDef>,
    /// Actions every implementing type gets; their conditions and writes name fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionDef>,
}

/// The keys of `def.implements` and the properties they name are valid. Whether a property
/// has the kind of its field is checked when a pack is read, where the interface is known.
pub fn check(def: &ObjectTypeDef) -> Result<(), FieldError> {
    for (i, fields) in &def.implements {
        let at = format!("implements.{i}");
        if !schema::valid_key(i) {
            return Err((at, FIELD_INVALID.into()));
        }
        for (field, prop) in fields {
            if !schema::valid_key(field) || !def.properties.iter().any(|p| &p.key == prop) {
                return Err((format!("{at}.{field}"), FIELD_INVALID.into()));
            }
        }
    }
    Ok(())
}

/// Completes `def.implements` from the interfaces `known`: each interface it names, and those
/// they extend, maps every field to a property of the same kind (same key when not said).
/// `Err` is the path of what does not fit.
pub fn resolve(def: &mut ObjectTypeDef, known: &[InterfaceDef]) -> Result<(), String> {
    let mut todo: Vec<(String, BTreeMap<String, String>)> =
        std::mem::take(&mut def.implements).into_iter().collect();
    let mut done = Implements::new();
    // The copies of an earlier read (an exported pack) come again from their interface.
    def.actions.retain(|a| a.interface.is_empty());
    while let Some((key, said)) = todo.pop() {
        if done.contains_key(&key) {
            continue;
        }
        let iface = known
            .iter()
            .find(|i| i.key == key)
            .ok_or_else(|| format!("{}: unknown interface {key}", def.key))?;
        let mut fields = BTreeMap::new();
        for f in &iface.fields {
            let prop = said.get(&f.key).unwrap_or(&f.key);
            // A state field (D1443) lists its values: the type's enum has each of them.
            let has_values = |p: &PropertyDef| match (&f.kind, &p.kind) {
                (PropertyKind::Enum { values: want }, PropertyKind::Enum { values }) => {
                    want.iter().all(|v| values.contains(v))
                }
                _ => true,
            };
            let fits = def.properties.iter().any(|p| {
                &p.key == prop
                    && std::mem::discriminant(&p.kind) == std::mem::discriminant(&f.kind)
                    && p.many == f.many
                    && has_values(p)
            });
            if !fits {
                return Err(format!(
                    "{}: {key}.{} needs a property like it",
                    def.key, f.key
                ));
            }
            fields.insert(f.key.clone(), prop.clone());
        }
        if let Some(extra) = said.keys().find(|k| !fields.contains_key(*k)) {
            return Err(format!("{}: {key} has no field {extra}", def.key));
        }
        for a in &iface.actions {
            if def.actions.iter().any(|d| d.key == a.key) {
                return Err(format!("{}: action {} twice", def.key, a.key));
            }
            let a = with_properties(a, &fields)
                .map_err(|k| format!("{}: {key}.{} names no field {k}", def.key, a.key))?;
            def.actions.push(ActionDef {
                interface: key.clone(),
                ..a
            });
        }
        todo.extend(iface.extends.iter().map(|e| (e.clone(), BTreeMap::new())));
        done.insert(key, fields);
    }
    def.implements = done;
    Ok(())
}

/// The action of an interface on one type: each field its conditions and writes name
/// becomes the property that fills it. `Err` is a key that names no field.
fn with_properties(a: &ActionDef, fields: &BTreeMap<String, String>) -> Result<ActionDef, String> {
    let prop = |k: &str| match k.starts_with('$') {
        true => Ok(k.to_string()),
        false => fields.get(k).cloned().ok_or_else(|| k.to_string()),
    };
    let mut a = a.clone();
    for c in &mut a.conditions {
        let ActionCondition { all, any, none, .. } = c;
        for f in all.iter_mut().chain(any.iter_mut()).chain(none.iter_mut()) {
            f.key = prop(&f.key)?;
        }
    }
    for w in &mut a.writes {
        if let ActionWrite::Set { set } = w {
            *set = std::mem::take(set)
                .into_iter()
                .map(|(k, v)| Ok((prop(&k)?, v)))
                .collect::<Result<_, String>>()?;
        }
    }
    Ok(a)
}

/// An interface has a key, a name and fields with valid keys.
pub fn check_def(i: &InterfaceDef) -> Result<(), FieldError> {
    if !schema::valid_key(&i.key) {
        return Err(("key".into(), FIELD_INVALID.into()));
    }
    if i.name.trim().is_empty() {
        return Err(("name".into(), FIELD_REQUIRED.into()));
    }
    if i.fields.iter().any(|f| !schema::valid_key(&f.key)) {
        return Err(("fields".into(), FIELD_INVALID.into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn iface(v: serde_json::Value) -> InterfaceDef {
        serde_json::from_value(v).unwrap()
    }

    fn pump(implements: serde_json::Value) -> ObjectTypeDef {
        serde_json::from_value(json!({ "key": "pump", "name": "Pump", "implements": implements,
            "properties": [{ "key": "serial", "kind": "text" }, { "key": "rated", "kind": "number" }] }))
        .unwrap()
    }

    #[test]
    fn a_type_maps_each_field_and_gets_the_interfaces_extended() {
        let known = [
            iface(
                json!({ "key": "asset", "name": "Asset", "fields": [{ "key": "serial", "kind": "text" }] }),
            ),
            iface(
                json!({ "key": "rated_asset", "name": "Rated", "extends": ["asset"],
                "fields": [{ "key": "rating", "kind": "number" }] }),
            ),
        ];
        let mut t = pump(json!({ "rated_asset": { "rating": "rated" } }));
        resolve(&mut t, &known).unwrap();
        assert_eq!(t.implements["rated_asset"]["rating"], "rated");
        assert_eq!(
            t.implements["asset"]["serial"], "serial",
            "extended, same key"
        );
        assert_eq!(check(&t), Ok(()));

        let wrong_kind = json!({ "rated_asset": { "rating": "serial" } });
        assert!(resolve(&mut pump(wrong_kind), &known).is_err());
        assert!(resolve(&mut pump(json!({ "unknown": {} })), &known).is_err());
        let no_field = json!({ "asset": { "colour": "serial" } });
        assert!(resolve(&mut pump(no_field), &known).is_err());
        let missing = pump(json!({ "asset": { "serial": "nowhere" } }));
        assert_eq!(check(&missing).unwrap_err().0, "implements.asset.serial");
    }

    #[test]
    fn a_state_field_needs_each_of_its_values_on_the_type() {
        let known = [iface(json!({ "key": "running", "name": "Running",
            "fields": [{ "key": "state", "kind": "enum", "values": ["in_service", "stopped"] }] }))];
        let typed = |values: serde_json::Value| -> ObjectTypeDef {
            serde_json::from_value(json!({ "key": "pump", "name": "Pump",
                "implements": { "running": { "state": "status" } },
                "properties": [{ "key": "status", "kind": "enum", "values": values }] }))
            .unwrap()
        };
        assert!(resolve(
            &mut typed(json!(["in_service", "stopped", "scrapped"])),
            &known
        )
        .is_ok());
        assert!(
            resolve(&mut typed(json!(["in_service"])), &known).is_err(),
            "stopped missing"
        );
    }

    #[test]
    fn an_interface_action_reaches_each_type_with_its_properties() {
        let known = [iface(json!({ "key": "asset", "name": "Asset",
            "fields": [{ "key": "code", "kind": "text" }],
            "actions": [{ "key": "recode", "name": "Recode",
                "params": [{ "key": "to", "kind": "text" }],
                "conditions": [{ "all": [{ "key": "code", "op": "exists" }], "message": "No code." }],
                "writes": [{ "set": { "code": "$to" } }] }] }))];
        let mut t = pump(json!({ "asset": { "code": "serial" } }));
        resolve(&mut t, &known).unwrap();
        let a = t.action("recode").unwrap();
        assert_eq!(a.interface, "asset");
        assert_eq!(a.conditions[0].all[0].key, "serial");
        assert_eq!(
            serde_json::to_value(&a.writes).unwrap(),
            json!([{ "set": { "serial": "$to" } }])
        );

        let mut again = t.clone();
        resolve(&mut again, &known).unwrap();
        assert_eq!(
            again.actions, t.actions,
            "a copy read again is not a second action"
        );
        let mut twice = pump(json!({ "asset": { "code": "serial" } }));
        twice.actions = vec![ActionDef {
            interface: String::new(),
            ..a.clone()
        }];
        assert!(
            resolve(&mut twice, &known).is_err(),
            "the type declares it already"
        );
        let mut bad = known[0].clone();
        bad.actions[0].writes = serde_json::from_value(json!([{ "set": { "rated": 1 } }])).unwrap();
        assert!(resolve(&mut pump(json!({ "asset": { "code": "serial" } })), &[bad]).is_err());
    }
}
