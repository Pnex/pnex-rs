//! A derived value (ontology-evolution.md D1444): an aggregate of the objects a path of links reaches,
//! computed at read with the rights of the reader. Never stored, never written.

use serde::{Deserialize, Serialize};

use super::aggregate::MetricOp;
use super::api::{Hop, PropertyFilter, MAX_HOPS};
use super::schema::{self, FieldError};
use super::{Names, PropertyDef};
use crate::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH, FIELD_REQUIRED};

/// Most derived values one type declares.
pub const DERIVED_MAX: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DerivedDef {
    /// Unique among the properties and derived values of the type.
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub names: Names,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub descriptions: Names,
    /// The links followed from the object, 1 to `MAX_HOPS`.
    pub path: Vec<Hop>,
    pub op: MetricOp,
    /// A number property of the objects reached; none for `count`. A derived value never
    /// reads another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub property: Option<String>,
    /// Only the objects reached that meet it.
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub filter: Option<PropertyFilter>,
}

/// The value for one object. `partial` says that some objects of the path are hidden from the
/// reader, never how many.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DerivedValue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

/// The shape of the derived values of a type beside its properties. The link types and the
/// property read are checked against the schema when the value is computed.
pub fn check(defs: &[DerivedDef], props: &[PropertyDef]) -> Result<(), FieldError> {
    if defs.len() > DERIVED_MAX {
        return Err((
            "derived".into(),
            format!("{FIELD_MAX_LENGTH}:{DERIVED_MAX}"),
        ));
    }
    for (i, d) in defs.iter().enumerate() {
        let at = |f: &str| format!("derived.{i}.{f}");
        let taken =
            props.iter().any(|p| p.key == d.key) || defs[..i].iter().any(|o| o.key == d.key);
        if !schema::valid_key(&d.key) || taken {
            return Err((at("key"), FIELD_INVALID.into()));
        }
        if d.name.trim().is_empty() {
            return Err((at("name"), FIELD_REQUIRED.into()));
        }
        schema::check_description(&at("description"), &d.description, &d.descriptions)?;
        if d.path.is_empty() || d.path.len() > MAX_HOPS {
            return Err((at("path"), FIELD_INVALID.into()));
        }
        if d.path.iter().any(|h| !schema::valid_key(&h.link_type)) {
            return Err((at("path"), FIELD_INVALID.into()));
        }
        let reads = match d.op {
            MetricOp::Count => false,
            MetricOp::CountDistinct => d.property.is_some(),
            _ => true,
        };
        if reads != d.property.is_some()
            || d.property.as_deref().is_some_and(|k| !schema::valid_key(k))
        {
            return Err((at("property"), FIELD_INVALID.into()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(v: serde_json::Value) -> DerivedDef {
        let mut base = json!({ "key": "open_jobs", "name": "Open jobs",
            "path": [{ "link_type": "located_at", "direction": "in" }], "op": "count" });
        base.as_object_mut()
            .unwrap()
            .extend(v.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn a_derived_value_follows_links_and_reads_a_number() {
        assert_eq!(check(&[def(json!({}))], &[]), Ok(()));
        let sum = def(json!({ "op": "sum", "property": "hours" }));
        assert_eq!(check(&[sum], &[]), Ok(()));
        let bad = |v| check(&[def(v)], &[]).unwrap_err().0;
        assert_eq!(bad(json!({ "op": "sum" })), "derived.0.property");
        assert_eq!(bad(json!({ "property": "hours" })), "derived.0.property");
        assert_eq!(bad(json!({ "path": [] })), "derived.0.path");
        let far = json!([{ "link_type": "a" }, { "link_type": "a" }, { "link_type": "a" },
            { "link_type": "a" }, { "link_type": "a" }]);
        assert_eq!(bad(json!({ "path": far })), "derived.0.path");
        let twice = [def(json!({})), def(json!({}))];
        assert_eq!(check(&twice, &[]).unwrap_err().0, "derived.1.key");
    }
}
