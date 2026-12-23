//! Sigma rules against events (detection-rules.md D1453–D1462). The server and an outpost
//! read the same documents with this crate, so a rule that was accepted runs the same way
//! in both. Nothing here opens a file or a connection.

pub mod atr;
pub mod stream;

use pnex_core::detection::{
    parse, DetectionDoc, DetectionException, DetectionLevel, DetectionMatch, DetectionTestResult,
    DetectionViolation, FIELD_MAX_BYTES,
};
use rsigma_eval::pipeline::{parse_pipeline, Pipeline};
use rsigma_eval::{Engine, EvalError, Event, JsonEvent, ResultBody, RuleFieldSet};
use rsigma_parser::{
    parse_sigma_yaml, ConditionOperator, CorrelationCondition, CorrelationRule, CorrelationType,
    Detection, FilterRule, Level, LogSource, Modifier, SigmaCollection, SigmaRule, SigmaValue,
};
use serde_json::{json, Value};

/// Regular expressions of one rule, and the memory of each once compiled: a few characters
/// may ask for gigabytes.
const REGEX_MAX: usize = 50;
const REGEX_BYTES: usize = 4 * 1024 * 1024;
/// Values of one rule with a wildcard inside (`a*b`), each a small expression once compiled.
const WILDCARD_MAX: usize = 500;
const WILDCARD_BYTES: usize = 16 * 1024;

/// A document that reads, and its rule ready to run.
pub struct Rule {
    pub doc: DetectionDoc,
    pub head: Head,
    body: Body,
    fields: Vec<String>,
    /// Memory its regular expressions may take.
    regex_bytes: usize,
}

/// What a rule says of itself, whether it reads events or chains other rules.
#[derive(Debug, Clone)]
pub struct Head {
    pub title: String,
    pub id: Option<String>,
    pub author: Option<String>,
    pub tags: Vec<String>,
    level: Option<Level>,
    /// The events it reads. A chain has none: it reads what its rules find.
    pub logsource: Option<LogSource>,
}

enum Body {
    Events {
        sigma: Box<SigmaRule>,
        engine: Box<Engine>,
    },
    /// A Sigma correlation over other rules of the org, named by `metadata.name` (D1463).
    Chain(Box<CorrelationRule>),
}

impl std::fmt::Debug for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Rule")
            .field(&self.doc.metadata.name)
            .finish()
    }
}

impl Rule {
    /// Everything a document may get wrong, in the words of its author's file.
    pub fn read(yaml: &str) -> Result<Self, Vec<DetectionViolation>> {
        Self::read_for(yaml, &[], "")
    }

    /// The fields it reads, its exceptions' included.
    pub fn fields(&self) -> &[String] {
        &self.fields
    }

    /// The same without the exceptions that ended before `today`, as `2027-03-20`.
    pub fn read_on(yaml: &str, today: &str) -> Result<Self, Vec<DetectionViolation>> {
        Self::read_for(yaml, &[], today)
    }

    /// The same on a stream that names its fields another way.
    fn read_for(
        yaml: &str,
        naming: &[Pipeline],
        today: &str,
    ) -> Result<Self, Vec<DetectionViolation>> {
        Self::of(parse(yaml)?, naming, today)
    }

    fn of(
        doc: DetectionDoc,
        naming: &[Pipeline],
        today: &str,
    ) -> Result<Self, Vec<DetectionViolation>> {
        let one = |code: &str, message: String| vec![DetectionViolation::rule(code, message)];
        let mut read = parse_sigma_yaml(&doc.spec.rule).map_err(|e| one("sigma", e.to_string()))?;
        let wrong: Vec<_> = read
            .errors()
            .map(|d| DetectionViolation::rule("sigma", d.message.clone()))
            .collect();
        if !wrong.is_empty() {
            return Err(wrong);
        }
        if !read.filters.is_empty() || read.rules.len() + read.correlations.len() != 1 {
            return Err(vec![DetectionViolation::new("spec.rule", "one_rule")]);
        }
        if let Some(chain) = read.correlations.pop() {
            return Self::chain(doc, chain);
        }
        for (i, e) in doc.spec.exceptions.iter().enumerate() {
            let filter = filter(e).map_err(|m| {
                let at = format!("spec.exceptions[{i}].filter");
                vec![DetectionViolation::new(at, "sigma").with(m)]
            })?;
            if e.holds(today) {
                read.filters.push(filter);
            }
        }
        let named = read.rules[0].detection.named.values();
        let others = read.filters.iter().flat_map(|f| f.detection.named.values());
        let regex_bytes = check_regexes(named.chain(others))?;
        let fields = RuleFieldSet::collect(&read, naming, true);
        let fields = fields
            .iter()
            .filter(|(_, o)| {
                use rsigma_eval::fields::FieldSource::{Detection, Filter};
                o.sources.contains(&Detection) || o.sources.contains(&Filter)
            })
            .map(|(name, _)| name.to_string())
            .collect::<Vec<_>>();
        if fields
            .iter()
            .any(|f| f.len() > FIELD_MAX_BYTES || f.contains('\0'))
        {
            let code = format!("max_field:{FIELD_MAX_BYTES}");
            return Err(vec![DetectionViolation::new("spec.rule", code)]);
        }
        let engine = engine(&doc, &read, naming)?;
        let sigma = read
            .rules
            .into_iter()
            .next()
            .expect("one rule, checked above");
        Ok(Self {
            doc,
            head: Head {
                title: sigma.title.clone(),
                id: sigma.id.clone(),
                author: sigma.author.clone(),
                tags: sigma.tags.clone(),
                level: sigma.level,
                logsource: Some(sigma.logsource.clone()),
            },
            body: Body::Events {
                sigma: Box::new(sigma),
                engine: Box::new(engine),
            },
            fields,
            regex_bytes,
        })
    }

