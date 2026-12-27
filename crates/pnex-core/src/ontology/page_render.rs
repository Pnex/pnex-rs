//! A pack page template filled from one object (crm.md D340):
//! generic placeholders in the template body, read at instantiation, so
//! the business content lives in the pack (D190) and the core only knows
//! objects, links and hierarchies. The result is plain Markdown: a snapshot
//! of the day, edited freely afterwards.
//!
//! - `{{title}}`, `{{today}}`, `{{prop:<key>}}`
//! - `{{links:<link type>}}` (from the object) or `{{links:<link type>:in}}`
//!   (to it): one bullet per open link, with its attributes;
//! - `{{tree:<hierarchy>}}`, `{{coverage:<hierarchy>}}`,
//!   `{{white_space:<hierarchy>}}`: the tree from the object, its counts
//!   and sums, its uncovered nodes (D330).
//!
//! An unknown placeholder is left as written, for the author to see.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::api::{HierarchyView, LinkView};
use super::schema::name_in;
use super::{Names, PropertyDef};

/// Bullets listed at most per placeholder.
pub const LIST_MAX: usize = 100;

/// What a template is filled with.
pub struct RenderCtx<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub properties: &'a Map<String, Value>,
    /// The object type's properties: an enum value shows its label (D370).
    pub defs: &'a [PropertyDef],
    /// Language of the labels (`fr-FR`…).
    pub lang: &'a str,
    pub today: &'a str,
    /// Open links touching the object.
    pub links: &'a [LinkView],
    /// Hierarchy key → tree from the object.
    pub trees: &'a HashMap<String, HierarchyView>,
}

/// The placeholders of a body, in order (`links:knows:in`…).
pub fn placeholders(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        out.push(after[..j].trim().to_string());
        rest = &after[j + 2..];
    }
    out
}

