//! Steps of a pipeline document as a graph, and the generic form of one step
//! (pipeline-observation.md D1088). Both read the YAML text: the form writes back one
//! value at a time through `pipeline::edit`, so comments and layout stay.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ingest::IngestStepView;
use pnex_core::pipeline::form::{step_fields, Field, Shape};
use serde_json::Value;

use super::graph::GraphNode;
use crate::components::ui::{FIELD_HELP, FIELD_LABEL, INPUT};

/// One step of the document: its kind and its body.
#[derive(Debug, Clone, PartialEq)]
pub struct DocStep {
    pub kind: String,
    pub body: Value,
}

/// The steps of a document, or none when it does not parse.
pub fn doc_steps(doc: &str) -> Vec<DocStep> {
    let Some(v) = pnex_core::pipeline::edit::value(doc) else {
        return Vec::new();
    };
    v.get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let (kind, body) = s.as_object()?.iter().next()?;
            Some(DocStep {
                kind: kind.clone(),
                body: body.clone(),
            })
        })
        .collect()
}

/// The journal of a pipeline's last run: the rows of each step on its node.
pub async fn last_journal(pipeline: &str) -> Option<Vec<IngestStepView>> {
    let runs = crate::api::pipelines::runs(pipeline, 1).await.ok()?;
    let run = runs.results.first()?.id.clone();
    crate::api::pipelines::run_steps(pipeline, &run).await.ok()
}

/// The id of step `i` in the graph: its number and kind.
pub fn node_id(i: usize, kind: &str) -> String {
    format!("{}. {}", i + 1, t!(&format!("pipe-step-kind-{kind}")))
}

/// The step index of a node id (`3. SQL` → 2).
pub fn step_index(node: &str) -> Option<usize> {
    node.split('.')
        .next()?
        .parse::<usize>()
        .ok()?
        .checked_sub(1)
}

/// Every text value of a step body, nested ones included.
pub fn texts(v: &Value) -> Vec<&str> {
    match v {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().flat_map(texts).collect(),
        Value::Object(m) => m.values().flat_map(texts).collect(),
        _ => Vec::new(),
    }
}

/// The working tables a step reads: `from`, `for_each`, and the names a
/// `sql` text cites.
fn inputs(step: &DocStep, produced: &[String]) -> Vec<String> {
    let mut out: Vec<String> = ["from", "for_each"]
        .iter()
        .filter_map(|k| step.body.get(*k)?.as_str().map(str::to_string))
        .collect();
    if let Some(sql) = step.body.get("sql").and_then(Value::as_str) {
        for word in sql.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if produced.iter().any(|p| p == word) && !out.iter().any(|o| o == word) {
                out.push(word.to_string());
            }
        }
    }
    out
}

/// Nodes and edges of the steps, each node with the rows of its step in the
/// last run: the n-th step of a kind matches the n-th journal line of it.
pub fn step_graph(
    steps: &[DocStep],
    last: &[IngestStepView],
) -> (Vec<GraphNode>, Vec<(String, String)>) {
    let produced: Vec<String> = steps
        .iter()
        .filter_map(|s| s.body.get("as")?.as_str().map(str::to_string))
        .collect();
    let mut seen: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let n = seen.entry(s.kind.as_str()).or_default();
        let line = last.iter().filter(|l| l.step == s.kind).nth(*n);
        *n += 1;
        let name = s.body.get("as").and_then(Value::as_str).unwrap_or("");
        let detail = match line {
            Some(l) if l.port == 1 => t!("pipe-step-failed").to_string(),
            Some(l) => {
                let rows = l.manifest.get("rows").and_then(Value::as_u64).unwrap_or(0);
                let rows = t!("pipe-rows", n : rows).to_string();
                if name.is_empty() {
                    rows
                } else {
                    format!("{name}, {rows}")
                }
            }
            None => name.to_string(),
        };
        let id = node_id(i, &s.kind);
        for input in inputs(s, &produced) {
            // The last step before this one that made the table.
            if let Some(j) = (0..i)
                .rev()
                .find(|j| steps[*j].body.get("as") == Some(&Value::String(input.clone())))
            {
                edges.push((node_id(j, &steps[j].kind), id.clone()));
            }
        }
        nodes.push(GraphNode {
            id,
            detail,
            warn: line.is_some_and(|l| l.port == 1),
            icon: super::graph::step_icon(&s.kind),
        });
    }
    (nodes, edges)
}

/// The value at `path` in a step body, or `Err` when a list stands on the way
/// (such a field is edited in the text) or its parent map is absent.
fn lookup<'a>(body: &'a Value, path: &[String]) -> Result<Option<&'a Value>, ()> {
    let mut at = body;
    for (i, part) in path.iter().enumerate() {
        match at {
            Value::Object(m) => match m.get(part) {
                Some(v) => at = v,
                None if i + 1 == path.len() => return Ok(None),
                None => return Err(()),
            },
            _ => return Err(()),
        }
    }
    if at.is_array() && path.len() > 1 {
        return Err(());
    }
    Ok(Some(at))
}

