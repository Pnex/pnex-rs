//! A read of a MongoDB collection (connectors.md D1633): an aggregation pipeline written
//! in JSON. Its text is kept as it was typed, because MongoDB reads the keys in order
//! (`$sort` on two fields) and neither `serde_json` nor `jsonb` keeps one. A value takes
//! a whole string, `"{{name}}"`, and never becomes a stage, an operator or a field.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};

use super::CursorSpec;
use crate::named_query::{placeholders, ParamKind};

pub const COLUMNS_MAX: usize = 200;
const STAGES_MAX: usize = 100;

/// The stages of a read. Others write (`$out`, `$merge`) or show the server and its
/// sessions instead of the data.
const STAGES: [&str; 29] = [
    "$addFields",
    "$bucket",
    "$bucketAuto",
    "$count",
    "$densify",
    "$facet",
    "$fill",
    "$geoNear",
    "$graphLookup",
    "$group",
    "$limit",
    "$lookup",
    "$match",
    "$project",
    "$redact",
    "$replaceRoot",
    "$replaceWith",
    "$sample",
    "$search",
    "$searchMeta",
    "$set",
    "$setWindowFields",
    "$skip",
    "$sort",
    "$sortByCount",
    "$unionWith",
    "$unset",
    "$unwind",
    "$vectorSearch",
];

/// Refused at any depth: a write, or JavaScript run by the server.
const REFUSED: [&str; 5] = ["$out", "$merge", "$where", "$function", "$accumulator"];

/// The types JSON lacks, as MongoDB Extended JSON writes them.
const TYPES: [&str; 11] = [
    "$oid",
    "$date",
    "$uuid",
    "$numberInt",
    "$numberLong",
    "$numberDouble",
    "$numberDecimal",
    "$binary",
    "$timestamp",
    "$minKey",
    "$maxKey",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MongoQuery {
    pub collection: String,
    /// A JSON array of read stages, `[{"$match": {"status": "{{status}}"}}]`.
    pub pipeline: String,
    /// The fields kept, in this order: `total`, `customer.name`. Absent: every field,
    /// which a pipeline step refuses, since a Table keeps the same columns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
}

/// JSON with its keys in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Object(IndexMap<String, Node>),
    Array(Vec<Node>),
    /// A text, a number, a boolean or null.
    Leaf(Value),
}

impl Node {
    fn parse(text: &str) -> Option<Self> {
        // It refuses a text nested too deep for the calls below.
        serde_json::from_str::<Value>(text).ok()?;
        Self::ordered(text)
    }

    fn ordered(text: &str) -> Option<Self> {
        Some(match text.trim_start().as_bytes().first()? {
            b'{' => {
                let fields: IndexMap<String, Box<RawValue>> = serde_json::from_str(text).ok()?;
                let fields = fields
                    .into_iter()
                    .map(|(k, v)| Some((k, Self::ordered(v.get())?)));
                Self::Object(fields.collect::<Option<_>>()?)
            }
            b'[' => {
                let items: Vec<Box<RawValue>> = serde_json::from_str(text).ok()?;
                let items = items.iter().map(|v| Self::ordered(v.get()));
                Self::Array(items.collect::<Option<_>>()?)
            }
            _ => Self::Leaf(serde_json::from_str(text).ok()?),
        })
    }

    /// A value of a type JSON lacks, `{"$oid": "…"}`.
    pub fn is_typed(&self) -> bool {
        matches!(self, Self::Object(o)
            if o.len() == 1 && o.keys().all(|k| TYPES.contains(&k.as_str())))
    }

    /// Every key and every text, keys first.
    fn walk<'a>(&'a self, key: &mut dyn FnMut(&'a str), text: &mut dyn FnMut(&'a str)) {
        match self {
            Self::Object(o) => o.iter().for_each(|(k, v)| {
                key(k);
                v.walk(key, text);
            }),
            Self::Array(a) => a.iter().for_each(|v| v.walk(key, text)),
            Self::Leaf(Value::String(s)) => text(s),
            Self::Leaf(_) => {}
        }
    }

    fn one(key: &str, v: Self) -> Self {
        Self::Object(IndexMap::from([(key.to_string(), v)]))
    }

    fn text(s: impl Into<String>) -> Self {
        Self::Leaf(Value::String(s.into()))
    }
}

