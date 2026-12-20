//! What becomes of the stored values when a type changes (ontology.md D1437): a change
//! that makes a stored value wrong, or removes a property that holds one, is refused
//! without a conversion.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::schema::{check_values, valid_date, valid_date_time, FieldError, FIELD_UNKNOWN};
use super::{PropertyDef, PropertyKind};
use crate::err_codes::FIELD_INVALID;

/// Most conversions one change of a type carries.
pub const CONVERSIONS_MAX: usize = 100;
/// Objects named per refused property.
pub const EXAMPLES_MAX: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ConversionOp {
    /// Reads the value as the new kind (`"12"` → `12`).
    Cast,
    /// Puts the value in the property `to`, which must be empty, cast to its kind.
    Move,
    /// Gives `value` to the objects that hold none.
    Fill,
    /// Removes the value: every one when the property leaves the type, else only those
    /// the new definition refuses.
    Drop,
}

/// What to do with the stored values of one property. They apply in the order given.
// No tagged enum: one carrying a `Value` breaks under serde_json `arbitrary_precision`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Conversion {
    pub property: String,
    pub op: ConversionOp,
    /// `move` only: the property that receives the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `fill` only: the value given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// Why stored values block a change of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BreakReason {
    /// The property leaves the type and still holds values.
    Removed,
    /// The new definition refuses the values.
    Invalid,
    /// The property becomes required and these objects hold none.
    Missing,
    /// `move`: the receiving property already holds a value.
    Occupied,
    /// Link types: one end holds several open links.
    Cardinality,
    /// Link types: open links join types the new definition does not admit.
    Ends,
}

/// A property (`from_types`, `to_types`, `one_target`, `one_source` for the rules of a
/// link type) whose stored values block the change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Breaking {
    pub property: String,
    pub reason: BreakReason,
    /// Objects (or links) touched.
    pub count: i64,
    /// Ids of some of these objects (the source of a link), never their values: opening
    /// one applies the reader's own rights.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<String>,
}

/// The part of a definition that decides whether a stored value is right.
fn same_rules(a: &PropertyDef, b: &PropertyDef) -> bool {
    let kind = match (&a.kind, &b.kind) {
        // The unit does not change which numbers are accepted.
        (
            PropertyKind::Number { min, max, .. },
            PropertyKind::Number {
                min: m2, max: x2, ..
            },
        ) => min == m2 && max == x2,
        (PropertyKind::Enum { values: a }, PropertyKind::Enum { values: b }) => {
            a.iter().all(|v| b.contains(v))
        }
        (a, b) if a.is_temporal() && b.is_temporal() => true,
        (a, b) => a == b,
    };
    kind && (a.required || !b.required)
        && a.normalize == b.normalize
        && a.normalize_by == b.normalize_by
}

/// A change of definitions and what to do with the values: built once, applied to each
/// stored document.
pub struct Plan<'a> {
    new: &'a [PropertyDef],
    conversions: &'a [Conversion],
    /// Keys whose stored values must be checked, removed ones included.
    touched: Vec<&'a str>,
}

