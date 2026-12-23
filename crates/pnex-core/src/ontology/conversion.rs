//! What becomes of the stored values when a type changes (ontology-evolution.md D1437): a change
//! that makes a stored value wrong, or removes a property that holds one, is refused
//! without a conversion.

use std::collections::BTreeMap;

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
    /// Reads the value as the new kind (`"12"` → `12`). Onto a list (D1445) a value becomes
    /// a list of one, or of its parts cut at `separator`; a list of one becomes its value.
    Cast,
    /// Puts the value in the property `to`, which must be empty, cast to its kind.
    Move,
    /// Gives `value` to the objects that hold none.
    Fill,
    /// Removes the value: every one when the property leaves the type, else only those
    /// the new definition refuses.
    Drop,
    /// Renames the values of `values` the new definition refuses (old → new).
    Map,
    /// The unit changes from `from` (none: no unit was declared): value × `factor` +
    /// `offset`. Does nothing to a value in another unit, so a pack ships it for good.
    Scale,
    /// The unit `from` was a wrong label: the numbers stay.
    Keep,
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
    /// `map` only: old value → new value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<BTreeMap<String, String>>,
    /// `scale` and `keep` only: the unit the numbers are in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// `scale` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factor: Option<f64>,
    /// `scale` only: 0 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f64>,
    /// `cast` onto a list only: the text between two values (`","`, `"\n"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separator: Option<String>,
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
    /// The unit changes and these numbers are still in the previous one.
    Unit,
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
pub(super) fn same_rules(a: &PropertyDef, b: &PropertyDef) -> bool {
    let kind = match (&a.kind, &b.kind) {
        // A first unit names what the numbers were; another one makes them wrong.
        (
            PropertyKind::Number { unit, min, max },
            PropertyKind::Number {
                unit: u2,
                min: m2,
                max: x2,
            },
        ) => min == m2 && max == x2 && (unit.is_none() || unit == u2),
        (PropertyKind::Enum { values: a }, PropertyKind::Enum { values: b }) => {
            a.iter().all(|v| b.contains(v))
        }
        (a, b) if a.is_temporal() && b.is_temporal() => true,
        (a, b) => a == b,
    };
    kind && a.many == b.many
        && (a.required || !b.required)
        && a.normalize == b.normalize
        && a.normalize_by == b.normalize_by
}

fn unit_of(d: &PropertyDef) -> Option<&str> {
    match &d.kind {
        PropertyKind::Number { unit, .. } => unit.as_deref(),
        _ => None,
    }
}