/// The name of a text worth exactly `{{name}}`.
pub(super) fn token(s: &str) -> Option<&str> {
    let inner = s.trim().strip_prefix("{{")?.strip_suffix("}}")?;
    (!inner.contains("{{") && !inner.contains("}}")).then(|| inner.trim())
}

/// Where a value is written.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// In a condition of `$match`: a text is a text.
    Condition,
    /// In an expression: a text that starts with `$` would name a field.
    Expression,
    /// Under `$oid`, `$date`…: the text of that type.
    Typed,
}

fn written(name: &str, kind: ParamKind, v: &str, at: Place) -> Result<Node, String> {
    let wrong = || name.to_string();
    let value = match kind {
        ParamKind::Date if at == Place::Typed => Node::text(format!("{v}T00:00:00Z")),
        _ if at == Place::Typed => Node::text(v),
        ParamKind::Date => Node::one("$date", Node::text(format!("{v}T00:00:00Z"))),
        ParamKind::Timestamp => Node::one("$date", Node::text(v)),
        ParamKind::Uuid => Node::one("$uuid", Node::text(v)),
        ParamKind::Integer | ParamKind::Number => {
            Node::Leaf(serde_json::from_str(v).map_err(|_| wrong())?)
        }
        ParamKind::Json => {
            let value = Node::parse(v).ok_or_else(wrong)?;
            // A list of ids stays a value; `{"$ne": null}` would change the question.
            let mut operator = false;
            value.walk(
                &mut |k| operator |= k.starts_with('$') && !TYPES.contains(&k),
                &mut |_| {},
            );
            if operator {
                return Err(wrong());
            }
            value
        }
        ParamKind::Text | ParamKind::Choice | ParamKind::Table => Node::text(v),
    };
    let reads_a_field = |v: &Node| match v {
        Node::Leaf(Value::String(s)) => s.starts_with('$'),
        Node::Leaf(_) => false,
        v => !v.is_typed(),
    };
    if at == Place::Expression && reads_a_field(&value) {
        return Ok(Node::one("$literal", value));
    }
    Ok(value)
}

/// One value of a read: its name, its type and its checked text.
pub type Given<'a> = (&'a str, ParamKind, Option<&'a str>);

/// `None`: an optional value left out takes its condition with it.
fn filled(v: &Node, given: &[Given], at: Place) -> Result<Option<Node>, String> {
    Ok(Some(match v {
        Node::Leaf(Value::String(s)) => {
            let found = token(s).and_then(|name| given.iter().find(|(n, ..)| *n == name));
            match found {
                Some((name, kind, Some(text))) => written(name, *kind, text, at)?,
                Some((.., None)) => return Ok(None),
                None => v.clone(),
            }
        }
        Node::Leaf(_) => v.clone(),
        Node::Array(a) => {
            let mut out = Vec::with_capacity(a.len());
            for v in a {
                out.extend(filled(v, given, at)?);
            }
            Node::Array(out)
        }
        Node::Object(o) => {
            let typed = v.is_typed();
            let mut out = IndexMap::with_capacity(o.len());
            for (k, v) in o {
                let at = match k.as_str() {
                    _ if typed => Place::Typed,
                    "$match" => Place::Condition,
                    "$expr" => Place::Expression,
                    _ => at,
                };
                if let Some(v) = filled(v, given, at)? {
                    out.insert(k.clone(), v);
                }
            }
            if out.is_empty() && !o.is_empty() {
                return Ok(None);
            }
            Node::Object(out)
        }
    }))
}

/// The stages with the value the cursor of a pipeline starts from, always a text: the
/// query says its type, `{"$date": "{{cursor}}"}`.
pub fn from_cursor(stages: &[Node], from: &str) -> Result<Vec<Node>, String> {
    let given = [("cursor", ParamKind::Text, Some(from))];
    let filled = stages
        .iter()
        .map(|s| filled(s, &given, Place::Expression).transpose());
    filled.flatten().collect()
}