impl<'a> Plan<'a> {
    /// Checks the conversions against both definitions; the error names
    /// `conversions.<i>.<field>`.
    pub fn new(
        old: &'a [PropertyDef],
        new: &'a [PropertyDef],
        conversions: &'a [Conversion],
    ) -> Result<Self, FieldError> {
        if conversions.len() > CONVERSIONS_MAX {
            return Err(("conversions".into(), FIELD_INVALID.into()));
        }
        let def = |k: &str| new.iter().find(|d| d.key == k);
        for (i, c) in conversions.iter().enumerate() {
            let bad = |f: &str, token: &str| (format!("conversions.{i}.{f}"), token.to_string());
            if def(&c.property).is_none() && !old.iter().any(|d| d.key == c.property) {
                return Err(bad("property", FIELD_UNKNOWN));
            }
            if c.to.is_some() != (c.op == ConversionOp::Move) {
                return Err(bad("to", FIELD_INVALID));
            }
            if c.value.is_some() != (c.op == ConversionOp::Fill) {
                return Err(bad("value", FIELD_INVALID));
            }
            match c.op {
                ConversionOp::Cast if def(&c.property).is_none() => {
                    return Err(bad("property", FIELD_UNKNOWN));
                }
                ConversionOp::Move
                    if c.to.as_deref() == Some(c.property.as_str())
                        || !c
                            .to
                            .as_deref()
                            .and_then(def)
                            .is_some_and(|d| !d.kind.is_temporal()) =>
                {
                    return Err(bad("to", FIELD_INVALID));
                }
                ConversionOp::Fill => {
                    let Some(d) = def(&c.property) else {
                        return Err(bad("property", FIELD_UNKNOWN));
                    };
                    let value = c.value.clone().unwrap_or_default();
                    if fits(d, &value).is_none() {
                        return Err(bad("value", FIELD_INVALID));
                    }
                }
                _ => {}
            }
        }
        let mut touched: Vec<&str> = old
            .iter()
            .filter(|o| !def(&o.key).is_some_and(|n| same_rules(o, n)))
            .chain(
                new.iter()
                    .filter(|n| n.required && !old.iter().any(|o| o.key == n.key)),
            )
            .map(|d| d.key.as_str())
            .collect();
        for c in conversions {
            touched.extend(std::iter::once(c.property.as_str()).chain(c.to.as_deref()));
        }
        touched.sort_unstable();
        touched.dedup();
        Ok(Self {
            new,
            conversions,
            touched,
        })
    }

    /// No stored value can be wrong: nothing to read.
    pub fn is_noop(&self) -> bool {
        self.touched.is_empty()
    }

    fn def(&self, key: &str) -> Option<&'a PropertyDef> {
        self.new.iter().find(|d| d.key == key)
    }

    /// Definitions whose values this change checks.
    pub fn touched_defs(&self) -> impl Iterator<Item = &'a PropertyDef> + '_ {
        self.touched.iter().filter_map(|k| self.def(k))
    }

    /// Converts one stored document in place; returns what still blocks the change.
    pub fn apply(&self, props: &mut Map<String, Value>) -> Vec<(String, BreakReason)> {
        let mut blocked = Vec::new();
        for c in self.conversions {
            let held = props.get(&c.property).filter(|v| !v.is_null()).cloned();
            match (c.op, held) {
                (ConversionOp::Cast, Some(v)) => {
                    if let Some(v) = self.def(&c.property).and_then(|d| cast(d, &v)) {
                        props.insert(c.property.clone(), v);
                    }
                }
                (ConversionOp::Move, Some(v)) => {
                    let Some(to) = c.to.as_deref() else { continue };
                    if props.get(to).is_some_and(|t| !t.is_null() && *t != v) {
                        blocked.push((to.to_string(), BreakReason::Occupied));
                        continue;
                    }
                    props.remove(&c.property);
                    let v = self.def(to).and_then(|d| cast(d, &v)).unwrap_or(v);
                    props.insert(to.to_string(), v);
                }
                (ConversionOp::Fill, None) => {
                    if let Some(v) = &c.value {
                        props.insert(c.property.clone(), v.clone());
                    }
                }
                (ConversionOp::Drop, Some(v)) => {
                    if self.def(&c.property).is_none_or(|d| fits(d, &v).is_none()) {
                        props.remove(&c.property);
                    }
                }
                _ => {}
            }
        }
        for key in &self.touched {
            let held = props.get(*key).filter(|v| !v.is_null()).cloned();
            let reason = match (self.def(key), &held) {
                (None, Some(_)) => BreakReason::Removed,
                (Some(d), None) if d.required => BreakReason::Missing,
                (Some(d), Some(v)) if !self.accepts(d, v, props) => BreakReason::Invalid,
                _ => continue,
            };
            blocked.push((key.to_string(), reason));
        }
        blocked
    }

    /// `v` is right for `d` beside its siblings (`normalize_by` reads one).
    fn accepts(&self, d: &PropertyDef, v: &Value, props: &Map<String, Value>) -> bool {
        let Some(by) = &d.normalize_by else {
            return fits(d, v).is_some();
        };
        let form = props
            .get(&by.key)
            .and_then(Value::as_str)
            .and_then(|k| by.values.get(k));
        fits(d, v).is_some()
            && form.is_none_or(|n| v.as_str().is_some_and(|s| !n.apply(s).is_empty()))
    }
}

