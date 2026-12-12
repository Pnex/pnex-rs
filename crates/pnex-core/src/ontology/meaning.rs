//! What the data an AI reads means (ontology.md D1220): the descriptions of the types,
//! properties and links present in a JSON document, for a model that has no tool to read
//! the schema itself (the AI nodes of a flow).

use std::collections::BTreeSet;

use serde_json::Value;

use super::{LinkTypeDef, ObjectTypeDef, PropertyDef, TypeSet};
use crate::flow::FlowGraph;

/// Longest list of definitions given to a model, in characters.
pub const MEANING_MAX: usize = 12_000;

/// Every object key of `v`, and every text under a key that names a type or a link type,
/// in the data as in the config of a node.
fn walk<'a>(v: &'a Value, keys: &mut BTreeSet<&'a str>, named: &mut BTreeSet<&'a str>) {
    match v {
        Value::Array(a) => a.iter().for_each(|v| walk(v, keys, named)),
        Value::Object(o) => {
            for (k, v) in o {
                keys.insert(k);
                match (k.as_str(), v) {
                    ("type_key" | "type" | "object_type" | "link_type", Value::String(t)) => {
                        named.insert(t);
                    }
                    ("with_links" | "link_types", Value::Array(a)) => {
                        named.extend(a.iter().filter_map(Value::as_str));
                    }
                    _ => walk(v, keys, named),
                }
            }
        }
        _ => {}
    }
}

/// The configs of the nodes of `graph` whose messages may reach `node`: the types its data
/// comes from are named there, since a message carries the properties of an object without
/// its type.
pub fn configs_upstream(graph: &FlowGraph, node: &str) -> Vec<Value> {
    let (mut seen, mut todo) = (BTreeSet::new(), vec![node]);
    while let Some(target) = todo.pop() {
        for n in &graph.nodes {
            let feeds = n
                .outputs
                .iter()
                .any(|w| w.targets.iter().any(|t| t == target));
            if feeds && seen.insert(n.id.as_str()) {
                todo.push(&n.id);
            }
        }
    }
    graph
        .nodes
        .iter()
        .filter(|n| seen.contains(n.id.as_str()))
        .filter_map(|n| serde_json::to_value(&n.kind).ok())
        .collect()
}

/// One line per described type, link type and property found in `data`, at most
/// [`MEANING_MAX`] characters; `None` when nothing there has a description.
///
/// A type counts when the data or `configs` ([`configs_upstream`]) name it, the ends of a
/// named link type when the data holds one of their properties. A property counts when its
/// key is in the data.
pub fn meaning_of(
    data: &[&Value],
    configs: &[Value],
    types: &[&ObjectTypeDef],
    links: &[&LinkTypeDef],
) -> Option<String> {
    let (mut keys, mut named) = (BTreeSet::new(), BTreeSet::new());
    data.iter().for_each(|v| walk(v, &mut keys, &mut named));
    let mut ignored = BTreeSet::new();
    configs
        .iter()
        .for_each(|v| walk(v, &mut ignored, &mut named));
    let links: Vec<_> = links
        .iter()
        .filter(|l| named.contains(l.key.as_str()))
        .collect();
    let is_end = |t: &str| {
        links.iter().any(|l| {
            [&l.from_types, &l.to_types]
                .iter()
                .any(|s| matches!(s, TypeSet::Only(k) if k.iter().any(|k| k == t)))
        })
    };
    let present = |p: &PropertyDef| keys.contains(p.key.as_str());

    let mut lines = Vec::new();
    let mut add = |key: &str, name: &str, description: &str, properties: &[PropertyDef]| {
        if !description.trim().is_empty() {
            lines.push(format!("- {key} ({name}): {}\n", description.trim()));
        }
        for p in properties.iter().filter(|p| present(p)) {
            if !p.description.trim().is_empty() {
                lines.push(format!(
                    "- {key}.{} ({}): {}\n",
                    p.key,
                    p.name,
                    p.description.trim()
                ));
            }
        }
    };
    for t in types {
        if named.contains(t.key.as_str()) || is_end(&t.key) && t.properties.iter().any(present) {
            add(&t.key, &t.name, &t.description, &t.properties);
        }
    }
    for l in &links {
        add(&l.key, &l.name, &l.description, &l.attributes);
    }
    let mut room = MEANING_MAX;
    let out: String = lines
        .into_iter()
        .take_while(|l| {
            let n = l.chars().count();
            let fits = n <= room;
            room = room.saturating_sub(n);
            fits
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn quote() -> ObjectTypeDef {
        serde_json::from_value(json!({
            "key": "quote", "name": "Quote", "description": "A priced offer sent to a customer.",
            "properties": [
                {"key": "amount", "name": "Amount", "kind": "number", "description": "Without tax."},
                {"key": "state", "name": "State", "kind": "text"},
                {"key": "valid_until", "name": "Valid until", "kind": "date", "description": "Last day."}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn only_what_the_data_holds_is_defined() {
        let q = quote();
        let read = json!({"rows": [{"object": {"type_key": "quote", "properties": {"amount": 12, "state": "sent"}}}]});
        assert_eq!(
            meaning_of(&[&read], &[], &[&q], &[]).as_deref(),
            Some("- quote (Quote): A priced offer sent to a customer.\n- quote.amount (Amount): Without tax.\n")
        );
        // The same key outside a known type means nothing to the ontology.
        assert_eq!(meaning_of(&[&json!({"amount": 12})], &[], &[&q], &[]), None);
        assert_eq!(meaning_of(&[&json!("free text")], &[], &[&q], &[]), None);
    }

    #[test]
    fn a_flow_message_gets_its_types_from_the_nodes_before() {
        let graph: FlowGraph = serde_json::from_value(json!({"nodes": [
            {"id": "read", "kind": "ontology_query", "config": {"object_type": "quote"}, "outputs": [{"port": 0, "targets": ["shape"]}]},
            {"id": "shape", "kind": "pnex_function", "config": {}, "outputs": [{"port": 0, "targets": ["write"]}]},
            {"id": "write", "kind": "llm_text", "config": {"prompt": "Sum up"}},
            {"id": "after", "kind": "ontology_query", "config": {"object_type": "invoice"}}
        ]}))
        .unwrap();
        let (q, message) = (quote(), json!({"amount": 12}));
        let of = |node: &str| {
            let configs = configs_upstream(&graph, node);
            meaning_of(&[&message], &configs, &[&q], &[])
        };
        assert!(of("write").unwrap().contains("quote.amount"));
        assert_eq!(of("after"), None);
        assert_eq!(of("unknown"), None);
    }

    #[test]
    fn a_long_schema_is_cut_at_a_line() {
        let mut q = quote();
        q.properties = (0..60)
            .map(|i| {
                serde_json::from_value(json!({"key": format!("p{i}"), "name": "P", "kind": "text",
                    "description": "x".repeat(super::super::schema::DESCRIPTION_MAX)}))
                .unwrap()
            })
            .collect();
        let data: Value = (0..60)
            .map(|i| (format!("p{i}"), json!(1)))
            .collect::<serde_json::Map<_, _>>()
            .into();
        let out = meaning_of(
            &[&json!({"type_key": "quote", "properties": data})],
            &[],
            &[&q],
            &[],
        )
        .unwrap();
        assert!(out.chars().count() <= MEANING_MAX && out.ends_with('\n'));
    }
}