impl MongoQuery {
    /// What is wrong with it, as `(field, token)`.
    pub fn check(&self) -> Option<(&'static str, String)> {
        let c = self.collection.as_str();
        if c.trim().is_empty()
            || c.len() > 200
            || c.starts_with("system.")
            || c.contains(['$', '\0'])
            || c.contains("{{")
        {
            return Some(("collection", "invalid".into()));
        }
        let wrong = |token: &str| Some(("pipeline", token.to_string()));
        let tree = match Node::parse(&self.pipeline) {
            Some(Node::Array(a)) if (1..=STAGES_MAX).contains(&a.len()) => a,
            _ => return wrong("invalid"),
        };
        for s in &tree {
            match s {
                Node::Object(o) if o.len() == 1 => {
                    if let Some(k) = o.keys().find(|k| !STAGES.contains(&k.as_str())) {
                        return wrong(&format!("stage:{k}"));
                    }
                }
                _ => return wrong("invalid"),
            }
        }
        // A stage inside another one (`$facet`, `$lookup`) is checked here, and by the
        // server, which takes a write at the end only.
        let (mut refused, mut named, mut mixed) = (None, false, false);
        Node::Array(tree).walk(
            &mut |k| {
                refused = refused.or(REFUSED.iter().find(|r| **r == k));
                named |= k.contains("{{");
            },
            &mut |s| mixed |= s.contains("{{") && token(s).is_none(),
        );
        if let Some(r) = refused {
            return wrong(&format!("stage:{r}"));
        }
        if named || mixed {
            return wrong("token_in_string");
        }
        let twice = |(i, c): (usize, &String)| {
            c.trim().is_empty() || c.len() > 200 || self.columns[..i].contains(c)
        };
        if self.columns.len() > COLUMNS_MAX || self.columns.iter().enumerate().any(twice) {
            return Some(("columns", "invalid".into()));
        }
        None
    }

    /// As [`Self::check`], for a step of a pipeline: its columns are said, and its only
    /// value is the cursor.
    pub fn step_check(&self, cursor: Option<&CursorSpec>) -> Option<(&'static str, String)> {
        if let Some(wrong) = self.check() {
            return Some(wrong);
        }
        if self.columns.is_empty() {
            return Some(("columns", "required".into()));
        }
        let mut values = placeholders(&self.pipeline).into_iter();
        if values.any(|n| n != "cursor" || cursor.is_none()) {
            return Some(("pipeline", "invalid".into()));
        }
        cursor
            .filter(|c| {
                c.check(true, &self.pipeline).is_some() || !self.columns.contains(&c.column)
            })
            .map(|_| ("cursor", "invalid".into()))
    }

    /// The stages with these values; a name not given stays as it is written.
    /// `Err`: the name of the value refused, or nothing when the query is wrong.
    pub fn stages(&self, given: &[Given]) -> Result<Vec<Node>, String> {
        if self.check().is_some() {
            return Err(String::new());
        }
        let tree = Node::parse(&self.pipeline).ok_or_else(String::new)?;
        match filled(&tree, given, Place::Expression)? {
            Some(Node::Array(stages)) => Ok(stages),
            _ => Ok(Vec::new()),
        }
    }

