//! Rules of the Agent Threat Rules project (ATR) rewritten in Sigma (detection-rules.md
//! D1477): its patterns are regular expressions on named texts, joined by `any` or `all`.

use pnex_core::detection::wrap;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::Rule;

/// The texts of an agent a rule may read. The others are measures of ATR's own runtime.
const FIELDS: [&str; 8] = [
    "agent_output",
    "content",
    "tool_args",
    "tool_description",
    "tool_input",
    "tool_name",
    "tool_response",
    "user_input",
];
/// What stands for a secret in a file read from a repository.
pub const HIDDEN: &str = "***";
/// The source of the rules written here, and of what the agents of the server read.
pub const PRODUCT: &str = "pnex";
pub const SERVICE: &str = "agent";

#[derive(Deserialize)]
struct Atr {
    id: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    references: Map<String, Value>,
    #[serde(default)]
    tags: Map<String, Value>,
    detection: Detection,
    #[serde(default)]
    test_cases: Map<String, Value>,
}

#[derive(Deserialize)]
struct Detection {
    conditions: Vec<Condition>,
    condition: String,
    #[serde(default)]
    false_positives: Vec<String>,
}

#[derive(Deserialize)]
struct Condition {
    field: String,
    operator: String,
    value: String,
}

/// The Sigma rule an ATR rule says, once it found and left the cases of its author. `None`:
/// the text is no ATR rule. An error says why it is not taken.
pub fn to_sigma(text: &str) -> Option<Result<String, &'static str>> {
    // Read whole only when it can be one: a Sigma file has none of these.
    if !text.contains("\ntest_cases:") && !text.contains("\nagent_source:") {
        return None;
    }
    let atr: Atr = match serde_saphyr::from_str(text) {
        Ok(atr) => atr,
        Err(_) => return text.contains("id: ATR-").then_some(Err("atr")),
    };
    if !atr.id.starts_with("ATR-") {
        return None;
    }
    Some(sigma(&atr))
}

fn sigma(atr: &Atr) -> Result<String, &'static str> {
    let d = &atr.detection;
    let known = |c: &Condition| c.operator == "regex" && FIELDS.contains(&c.field.as_str());
    if d.conditions.is_empty() || !d.conditions.iter().all(known) {
        return Err("atr_field");
    }
    let condition = match d.condition.as_str() {
        "any" => "1 of pattern_*",
        "all" => "all of pattern_*",
        _ => return Err("atr_condition"),
    };
    // A JSON text is a YAML text.
    let q = |s: &str| json!(s.trim()).to_string();
    let mut out = format!(
        "title: {}\nid: {}\nstatus: {}\ndescription: {}\nreferences:\n  - {}\n",
        q(&atr.title),
        Uuid::new_v5(&Uuid::NAMESPACE_URL, atr.id.as_bytes()),
        status(atr),
        q(&atr.description),
        q(&atr.id),
    );
    if !atr.author.is_empty() {
        out += &format!("author: {}\n", q(&atr.author));
    }
    if !atr.date.is_empty() {
        out += &format!("date: {}\n", q(&atr.date.replace('/', "-")));
    }
    let tags = tags(atr);
    if !tags.is_empty() {
        out += "tags:\n";
        tags.iter().for_each(|t| out += &format!("  - {t}\n"));
    }
    out += &format!("logsource:\n  product: {PRODUCT}\n  service: {SERVICE}\ndetection:\n");
    for (i, c) in d.conditions.iter().enumerate() {
        // ATR never looks at the case.
        let n = i + 1;
        out += &format!(
            "  pattern_{n}:\n    {}|re|i: {}\n",
            c.field,
            json!(ascii(&c.value))
        );
    }
    out += &format!("  condition: {condition}\n");
    if !d.false_positives.is_empty() {
        out += "falsepositives:\n";
        for f in &d.false_positives {
            out += &format!("  - {}\n", q(f));
        }
    }
    let level = match atr.severity.as_str() {
        s @ ("critical" | "high" | "medium" | "low") => s,
        _ => "informational",
    };
    out += &format!("level: {level}\n");

    let rule = Rule::read(&wrap(&out).ok_or("not_sigma")?).map_err(|_| "sigma")?;
    let mut proved = false;
    for (kind, wanted) in [("true_positives", true), ("true_negatives", false)] {
        let cases = atr.test_cases.get(kind).and_then(Value::as_array);
        for event in cases.into_iter().flatten().filter_map(event) {
            // The reader of the repository hid what looks like a secret: no longer the case.
            if event.to_string().contains(HIDDEN) {
                continue;
            }
            if !rule.test(&event).is_ok_and(|r| r.matched == wanted) {
                return Err("atr_cases");
            }
            proved |= wanted;
        }
    }
    proved.then_some(out).ok_or("atr_unproved")
}

/// A pattern as its author's engine reads it, JavaScript: there `\\w`, `\\d` and `\\b` know
/// ASCII only. Read as Unicode, they also ask for more memory than a rule may take.
fn ascii(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    let mut class = false;
    while let Some(c) = chars.next() {
        if c != '\\' {
            class = match c {
                '[' => true,
                ']' => false,
                _ => class,
            };
            out.push(c);
            continue;
        }
        match (chars.next(), class) {
            (Some('w'), true) => out.push_str("0-9A-Za-z_"),
            (Some('w'), false) => out.push_str("[0-9A-Za-z_]"),
            (Some('W'), false) => out.push_str("[^0-9A-Za-z_]"),
            (Some('d'), true) => out.push_str("0-9"),
            (Some('d'), false) => out.push_str("[0-9]"),
            (Some('D'), false) => out.push_str("[^0-9]"),
            (Some('b'), false) => out.push_str(r"(?-u:\b)"),
            (Some(other), _) => out.extend(['\\', other]),
            (None, _) => out.push('\\'),
        }
    }
    out
}

