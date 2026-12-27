//! `search` (api.md D1532): finds the operations whose text matches, and answers their
//! TypeScript signatures, made from the spec.

use std::sync::Arc;

use serde_json::Value;

use super::{Operation, ORG_HEADER};

const COMPONENTS: &str = "#/components/schemas/";
/// Operations a search answers, by default and at most.
pub const FOUND_DEFAULT: usize = 5;
pub const FOUND_MAX: usize = 20;
/// Bytes after which a search names the operations without their signature.
const TEXT_MAX: usize = 40_000;

/// Lowercase words without a plural `s`: `objects` finds `object`.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 1)
        .map(|w| {
            let w = w.to_lowercase();
            match w.strip_suffix('s') {
                Some(one) if one.len() > 2 => one.to_string(),
                _ => w,
            }
        })
        .collect()
}

/// The operations of `all` that say something of `query`, best first. A rare word counts
/// more than a word every operation has, and a name more than a description.
pub fn find(all: &[Arc<Operation>], query: &str) -> Vec<Arc<Operation>> {
    let asked = words(query);
    let texts: Vec<[Vec<String>; 3]> = all
        .iter()
        .map(|op| {
            let field = |key: &str| words(op.op[key].as_str().unwrap_or_default());
            [words(&op.name), field("summary"), field("description")]
        })
        .collect();
    let rarity: Vec<f64> = asked
        .iter()
        .map(|w| {
            let having = texts.iter().filter(|t| t.iter().any(|f| f.contains(w)));
            (1.0 + all.len() as f64 / (1.0 + having.count() as f64)).ln()
        })
        .collect();
    let mut found: Vec<(f64, &Arc<Operation>)> = all
        .iter()
        .zip(&texts)
        .map(|(op, [name, summary, description])| {
            let score = asked.iter().zip(&rarity).map(|(w, rare)| {
                let at = |field: &Vec<String>, weight| if field.contains(w) { weight } else { 0.0 };
                rare * (at(name, 3.0) + at(summary, 2.0) + at(description, 1.0))
            });
            let exact = if op.name == query.trim() { 1000.0 } else { 0.0 };
            (exact + score.sum::<f64>(), op)
        })
        .filter(|(score, _)| *score > 0.0)
        .collect();
    // Stable: equal scores keep the order of the spec.
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().map(|(_, op)| op.clone()).collect()
}

/// The signatures of the first `limit` operations of `found`, then the types they name.
pub fn text(found: &[Arc<Operation>], limit: usize) -> String {
    if found.is_empty() {
        return "No operation matches. Search other words, in English.".into();
    }
    let mut out = String::new();
    let mut done: Vec<String> = Vec::new();
    for op in found.iter().take(limit) {
        if out.len() > TEXT_MAX {
            out.push_str(&format!(
                "// {}: search its name for its signature\n",
                op.name
            ));
            continue;
        }
        let mut named = Vec::new();
        out.push_str(&signature(op, &mut named));
        while let Some(name) = named.pop() {
            if done.contains(&name) {
                continue;
            }
            let schema = &op.schemas[&name];
            let doc = comment(schema["description"].as_str(), "");
            out.push_str(&format!(
                "{doc}type {} = {};\n",
                ident(&name),
                ts(schema, &mut named, "")
            ));
            done.push(name);
        }
        out.push('\n');
    }
    if found.len() > limit {
        let more: Vec<_> = found[limit..].iter().take(FOUND_MAX).collect();
        let more: Vec<_> = more.iter().map(|op| op.name.as_str()).collect();
        out.push_str(&format!("// Also: {}\n", more.join(", ")));
    }
    out
}

/// `pnex.call("name", args): Promise<answer>`, under what the spec says of it.
fn signature(op: &Operation, named: &mut Vec<String>) -> String {
    let mut args = String::new();
    let mut optional = true;
    for p in op.op["parameters"].as_array().into_iter().flatten() {
        let name = p["name"].as_str().unwrap_or_default();
        // The script runs in one org.
        if name.eq_ignore_ascii_case(ORG_HEADER) {
            continue;
        }
        let required = p["required"] == true;
        optional &= !required;
        field(
            &mut args,
            name,
            required,
            p["description"].as_str(),
            &ts(&p["schema"], named, "  "),
            "",
        );
    }
    if let Some(body) = op.op["requestBody"].as_object() {
        let required = body.get("required") == Some(&Value::Bool(true));
        optional &= !required;
        let schema = &body["content"]["application/json"]["schema"];
        field(
            &mut args,
            "body",
            required,
            None,
            &ts(schema, named, "  "),
            "",
        );
    }
    let answer = op.op["responses"]
        .as_object()
        .into_iter()
        .flatten()
        .find(|(status, _)| status.starts_with('2'))
        .map(|(_, r)| &r["content"]["application/json"]["schema"])
        .filter(|s| !s.is_null())
        .map_or("null".into(), |s| ts(s, named, ""));
    let text = |key: &str| op.op[key].as_str().unwrap_or_default();
    let mut doc = format!("{}\n{}", text("summary"), text("description"));
    // Temporal semantics (D899): tells the model whether `as_of` holds.
    if let Some(sem) = op.op["x-pnex-as-of"]
        .as_str()
        .filter(|s| *s != "current_only")
    {
        doc.push_str(&format!("\nTemporal semantics: {sem}."));
    }
    let args = match args.is_empty() {
        true => String::new(),
        false => format!(", args{}: {{\n{args}}}", if optional { "?" } else { "" }),
    };
    format!(
        "{}pnex.call(\"{}\"{args}): Promise<{answer}>\n",
        comment(Some(doc.trim()), ""),
        op.name
    )
}

