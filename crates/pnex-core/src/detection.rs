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

/// Exceptions of one rule: the engine takes 64 filters.
pub const EXCEPTIONS_MAX: usize = 50;
const REASON_MAX_CHARS: usize = 1024;
/// Test cases one rule may hold.
pub const TESTS_MAX: usize = 20;
const TEST_NAME_MAX_CHARS: usize = 200;

/// An event the rule must find, or must not: each save plays it (D1476).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectionTestCase {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Whether the rule finds it, its exceptions included.
    pub matches: bool,
    pub event: Value,
}

/// Events the org expects: the rule leaves them out (D1475).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectionException {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Its last day (UTC), as `2027-03-20`. Without one, `reason` is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// The `filter` section of a Sigma filter, without `rules`: the events its `condition`
    /// refuses are left out.
    pub filter: BTreeMap<String, Value>,
}

impl DetectionException {
    /// Whether it still holds on a day; on no day, it does.
    pub fn holds(&self, today: &str) -> bool {
        self.until.as_deref().is_none_or(|last| today <= last)
    }

    fn violation(&self) -> Option<(&'static str, &'static str)> {
        let date = |d: &str| d.len() == 10 && d.parse::<chrono::NaiveDate>().is_ok();
        if self.until.as_deref().is_some_and(|d| !date(d)) {
            return Some(("until", "invalid"));
        }
        if self.until.is_none() && self.reason.trim().is_empty() {
            return Some(("reason", "required"));
        }
        if self.reason.chars().count() > REASON_MAX_CHARS {
            return Some(("reason", "invalid"));
        }
        // It is about the rule that holds it, and no other.
        self.filter
            .contains_key("rules")
            .then_some(("filter.rules", "invalid"))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectionSpec {
    #[serde(default)]
    pub enabled: bool,
    /// What each `%name%` of a template stands for.
    #[serde(default)]
    pub values: BTreeMap<String, Vec<String>>,
    /// They stay when the source of the rule changes its text.
    #[serde(default)]
    pub exceptions: Vec<DetectionException>,
    /// Events that prove the rule and its exceptions; they stay with the exceptions.
    #[serde(default)]
    pub tests: Vec<DetectionTestCase>,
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
    /// Absent: the org wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<DetectionUpstream>,
}

/// The repository a rule came from, and where the rule of the org stands beside it (D1471).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionUpstream {
    pub repository: String,
    /// The tag or the branch last read.
    pub version: String,
    pub path: String,
    /// The org changed the text it took.
    pub modified: bool,
    /// The Sigma rule as the source has it now, when the org has not taken it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer: Option<String>,
    /// The source no longer has the rule.
    pub gone: bool,
}

/// `POST /detection-rules/enable`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SwitchDetectionRules {
    /// Turn the rules on, or off.
    pub enabled: bool,
    /// How many rules the list shows with these filters: another number is refused.
    #[cfg_attr(feature = "openapi", schema(format = Int64))]
    pub expected_count: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SwitchedDetectionRules {
    #[cfg_attr(feature = "openapi", schema(format = Int64))]
    pub changed: i64,
    /// The rules left as they were, such as a template without its values.
    #[cfg_attr(feature = "openapi", schema(format = Int64))]
    pub refused: i64,
    /// The first of them, by title.
    pub problems: Vec<DetectionSwitchProblem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionSwitchProblem {
    pub key: String,
    pub name: String,
    pub violations: Vec<DetectionViolation>,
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

/// Rejected findings an exception must cite, and the people who rejected them (D1466).
pub const REJECTIONS_MIN: usize = 3;
pub const REJECTERS_MIN: usize = 2;
/// Findings one proposal may cite.
pub const REJECTIONS_MAX: usize = 100;

/// An exception a machine proposes, with the rejected findings that ask for it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ProposeDetectionException {
    /// `reason`, `until` (`2027-03-20`) and `filter`, as in `spec.exceptions`.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub exception: DetectionException,
    /// Ids of rejected proposals of findings of this rule: 3 at least, from 2 people.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub rejected: Vec<uuid::Uuid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProposedDetectionException {
    /// Absent when the same exception already waits for a person.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub proposal_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionTestResult {
    pub matched: bool,
    /// The rule matches, and one of its exceptions leaves the event out.
    #[serde(default)]
    pub excepted: bool,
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

/// How well the rules of an org watch one ATT&CK technique (D1470).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum CoverageState {
    /// No rule known.
    None,
    /// Rules in the catalogue, none on.
    Available,
    /// A rule is on, but no live stream gives it what it reads.
    Blind,
    /// A rule is on, and a stream sent it every field it reads in the last 24 hours.
    Covered,
}

/// A tactic of ATT&CK, as the pack `detection` brings it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CoverageTactic {
    /// `TA0005`.
    pub id: String,
    pub name: String,
}

/// A technique and the rules that name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CoverageTechnique {
    /// `T1059.001`.
    pub id: String,
    pub name: String,
    /// Its object.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub object_id: String,
    /// Ids of its tactics.
    pub tactics: Vec<String>,
    /// Ids ATT&CK withdrew for it: a rule may still name it by one of them.
    pub former_ids: Vec<String>,
    pub state: CoverageState,
    /// Rules that name it and are on.
    pub rules_on: u32,
    /// Rules that name it and are off.
    pub rules_off: u32,
}

