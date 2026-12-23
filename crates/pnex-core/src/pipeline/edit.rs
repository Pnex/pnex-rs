//! Rewrites one value of a pipeline document in place (pipeline-observation.md D1088):
//! the graph view edits a field, and every other byte of the document,
//! comments included, stays as it was.

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_saphyr::Spanned;

use super::form::Shape;

/// A document read with the byte span of each value.
enum Node {
    Map(Vec<(Spanned<String>, Spanned<Node>)>),
    Seq(Vec<Spanned<Node>>),
    Scalar,
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Node;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a YAML value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Node, A::Error> {
                let mut out = Vec::new();
                while let Some(k) = m.next_key::<Spanned<String>>()? {
                    out.push((k, m.next_value()?));
                }
                Ok(Node::Map(out))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Node, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = s.next_element()? {
                    out.push(v);
                }
                Ok(Node::Seq(out))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
            fn visit_none<E: de::Error>(self) -> Result<Node, E> {
                Ok(Node::Scalar)
            }
        }
        d.deserialize_any(V)
    }
}

/// Why a value could not be set.
#[derive(Debug, PartialEq)]
pub enum EditError {
    /// The document does not parse.
    Invalid,
    /// Nothing at this path.
    NotFound,
    /// The path names a map or a list, not one value.
    NotScalar,
    /// A block scalar (`|`, `>`) takes text only.
    NotText,
}

/// The document as JSON, for views that read it without the server.
pub fn value(doc: &str) -> Option<serde_json::Value> {
    serde_saphyr::from_str(doc).ok()
}

fn parse(doc: &str) -> Result<Spanned<Node>, EditError> {
    serde_saphyr::from_str(doc).map_err(|_| EditError::Invalid)
}

/// Byte offset and length of a scalar.
fn span(n: &Spanned<Node>) -> Option<(usize, usize)> {
    let s = n.referenced.span();
    Some((s.byte_offset()? as usize, s.byte_len()? as usize))
}

/// Where a value ends: a scalar's last byte, else its last value's end with
/// the closing brackets of the flow containers between them. A block
/// scalar's span runs to the next key: its blank tail is left out.
fn end_of(doc: &str, n: &Spanned<Node>) -> Option<usize> {
    let inner = match &n.value {
        Node::Map(m) => end_of(doc, &m.last()?.1)?,
        Node::Seq(s) => end_of(doc, s.last()?)?,
        Node::Scalar => {
            let (o, l) = span(n)?;
            return Some(
                o + doc[o..o + l]
                    .trim_end_matches([' ', '\n', '\r', '\t'])
                    .len(),
            );
        }
    };
    let rest = &doc[inner..];
    let skipped = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    Some(match rest[skipped..].chars().next() {
        Some('}' | ']') => inner + skipped + 1,
        _ => inner,
    })
}

/// The end of the line holding byte `at`.
fn line_end(doc: &str, at: usize) -> usize {
    doc[at..].find('\n').map_or(doc.len(), |i| at + i)
}

/// A map written `{a: 1, b: 2}`: its first key follows `{` or `,`.
fn flow(doc: &str, map: &[(Spanned<String>, Spanned<Node>)]) -> Option<bool> {
    let (k, _) = map.first()?;
    let at = k.referenced.span().byte_offset()? as usize;
    Some(
        doc[..at]
            .trim_end_matches([' ', '\t'])
            .ends_with(['{', ',']),
    )
}

/// Adds `key: value` after the last entry of `map`, in its style: a line
/// of its own in a block map, `, key: value` in a flow map.
fn insert(
    doc: &str,
    map: &[(Spanned<String>, Spanned<Node>)],
    key: &str,
    value: &serde_json::Value,
) -> Option<String> {
    let (last_key, last) = map.last()?;
    let end = end_of(doc, last)?;
    let text = inline("", value);
    if flow(doc, map)? {
        return Some(format!("{}, {key}: {text}{}", &doc[..end], &doc[end..]));
    }
    let at = line_end(doc, end);
    let indent = " ".repeat(last_key.referenced.column().saturating_sub(1) as usize);
    Some(format!(
        "{}\n{indent}{key}: {text}{}",
        &doc[..at],
        &doc[at..]
    ))
}