fn field(out: &mut String, name: &str, required: bool, doc: Option<&str>, ty: &str, pad: &str) {
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let key = match plain && !name.starts_with(|c: char| c.is_ascii_digit()) {
        true => name.to_string(),
        false => serde_json::to_string(name).unwrap_or_default(),
    };
    out.push_str(&comment(doc, &format!("{pad}  ")));
    let mark = if required { "" } else { "?" };
    out.push_str(&format!("{pad}  {key}{mark}: {ty};\n"));
}

fn comment(text: Option<&str>, pad: &str) -> String {
    match text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            let one_line = t.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("{pad}/** {} */\n", one_line.replace("*/", "* /"))
        }
        None => String::new(),
    }
}

/// A component name as a TypeScript identifier.
fn ident(name: &str) -> String {
    name.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
}

/// The type of `schema`; the components it names go to `named`.
fn ts(schema: &Value, named: &mut Vec<String>, pad: &str) -> String {
    if let Some(name) = schema["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix(COMPONENTS))
    {
        named.push(name.to_string());
        return ident(name);
    }
    if let Some(values) = schema["enum"].as_array() {
        let values: Vec<_> = values.iter().map(Value::to_string).collect();
        return values.join(" | ");
    }
    if !schema["const"].is_null() {
        return schema["const"].to_string();
    }
    for (key, sep) in [("oneOf", " | "), ("anyOf", " | "), ("allOf", " & ")] {
        if let Some(parts) = schema[key].as_array() {
            let mut parts: Vec<_> = parts.iter().map(|p| ts(p, named, pad)).collect();
            parts.dedup();
            return format!("({})", parts.join(sep));
        }
    }
    if let Some(types) = schema["type"].as_array() {
        let types: Vec<_> = types.iter().filter_map(Value::as_str).collect();
        let types: Vec<_> = types.iter().map(|t| one(t, schema, named, pad)).collect();
        return types.join(" | ");
    }
    match schema["type"].as_str() {
        Some(t) => one(t, schema, named, pad),
        None if schema["properties"].is_object() => one("object", schema, named, pad),
        None => "unknown".into(),
    }
}

fn one(kind: &str, schema: &Value, named: &mut Vec<String>, pad: &str) -> String {
    match kind {
        "integer" | "number" => "number".into(),
        "string" | "boolean" | "null" => kind.into(),
        "array" => match ts(&schema["items"], named, pad) {
            item if item.contains(' ') => format!("({item})[]"),
            item => format!("{item}[]"),
        },
        _ => {
            let Some(props) = schema["properties"].as_object().filter(|p| !p.is_empty()) else {
                let extra = &schema["additionalProperties"];
                return match extra.is_object() {
                    true => format!("Record<string, {}>", ts(extra, named, pad)),
                    false => "Record<string, unknown>".into(),
                };
            };
            let required = |name: &str| {
                let all = schema["required"].as_array().into_iter().flatten();
                all.filter_map(Value::as_str).any(|r| r == name)
            };
            let deeper = format!("{pad}  ");
            let mut out = String::from("{\n");
            for (name, p) in props {
                let ty = ts(p, named, &deeper);
                field(
                    &mut out,
                    name,
                    required(name),
                    p["description"].as_str(),
                    &ty,
                    pad,
                );
            }
            format!("{out}{pad}}}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::OPERATIONS;
    use super::*;

    #[test]
    fn a_search_finds_the_operation_a_person_would_pick() {
        for (query, wanted) in [
            ("query objects by type", "ontology_query"),
            ("create an object", "ontology_objects_create"),
            ("create a link between two objects", "ontology_links_create"),
            ("list mails of a mailbox", "mailboxes_messages_list"),
            ("search everything by name", "search_global"),
            ("geocode an address", "geo_geocode"),
            (
                "find an object by external id",
                "ontology_external_ids_resolve",
            ),
            ("object types list", "ontology_types_list"),
            ("signed-in user info", "user_info_get"),
            ("ontology_objects_links", "ontology_objects_links"),
        ] {
            let found = find(&OPERATIONS, query);
            let names: Vec<_> = found.iter().take(5).map(|op| op.name.as_str()).collect();
            assert!(names.contains(&wanted), "{query}: {names:?}");
        }
        assert!(find(&OPERATIONS, "zzzz").is_empty());
    }

    #[test]
    fn a_signature_names_only_types_it_gives() {
        for op in OPERATIONS.iter() {
            let text = text(std::slice::from_ref(op), 1);
            assert!(
                text.contains(&format!("pnex.call(\"{}\"", op.name)),
                "{text}"
            );
            assert!(
                !text.contains(COMPONENTS) && !text.contains("X-Org-Id?"),
                "{text}"
            );
            let mut named = Vec::new();
            signature(op, &mut named);
            for name in named {
                let given = format!("type {} = ", ident(&name));
                assert_eq!(text.matches(&given).count(), 1, "{}: {name}", op.name);
            }
        }
        let query = OPERATIONS
            .iter()
            .find(|op| op.name == "ontology_query")
            .unwrap();
        let text = text(std::slice::from_ref(query), 1);
        assert!(
            text.contains("args: {\n") && text.contains("  body: "),
            "{text}"
        );
    }
}