    /// An exception holds on events, and a chain reads none.
    fn chain(doc: DetectionDoc, chain: CorrelationRule) -> Result<Self, Vec<DetectionViolation>> {
        if !doc.spec.exceptions.is_empty() {
            return Err(vec![DetectionViolation::new(
                "spec.exceptions",
                "chain_exceptions",
            )]);
        }
        if !doc.spec.tests.is_empty() {
            return Err(vec![DetectionViolation::new("spec.tests", "chain")]);
        }
        if needs_window_end(&chain) {
            return Err(vec![DetectionViolation::new("spec.rule", "chain_window")]);
        }
        let fields = chain_fields(&chain);
        if fields.iter().any(|f| f.len() > FIELD_MAX_BYTES) {
            let code = format!("max_field:{FIELD_MAX_BYTES}");
            return Err(vec![DetectionViolation::new("spec.rule", code)]);
        }
        Ok(Self {
            head: Head {
                title: chain.title.clone(),
                id: chain.id.clone(),
                author: chain.author.clone(),
                tags: chain.tags.clone(),
                level: chain.level,
                logsource: None,
            },
            body: Body::Chain(Box::new(chain)),
            doc,
            fields,
            regex_bytes: 0,
        })
    }

    /// The names of the rules it chains; none for a rule that reads events.
    pub fn chained(&self) -> &[String] {
        match &self.body {
            Body::Chain(c) => &c.rules,
            Body::Events { .. } => &[],
        }
    }

    pub fn level(&self) -> DetectionLevel {
        match self.head.level {
            Some(Level::Critical) => DetectionLevel::Critical,
            Some(Level::High) => DetectionLevel::High,
            Some(Level::Medium) => DetectionLevel::Medium,
            Some(Level::Low) => DetectionLevel::Low,
            Some(Level::Informational) | None => DetectionLevel::Informational,
        }
    }

    /// Product, category and service of the events it reads.
    pub fn source(&self) -> String {
        let Some(s) = &self.head.logsource else {
            return String::new();
        };
        let parts = [&s.product, &s.category, &s.service];
        let parts: Vec<&str> = parts.into_iter().flatten().map(String::as_str).collect();
        parts.join(" / ")
    }

    /// Each test case of the text played (D1476): an exception that hides a case the rule must
    /// find, or a rule that no longer finds it, is refused with the case.
    pub fn prove(&self) -> Vec<DetectionViolation> {
        let mut out = Vec::new();
        for (i, case) in self.doc.spec.tests.iter().enumerate() {
            let code = match self.test(&case.event) {
                Err(mut wrong) => {
                    out.append(&mut wrong);
                    continue;
                }
                Ok(r) if r.matched == case.matches => continue,
                Ok(r) if r.excepted => "excepted",
                Ok(_) if case.matches => "missed",
                Ok(_) => "found",
            };
            out.push(DetectionViolation::new(format!("spec.tests[{i}]"), code));
        }
        out
    }

