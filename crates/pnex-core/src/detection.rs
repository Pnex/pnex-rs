//! Detection rules (detection-rules.md D1453–D1462): a manifest whose `spec.rule` is a Sigma
//! rule, word for word. What the rule itself may say is read by `pnex-detect`, on the server
//! and in an outpost.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::{key_from, Manifest, API_VERSION};
use crate::provenance::Provenance;

pub const KIND: &str = "DetectionRule";
/// The largest rule published, a list of drivers by hash, takes 300 KB.
pub const DOCUMENT_MAX_BYTES: usize = 512 * 1024;
pub const VALUES_MAX: usize = 1000;
pub const VALUE_MAX_CHARS: usize = 1024;
/// An event the server tries rules on: theirs take a few KB.
pub const EVENT_MAX_BYTES: usize = 256 * 1024;
/// The name of a field a rule reads.
pub const FIELD_MAX_BYTES: usize = 256;

pub type DetectionDoc = Manifest<DetectionSpec>;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectionSpec {
    #[serde(default)]
    pub enabled: bool,
    /// What each `%name%` of a template stands for.
    #[serde(default)]
    pub values: BTreeMap<String, Vec<String>>,
    /// The Sigma rule as its author wrote it.
    pub rule: String,
}

/// How serious a match is, in the words of Sigma.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum DetectionLevel {
    /// Also what a rule without a level has.
    #[default]
    Informational,
    Low,
    Medium,
    High,
    Critical,
}

impl DetectionLevel {
    pub const ALL: [Self; 5] = [
        Self::Critical,
        Self::High,
        Self::Medium,
        Self::Low,
        Self::Informational,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Informational => "informational",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.as_str() == s)
    }
}

/// A detection rule of the org.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionRule {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    /// `metadata.name`, fixed after creation.
    pub key: String,
    /// Title of the Sigma rule.
    pub name: String,
    pub enabled: bool,
    pub level: DetectionLevel,
    /// Who wrote the Sigma rule: named wherever it matches, as its licence asks.
    pub author: String,
    /// The events it reads: product, category, service.
    pub source: String,
    /// Its tags, `attack.t1070.001` among them.
    pub tags: Vec<String>,
    pub current_version_number: i32,
    /// The YAML document as written.
    pub document: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionRuleVersion {
    pub version_number: i32,
    pub document: String,
    pub provenance: Provenance,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateDetectionRule {
    /// The manifest, or a Sigma rule alone: the server then wraps it, not enabled.
    pub document: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateDetectionRule {
    /// The version the document was written on.
    pub expected_version_number: i32,
    pub document: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionTest {
    pub document: String,
    /// One event, as the source writes it. It is not kept.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub event: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionTestResult {
    pub matched: bool,
    /// What made the rule match.
    pub fields: Vec<DetectionMatch>,
    /// Fields the rule reads and the event does not carry: a wrong name never matches.
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionMatch {
    pub field: String,
    /// The value of the event, as JSON text when it is not a text.
    pub value: String,
}

/// How a stream names its fields, when it follows a naming the engine knows.
pub const NAMINGS: [&str; 4] = ["ecs_windows", "ecs_linux", "sysmon", "fibratus_windows"];
const SOURCE_FIELDS_MAX: usize = 500;
const SOURCE_TEXT_MAX: usize = 200;

/// What a stream carries, in the words of Sigma (D1472): the rules that are on and ask for
/// nothing else run on it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DetectionSource {
    /// As `windows`. Left out, the rules of every product run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    /// As `process_creation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// As `security`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// `ecs_windows`, `ecs_linux`, `sysmon` or `fibratus_windows`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub naming: Option<String>,
    /// Field of the rules to field of the events, for the names `naming` does not give.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
}

impl DetectionSource {
    /// The first field that is wrong.
    pub fn violation(&self) -> Option<&'static str> {
        let wrong = |s: &str| s.trim().is_empty() || s.len() > SOURCE_TEXT_MAX || s.contains('\0');
        let bad = |s: &Option<String>| s.as_deref().is_some_and(wrong);
        if bad(&self.product) {
            return Some("product");
        }
        if bad(&self.category) {
            return Some("category");
        }
        if bad(&self.service) {
            return Some("service");
        }
        if self
            .naming
            .as_deref()
            .is_some_and(|n| !NAMINGS.contains(&n))
        {
            return Some("naming");
        }
        let fields = &self.fields;
        (fields.len() > SOURCE_FIELDS_MAX || fields.iter().any(|(a, b)| wrong(a) || wrong(b)))
            .then_some("fields")
    }
}

/// The rules of the org on one stream, and the Table of what they find.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct StreamDetection {
    #[serde(default)]
    pub source: DetectionSource,
    /// Name of the Table that receives the findings.
    pub table: String,
}

/// What one rule found in one step for one entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionFinding {
    /// Id of the rule.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub rule: String,
    pub version: i32,
    /// In the order of `by`; a part the events did not carry is empty.
    pub entity: Vec<String>,
    /// Events that matched.
    pub count: i64,
}

/// A rule to run: its version and its whole document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunningRule {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub version: i32,
    pub document: String,
}

/// A problem of a document: where, a machine code, and the words of the Sigma reader.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionViolation {
    pub path: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl DetectionViolation {
    pub fn new(path: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            code: code.into(),
            message: None,
        }
    }

    pub fn rule(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            ..Self::new("spec.rule", code)
        }
    }
}