/// Hierarchies a body needs.
pub fn hierarchies(body: &str) -> Vec<String> {
    let mut keys: Vec<String> = placeholders(body)
        .iter()
        .filter_map(|p| {
            let (kind, key) = p.split_once(':')?;
            matches!(kind, "tree" | "coverage" | "white_space").then(|| key.to_string())
        })
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// Text of a property value: money as `amount currency`, booleans as
/// ✓ / ✗, lists joined.
pub fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "✓" } else { "✗" }.into(),
        Value::Number(n) => n.to_string(),
        Value::Object(o) if o.contains_key("amount") => {
            let amount = o.get("amount").map(text).unwrap_or_default();
            let currency = o.get("currency").and_then(Value::as_str).unwrap_or("");
            format!("{amount} {currency}").trim().to_string()
        }
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn attrs(a: &Map<String, Value>) -> String {
    a.iter()
        .filter(|(_, v)| !text(v).is_empty())
        .map(|(k, v)| format!("{}: {}", words(k), text(v)))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn links(ctx: &RenderCtx, link_type: &str, incoming: bool) -> String {
    let lines: Vec<String> = ctx
        .links
        .iter()
        .filter(|l| l.link_type == link_type && l.valid_to.is_none())
        .filter_map(|l| {
            let (me, other) = if incoming {
                (&l.target, &l.source)
            } else {
                (&l.source, &l.target)
            };
            (me.id == ctx.id).then(|| {
                let a = attrs(&l.attributes);
                if a.is_empty() {
                    format!("- {}", other.title)
                } else {
                    format!("- {} — {a}", other.title)
                }
            })
        })
        .take(LIST_MAX)
        .collect();
    if lines.is_empty() {
        "—".into()
    } else {
        lines.join("\n")
    }
}

fn tree(v: &HierarchyView, lang: &str) -> String {
    let lines: Vec<String> = v
        .nodes
        .iter()
        .take(LIST_MAX)
        .map(|n| {
            let marks: Vec<String> = n
                .marks
                .iter()
                .map(|m| format!("[{}]", label(&m.value, &m.labels, lang)))
                .collect();
            let mut line = format!("{}- {}", "  ".repeat(n.depth as usize), n.title);
            if !marks.is_empty() {
                line.push(' ');
                line.push_str(&marks.join(" "));
            }
            line
        })
        .collect();
    lines.join("\n")
}

/// A key or an enum value as words: `_` would open emphasis in Markdown.
fn words(k: &str) -> String {
    k.replace('_', " ")
}

/// An enum value's label in `lang`, else the value as words.
fn label(value: &str, labels: &Names, lang: &str) -> String {
    name_in(labels, lang).map_or_else(|| words(value), str::to_string)
}

/// A property's text, enum values (one or a list) as their labels.
fn prop(ctx: &RenderCtx, key: &str) -> String {
    let Some(v) = ctx.properties.get(key) else {
        return String::new();
    };
    let Some(def) = ctx
        .defs
        .iter()
        .find(|d| d.key == key && !d.labels.is_empty())
    else {
        return text(v);
    };
    let one = |x: &Value| match x {
        Value::String(s) => def
            .label_of(s, ctx.lang)
            .map_or_else(|| s.clone(), str::to_string),
        other => text(other),
    };
    match v {
        Value::Array(a) => a.iter().map(one).collect::<Vec<_>>().join(", "),
        other => one(other),
    }
}

/// A property's display name in the page language, else its key as words.
fn prop_name(ctx: &RenderCtx, key: &str) -> String {
    ctx.defs
        .iter()
        .find(|d| d.key == key && !d.name.trim().is_empty())
        .map_or_else(
            || words(key),
            |d| super::localized(&d.name, &d.names, ctx.lang).to_string(),
        )
}

fn coverage(ctx: &RenderCtx, v: &HierarchyView) -> String {
    let mut parts: Vec<String> = v
        .counts
        .iter()
        .map(|c| format!("{} {}", label(&c.value, &c.labels, ctx.lang), c.count))
        .collect();
    parts.extend(
        v.totals
            .iter()
            .map(|t| format!("{} {}", prop_name(ctx, &t.property), t.total)),
    );
    parts.extend(v.tallies.iter().map(|t| {
        let link = name_in(&t.names, ctx.lang).unwrap_or(&t.name);
        match &t.value {
            Some(val) => format!("{link} {} {}", label(val, &t.labels, ctx.lang), t.count),
            None => format!("{link} {}", t.count),
        }
    }));
    if v.has_coverage {
        parts.push(format!("white space {}", v.white_space));
    }
    if parts.is_empty() {
        "—".into()
    } else {
        parts.join(" · ")
    }
}

fn white_space(v: &HierarchyView) -> String {
    let mut seen = std::collections::HashSet::new();
    let lines: Vec<String> = v
        .nodes
        .iter()
        .filter(|n| n.white_space && seen.insert(n.id.clone()))
        .take(LIST_MAX)
        .map(|n| format!("- {}", n.title))
        .collect();
    if lines.is_empty() {
        "—".into()
    } else {
        lines.join("\n")
    }
}

fn fill(ctx: &RenderCtx, p: &str) -> Option<String> {
    let parts: Vec<&str> = p.split(':').collect();
    let tree_of = |k: &str| ctx.trees.get(k);
    Some(match parts.as_slice() {
        ["title"] => ctx.title.to_string(),
        ["today"] => ctx.today.to_string(),
        ["prop", key] => prop(ctx, key),
        ["links", t] => links(ctx, t, false),
        ["links", t, "in"] => links(ctx, t, true),
        ["tree", k] => tree(tree_of(k)?, ctx.lang),
        ["coverage", k] => coverage(ctx, tree_of(k)?),
        ["white_space", k] => white_space(tree_of(k)?),
        _ => return None,
    })
}

/// The body with its placeholders filled.
pub fn render(body: &str, ctx: &RenderCtx) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            out.push_str(&rest[i..]);
            return out;
        };
        let p = after[..j].trim();
        match fill(ctx, p) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[i..i + 2 + j + 2]),
        }
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ontology::api::{HierarchyNode, MarkCount, NodeMark, ObjectRef, PropertyTotal};
    use serde_json::json;

    fn r(id: &str, title: &str) -> ObjectRef {
        ObjectRef {
            id: id.into(),
            type_key: "organization".into(),
            title: title.into(),
            native_id: String::new(),
        }
    }

    fn link(t: &str, from: ObjectRef, to: ObjectRef, attrs: Value) -> LinkView {
        LinkView {
            revision: String::new(),
            id: 1,
            link_type: t.into(),
            source: from,
            target: to,
            attributes: attrs.as_object().cloned().unwrap_or_default(),
            valid_from: "2026-01-01T00:00:00Z".into(),
            valid_to: None,
            source_ref: None,
            history: None,
            composed: false,
        }
    }

    #[test]
    fn placeholders_fill_from_the_object_its_links_and_its_tree() {
        let me = r("m", "Mecaworks France");
        let links = vec![
            link(
                "uses_solution",
                me.clone(),
                r("c", "Concurrent SA"),
                json!({"since": "2024-01-01"}),
            ),
            link(
                "signal_about",
                r("s", "Ouverture usine"),
                me.clone(),
                json!({}),
            ),
        ];
        let node = |id: &str, title: &str, depth, white| HierarchyNode {
            id: id.into(),
            type_key: "organization".into(),
            title: title.into(),
            depth,
            link: String::new(),
            also_under: vec![],
            current: false,
            marks: vec![NodeMark {
                property: "account_status".into(),
                value: "customer".into(),
                color: "green".into(),
                labels: [("fr".to_string(), "Client actif".to_string())].into(),
            }],
            white_space: white,
        };
        let view = HierarchyView {
            nodes: vec![
                node("m", "Mecaworks France", 0, false),
                node("t", "Toulouse", 1, true),
            ],
            counts: vec![MarkCount {
                property: "account_status".into(),
                value: "customer".into(),
                color: "green".into(),
                labels: Default::default(),
                count: 2,
            }],
            totals: vec![PropertyTotal {
                property: "current_users".into(),
                total: 50.0,
            }],
            has_coverage: true,
            white_space: 1,
            ..Default::default()
        };
        let trees = HashMap::from([("sales_group".to_string(), view)]);
        let props = json!({"siren": "429853351", "last_revenue": {"amount": 343838577.0, "currency": "EUR"}, "account_status": "customer"});
        let defs: Vec<PropertyDef> = serde_json::from_value(json!([{
            "key": "account_status", "kind": "enum", "values": ["customer", "target"],
            "labels": {"customer": {"en": "Customer", "fr": "Client actif"}}
        }, {
            "key": "current_users", "name": "Current users",
            "names": {"fr": "Utilisateurs actuels"}, "kind": "number"
        }]))
        .unwrap();
        let ctx = RenderCtx {
            id: "m",
            title: "Mecaworks France",
            properties: props.as_object().unwrap(),
            defs: &defs,
            lang: "fr-FR",
            today: "2026-10-22",
            links: &links,
            trees: &trees,
        };
        let body = "# Plan — {{title}} ({{today}})\nSIREN {{prop:siren}}, CA {{prop:last_revenue}}, {{prop:account_status}}\n{{links:uses_solution}}\n{{links:signal_about:in}}\n{{tree:sales_group}}\n{{coverage:sales_group}}\n{{white_space:sales_group}}\n{{nope}} {{links:knows}}";
        assert_eq!(hierarchies(body), vec!["sales_group"]);
        let out = render(body, &ctx);
        assert_eq!(
            out,
            "# Plan — Mecaworks France (2026-10-22)\nSIREN 429853351, CA 343838577.0 EUR, Client actif\n- Concurrent SA — since: 2024-01-01\n- Ouverture usine\n- Mecaworks France [Client actif]\n  - Toulouse [Client actif]\ncustomer 2 · Utilisateurs actuels 50 · white space 1\n- Toulouse\n{{nope}} —"
        );
    }
}