/// The ATT&CK techniques and what watches them. Without the pack `detection`, both lists are
/// empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetectionCoverage {
    pub tactics: Vec<CoverageTactic>,
    pub techniques: Vec<CoverageTechnique>,
    /// Technique ids the rules name and ATT&CK does not know.
    pub unknown: Vec<String>,
}

/// The ATT&CK technique a tag names, as `T1059.001`: `attack.t1059.001` names one,
/// `attack.ta0002` or `attack.execution` none.
pub fn attack_technique(tag: &str) -> Option<String> {
    let id = tag.trim().strip_prefix("attack.t")?;
    let (main, sub) = id.split_once('.').unwrap_or((id, ""));
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(main, 4) || !(sub.is_empty() || digits(sub, 3)) {
        return None;
    }
    Some(format!("T{id}"))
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
    #[serde(default)]
    pub cases: DetectionCases,
}

/// What a finding becomes besides its row in the Table (D1458): a person decides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DetectionCases {
    /// A rule of this level or above proposes an event in a case. Left out: `high`; `null`:
    /// never.
    #[serde(default = "DetectionCases::from_high")]
    pub from: Option<DetectionLevel>,
    /// Type of the object an entity names; empty when it names none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub object_type: String,
    /// Its unique property that holds the entity, or `external:<system>`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// The part of the entity that names the object; empty for the first.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

impl Default for DetectionCases {
    fn default() -> Self {
        Self {
            from: Self::from_high(),
            object_type: String::new(),
            key: String::new(),
            by: String::new(),
        }
    }
}

impl DetectionCases {
    fn from_high() -> Option<DetectionLevel> {
        Some(DetectionLevel::High)
    }

    /// The first field that is wrong, on a stream whose entities have these parts.
    pub fn violation(&self, by: &[String]) -> Option<&'static str> {
        let long = |s: &str| s.len() > SOURCE_TEXT_MAX || s.contains('\0');
        if long(&self.object_type) || self.object_type.is_empty() != self.key.is_empty() {
            return Some("object_type");
        }
        if long(&self.key) {
            return Some("key");
        }
        (!self.by.is_empty() && !by.contains(&self.by)).then_some("by")
    }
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
    if doc.spec.exceptions.len() > EXCEPTIONS_MAX {
        let code = format!("max_items:{EXCEPTIONS_MAX}");
        out.push(DetectionViolation::new("spec.exceptions", code));
    }
    if doc.spec.tests.len() > TESTS_MAX {
        let code = format!("max_items:{TESTS_MAX}");
        out.push(DetectionViolation::new("spec.tests", code));
    }
    for (i, t) in doc.spec.tests.iter().enumerate() {
        if !t.event.is_object() || t.event.to_string().len() > EVENT_MAX_BYTES {
            out.push(DetectionViolation::new(
                format!("spec.tests[{i}].event"),
                "invalid",
            ));
        }
        if t.name.chars().count() > TEST_NAME_MAX_CHARS {
            out.push(DetectionViolation::new(
                format!("spec.tests[{i}].name"),
                "invalid",
            ));
        }
    }
    for (i, e) in doc.spec.exceptions.iter().enumerate() {
        if let Some((field, code)) = e.violation() {
            let path = format!("spec.exceptions[{i}].{field}");
            out.push(DetectionViolation::new(path, code));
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
        // A rule says what it reads, a chain which rules it links.
        #[serde(rename = "logsource", alias = "correlation")]
        _reads: BTreeMap<String, Value>,
    }
    if text.len() > DOCUMENT_MAX_BYTES {
        return None;
    }
    let head: Head = serde_saphyr::from_str(text).ok()?;
    let key = key_from(&head.title, "rule");
    let spec = DetectionSpec {
        rule: text.to_string(),
        ..Default::default()
    };
    Some(manifest(&key, &spec))
}