    /// The rule on one event. A template that still waits for its values is not tried: it
    /// would read them from the event, which its sender writes.
    pub fn test(&self, event: &Value) -> Result<DetectionTestResult, Vec<DetectionViolation>> {
        let Body::Events { engine, .. } = &self.body else {
            return Err(vec![DetectionViolation::new("spec.rule", "chain")]);
        };
        if let Some(waiting) = engine.rules_with_runtime_placeholders().first() {
            return Err(vec![missing(&waiting.placeholders)]);
        }
        let borrowed = event;
        let event = JsonEvent::borrow(event);
        let found = engine.evaluate(&event);
        let excepted = found.is_empty() && !self.doc.spec.exceptions.is_empty() && {
            let mut plain = self.doc.clone();
            plain.spec.exceptions.clear();
            Self::of(plain, &[], "")?.test(borrowed)?.matched
        };
        let fields = found.iter().flat_map(|r| match &r.body {
            ResultBody::Detection(d) => d.matched_fields.as_slice(),
            ResultBody::Correlation(_) => &[],
        });
        let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
        Ok(DetectionTestResult {
            matched: !found.is_empty(),
            excepted,
            fields: fields
                .map(|f| DetectionMatch {
                    field: f.field.clone(),
                    value: text(&f.value),
                })
                .collect(),
            missing: self
                .fields
                .iter()
                .filter(|f| event.get_field(f).is_none())
                .cloned()
                .collect(),
        })
    }
}

/// A chain the engine would tell too early: it weighs its condition at each event, so "less
/// than", "equal" or an average would fire before the window ends.
// shortcut: refused rather than run; wait for the end of the window when an org needs them.
fn needs_window_end(chain: &CorrelationRule) -> bool {
    use CorrelationType::{ValueAvg, ValueMedian, ValuePercentile};
    if matches!(
        chain.correlation_type,
        ValueAvg | ValueMedian | ValuePercentile
    ) {
        return true;
    }
    let CorrelationCondition::Threshold { predicates, .. } = &chain.condition else {
        return false;
    };
    let rising =
        |op: &ConditionOperator| matches!(op, ConditionOperator::Gt | ConditionOperator::Gte);
    !predicates.iter().all(|(op, _)| rising(op))
}

/// The fields a chain groups by and adds up, each rule's own name of them included.
fn chain_fields(chain: &CorrelationRule) -> Vec<String> {
    let mut out: Vec<String> = chain.group_by.clone();
    for a in &chain.aliases {
        out.retain(|f| f != &a.alias);
        out.extend(a.mapping.values().cloned());
    }
    if let CorrelationCondition::Threshold {
        field: Some(fields),
        ..
    } = &chain.condition
    {
        out.extend(fields.iter().cloned());
    }
    out.sort();
    out.dedup();
    out
}

/// An exception as the Sigma filter of its rule.
fn filter(e: &DetectionException) -> Result<FilterRule, String> {
    // JSON is YAML. The source is asked by the reader only: the filter holds on its rule.
    let text =
        json!({ "title": "exception", "logsource": { "product": "any" }, "filter": e.filter });
    let read = parse_sigma_yaml(&text.to_string()).map_err(|e| e.to_string())?;
    if let Some(wrong) = read.errors().next() {
        return Err(wrong.message.clone());
    }
    let mut filter = read.filters.into_iter().next().ok_or("no filter")?;
    filter.logsource = None;
    Ok(filter)
}

fn missing(names: &[String]) -> DetectionViolation {
    DetectionViolation::new("spec.values", format!("missing:{}", names.join(",")))
}

/// The engine of one rule, its `%name%` replaced by the values of the document.
fn engine(
    doc: &DetectionDoc,
    read: &SigmaCollection,
    naming: &[Pipeline],
) -> Result<Engine, Vec<DetectionViolation>> {
    // JSON is YAML. Only these two keys: a pipeline may also name files and commands.
    let values = json!({
        "name": "values",
        "vars": doc.spec.values,
        "transformations": [{ "id": "values", "type": "value_placeholders", "allow_unresolved": true }],
    });
    let values = parse_pipeline(&values.to_string())
        .map_err(|e| vec![DetectionViolation::new("spec.values", "invalid").with(e.to_string())])?;
    let mut engine = Engine::new_with_pipeline(values);
    for p in naming {
        engine.add_pipeline(p.clone());
    }
    // A rule that is off may wait for its values; see `test`.
    engine.set_reject_runtime_placeholders(doc.spec.enabled);
    engine.add_collection(read).map_err(|e| {
        vec![match e {
            EvalError::RuntimePlaceholder { placeholders, .. } => missing(&placeholders),
            e => DetectionViolation::rule("sigma", e.to_string()),
        }]
    })?;
    Ok(engine)
}