/// Reads the document around the rule; of the rule, only that it is YAML.
pub fn parse(yaml: &str) -> Result<DetectionDoc, Vec<DetectionViolation>> {
    if yaml.len() > DOCUMENT_MAX_BYTES {
        let code = format!("max_bytes:{DOCUMENT_MAX_BYTES}");
        return Err(vec![DetectionViolation::new("document", code)]);
    }
    let doc: DetectionDoc = serde_saphyr::from_str(yaml).map_err(|e| {
        vec![DetectionViolation {
            message: Some(e.to_string()),
            ..DetectionViolation::new("document", "yaml")
        }]
    })?;
    let mut out: Vec<_> = doc
        .envelope_violations(KIND)
        .into_iter()
        .map(|(path, code)| DetectionViolation::new(path, code))
        .collect();
    for (name, values) in &doc.spec.values {
        let long = |v: &String| v.is_empty() || v.chars().count() > VALUE_MAX_CHARS;
        if values.len() > VALUES_MAX || values.iter().any(long) {
            let path = format!("spec.values.{name}");
            out.push(DetectionViolation::new(path, "invalid"));
        }
    }
    // The reader of rules takes minutes on a text nested without end; this one refuses it.
    if let Err(e) = serde_saphyr::from_str::<serde::de::IgnoredAny>(&doc.spec.rule) {
        out.push(DetectionViolation::rule("sigma", e.to_string()));
    }
    if out.is_empty() {
        Ok(doc)
    } else {
        Err(out)
    }
}

/// The manifest of a Sigma rule alone, not enabled; `None` when the text is not one.
pub fn wrap(text: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Head {
        title: String,
        #[serde(rename = "logsource")]
        _logsource: BTreeMap<String, Value>,
    }
    if text.len() > DOCUMENT_MAX_BYTES {
        return None;
    }
    let head: Head = serde_saphyr::from_str(text).ok()?;
    let key = key_from(&head.title, "rule");
    // `|2`: the block starts two columns further, whatever its first line is.
    let mut out = format!(
        "apiVersion: {API_VERSION}\nkind: {KIND}\nmetadata: {{ name: {key} }}\n\
         spec:\n  enabled: false\n  rule: |2\n"
    );
    for line in text.trim_end().lines() {
        if !line.trim().is_empty() {
            out.push_str("    ");
            out.push_str(line.trim_end());
        }
        out.push('\n');
    }
    Some(out)
}

/// The same text with the rule on or off; `None` when `spec` is not written line by line.
pub fn with_enabled(text: &str, on: bool) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let spec = lines.iter().position(|l| l.trim_end() == "spec:")?;
    let indent = |l: &str| l.len() - l.trim_start().len();
    let first = lines[spec + 1..]
        .iter()
        .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))?;
    let pad = " ".repeat(indent(first));
    let start = format!("{pad}enabled:");
    let line = format!("{start} {on}");
    match lines[spec + 1..].iter().position(|l| l.starts_with(&start)) {
        Some(at) => {
            let old = &lines[spec + 1 + at];
            let comment = old.find(" #").map(|c| old[c..].to_string());
            lines[spec + 1 + at] = line + &comment.unwrap_or_default();
        }
        None => lines.insert(spec + 1, line),
    }
    let out = lines.join("\n") + "\n";
    // Whatever the text looks like, only the switch may have changed.
    let (old, new) = (parse(text).ok()?, parse(&out).ok()?);
    let mut wanted = old.clone();
    wanted.spec.enabled = on;
    (new == wanted).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGMA: &str = "# header\ntitle: Security log cleared\nlogsource:\n    product: windows\n\ndetection:\n    s:\n        EventID: 1102\n    condition: s\n";

    #[test]
    fn a_sigma_rule_alone_is_wrapped_word_for_word() {
        let doc = parse(&wrap(SIGMA).unwrap()).unwrap();
        assert_eq!(doc.metadata.name, "security_log_cleared");
        assert!(!doc.spec.enabled);
        assert_eq!(doc.spec.rule, SIGMA);
        // Its first line may be indented.
        let odd = format!("  # note\n{SIGMA}");
        assert_eq!(parse(&wrap(&odd).unwrap()).unwrap().spec.rule, odd);
        // A manifest, or anything else, is not a Sigma rule.
        assert_eq!(wrap(&wrap(SIGMA).unwrap()), None);
        assert_eq!(wrap("title: x"), None);
    }

    #[test]
    fn the_switch_changes_one_line() {
        let off = wrap(SIGMA).unwrap();
        let on = with_enabled(&off, true).unwrap();
        assert_eq!(on, off.replace("enabled: false", "enabled: true"));
        let bare = off.replace("  enabled: false\n", "");
        assert!(
            parse(&with_enabled(&bare, true).unwrap())
                .unwrap()
                .spec
                .enabled
        );
        let noted = off.replace("enabled: false", "enabled: false # wait");
        assert!(with_enabled(&noted, true)
            .unwrap()
            .contains("enabled: true # wait"));
        // The word inside the rule is not the switch.
        let inside = off.replace("EventID: 1102", "enabled: false");
        let on = with_enabled(&inside, true).unwrap();
        assert!(on.contains("            enabled: false"), "{on}");
    }

    #[test]
    fn a_document_is_checked_around_its_rule() {
        let text = wrap(SIGMA).unwrap();
        let code = |t: &str| parse(t).unwrap_err()[0].code.clone();
        assert_eq!(
            code(&text.replace("kind: DetectionRule", "kind: Rule")),
            "expected:DetectionRule"
        );
        assert_eq!(code(&text.replace("enabled: false", "unknown: 1")), "yaml");
        assert_eq!(
            code(&"x".repeat(DOCUMENT_MAX_BYTES + 1)),
            "max_bytes:524288"
        );
        assert_eq!(
            code(&text.replace("enabled: false", "values: { a: [''] }")),
            "invalid"
        );
    }
}