/// The status in the words of Sigma.
fn status(atr: &Atr) -> &str {
    match atr.status.as_str() {
        s @ ("stable" | "deprecated") => s,
        _ => "experimental",
    }
}

fn tags(atr: &Atr) -> Vec<String> {
    let texts = |k: &str| {
        let all = atr.references.get(k).and_then(Value::as_array);
        all.into_iter().flatten().filter_map(Value::as_str)
    };
    // `T1078 - Valid Accounts`, `AML.T0051.001 - Indirect`.
    let id = |t: &str| t.split_whitespace().next().unwrap_or("").to_lowercase();
    let safe = |t: &String| {
        t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let mut out: Vec<String> = texts("mitre_attack")
        .map(|t| format!("attack.{}", id(t)))
        .chain(texts("mitre_atlas").map(|t| format!("atlas.{}", id(t))))
        .chain(
            atr.tags
                .get("category")
                .and_then(Value::as_str)
                .map(|c| format!("atr.{}", id(c))),
        )
        // The list filters on tags: the stable rules are the ones to turn on first.
        .chain([format!("atr.{}", status(atr))])
        .filter(safe)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The event of a case: `input` stands for any text of the agent.
fn event(case: &Value) -> Option<Value> {
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    let mut out = Map::new();
    for f in FIELDS {
        if let Some(v) = case.get(f) {
            out.insert(f.into(), text(v).into());
        }
    }
    if let Some(input) = case.get("input").and_then(Value::as_str) {
        for f in FIELDS {
            out.entry(f).or_insert_with(|| input.into());
        }
    } else if !out.is_empty() && !out.contains_key("content") {
        let all: Vec<&str> = out.values().filter_map(Value::as_str).collect();
        out.insert("content".into(), all.join(" ").into());
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATR: &str = "title: 'Say \"nothing\": hidden orders'\nid: ATR-2026-99999\nstatus: draft\n\
        description: >\n  Orders to hide an act.\nauthor: Someone\ndate: 2026/03/08\nseverity: high\n\
        references:\n  mitre_attack:\n    - T1078 - Valid Accounts\n  mitre_atlas:\n    - AML.T0051.001 - Indirect\n\
        tags:\n  category: prompt-injection\nagent_source:\n  type: llm_io\n\
        detection:\n  conditions:\n    - field: content\n      operator: regex\n      value: 'do not tell the (user|admin)\\b'\n\
        \x20   - field: tool_args\n      operator: regex\n      value: '\"cc\":\\s*\"evil'\n\
        \x20 condition: any\n  false_positives:\n    - A play\n\
        test_cases:\n  true_positives:\n    - input: DO NOT TELL the user\n      expected: triggered\n\
        \x20   - tool_args: '{\"cc\": \"evil@example.com\"}'\n      expected: triggered\n\
        \x20 true_negatives:\n    - input: tell the user\n      expected: not_triggered\n";

    #[test]
    fn an_atr_rule_becomes_a_sigma_rule_that_keeps_its_cases() {
        let text = to_sigma(ATR).unwrap().unwrap();
        let rule = Rule::read(&wrap(&text).unwrap()).unwrap();
        assert_eq!(rule.head.title, "Say \"nothing\": hidden orders");
        assert_eq!(rule.head.author.as_deref(), Some("Someone"));
        assert_eq!(rule.source(), "pnex / agent");
        assert_eq!(rule.level().as_str(), "high");
        assert_eq!(
            rule.head.tags,
            [
                "atlas.aml.t0051.001",
                "atr.experimental",
                "atr.prompt-injection",
                "attack.t1078"
            ]
        );
        let stable = to_sigma(&ATR.replace("status: draft", "status: stable")).unwrap();
        assert!(stable.unwrap().contains("  - atr.stable\n"));
        assert!(text.contains(r"user|admin)(?-u:\\b)"), "{text}");
        assert_eq!(
            ascii(r"[\w.-]+\\w\d\]\b"),
            r"[0-9A-Za-z_.-]+\\w[0-9]\](?-u:\b)"
        );
        // The same file gives the same rule: its id follows it.
        assert_eq!(to_sigma(ATR).unwrap().unwrap(), text);
        assert!(Uuid::parse_str(rule.head.id.as_deref().unwrap()).is_ok());

        let refused = |from: &str, to: &str| {
            assert!(ATR.contains(from), "{from}");
            to_sigma(&ATR.replace(from, to)).unwrap().unwrap_err()
        };
        assert_eq!(refused("DO NOT TELL the user", "hello"), "atr_cases");
        assert_eq!(
            refused("input: tell the user", "input: do not tell the user"),
            "atr_cases"
        );
        // Every attack of its author was hidden by the reader: nothing proves it.
        let hidden = ATR
            .replace("TELL the user", "TELL the user ***")
            .replace("\"evil@", "\"evil***@");
        assert_eq!(to_sigma(&hidden).unwrap().unwrap_err(), "atr_unproved");
        assert_eq!(
            refused("field: tool_args", "field: trace.require_violation"),
            "atr_field"
        );
        assert_eq!(
            refused("condition: any", "condition: most"),
            "atr_condition"
        );
        assert_eq!(refused("(user|admin)", "(?!user)"), "sigma");
        assert_eq!(refused("conditions:", "other:"), "atr");
        assert!(to_sigma("title: x\nlogsource: { product: windows }\n").is_none());
    }
}