/// The memory they may take together.
fn check_regexes<'a>(
    named: impl Iterator<Item = &'a Detection>,
) -> Result<usize, Vec<DetectionViolation>> {
    let (mut found, mut wildcards) = (Vec::new(), 0);
    for d in named {
        regexes(d, &mut found, &mut wildcards);
    }
    if found.len() > REGEX_MAX {
        let code = format!("max_regex:{REGEX_MAX}");
        return Err(vec![DetectionViolation::new("spec.rule", code)]);
    }
    if wildcards > WILDCARD_MAX {
        let code = format!("max_wildcard:{WILDCARD_MAX}");
        return Err(vec![DetectionViolation::new("spec.rule", code)]);
    }
    let mut bytes = wildcards * WILDCARD_BYTES;
    for text in found {
        let fits = |max: usize| regex::RegexBuilder::new(text).size_limit(max).build();
        // Counted to the next power of two: a step too coarse keeps out rules that fit.
        let mut small = (1..=8).rev().map(|n| REGEX_BYTES >> n);
        bytes += match small.find(|max| fits(*max).is_ok()) {
            Some(max) => max,
            None => fits(REGEX_BYTES)
                .map(|_| REGEX_BYTES)
                .map_err(|e| vec![DetectionViolation::rule("sigma", e.to_string())])?,
        };
    }
    Ok(bytes)
}

fn regexes<'a>(d: &'a Detection, out: &mut Vec<&'a str>, wildcards: &mut usize) {
    let inner = |values: &[SigmaValue]| {
        let cut = |v: &&SigmaValue| match v {
            // At an end, a wildcard asks for no expression.
            SigmaValue::String(s) => {
                let text = s.original.trim_matches('*');
                text.contains(['*', '?'])
            }
            _ => false,
        };
        values.iter().filter(cut).count()
    };
    let mut items: &[_] = &[];
    match d {
        Detection::AllOf(all) => items = all,
        Detection::AnyOf(all) | Detection::And(all) => {
            all.iter().for_each(|d| regexes(d, out, wildcards))
        }
        Detection::ArrayMatch { body, .. } => regexes(body, out, wildcards),
        Detection::Conditional { named, .. } => {
            named.values().for_each(|d| regexes(d, out, wildcards))
        }
        Detection::Keywords(values) => *wildcards += inner(values),
    }
    for item in items {
        if !item.field.has_modifier(Modifier::Re) {
            *wildcards += inner(&item.values);
            continue;
        }
        out.extend(item.values.iter().filter_map(|v| match v {
            SigmaValue::String(s) => Some(s.original.as_str()),
            _ => None,
        }));
    }
}

trait With {
    fn with(self, message: String) -> Self;
}