/// The manifest of a Sigma rule, its text word for word.
pub fn manifest(key: &str, spec: &DetectionSpec) -> String {
    let mut out = format!(
        "apiVersion: {API_VERSION}\nkind: {KIND}\nmetadata: {{ name: {key} }}\n\
         spec:\n  enabled: {}\n",
        spec.enabled
    );
    if !spec.values.is_empty() {
        // JSON is YAML, whatever the values hold.
        out.push_str(&format!("  values: {}\n", serde_json::json!(spec.values)));
    }
    if !spec.exceptions.is_empty() {
        out.push_str("  exceptions:\n");
        out.extend(spec.exceptions.iter().map(item));
    }
    if !spec.tests.is_empty() {
        out.push_str("  tests:\n");
        out.extend(spec.tests.iter().map(test_item));
    }
    // `|2`: the block starts two columns further, whatever its first line is.
    out.push_str("  rule: |2\n");
    for line in spec.rule.trim_end().lines() {
        if !line.trim().is_empty() {
            out.push_str("    ");
            out.push_str(line.trim_end());
        }
        out.push('\n');
    }
    out
}

/// An exception as an entry of `spec.exceptions`, one field per line.
fn item(e: &DetectionException) -> String {
    let mut out = format!("    - reason: {}\n", serde_json::json!(e.reason));
    if let Some(until) = &e.until {
        out.push_str(&format!("      until: {until}\n"));
    }
    out.push_str("      filter:\n");
    for (name, value) in &e.filter {
        out.push_str(&format!("        {}: {value}\n", serde_json::json!(name)));
    }
    out
}

/// A test case as an entry of `spec.tests`; JSON is YAML, whatever the event holds.
fn test_item(t: &DetectionTestCase) -> String {
    let mut out = format!("    - matches: {}\n", t.matches);
    if !t.name.is_empty() {
        out.push_str(&format!("      name: {}\n", serde_json::json!(t.name)));
    }
    out.push_str(&format!("      event: {}\n", t.event));
    out
}

/// The same text with one more test case, the first of them; `None` when `spec` is not
/// written line by line.
pub fn with_test(text: &str, t: &DetectionTestCase) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let spec = lines.iter().position(|l| l.trim_end() == "spec:")?;
    let at = |start: &str| lines[spec + 1..].iter().position(|l| l.starts_with(start));
    match (at("  tests:"), at("  rule:")) {
        (Some(n), _) => lines.insert(spec + n + 2, test_item(t).trim_end().to_string()),
        (None, Some(n)) => {
            let added = format!("  tests:\n{}", test_item(t).trim_end());
            lines.insert(spec + 1 + n, added);
        }
        (None, None) => return None,
    }
    let out = lines.join("\n") + "\n";
    // Whatever the text looks like, only the test case may have come.
    let (old, new) = (parse(text).ok()?, parse(&out).ok()?);
    let mut wanted = old;
    wanted.spec.tests.insert(0, t.clone());
    (new == wanted).then_some(out)
}

/// The same text with one more exception, the first of them; `None` when `spec` is not
/// written line by line.
pub fn with_exception(text: &str, e: &DetectionException) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let spec = lines.iter().position(|l| l.trim_end() == "spec:")?;
    let at = |start: &str| lines[spec + 1..].iter().position(|l| l.starts_with(start));
    match (at("  exceptions:"), at("  enabled:")) {
        (Some(n), _) => lines.insert(spec + n + 2, item(e).trim_end().to_string()),
        (None, n) => {
            let added = format!("  exceptions:\n{}", item(e).trim_end());
            lines.insert(spec + 1 + n.map_or(0, |n| n + 1), added);
        }
    }
    let out = lines.join("\n") + "\n";
    // Whatever the text looks like, only the exception may have come.
    let (old, new) = (parse(text).ok()?, parse(&out).ok()?);
    let mut wanted = old;
    wanted.spec.exceptions.insert(0, e.clone());
    (new == wanted).then_some(out)
}