    /// Lowest first, so that the last row holds the highest value of the cursor.
    pub fn by(column: &str) -> Node {
        Node::one("$sort", Node::one(column, Node::Leaf(json!(1))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(pipeline: &str) -> MongoQuery {
        MongoQuery {
            collection: "orders".into(),
            pipeline: pipeline.into(),
            columns: Vec::new(),
        }
    }

    fn text(n: &Node) -> String {
        match n {
            Node::Object(o) => {
                let f: Vec<_> = o.iter().map(|(k, v)| format!("{k}:{}", text(v))).collect();
                format!("{{{}}}", f.join(","))
            }
            Node::Array(a) => format!("[{}]", a.iter().map(text).collect::<Vec<_>>().join(",")),
            Node::Leaf(v) => v.to_string(),
        }
    }

    fn stages(pipeline: &str, given: &[Given]) -> Result<String, String> {
        q(pipeline).stages(given).map(|s| text(&Node::Array(s)))
    }

    #[test]
    fn the_keys_keep_their_order() {
        let out = stages(
            r#"[{"$sort": {"b": 1, "a": -1, "c": 10000000000000000}}]"#,
            &[],
        );
        assert_eq!(out.unwrap(), "[{$sort:{b:1,a:-1,c:10000000000000000}}]");
    }

    #[test]
    fn only_a_read_is_taken() {
        let token = |p: &str| q(p).check().map(|(_, t)| t).unwrap_or_default();
        assert_eq!(token(r#"[{"$match": {"a": 1}}, {"$limit": 5}]"#), "");
        assert_eq!(token(r#"[{"$match": {}}, {"$out": "x"}]"#), "stage:$out");
        assert_eq!(token(r#"[{"$merge": {"into": "x"}}]"#), "stage:$merge");
        assert_eq!(token(r#"[{"$currentOp": {}}]"#), "stage:$currentOp");
        assert_eq!(token(r#"[{"$match": {"$where": "1"}}]"#), "stage:$where");
        assert_eq!(
            token(r#"[{"$facet": {"a": [{"$merge": "x"}]}}]"#),
            "stage:$merge"
        );
        assert_eq!(
            token(r#"[{"$project": {"a": {"$function": {"body": "x"}}}}]"#),
            "stage:$function"
        );
        // The same key written twice, or escaped, is still the key.
        assert_eq!(token(r#"[{"$match": {}, "\u0024out": "x"}]"#), "invalid");
        assert_eq!(token(r#"[{"\u0024out": "x"}]"#), "stage:$out");
        for bad in ["", "{}", "[]", "[1]", "[{}]", r#"[{"$match": {}}"#] {
            assert_eq!(token(bad), "invalid", "{bad}");
        }
        assert_eq!(token(&"[".repeat(50_000)), "invalid");
        for bad in [
            r#"[{"$match": {"{{k}}": 1}}]"#,
            r#"[{"$match": {"a": "x{{k}}"}}]"#,
        ] {
            assert_eq!(token(bad), "token_in_string", "{bad}");
        }
        for bad in ["", "system.users", "a$b", "{{c}}"] {
            let q = MongoQuery {
                collection: bad.into(),
                ..q(r#"[{"$match": {}}]"#)
            };
            assert_eq!(q.check(), Some(("collection", "invalid".into())), "{bad}");
        }
    }

    #[test]
    fn a_value_never_becomes_a_part_of_the_question() {
        use ParamKind::{Date, Integer, Json, Text, Timestamp};
        let m = r#"[{"$match": {"a": "{{v}}", "$expr": {"$eq": ["$b", "{{v}}"]}}}]"#;
        assert_eq!(
            stages(m, &[("v", Text, Some("$secret"))]).unwrap(),
            r#"[{$match:{a:"$secret",$expr:{$eq:["$b",{$literal:"$secret"}]}}}]"#
        );
        let p = r#"[{"$project": {"a": "{{v}}"}}, {"$limit": "{{n}}"}]"#;
        assert_eq!(
            stages(
                p,
                &[("v", Text, Some("$secret")), ("n", Integer, Some("5"))]
            )
            .unwrap(),
            r#"[{$project:{a:{$literal:"$secret"}}},{$limit:5}]"#
        );
        let m = r#"[{"$match": {"a": "{{v}}"}}]"#;
        for operator in [r#"{"$ne": null}"#, r#"[{"b": {"$gt": ""}}]"#] {
            assert_eq!(stages(m, &[("v", Json, Some(operator))]), Err("v".into()));
        }
        let ids = r#"[{"$match": {"_id": {"$in": "{{v}}"}}}]"#;
        assert_eq!(
            stages(ids, &[("v", Json, Some(r#"[{"$oid": "x"}]"#))]).unwrap(),
            r#"[{$match:{_id:{$in:[{$oid:"x"}]}}}]"#
        );
        let d = r#"[{"$match": {"a": "{{t}}", "b": {"$date": "{{d}}"}, "c": "{{d}}"}}]"#;
        assert_eq!(
            stages(
                d,
                &[
                    ("t", Timestamp, Some("2026-01-01T00:00:00.000000Z")),
                    ("d", Date, Some("2026-01-02"))
                ]
            )
            .unwrap(),
            r#"[{$match:{a:{$date:"2026-01-01T00:00:00.000000Z"},b:{$date:"2026-01-02T00:00:00Z"},c:{$date:"2026-01-02T00:00:00Z"}}}]"#
        );
    }

    #[test]
    fn a_value_left_out_takes_its_condition() {
        let m = r#"[{"$match": {"a": {"$gte": "{{v}}"}, "b": {}}}, {"$limit": "{{v}}"}]"#;
        let none = [("v", ParamKind::Text, None)];
        assert_eq!(stages(m, &none).unwrap(), "[{$match:{b:{}}}]");
        let only = r#"[{"$match": {"a": "{{v}}"}}]"#;
        assert_eq!(stages(only, &none).unwrap(), "[]");
        // The cursor of a pipeline is given later.
        assert_eq!(stages(only, &[]).unwrap(), r#"[{$match:{a:"{{v}}"}}]"#);
    }
}