/// Sets the value at `path` (keys and list indices, dot-separated:
/// `steps.2.sql.as`) to `value`, a JSON scalar. Only that value's bytes
/// change; a key its map leaves out is added to it.
pub fn set(doc: &str, path: &str, value: &serde_json::Value) -> Result<String, EditError> {
    let root = parse(doc)?;
    let mut at = &root;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, part) in parts.iter().enumerate() {
        let next = match &at.value {
            Node::Map(m) => m.iter().find(|(k, _)| k.value == *part).map(|(_, v)| v),
            Node::Seq(s) => part.parse::<usize>().ok().and_then(|i| s.get(i)),
            Node::Scalar => None,
        };
        at = match (next, &at.value) {
            (Some(n), _) => n,
            (None, Node::Map(m)) if i + 1 == parts.len() => {
                let out = insert(doc, m, part, value).ok_or(EditError::NotFound)?;
                return checked(out, path, value);
            }
            _ => return Err(EditError::NotFound),
        };
    }
    if !matches!(at.value, Node::Scalar) {
        return Err(EditError::NotScalar);
    }
    let (start, len) = span(at).ok_or(EditError::Invalid)?;
    let end = start + len;
    let old = &doc[start..end];
    let text = if block(doc, start) {
        let serde_json::Value::String(v) = value else {
            return Err(EditError::NotText);
        };
        // The span runs to the next key: its trailing blank part stays.
        let kept = old.trim_end_matches([' ', '\n', '\r', '\t']).len();
        let line_start = doc[..start].rfind('\n').map_or(0, |i| i + 1);
        let indent = &doc[line_start..start];
        let body = v
            .trim_end_matches('\n')
            .split('\n')
            .collect::<Vec<_>>()
            .join(&format!("\n{indent}"));
        format!("{body}{}", &old[kept..])
    } else {
        inline(old, value)
    };
    checked(
        format!("{}{text}{}", &doc[..start], &doc[end..]),
        path,
        value,
    )
}

/// The edit must read back as the value asked for, or nothing changes.
fn checked(out: String, path: &str, value: &serde_json::Value) -> Result<String, EditError> {
    let back: serde_json::Value = serde_saphyr::from_str(&out).map_err(|_| EditError::Invalid)?;
    let got = path.split('.').try_fold(&back, |v, part| match v {
        serde_json::Value::Array(a) => part.parse::<usize>().ok().and_then(|i| a.get(i)),
        _ => v.get(part),
    });
    let same = match (got, value) {
        (Some(serde_json::Value::String(a)), serde_json::Value::String(b)) => {
            a.trim_end_matches('\n') == b.trim_end_matches('\n')
        }
        (Some(a), b) => a == b,
        (None, _) => false,
    };
    if !same {
        return Err(EditError::Invalid);
    }
    Ok(out)
}

/// Adds a step of `kind` after step `after` (first when `None`), its
/// required plain fields empty for the form to fill. The document may not
/// validate until they are.
pub fn add_step(doc: &str, after: Option<usize>, kind: &str) -> Result<String, EditError> {
    let root = parse(doc)?;
    let Node::Map(top) = &root.value else {
        return Err(EditError::Invalid);
    };
    let (_, steps) = top
        .iter()
        .find(|(k, _)| k.value == "steps")
        .ok_or(EditError::NotFound)?;
    let Node::Seq(items) = &steps.value else {
        return Err(EditError::NotScalar);
    };
    let first = items.first().ok_or(EditError::NotFound)?;
    let Node::Map(m) = &first.value else {
        return Err(EditError::Invalid);
    };
    let key = &m.first().ok_or(EditError::Invalid)?.0;
    // `- kind:`: the step's key sits two columns right of its dash.
    let dash = key.referenced.column().saturating_sub(3) as usize;
    let fields = super::form::step_fields();
    let (_, fields) = fields
        .iter()
        .find(|(k, _)| k == kind)
        .ok_or(EditError::NotFound)?;
    let body: Vec<String> = fields
        .iter()
        .filter(|f| f.required && f.path.len() == 1)
        .filter_map(|f| {
            let v = match &f.shape {
                Shape::Text => "\"\"".to_string(),
                Shape::Integer | Shape::Number => "0".into(),
                Shape::Bool => "false".into(),
                Shape::Choice(c) => c.first()?.clone(),
                Shape::Other => return None,
            };
            Some(format!("{}: {v}", f.path[0]))
        })
        .collect();
    let line = format!("{}- {kind}: {{{}}}", " ".repeat(dash), body.join(", "));
    let out = match after {
        None => {
            let at = key
                .referenced
                .span()
                .byte_offset()
                .ok_or(EditError::Invalid)? as usize;
            let at = doc[..at].rfind('\n').map_or(0, |i| i + 1);
            format!("{}{line}\n{}", &doc[..at], &doc[at..])
        }
        Some(i) => {
            let step = items.get(i).ok_or(EditError::NotFound)?;
            let at = line_end(doc, end_of(doc, step).ok_or(EditError::Invalid)?);
            format!("{}\n{line}{}", &doc[..at], &doc[at..])
        }
    };
    serde_saphyr::from_str::<serde_json::Value>(&out).map_err(|_| EditError::Invalid)?;
    Ok(out)
}