/// The same document around another Sigma rule: all that the org set stays.
pub fn with_rule(text: &str, rule: &str) -> Option<String> {
    let mut doc = parse(text).ok()?;
    doc.spec.rule = rule.to_string();
    Some(manifest(&doc.metadata.name, &doc.spec))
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
    fn a_chain_alone_is_wrapped_too() {
        let chain = "title: Failures then success\ncorrelation:\n    type: temporal_ordered\n    \
                     rules: [login_failed, login]\n    group-by: [user]\n    timespan: 10m\n";
        let doc = parse(&wrap(chain).unwrap()).unwrap();
        assert_eq!(doc.metadata.name, "failures_then_success");
        assert_eq!(doc.spec.rule, chain);
    }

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
    fn a_tag_names_a_technique_or_nothing() {
        assert_eq!(
            attack_technique("attack.t1059.001").as_deref(),
            Some("T1059.001")
        );
        assert_eq!(attack_technique("attack.t1070").as_deref(), Some("T1070"));
        for other in [
            "attack.ta0002",
            "attack.execution",
            "attack.t10",
            "attack.t1059.1",
            "cve.2021",
        ] {
            assert_eq!(attack_technique(other), None, "{other}");
        }
    }

    #[test]
    fn a_stream_proposes_the_high_findings_unless_told_otherwise() {
        let read = |v: Value| serde_json::from_value::<StreamDetection>(v).unwrap();
        let old = read(serde_json::json!({ "table": "found" }));
        assert_eq!(old.cases.from, Some(DetectionLevel::High));
        let never = read(serde_json::json!({ "table": "found", "cases": { "from": null } }));
        assert_eq!(never.cases.from, None);
        // Never stays never once saved and read again.
        assert_eq!(read(serde_json::json!(never)), never);
        let by = ["host".to_string()];
        let cases = |object_type: &str, key: &str, by: &str| DetectionCases {
            object_type: object_type.into(),
            key: key.into(),
            by: by.into(),
            ..Default::default()
        };
        assert_eq!(cases("server", "fqdn", "host").violation(&by), None);
        assert_eq!(cases("server", "", "").violation(&by), Some("object_type"));
        assert_eq!(cases("server", "fqdn", "user").violation(&by), Some("by"));
    }

    #[test]
    fn a_test_case_is_added_and_outlives_a_new_text() {
        let t = DetectionTestCase {
            name: "cleared by \"wevtutil\"".into(),
            matches: true,
            event: serde_json::json!({ "EventID": 1102, "Data": "a: b\n- c" }),
        };
        let text = wrap(SIGMA).unwrap();
        let one = with_test(&text, &t).unwrap();
        let quiet = DetectionTestCase {
            name: String::new(),
            matches: false,
            ..t.clone()
        };
        let two = with_test(&one, &quiet).unwrap();
        let read = parse(&two).unwrap();
        assert_eq!(read.spec.tests, [quiet, t]);
        let newer = with_rule(&two, "title: x\n").unwrap();
        assert_eq!(parse(&newer).unwrap().spec.tests, read.spec.tests);
        let mut wrong = read.spec.clone();
        wrong.tests[0].event = serde_json::json!([1]);
        let wrong = parse(&manifest("k", &wrong)).unwrap_err();
        assert_eq!(wrong[0].path, "spec.tests[0].event");
    }

    #[test]
    fn an_exception_is_added_and_outlives_a_new_text() {
        let e = DetectionException {
            reason: "Backup: \"nightly\"".into(),
            until: Some("2027-03-20".into()),
            filter: BTreeMap::from([
                ("selection".into(), serde_json::json!({ "User": "svc" })),
                ("condition".into(), "not selection".into()),
            ]),
        };
        let text = wrap(SIGMA).unwrap();
        let one = with_exception(&text, &e).unwrap();
        let two = with_exception(
            &one,
            &DetectionException {
                until: None,
                ..e.clone()
            },
        )
        .unwrap();
        let read = parse(&two).unwrap();
        assert_eq!(
            (read.spec.exceptions.len(), &read.spec.exceptions[1]),
            (2, &e)
        );
        let newer = with_rule(&two, "title: x\n").unwrap();
        assert_eq!(parse(&newer).unwrap().spec.exceptions, read.spec.exceptions);
        assert!(e.holds("2027-03-20") && !e.holds("2027-03-21") && e.holds(""));
        // Written on one line: left to the author.
        assert_eq!(
            with_exception(&text.replace("spec:\n", "spec:\n  exceptions: []\n"), &e),
            None
        );
        let wrong = |change: fn(&mut DetectionException)| {
            let mut bad = e.clone();
            change(&mut bad);
            let spec = DetectionSpec {
                exceptions: vec![bad],
                rule: SIGMA.into(),
                ..Default::default()
            };
            parse(&manifest("r", &spec)).unwrap_err()[0].path.clone()
        };
        assert_eq!(
            wrong(|e| e.until = Some("2027-02-30".into())),
            "spec.exceptions[0].until"
        );
        assert_eq!(
            wrong(|e| (e.until, e.reason) = (None, " ".into())),
            "spec.exceptions[0].reason"
        );
        assert_eq!(
            wrong(|e| drop(e.filter.insert("rules".into(), "any".into()))),
            "spec.exceptions[0].filter.rules"
        );
    }

    #[test]
    fn another_rule_keeps_what_the_org_set() {
        let mine = wrap(SIGMA).unwrap().replace(
            "enabled: false",
            "enabled: true\n  values: { admins: ['a: \"b\"', svc] }",
        );
        let newer = SIGMA.replace("1102", "517");
        let (old, new) = (
            parse(&mine).unwrap(),
            parse(&with_rule(&mine, &newer).unwrap()).unwrap(),
        );
        assert_eq!(new.spec.rule, newer);
        assert!(new.spec.enabled);
        assert_eq!(
            (new.spec.values, new.metadata),
            (old.spec.values, old.metadata)
        );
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
