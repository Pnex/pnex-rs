//! The fields of each step kind, read from the steps' JSON schema (D1088):
//! one generic form edits any step, and each field has its labels in the
//! `.ftl` files under `pipe-step-<kind>-<key>` and `…-help`.

use serde_json::Value;

/// How a field is edited.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Text,
    Number,
    Integer,
    Bool,
    /// One of these words.
    Choice(Vec<String>),
    /// A list, a map or several shapes: edited in the text view.
    Other,
}

/// One field of a step, nested fields included.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Its names from the step's body, list items skipped: `objects`, `key`.
    pub path: Vec<String>,
    pub shape: Shape,
    pub required: bool,
    /// The doc comment of the field, in English.
    pub description: Option<String>,
}

impl Field {
    /// The `.ftl` key of its label: `pipe-step-write-objects-key`.
    pub fn label_key(&self, kind: &str) -> String {
        format!("pipe-step-{kind}-{}", self.path.join("-").replace('_', "-"))
    }
}

/// The step kinds and their fields, in the order of the schema.
pub fn step_fields() -> Vec<(String, Vec<Field>)> {
    let schema = serde_json::to_value(schemars::schema_for!(super::doc::Step)).unwrap_or_default();
    let defs = &schema["$defs"];
    let mut out = Vec::new();
    for variant in schema["oneOf"].as_array().into_iter().flatten() {
        let Some(kind) = variant["required"][0].as_str() else {
            continue;
        };
        let mut fields = Vec::new();
        walk(
            &variant["properties"][kind],
            defs,
            &mut Vec::new(),
            &mut Vec::new(),
            &mut fields,
        );
        out.push((kind.to_string(), fields));
    }
    out
}

/// Follows a `$ref`, once per path (a recursive type stops there).
fn resolve<'a>(v: &'a Value, defs: &'a Value, seen: &mut Vec<String>) -> Option<&'a Value> {
    match v.get("$ref").and_then(Value::as_str) {
        Some(r) => {
            let name = r.rsplit('/').next()?.to_string();
            if seen.contains(&name) {
                return None;
            }
            seen.push(name.clone());
            defs.get(&name)
        }
        None => Some(v),
    }
}

fn walk(
    v: &Value,
    defs: &Value,
    path: &mut Vec<String>,
    seen: &mut Vec<String>,
    out: &mut Vec<Field>,
) {
    let depth = seen.len();
    let Some(v) = resolve(v, defs, seen) else {
        return;
    };
    // An optional value is `anyOf: [T, null]`; a list item is `items`.
    let inner: Vec<&Value> = ["anyOf", "oneOf", "allOf"]
        .iter()
        .flat_map(|k| v.get(*k).and_then(Value::as_array).into_iter().flatten())
        .chain(v.get("items"))
        .chain(v.get("additionalProperties").filter(|a| a.is_object()))
        .collect();
    if let Some(props) = v.get("properties").and_then(Value::as_object) {
        let required: Vec<&str> = v["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for (name, p) in props {
            path.push(name.clone());
            let mut s = seen.clone();
            let target = resolve(p, defs, &mut s).unwrap_or(p);
            out.push(Field {
                path: path.clone(),
                shape: shape(target, defs),
                required: required.contains(&name.as_str()),
                description: p
                    .get("description")
                    .or(target.get("description"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
            walk(p, defs, path, &mut s, out);
            path.pop();
        }
    }
    for i in inner {
        walk(i, defs, path, seen, out);
    }
    seen.truncate(depth);
}

fn shape(v: &Value, defs: &Value) -> Shape {
    // `T | null` edits as T.
    let alts: Vec<&Value> = v
        .get("anyOf")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|x| x["type"] != "null").collect())
        .unwrap_or_else(|| vec![v]);
    let [one] = alts.as_slice() else {
        return Shape::Other;
    };
    let one = resolve(one, defs, &mut Vec::new()).unwrap_or(one);
    if let Some(words) = one.get("enum").and_then(Value::as_array) {
        return Shape::Choice(
            words
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        );
    }
    let ty = match &one["type"] {
        Value::Array(t) => t.iter().find(|x| *x != "null").cloned().unwrap_or_default(),
        t => t.clone(),
    };
    match ty.as_str() {
        Some("string") => Shape::Text,
        Some("number") => Shape::Number,
        Some("integer") => Shape::Integer,
        Some("boolean") => Shape::Bool,
        _ => Shape::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_lists_its_fields() {
        let all = step_fields();
        let kinds: Vec<&str> = all.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "enumerate",
                "fetch",
                "connector",
                "browse",
                "extract",
                "unpack",
                "read",
                "sql",
                "stream",
                "call",
                "model",
                "write"
            ]
        );
        let sql = &all.iter().find(|(k, _)| k == "sql").unwrap().1;
        let q = sql.iter().find(|f| f.path == ["sql"]).unwrap();
        assert_eq!((&q.shape, q.required), (&Shape::Text, true));
        assert_eq!(q.label_key("sql"), "pipe-step-sql-sql");
        let tables = sql.iter().find(|f| f.path == ["tables"]).unwrap();
        assert_eq!(tables.shape, Shape::Other);
        let write = &all.iter().find(|(k, _)| k == "write").unwrap().1;
        assert!(write
            .iter()
            .any(|f| f.path == ["objects", "objects", "key"]));
    }

    /// `cargo test -p pnex-core --lib dump_step_fields -- --ignored`: the
    /// field list, for writing the `.ftl` keys.
    #[test]
    #[ignore]
    fn dump_step_fields() {
        for (kind, fields) in step_fields() {
            for f in fields {
                println!(
                    "{}\t{:?}\t{}",
                    f.label_key(&kind),
                    f.shape,
                    f.description.unwrap_or_default().replace('\n', " ")
                );
            }
        }
    }
}