impl With for DetectionViolation {
    fn with(mut self, message: String) -> Self {
        self.message = Some(message);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::detection::{with_enabled, wrap};

    fn doc(detection: &str) -> String {
        wrap(&format!(
            "title: Log cleared\nauthor: A. Writer\nlogsource: {{ product: windows, service: security }}\n\
             detection:\n{detection}level: high\n"
        ))
        .unwrap()
    }

    fn code(text: &str) -> String {
        Rule::read(text).unwrap_err()[0].code.clone()
    }

    #[test]
    fn a_rule_matches_an_event_and_names_the_missing_fields() {
        let r = Rule::read(&doc(
            "  s:\n    EventID: 1102\n    User|startswith: adm\n  f:\n    Host: ok\n  condition: s and not f\n",
        ))
        .unwrap();
        assert_eq!(
            (r.level(), r.source().as_str()),
            (DetectionLevel::High, "windows / security")
        );
        let hit = r
            .test(&json!({ "EventID": 1102, "User": "admin" }))
            .unwrap();
        assert!(hit.matched);
        assert_eq!(hit.missing, ["Host"]);
        assert!(
            hit.fields
                .iter()
                .any(|f| f.field == "EventID" && f.value == "1102"),
            "{hit:?}"
        );
        let miss = r
            .test(&json!({ "event_id": 1102, "User": "admin" }))
            .unwrap();
        assert!(!miss.matched);
        assert_eq!(miss.missing, ["EventID", "Host"]);
    }

    #[test]
    fn an_exception_leaves_out_what_the_org_expects_until_its_last_day() {
        let text = doc("  s:\n    EventID: 1102\n  condition: s\n");
        let with = |filter: &str| {
            let added = format!(
                "spec:\n  values: {{ known: [svc] }}\n  exceptions:\n    - until: 2027-03-20\n      filter: {filter}\n"
            );
            text.replace("spec:\n", &added)
        };
        let known = with("{ selection: { User|expand: '%known%' }, condition: not selection }");
        let event = |user: &str| json!({ "EventID": 1102, "User": user });
        let on = |day: &str, user: &str| {
            let r = Rule::read_on(&known, day)
                .unwrap()
                .test(&event(user))
                .unwrap();
            (r.matched, r.excepted)
        };
        assert_eq!(on("2027-03-20", "svc"), (false, true));
        assert_eq!(on("2027-03-20", "eve"), (true, false));
        assert_eq!(on("2027-03-21", "svc"), (true, false), "it ended");
        let wrong = Rule::read(&with("{ selection: { User: a } }")).unwrap_err();
        assert_eq!(
            (wrong[0].path.as_str(), wrong[0].code.as_str()),
            ("spec.exceptions[0].filter", "sigma")
        );
        let heavy = with("{ selection: { User|re: '(a{1000}){1000}' }, condition: not selection }");
        assert!(Rule::read(&heavy).is_err(), "its expressions count too");

        // The test cases prove it: an exception too wide hides an attack the rule must find.
        let proved = |filter: &str, tests: &str| {
            let text =
                with(filter).replace("  exceptions:", &format!("  tests:\n{tests}  exceptions:"));
            let codes: Vec<_> = Rule::read(&text)
                .unwrap()
                .prove()
                .into_iter()
                .map(|v| v.code)
                .collect();
            codes
        };
        let attack = "    - { matches: true, event: { EventID: 1102, User: eve } }\n";
        let backup = "    - { matches: false, event: { EventID: 1102, User: svc } }\n";
        let tests = format!("{attack}{backup}");
        let narrow = "{ selection: { User: svc }, condition: not selection }";
        assert!(proved(narrow, &tests).is_empty());
        let wide = "{ selection: { EventID: 1102 }, condition: not selection }";
        assert_eq!(proved(wide, &tests), ["excepted"]);
        let none = "{ selection: { User: nobody }, condition: not selection }";
        assert_eq!(proved(none, &tests), ["found"]);
        let other = "    - { matches: true, event: { EventID: 4624 } }\n";
        assert_eq!(proved(narrow, other), ["missed"]);
    }

    #[test]
    fn a_template_runs_only_with_its_values() {
        let text = doc("  s:\n    User|expand: '%admins%'\n  condition: s\n");
        // Off, it may wait for its values.
        let waiting = Rule::read(&text)
            .unwrap()
            .test(&json!({ "User": "eve", "admins": "eve" }));
        assert_eq!(waiting.unwrap_err()[0].code, "missing:admins");
        let on = with_enabled(&text, true).unwrap();
        assert_eq!(code(&on), "missing:admins");
        let r = Rule::read(&on.replace("spec:\n", "spec:\n  values: { admins: [ann, bob] }\n"))
            .unwrap();
        assert!(r.test(&json!({ "User": "bob" })).unwrap().matched);
        // The sender of an event cannot give the value itself.
        assert!(
            !r.test(&json!({ "User": "eve", "admins": "eve" }))
                .unwrap()
                .matched
        );
    }

    #[test]
    fn what_cannot_run_is_refused_with_its_reason() {
        let no_condition = Rule::read(&doc("  s:\n    A: 1\n")).unwrap_err();
        assert_eq!(no_condition[0].code, "sigma");
        assert!(no_condition[0]
            .message
            .as_ref()
            .is_some_and(|m| !m.is_empty()));
        assert_eq!(code(&doc("  s:\n    A|nope: 1\n  condition: s\n")), "sigma");
        assert_eq!(code(&doc("  s:\n    A|re: '('\n  condition: s\n")), "sigma");
        // A short text that would take gigabytes.
        assert_eq!(
            code(&doc("  s:\n    A|re: '(\\w{500}){500}'\n  condition: s\n")),
            "sigma"
        );
        let many: String = (0..=REGEX_MAX)
            .map(|i| format!("      - 'a{i}'\n"))
            .collect();
        assert_eq!(
            code(&doc(&format!("  s:\n    A|re:\n{many}  condition: s\n"))),
            "max_regex:50"
        );
        let many: String = (0..=WILDCARD_MAX)
            .map(|i| format!("      - 'a{i}*b'\n"))
            .collect();
        assert_eq!(
            code(&doc(&format!("  s:\n    A:\n{many}  condition: s\n"))),
            "max_wildcard:500"
        );
        let long = "F".repeat(FIELD_MAX_BYTES + 1);
        assert_eq!(
            code(&doc(&format!("  s:\n    {long}: 1\n  condition: s\n"))),
            "max_field:256"
        );
    }
}