/// The stored form of `v` under `d` alone, `None` when `d` refuses it.
fn fits(d: &PropertyDef, v: &Value) -> Option<Value> {
    // Alone, a property has no sibling to read.
    let alone = PropertyDef {
        normalize_by: None,
        required: true,
        ..d.clone()
    };
    let doc = Map::from_iter([(d.key.clone(), v.clone())]);
    check_values(std::slice::from_ref(&alone), &doc)
        .ok()?
        .remove(&d.key)
}

/// `v` read as the kind of `d`, `None` when it cannot be.
fn cast(d: &PropertyDef, v: &Value) -> Option<Value> {
    let read = match (&d.kind, v) {
        (PropertyKind::Text { .. }, Value::Number(_) | Value::Bool(_)) => {
            Value::String(v.to_string())
        }
        (PropertyKind::Number { .. }, Value::String(s)) => {
            Value::Number(serde_json::from_str(s.trim()).ok()?)
        }
        (PropertyKind::Bool, Value::String(s)) => Value::Bool(s.trim().parse().ok()?),
        // The day as written, whatever its offset.
        (PropertyKind::Date, Value::String(s)) if valid_date_time(s) => {
            Value::String(s.get(..10)?.to_string())
        }
        (PropertyKind::DateTime, Value::String(s)) if valid_date(s) => {
            Value::String(format!("{s}T00:00:00Z"))
        }
        _ => v.clone(),
    };
    fits(d, &read)
}

/// The refusals of a whole type: one line per property and reason.
#[derive(Debug, Default)]
pub struct Refusals(std::collections::BTreeMap<(String, BreakReason), (i64, Vec<String>)>);

