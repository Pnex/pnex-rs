//! Rewrites one value of a pipeline document in place (pipelines.md D1088):
//! the graph view edits a field, and every other byte of the document,
//! comments included, stays as it was.

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_saphyr::Spanned;

/// A document read with the byte span of each value.
enum Node {
    Map(Vec<(String, Spanned<Node>)>),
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
                while let Some(k) = m.next_key::<String>()? {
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

/// Sets the value at `path` (keys and list indices, dot-separated:
/// `steps.2.sql.as`) to `value`, a JSON scalar. Only that value's bytes change.
pub fn set(doc: &str, path: &str, value: &serde_json::Value) -> Result<String, EditError> {
    let root: Spanned<Node> = serde_saphyr::from_str(doc).map_err(|_| EditError::Invalid)?;
    let mut at = &root;
    for part in path.split('.') {
        at = match &at.value {
            Node::Map(m) => m.iter().find(|(k, _)| k == part).map(|(_, v)| v),
            Node::Seq(s) => part.parse::<usize>().ok().and_then(|i| s.get(i)),
            Node::Scalar => None,
        }
        .ok_or(EditError::NotFound)?;
    }
    if !matches!(at.value, Node::Scalar) {
        return Err(EditError::NotScalar);
    }
    let span = at.referenced.span();
    let (Some(start), Some(len)) = (span.byte_offset(), span.byte_len()) else {
        return Err(EditError::Invalid);
    };
    let (start, end) = (start as usize, (start + len) as usize);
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
    let out = format!("{}{text}{}", &doc[..start], &doc[end..]);
    // The edit must read back as the value asked for, or nothing changes.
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
    fn a_wrong_path_changes_nothing() {
        assert_eq!(set(DOC, "steps.5", &json!(1)), Err(EditError::NotFound));
        assert_eq!(
            set(DOC, "steps.0.nope", &json!(1)),
            Err(EditError::NotFound)
        );
        assert_eq!(set(DOC, "steps.0", &json!(1)), Err(EditError::NotScalar));
        assert_eq!(set("a: [", "a", &json!(1)), Err(EditError::Invalid));
    }
}