/// A change of definitions and what to do with the values: built once, applied to each
/// stored document.
pub struct Plan<'a> {
    new: &'a [PropertyDef],
    conversions: &'a [Conversion],
    /// Keys whose stored values must be checked, removed ones included.
    touched: Vec<&'a str>,
    /// The unit the stored numbers are in, by key.
    units: Vec<(&'a str, &'a str)>,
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
            if c.values.as_ref().is_some_and(|v| !v.is_empty()) != (c.op == ConversionOp::Map) {
                return Err(bad("values", FIELD_INVALID));
            }
            let scaled = c.op == ConversionOp::Scale;
            if c.factor.is_some_and(|f| f.is_finite() && f != 0.0) != scaled {
                return Err(bad("factor", FIELD_INVALID));
            }
            if c.offset.is_some_and(|o| !scaled || !o.is_finite()) {
                return Err(bad("offset", FIELD_INVALID));
            }
            if c.from.is_some() && !scaled && c.op != ConversionOp::Keep {
                return Err(bad("from", FIELD_INVALID));
            }
            match c.op {
                ConversionOp::Map => {
                    let Some(d) = def(&c.property) else {
                        return Err(bad("property", FIELD_UNKNOWN));
                    };
                    let mut to = c.values.iter().flat_map(|v| v.values());
                    if to.any(|v| fits(d, &Value::String(v.clone())).is_none()) {
                        return Err(bad("values", FIELD_INVALID));
                    }
                }
                ConversionOp::Scale | ConversionOp::Keep
                    if !old.iter().chain(new).any(|d| {
                        d.key == c.property && matches!(d.kind, PropertyKind::Number { .. })
                    }) =>
                {
                    return Err(bad("property", FIELD_INVALID));
                }
                ConversionOp::Cast if def(&c.property).is_none() => {
                    return Err(bad("property", FIELD_UNKNOWN));
                }
                _ if c.separator.as_ref().is_some_and(|s| {
                    s.is_empty()
                        || c.op != ConversionOp::Cast
                        || !def(&c.property).is_some_and(|d| d.many)
                }) =>
                {
                    return Err(bad("separator", FIELD_INVALID));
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
            units: old
                .iter()
                .filter_map(|d| Some((d.key.as_str(), unit_of(d)?)))
                .collect(),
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
        let mut units = self.units.clone();
        let in_unit = |units: &[(&'a str, &'a str)], key: &str| {
            units.iter().find(|(k, _)| *k == key).map(|(_, u)| *u)
        };
        for c in self.conversions {
            let held = props.get(&c.property).filter(|v| !v.is_null()).cloned();
            match (c.op, held) {
                (ConversionOp::Cast, Some(v)) => {
                    let d = self.def(&c.property);
                    let v = match (d.is_some_and(|d| d.many), v, c.separator.as_deref()) {
                        (true, Value::String(t), Some(sep)) => Value::Array(
                            t.split(sep).map(str::trim).filter(|p| !p.is_empty()).fold(
                                Vec::new(),
                                |mut parts, p| {
                                    let p = Value::String(p.to_string());
                                    if !parts.contains(&p) {
                                        parts.push(p);
                                    }
                                    parts
                                },
                            ),
                        ),
                        (_, v, _) => v,
                    };
                    if let Some(v) = d.and_then(|d| cast(d, &v)) {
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
                    if let Some(u) = in_unit(&units, &c.property) {
                        units.retain(|(k, _)| *k != to && *k != c.property);
                        units.push((to, u));
                    }
                    let v = self.def(to).and_then(|d| cast(d, &v)).unwrap_or(v);
                    props.insert(to.to_string(), v);
                }
                (ConversionOp::Fill, None) => {
                    if let Some(v) = &c.value {
                        props.insert(c.property.clone(), v.clone());
                    }
                }
                (ConversionOp::Drop, Some(v))
                    if self.def(&c.property).is_none_or(|d| fits(d, &v).is_none()) =>
                {
                    props.remove(&c.property);
                }
                (ConversionOp::Map, Some(Value::String(s))) => {
                    let Some(d) = self.def(&c.property) else {
                        continue;
                    };
                    let new = c.values.as_ref().and_then(|v| v.get(&s)).cloned();
                    if let Some(new) = new.filter(|_| fits(d, &Value::String(s)).is_none()) {
                        props.insert(c.property.clone(), Value::String(new));
                    }
                }
                (op @ (ConversionOp::Scale | ConversionOp::Keep), Some(Value::Number(n)))
                    if in_unit(&units, &c.property) == c.from.as_deref() =>
                {
                    if op == ConversionOp::Scale {
                        let Some(v) = scale(&n, c.factor, c.offset) else {
                            continue;
                        };
                        props.insert(c.property.clone(), v);
                    }
                    units.retain(|(k, _)| *k != c.property);
                    if let Some(u) = self.def(&c.property).and_then(unit_of) {
                        units.push((&c.property, u));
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
                // Before the bounds: they are written in the new unit.
                (Some(d), Some(Value::Number(_)))
                    if matches!(d.kind, PropertyKind::Number { .. })
                        && in_unit(&units, key).is_some_and(|u| unit_of(d) != Some(u)) =>
                {
                    BreakReason::Unit
                }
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

/// `n` × `factor` + `offset`, without the noise of binary fractions (`3.3000000000000003`).
fn scale(n: &serde_json::Number, factor: Option<f64>, offset: Option<f64>) -> Option<Value> {
    let x = n.as_f64()? * factor? + offset.unwrap_or_default();
    let x: f64 = format!("{x:.12e}").parse().ok()?;
    // A whole number stays one, up to what `f64` holds exactly.
    if x.fract() == 0.0 && x.abs() < 1e15 {
        return Some(Value::from(x as i64));
    }
    serde_json::Number::from_f64(x).map(Value::Number)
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
    let one = PropertyDef {
        many: false,
        ..d.clone()
    };
    match (d.many, v) {
        (true, Value::Array(items)) => {
            let items = items
                .iter()
                .map(|i| cast(&one, i))
                .collect::<Option<Vec<_>>>()?;
            return fits(d, &Value::Array(items));
        }
        (true, v) => return fits(d, &Value::Array(vec![cast(&one, v)?])),
        (false, Value::Array(items)) => {
            return items
                .first()
                .filter(|_| items.len() == 1)
                .and_then(|i| cast(d, i))
        }
        _ => {}
    }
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
            { "key": "n", "kind": "number", "min": 1.0, "required": true },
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
    fn a_text_becomes_a_list_and_a_list_of_one_its_value() {
        let text = json!([{ "key": "p", "kind": "text" }]);
        let list = json!([{ "key": "p", "kind": "text", "many": true }]);
        let cut = json!([{ "property": "p", "op": "cast", "separator": "," }]);
        let (v, blocked) = run(
            text.clone(),
            list.clone(),
            cut,
            json!({ "p": "EU, US,,EU" }),
        );
        assert_eq!((v["p"].clone(), blocked), (json!(["EU", "US"]), vec![]));
        let wrap = json!([{ "property": "p", "op": "cast" }]);
        let (v, _) = run(
            text.clone(),
            list.clone(),
            wrap.clone(),
            json!({ "p": "EU, US" }),
        );
        assert_eq!(v["p"], json!(["EU, US"]));
        let (v, _) = run(
            list.clone(),
            text.clone(),
            wrap.clone(),
            json!({ "p": ["EU"] }),
        );
        assert_eq!(v["p"], "EU");
        let (_, blocked) = run(list, text.clone(), wrap, json!({ "p": ["EU", "US"] }));
        assert_eq!(blocked, vec![("p".to_string(), BreakReason::Invalid)]);
        // A separator cuts a text onto a list only.
        let bad = json!([{ "property": "p", "op": "cast", "separator": "," }]);
        let c: Vec<Conversion> = serde_json::from_value(bad).unwrap();
        let d = defs(text);
        assert!(Plan::new(&d, &d, &c).is_err());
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
    fn a_unit_change_says_what_becomes_of_the_numbers() {
        let kpa = json!([{ "key": "p", "kind": "number", "unit": "kPa", "max": 500.0 }]);
        let bar = json!([{ "key": "p", "kind": "number", "unit": "bar" }]);
        let none = json!([{ "key": "p", "kind": "number" }]);
        let doc = json!({ "p": 1.1 });
        let unit = vec![("p".to_string(), BreakReason::Unit)];
        let to_kpa = json!([{ "property": "p", "op": "scale", "from": "bar", "factor": 100.0 }]);
        let go = |old: &Value, new: &Value, conv: Value| {
            run(old.clone(), new.clone(), conv, doc.clone())
        };
        assert_eq!(go(&bar, &kpa, json!([])).1, unit);
        // Taking the label away first is no way around.
        assert_eq!(go(&bar, &none, json!([])).1, unit);
        assert_eq!(go(&none, &bar, json!([])).1, vec![]);
        assert_eq!(
            go(&bar, &kpa, to_kpa.clone()),
            (json!({ "p": 110 }), vec![])
        );
        // A pack ships it for good: a later upgrade scales nothing twice.
        assert_eq!(go(&kpa, &kpa, to_kpa.clone()).0, doc);
        // Another starting unit is not converted by this factor.
        let psi = json!([{ "key": "p", "kind": "number", "unit": "psi" }]);
        assert_eq!(go(&psi, &kpa, to_kpa), (doc.clone(), unit.clone()));
        let keep = json!([{ "property": "p", "op": "keep", "from": "bar" }]);
        assert_eq!(go(&bar, &kpa, keep), (doc.clone(), vec![]));
        let celsius = json!([{ "property": "p", "op": "scale", "from": "bar", "factor": 1.8, "offset": 32.0 }]);
        assert_eq!(go(&bar, &kpa, celsius).0, json!({ "p": 33.98 }));
        // A move carries the unit along.
        let q = json!([{ "key": "q", "kind": "number", "unit": "kPa" }]);
        let mv = json!([{ "property": "p", "op": "move", "to": "q" }]);
        assert_eq!(
            go(&bar, &q, mv).1,
            vec![("q".to_string(), BreakReason::Unit)]
        );
        let mv = json!([{ "property": "p", "op": "move", "to": "q" },
            { "property": "q", "op": "scale", "from": "bar", "factor": 100.0 }]);
        assert_eq!(go(&bar, &q, mv), (json!({ "q": 110 }), vec![]));
    }

    #[test]
    fn map_renames_the_refused_values_only() {
        let old = json!([{ "key": "s", "kind": "enum", "values": ["open", "done", "old"] }]);
        let new = json!([{ "key": "s", "kind": "enum", "values": ["started", "done"] }]);
        let conv = json!([{ "property": "s", "op": "map",
            "values": { "open": "started", "done": "started" } }]);
        let go = |v: &str| run(old.clone(), new.clone(), conv.clone(), json!({ "s": v }));
        assert_eq!(go("open"), (json!({ "s": "started" }), vec![]));
        assert_eq!(go("done"), (json!({ "s": "done" }), vec![]));
        assert_eq!(go("old").1, vec![("s".to_string(), BreakReason::Invalid)]);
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
        assert_eq!(
            refused(json!({ "property": "b", "op": "scale", "factor": 0.0 })),
            "conversions.0.factor"
        );
        assert_eq!(
            refused(json!({ "property": "b", "op": "map", "values": { "a": "x" } })),
            "conversions.0.values"
        );
        assert_eq!(
            refused(json!({ "property": "a", "op": "keep" })),
            "conversions.0.property"
        );
        assert_eq!(
            refused(json!({ "property": "a", "op": "drop", "from": "bar" })),
            "conversions.0.from"
        );
    }
}