impl Refusals {
    pub fn add(&mut self, key: &str, reason: BreakReason, count: i64, object_id: String) {
        let (n, examples) = self.0.entry((key.to_string(), reason)).or_default();
        *n += count;
        if examples.len() < EXAMPLES_MAX && !examples.contains(&object_id) {
            examples.push(object_id);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn into_vec(self) -> Vec<Breaking> {
        self.0
            .into_iter()
            .map(|((property, reason), (count, examples))| Breaking {
                property,
                reason,
                count,
                examples,
            })
            .collect()
    }
}

/// `phone (12), status (3)`: the refused properties and their counts.
pub fn summary(breaking: &[Breaking]) -> String {
    let parts: Vec<String> = breaking
        .iter()
        .map(|b| format!("{} ({})", b.property, b.count))
        .collect();
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn defs(v: Value) -> Vec<PropertyDef> {
        serde_json::from_value(v).unwrap()
    }

    type Ran = (Value, Vec<(String, BreakReason)>);

    fn run(old: Value, new: Value, conv: Value, doc: Value) -> Ran {
        let (old, new) = (defs(old), defs(new));
        let conv: Vec<Conversion> = serde_json::from_value(conv).unwrap();
        let plan = Plan::new(&old, &new, &conv).unwrap();
        let mut props = doc.as_object().unwrap().clone();
        let blocked = plan.apply(&mut props);
        (Value::Object(props), blocked)
    }

    #[test]
    fn a_wider_definition_reads_nothing() {
        let old = defs(json!([
            { "key": "n", "kind": "number", "unit": "bar", "min": 1.0, "required": true },
            { "key": "s", "kind": "enum", "values": ["a"] }
        ]));
        let new = defs(json!([
            { "key": "n", "kind": "number", "unit": "psi", "min": 1.0, "name": "N" },
            { "key": "s", "kind": "enum", "values": ["b", "a"] },
            { "key": "x", "kind": "text" }
        ]));
        assert!(Plan::new(&old, &new, &[]).unwrap().is_noop());
    }

    #[test]
    fn what_makes_a_value_wrong_is_refused() {
        let old = json!([
            { "key": "gone", "kind": "text" },
            { "key": "n", "kind": "number" },
            { "key": "s", "kind": "enum", "values": ["a", "b"] }
        ]);
        let new = json!([
            { "key": "n", "kind": "number", "max": 5.0 },
            { "key": "s", "kind": "enum", "values": ["a"] },
            { "key": "must", "kind": "text", "required": true }
        ]);
        let doc = json!({ "gone": "x", "n": 9, "s": "b" });
        let (_, blocked) = run(old.clone(), new.clone(), json!([]), doc.clone());
        assert_eq!(
            blocked,
            vec![
                ("gone".to_string(), BreakReason::Removed),
                ("must".to_string(), BreakReason::Missing),
                ("n".to_string(), BreakReason::Invalid),
                ("s".to_string(), BreakReason::Invalid),
            ]
        );
        let conv = json!([
            { "property": "gone", "op": "move", "to": "must" },
            { "property": "n", "op": "drop" },
            { "property": "s", "op": "drop" }
        ]);
        let (out, blocked) = run(old.clone(), new.clone(), conv.clone(), doc);
        assert_eq!((out, blocked), (json!({ "must": "x" }), vec![]));
        // `drop` keeps the values the new definition accepts.
        let (out, _) = run(old, new, conv, json!({ "must": "y", "n": 2, "s": "a" }));
        assert_eq!(out, json!({ "must": "y", "n": 2, "s": "a" }));
    }

    #[test]
    fn cast_reads_the_new_kind_or_refuses() {
        let one = |from: Value, to: Value, v: Value| {
            let (mut old, mut new) = (from, to);
            old["key"] = json!("p");
            new["key"] = json!("p");
            run(
                json!([old]),
                json!([new]),
                json!([{ "property": "p", "op": "cast" }]),
                json!({ "p": v }),
            )
        };
        let text = || json!({ "kind": "text" });
        assert_eq!(
            one(text(), json!({ "kind": "number" }), json!(" 12 ")).0["p"],
            json!(12)
        );
        assert_eq!(
            one(json!({ "kind": "number" }), text(), json!(12)).0["p"],
            "12"
        );
        let day = one(
            json!({ "kind": "date_time" }),
            json!({ "kind": "date" }),
            json!("2026-12-20T23:30:00+01:00"),
        );
        assert_eq!(day.0["p"], "2026-12-20");
        let (kept, blocked) = one(text(), json!({ "kind": "number" }), json!("a dozen"));
        assert_eq!(kept["p"], "a dozen");
        assert_eq!(blocked, vec![("p".to_string(), BreakReason::Invalid)]);
    }

    #[test]
    fn move_never_overwrites() {
        let old = json!([{ "key": "a", "kind": "text" }, { "key": "b", "kind": "text" }]);
        let conv = json!([{ "property": "a", "op": "move", "to": "b" }]);
        let new = json!([{ "key": "b", "kind": "text" }]);
        let (_, blocked) = run(old, new, conv, json!({ "a": "x", "b": "y" }));
        assert!(blocked.contains(&("b".to_string(), BreakReason::Occupied)));
    }

    #[test]
    fn a_wrong_conversion_names_its_field() {
        let old = defs(json!([{ "key": "a", "kind": "text" }]));
        let new = defs(json!([{ "key": "b", "kind": "number", "required": true }]));
        let refused = |c: Value| {
            let c: Vec<Conversion> = serde_json::from_value(json!([c])).unwrap();
            Plan::new(&old, &new, &c).err().unwrap().0
        };
        assert_eq!(
            refused(json!({ "property": "z", "op": "drop" })),
            "conversions.0.property"
        );
        assert_eq!(
            refused(json!({ "property": "a", "op": "move" })),
            "conversions.0.to"
        );
        assert_eq!(
            refused(json!({ "property": "a", "op": "move", "to": "c" })),
            "conversions.0.to"
        );
        assert_eq!(
            refused(json!({ "property": "b", "op": "fill", "value": "x" })),
            "conversions.0.value"
        );
    }
}