/// The byte range of each step, from the start of its first line to the end
/// of its last: the text view marks the step the graph selects.
pub fn step_ranges(doc: &str) -> Result<Vec<(usize, usize)>, EditError> {
    let root = parse(doc)?;
    let Node::Map(top) = &root.value else {
        return Err(EditError::Invalid);
    };
    let Some((_, steps)) = top.iter().find(|(k, _)| k.value == "steps") else {
        return Ok(Vec::new());
    };
    let Node::Seq(items) = &steps.value else {
        return Ok(Vec::new());
    };
    items
        .iter()
        .map(|item| {
            let Node::Map(m) = &item.value else {
                return Err(EditError::Invalid);
            };
            let key = m.first().ok_or(EditError::Invalid)?.0.referenced.span();
            let at = key.byte_offset().ok_or(EditError::Invalid)? as usize;
            let start = doc[..at].rfind('\n').map_or(0, |i| i + 1);
            let end = line_end(doc, end_of(doc, item).ok_or(EditError::Invalid)?);
            Ok((start, end))
        })
        .collect()
}

/// A value at `start` is a block scalar when its line before it is blank
/// and the line above ends with a block indicator.
fn block(doc: &str, start: usize) -> bool {
    let line_start = doc[..start].rfind('\n').map_or(0, |i| i + 1);
    if !doc[line_start..start].trim().is_empty() || line_start == 0 {
        return false;
    }
    let above = doc[..line_start - 1].rsplit('\n').next().unwrap_or("");
    let above = above.split(" #").next().unwrap_or("").trim_end();
    above
        .rsplit(' ')
        .next()
        .is_some_and(|t| t.starts_with('|') || t.starts_with('>'))
}