/// The form of one step: one row per field of its kind, from the schema.
/// `on_set` gets the field's path in the body and its new value.
#[component]
pub fn StepForm(
    kind: String,
    body: Value,
    read_only: bool,
    on_set: EventHandler<(Vec<String>, Value)>,
) -> Element {
    let all = use_hook(step_fields);
    let fields: Vec<Field> = all
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, f)| f.clone())
        .unwrap_or_default();
    rsx! {
        div { class: "space-y-4", "data-testid": "pipe-step-form",
            for f in fields {
                if let Ok(current) = lookup(&body, &f.path) {
                    StepField {
                        key: "{f.label_key(&kind)}",
                        label: f.label_key(&kind),
                        field: f.clone(),
                        current: current.cloned(),
                        read_only,
                        on_set,
                    }
                }
            }
        }
    }
}

/// A number typed in a field, or none when it does not read as one.
fn number(text: &str, integer: bool) -> Option<Value> {
    if integer {
        return text.parse::<i64>().ok().map(Value::from);
    }
    text.parse::<f64>()
        .ok()
        .and_then(serde_json::Number::from_f64)
        .map(Value::Number)
}

#[component]
fn StepField(
    label: String,
    field: Field,
    current: Option<Value>,
    read_only: bool,
    on_set: EventHandler<(Vec<String>, Value)>,
) -> Element {
    let path = field.path.clone();
    let send = move |v: Value| on_set.call((path.clone(), v));
    let text = match &current {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    let help = format!("{label}-help");
    let id = format!("pipe-field-{}", field.path.join("-"));
    let input = match &field.shape {
        Shape::Bool => {
            let on = current.as_ref().and_then(Value::as_bool).unwrap_or(false);
            rsx! {
                input {
                    id: "{id}",
                    r#type: "checkbox",
                    checked: on,
                    disabled: read_only,
                    onchange: move |e| send(Value::Bool(e.checked())),
                }
            }
        }
        Shape::Choice(options) => {
            let options = options.clone();
            rsx! {
                select {
                    id: "{id}",
                    class: INPUT,
                    disabled: read_only,
                    value: "{text}",
                    onchange: move |e| send(Value::String(e.value())),
                    if current.is_none() {
                        option { value: "", "" }
                    }
                    for o in options {
                        option { key: "{o}", value: "{o}", "{o}" }
                    }
                }
            }
        }
        Shape::Integer | Shape::Number => {
            let integer = field.shape == Shape::Integer;
            let mut send = send.clone();
            rsx! {
                input {
                    id: "{id}",
                    class: INPUT,
                    r#type: "number",
                    step: if integer { "1" } else { "any" },
                    disabled: read_only,
                    value: "{text}",
                    onchange: move |e| number(&e.value(), integer).into_iter().for_each(&mut send),
                }
            }
        }
        Shape::Text if text.contains('\n') => rsx! {
            textarea {
                id: "{id}",
                class: "{INPUT} min-h-32 font-mono text-xs",
                spellcheck: "false",
                disabled: read_only,
                value: "{text}",
                onchange: move |e| send(Value::String(e.value())),
            }
        },
        Shape::Text => rsx! {
            input {
                id: "{id}",
                class: INPUT,
                disabled: read_only,
                value: "{text}",
                onchange: move |e| send(Value::String(e.value())),
            }
        },
        Shape::Other => rsx! {
            p {
                class: "truncate font-mono text-xs text-slate",
                title: "{text}",
                "{text}"
            }
            p { class: FIELD_HELP, {t!("pipe-step-in-code")} }
        },
    };
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "{id}",
                {t!(& label)}
                if field.required {
                    span { class: "text-alarm", " *" }
                }
            }
            {input}
            p { class: "{FIELD_HELP} mt-1", {t!(& help)} }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_linked_by_the_tables_they_make() {
        let doc = "steps:\n  - connector: {name: erp, as: raw}\n  - read: {from: raw, format: csv, as: orders}\n  - sql: {as: clean, sql: \"SELECT * FROM orders\"}\n  - write: {from: clean}\n";
        let steps = doc_steps(doc);
        assert_eq!(steps.len(), 4);
        assert_eq!(step_index("3. SQL"), Some(2));
        assert_eq!(step_index("0. x"), None);
        let produced = vec!["raw".to_string(), "orders".into(), "clean".into()];
        assert_eq!(inputs(&steps[2], &produced), ["orders"]);
        assert_eq!(inputs(&steps[3], &produced), ["clean"]);
        let body = serde_json::json!({"objects": [{"key": "id"}], "table": {"name": "t"}});
        assert_eq!(
            lookup(&body, &["table".into(), "name".into()]),
            Ok(Some(&Value::from("t")))
        );
        assert_eq!(lookup(&body, &["table".into(), "mode".into()]), Ok(None));
        assert_eq!(lookup(&body, &["objects".into(), "key".into()]), Err(()));
        assert_eq!(lookup(&body, &["other".into(), "key".into()]), Err(()));
    }
}
