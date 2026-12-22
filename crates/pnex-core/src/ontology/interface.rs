//! Interfaces (ontology.md D1443): what several types have in common. A pack declares an
//! interface and its fields; a type implements it and says which of its properties fills
//! each field. A query and the ends of a link accept an interface in the place of a type.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::schema::{self, FieldError};
use super::{Names, ObjectTypeDef, PropertyDef};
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
            let fits = def.properties.iter().any(|p| {
                &p.key == prop
                    && std::mem::discriminant(&p.kind) == std::mem::discriminant(&f.kind)
                    && p.many == f.many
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
        todo.extend(iface.extends.iter().map(|e| (e.clone(), BTreeMap::new())));
        done.insert(key, fields);
    }
    def.implements = done;
    Ok(())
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
}