/// A value written on one line, in the style of the one it replaces.
fn inline(old: &str, value: &serde_json::Value) -> String {
    let serde_json::Value::String(s) = value else {
        return value.to_string();
    };
    if old.starts_with('\'') && !s.contains('\n') {
        return format!("'{}'", s.replace('\'', "''"));
    }
    let plain = !old.starts_with('"')
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c))
        && !matches!(
            s.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n"
        );
    if plain {
        s.clone()
    } else {
        // A JSON string is a double-quoted YAML scalar.
        serde_json::Value::String(s.clone()).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DOC: &str = "key: p # name\nsteps:\n  - sql: {as: t1, sql: \"SELECT 1\"} # first\n  - write:\n      from: 't1'\n      sql: |\n        SELECT 2\n        FROM x\n      n: 3\n";

    #[test]
    fn only_the_value_changes() {
        let out = set(DOC, "steps.0.sql.as", &json!("t9")).unwrap();
        assert_eq!(out, DOC.replace("as: t1", "as: t9"));
        let out = set(DOC, "steps.0.sql.sql", &json!("SELECT \"a\", 2")).unwrap();
        assert_eq!(out, DOC.replace("\"SELECT 1\"", r#""SELECT \"a\", 2""#));
        let out = set(DOC, "steps.1.write.from", &json!("it's")).unwrap();
        assert_eq!(out, DOC.replace("'t1'", "'it''s'"));
        let out = set(DOC, "steps.1.write.n", &json!(12)).unwrap();
        assert_eq!(out, DOC.replace("n: 3", "n: 12"));
        // A plain value that would read as another type is quoted.
        let out = set(DOC, "key", &json!("yes")).unwrap();
        assert_eq!(out, DOC.replace("key: p", "key: \"yes\""));
        let out = set(DOC, "key", &json!("a: b")).unwrap();
        assert_eq!(out, DOC.replace("key: p", "key: \"a: b\""));
    }

    #[test]
    fn a_block_keeps_its_indent() {
        let out = set(
            DOC,
            "steps.1.write.sql",
            &json!("SELECT 3\nFROM y\nWHERE z\n"),
        )
        .unwrap();
        assert_eq!(
            out,
            DOC.replace(
                "SELECT 2\n        FROM x",
                "SELECT 3\n        FROM y\n        WHERE z"
            )
        );
        assert_eq!(
            set(DOC, "steps.1.write.sql", &json!(3)),
            Err(EditError::NotText)
        );
    }

    #[test]
    fn a_missing_field_is_added_in_its_map_style() {
        let out = set(DOC, "steps.1.write.max", &json!(5)).unwrap();
        assert_eq!(
            out,
            DOC.replace("      n: 3\n", "      n: 3\n      max: 5\n")
        );
        let out = set(DOC, "steps.0.sql.tables", &json!("x")).unwrap();
        assert_eq!(
            out,
            DOC.replace("sql: \"SELECT 1\"}", "sql: \"SELECT 1\", tables: x}")
        );
        // A key beside a flow map goes on a line of its own, after it.
        let out = set(DOC, "steps.0.extra", &json!(1)).unwrap();
        assert_eq!(out, DOC.replace("} # first\n", "} # first\n    extra: 1\n"));
        // A flow map whose last value is a flow map: after its `}`.
        let doc = "a: {b: 1, c: {d: 2}}\n";
        assert_eq!(
            set(doc, "a.e", &json!(3)).unwrap(),
            "a: {b: 1, c: {d: 2}, e: 3}\n"
        );
        // After a block scalar, the new key goes after its last line.
        let doc = "steps:\n  - sql:\n      sql: |\n        SELECT 1\n  - call: {as: c}\n";
        let out = set(doc, "steps.0.sql.as", &json!("t")).unwrap();
        assert_eq!(out, doc.replace("SELECT 1\n", "SELECT 1\n      as: t\n"));
    }

    #[test]
    fn a_step_is_added_with_its_required_fields() {
        let out = add_step(DOC, Some(0), "sql").unwrap();
        assert!(
            out.contains("} # first\n  - sql: {as: \"\", sql: \"\"}\n  - write:"),
            "{out}"
        );
        let out = add_step(DOC, Some(1), "call").unwrap();
        assert!(
            out.ends_with("      n: 3\n  - call: {as: \"\", from: \"\", function: \"\"}\n"),
            "{out}"
        );
        let out = add_step(DOC, None, "unpack").unwrap();
        assert!(out.contains("steps:\n  - unpack: {"), "{out}");
        assert_eq!(add_step(DOC, Some(9), "sql"), Err(EditError::NotFound));
        assert_eq!(add_step(DOC, Some(0), "nope"), Err(EditError::NotFound));
    }

    #[test]
    fn each_step_has_its_lines() {
        let r = step_ranges(DOC).unwrap();
        let text: Vec<&str> = r.iter().map(|(a, b)| &DOC[*a..*b]).collect();
        assert_eq!(
            text,
            [
                "  - sql: {as: t1, sql: \"SELECT 1\"} # first",
                "  - write:\n      from: 't1'\n      sql: |\n        SELECT 2\n        FROM x\n      n: 3"
            ]
        );
    }

    #[test]
    fn a_wrong_path_changes_nothing() {
        assert_eq!(set(DOC, "steps.5", &json!(1)), Err(EditError::NotFound));
        assert_eq!(
            set(DOC, "steps.0.nope.deeper", &json!(1)),
            Err(EditError::NotFound)
        );
        assert_eq!(set(DOC, "steps.0", &json!(1)), Err(EditError::NotScalar));
        assert_eq!(set("a: [", "a", &json!(1)), Err(EditError::Invalid));
    }
}
