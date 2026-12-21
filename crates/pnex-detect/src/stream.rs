//! The rules of an org over one stream (detection-rules.md D1472): all in one engine, whose
//! index tries on an event only the rules it may match.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use pnex_core::detection::{DetectionSource, DetectionViolation, RunningRule};
use rsigma_eval::pipeline::{builtin, parse_pipeline, Pipeline};
use rsigma_eval::{
    apply_pipelines_to_correlation_from, json_field, CorrelationConfig, CorrelationEngine, Engine,
    EvaluationResult, Event, JsonEvent, PipelineState, ResultBody, TimestampFallback,
};
use rsigma_parser::SigmaRule;
use serde_json::{json, Map, Value};

use crate::{chain_fields, Body, Rule};

/// Memory the regular expressions of all the rules of a stream may take.
const REGEX_BYTES_MAX: usize = 128 * 1024 * 1024;
/// The first events are searched for the fields not seen yet, then one in `LOOK_EVERY`.
const LOOK_FIRST: u32 = 1000;
const LOOK_EVERY: u32 = 64;
/// Events a thread takes at once.
const EVENTS_A_PART: usize = 64;

/// A part the stream does not tell keeps the rule: one finding too many rather than a blind
/// spot. A chain reads what its rules find, wherever they run.
pub fn may_carry(source: &DetectionSource, rule: &Rule) -> bool {
    let Some(asked) = &rule.head.logsource else {
        return true;
    };
    let fits = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b.trim()),
        _ => true,
    };
    fits(&asked.product, &source.product)
        && fits(&asked.category, &source.category)
        && fits(&asked.service, &source.service)
}

fn naming(source: &DetectionSource) -> Result<Vec<Pipeline>, DetectionViolation> {
    let mut out = Vec::new();
    if !source.fields.is_empty() {
        let own = json!({
            "name": "fields",
            "transformations": [
                { "id": "fields", "type": "field_name_mapping", "mapping": source.fields },
            ],
        });
        let own = parse_pipeline(&own.to_string());
        out.push(own.map_err(|_| DetectionViolation::new("fields", "invalid"))?);
    }
    if let Some(name) = &source.naming {
        let known = builtin::resolve_builtin(name).and_then(Result::ok);
        out.push(known.ok_or_else(|| DetectionViolation::new("naming", "invalid"))?);
    }
    Ok(out)
}

/// Fields of the rules that no event carried yet.
#[derive(Clone)]
pub struct Unseen {
    pub fields: Vec<String>,
    events: u32,
}

impl Unseen {
    fn look(&mut self, event: &JsonEvent) {
        if self.events < LOOK_FIRST || self.events.is_multiple_of(LOOK_EVERY) {
            self.fields.retain(|f| event.get_field(f).is_none());
        }
        self.events = self.events.wrapping_add(1);
    }
}

pub struct RuleSet {
    left_out: usize,
    engine: Engine,
    /// `<id>@<version>` of each rule.
    names: Vec<String>,
    /// `metadata.name` of each rule: what a chain calls it.
    keys: Vec<String>,
    fields: Vec<String>,
    chains: Option<Chains>,
    recipe: Option<Recipe>,
}

/// What builds the chains again: a webhook runs them with a state of its own at each call.
struct Recipe {
    naming: Vec<Pipeline>,
    chains: Vec<RunningRule>,
    events: Vec<(String, Box<SigmaRule>)>,
    on: HashSet<String>,
    today: String,
}

/// What an event that a chain reads leaves until its step closes: the detections of the
/// rules the chains read, and the fields they group by. Never the event.
#[derive(Debug, Clone)]
pub struct Kept {
    fields: Map<String, Value>,
    detections: Vec<EvaluationResult>,
}

/// Where the time of a kept event goes: no field of a rule may start with `@pnex`.
const AT: &str = "@pnex_at";

/// The chains of a stream (D1463), fed with what the rules found, step by step in the time
/// of the events: their state then matches the position of the stream.
pub struct Chains {
    engine: CorrelationEngine,
    /// `metadata.name` of the rules they read.
    read: HashSet<String>,
    /// Fields their events keep.
    keep: Vec<String>,
    /// `<id>@<version>` of each chain, by id.
    names: HashMap<String, String>,
}

impl Chains {
    /// The chains whose rules all run here. Those that name a rule turned off or absent are
    /// told in `wrong`.
    fn new(
        naming: &[Pipeline],
        given: Vec<(&RunningRule, Rule)>,
        events: &[(String, Box<SigmaRule>)],
        on: &HashSet<String>,
        wrong: &mut Vec<(String, Vec<DetectionViolation>)>,
    ) -> Option<Self> {
        let mut known: HashSet<String> = events.iter().map(|(k, _)| k.clone()).collect();
        let (mut left, mut ready) = (given, Vec::new());
        // A chain may read another: each turn takes those whose rules are all known.
        loop {
            let (now, rest): (Vec<_>, Vec<_>) = left
                .into_iter()
                .partition(|(_, c)| c.chained().iter().all(|n| known.contains(n)));
            left = rest;
            if now.is_empty() {
                break;
            }
            known.extend(now.iter().map(|(_, c)| c.doc.metadata.name.clone()));
            ready.extend(now);
        }
        for (r, c) in left {
            let absent = c.chained().iter().map(String::as_str);
            let absent: Vec<&str> = absent.filter(|n| !on.contains(*n)).collect();
            if !absent.is_empty() {
                let code = format!("chain_rules:{}", absent.join(","));
                wrong.push((
                    r.id.clone(),
                    vec![DetectionViolation::new("spec.rule", code)],
                ));
            }
        }
        if ready.is_empty() {
            return None;
        }
        let config = CorrelationConfig {
            timestamp_fields: vec![AT.into()],
            timestamp_fallback: TimestampFallback::Skip,
            ..Default::default()
        };
        let mut engine = CorrelationEngine::new(config);
        let read: HashSet<String> = ready
            .iter()
            .flat_map(|(_, c)| c.chained())
            .cloned()
            .collect();
        for (key, sigma) in events.iter().filter(|(k, _)| read.contains(k)) {
            let mut one = (**sigma).clone();
            (one.id, one.name) = (Some(key.clone()), Some(key.clone()));
            // Read before: it compiles here too.
            let _ = engine.add_rule(&one);
        }
        let (mut keep, mut names) = (BTreeSet::new(), HashMap::new());
        for (r, c) in ready {
            let Body::Chain(mut chain) = c.body else {
                continue;
            };
            let named = apply_pipelines_to_correlation_from(naming, &mut chain, Default::default());
            (chain.id, chain.name) = (Some(r.id.clone()), Some(c.doc.metadata.name.clone()));
            if let Err(e) = named.and_then(|_: PipelineState| engine.add_correlation(&chain)) {
                let v = DetectionViolation::rule("sigma", e.to_string());
                wrong.push((r.id.clone(), vec![v]));
                continue;
            }
            keep.extend(chain_fields(&chain));
            names.insert(r.id.clone(), name(&r.id, r.version));
        }
        Some(Self {
            engine,
            read,
            keep: keep.into_iter().collect(),
            names,
        })
    }

    /// What the chains read of one event, if they read any of the rules it matched.
    fn kept(&self, event: &Value, found: &[EvaluationResult], keys: &[String]) -> Option<Kept> {
        let detections: Vec<EvaluationResult> = found
            .iter()
            .filter_map(|r| {
                let key = keys.get(r.header.rule_id.as_ref()?.parse::<usize>().ok()?)?;
                if !self.read.contains(key) {
                    return None;
                }
                let mut r = r.clone();
                r.header.rule_id = Some(key.clone());
                if let ResultBody::Detection(d) = &mut r.body {
                    (d.matched_fields, d.event) = (Vec::new(), None);
                }
                Some(r)
            })
            .collect();
        if detections.is_empty() {
            return None;
        }
        let fields = self.keep.iter().filter_map(|f| {
            let v = json_field(event, f)?;
            Some((f.clone(), v.to_json()))
        });
        Some(Kept {
            fields: fields.collect(),
            detections,
        })
    }

    /// One kept event, at its time: the `<id>@<version>` of the chains it completes. Feed
    /// the events in the order of their time.
    pub fn feed(&mut self, at: i64, kept: Kept) -> Vec<String> {
        let mut fields = kept.fields;
        fields.insert(AT.into(), at.into());
        let event = Value::Object(fields);
        let out = self
            .engine
            .correlate_detections(&JsonEvent::borrow(&event), kept.detections);
        let chains = out.iter().filter_map(|r| match r.body {
            ResultBody::Correlation(_) => self.names.get(r.header.rule_id.as_ref()?),
            ResultBody::Detection(_) => None,
        });
        chains.cloned().collect()
    }

    /// What the open chains hold, to start again from it.
    pub fn state(&self) -> Value {
        serde_json::to_value(self.engine.export_state()).unwrap_or_default()
    }

    /// Takes a state given by [`Self::state`], of these chains or of their former versions.
    pub fn restore(&mut self, state: Value) -> bool {
        serde_json::from_value(state).is_ok_and(|s| self.engine.import_state(s))
    }
}

/// What names a rule in the findings, and back.
fn name(id: &str, version: i32) -> String {
    format!("{id}@{version}")
}

pub fn named(name: &str) -> Option<(&str, i32)> {
    let (id, version) = name.split_once('@')?;
    Some((id, version.parse().ok()?))
}

impl RuleSet {
    /// The rules this stream may carry, and the ids of those that cannot run with what is
    /// wrong: one of them holds none of the rest. `today`: see [`Rule::read_on`].
    #[allow(clippy::type_complexity)]
    pub fn new(
        source: &DetectionSource,
        given: &[RunningRule],
        today: &str,
    ) -> Result<(Self, Vec<(String, Vec<DetectionViolation>)>), DetectionViolation> {
        let naming = naming(source)?;
        let (mut names, mut compiled, mut wrong) = (Vec::new(), Vec::new(), Vec::new());
        let (mut keys, mut events, mut chains) = (Vec::new(), Vec::new(), Vec::new());
        let mut on = HashSet::new();
        let mut fields = BTreeSet::new();
        let mut regex_bytes = 0;
        for r in given {
            let rule = match Rule::read_for(&r.document, &naming, today) {
                Ok(rule) => rule,
                Err(v) => {
                    wrong.push((r.id.clone(), v));
                    continue;
                }
            };
            if !rule.doc.spec.enabled {
                continue;
            }
            on.insert(rule.doc.metadata.name.clone());
            if !rule.chained().is_empty() {
                chains.push((r, rule));
                continue;
            }
            if !may_carry(source, &rule) {
                continue;
            }
            if regex_bytes + rule.regex_bytes > REGEX_BYTES_MAX {
                let v = DetectionViolation::new("spec.rule", "max_regex_memory");
                wrong.push((r.id.clone(), vec![v]));
                continue;
            }
            regex_bytes += rule.regex_bytes;
            let Body::Events { sigma, engine } = rule.body else {
                continue;
            };
            // The number stands for the rule: two may hold the same Sigma id.
            let mut one = engine.rules()[0].clone();
            one.id = Some(names.len().to_string());
            compiled.push(one);
            fields.extend(rule.fields);
            names.push(name(&r.id, r.version));
            keys.push(rule.doc.metadata.name.clone());
            events.push((rule.doc.metadata.name, sigma));
        }
        let read: HashSet<&String> = chains.iter().flat_map(|(_, c)| c.chained()).collect();
        events.retain(|(key, _)| read.contains(key));
        let docs = chains.iter().map(|(r, _)| (*r).clone()).collect();
        let chains = Chains::new(&naming, chains, &events, &on, &mut wrong);
        let recipe = chains.as_ref().map(|c| {
            fields.extend(c.keep.iter().cloned());
            Recipe {
                naming,
                chains: docs,
                events,
                on,
                today: today.into(),
            }
        });
        let mut engine = Engine::new();
        engine.extend_compiled_rules(compiled);
        let set = Self {
            left_out: wrong.len(),
            engine,
            names,
            keys,
            fields: fields.into_iter().collect(),
            chains,
            recipe,
        };
        Ok((set, wrong))
    }

    /// Rules that read events, and chains.
    pub fn len(&self) -> usize {
        self.names.len() + self.chains.as_ref().map_or(0, |c| c.names.len())
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Rules given that cannot run, such as those past the memory a set may take.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    pub fn chains(&mut self) -> Option<&mut Chains> {
        self.chains.as_mut()
    }

    /// The same chains with no state, for a caller that keeps the state elsewhere.
    pub fn fresh_chains(&self) -> Option<Chains> {
        let r = self.recipe.as_ref()?;
        let given = r.chains.iter().filter_map(|c| {
            let rule = Rule::read_for(&c.document, &r.naming, &r.today).ok()?;
            Some((c, rule))
        });
        Chains::new(
            &r.naming,
            given.collect(),
            &r.events,
            &r.on,
            &mut Vec::new(),
        )
    }

    pub fn unseen(&self) -> Unseen {
        Unseen {
            fields: self.fields.clone(),
            events: 0,
        }
    }

    /// [`Self::find_kept`] for each event, on every processor there is.
    #[allow(clippy::type_complexity)]
    pub fn find_all(
        &self,
        events: &[&[u8]],
        unseen: &mut Unseen,
    ) -> Vec<(Vec<&str>, Option<Kept>)> {
        if self.is_empty() {
            return events.iter().map(|_| (Vec::new(), None)).collect();
        }
        let parts: Vec<&[&[u8]]> = events.chunks(EVENTS_A_PART).collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(parts.len()));
        // Each thread takes the next part: a slow processor holds nobody.
        let next = AtomicUsize::new(0);
        let work = |mut seen: Unseen| {
            let mut done = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(part) = parts.get(i) else {
                    return (done, seen.fields);
                };
                let found: Vec<_> = part.iter().map(|e| self.find_kept(e, &mut seen)).collect();
                done.push((i, found));
            }
        };
        let mut all = Vec::with_capacity(parts.len());
        std::thread::scope(|s| {
            let others: Vec<_> = (1..threads)
                .map(|_| {
                    let seen = unseen.clone();
                    s.spawn(|| work(seen))
                })
                .collect();
            let mut ended = vec![work(unseen.clone())];
            for t in others {
                ended.push(t.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
            }
            for (done, left) in ended {
                all.extend(done);
                unseen.fields.retain(|f| left.binary_search(f).is_ok());
            }
        });
        unseen.events = unseen.events.wrapping_add(events.len() as u32);
        all.sort_unstable_by_key(|(i, _)| *i);
        all.into_iter().flat_map(|(_, found)| found).collect()
    }

    /// The names of the rules one event matches. What is no JSON object matches none.
    pub fn find(&self, event: &[u8], unseen: &mut Unseen) -> Vec<&str> {
        self.find_kept(event, unseen).0
    }

    /// The same, with what the chains keep of the event.
    pub fn find_kept(&self, event: &[u8], unseen: &mut Unseen) -> (Vec<&str>, Option<Kept>) {
        if self.is_empty() {
            return (Vec::new(), None);
        }
        let Ok(raw @ Value::Object(_)) = serde_json::from_slice(event) else {
            return (Vec::new(), None);
        };
        let event = JsonEvent::borrow(&raw);
        unseen.look(&event);
        let found = self.engine.evaluate(&event);
        let numbers = found
            .iter()
            .filter_map(|r| r.header.rule_id.as_ref()?.parse::<usize>().ok());
        let names = numbers.filter_map(|n| Some(self.names.get(n)?.as_str()));
        let kept = self
            .chains
            .as_ref()
            .and_then(|c| c.kept(&raw, &found, &self.keys));
        (names.collect(), kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::detection::{with_enabled, wrap};

    fn rule(id: &str, source: &str, field: &str, on: bool) -> RunningRule {
        let text = wrap(&format!(
            "title: {id}\nid: 11111111-1111-4111-8111-111111111111\n\
             logsource: {{ {source} }}\ndetection:\n  s: {{ {field}: 1102 }}\n  condition: s\n"
        ));
        RunningRule {
            id: id.into(),
            version: 3,
            document: with_enabled(&text.unwrap(), on).unwrap(),
        }
    }

    #[test]
    fn a_stream_runs_the_rules_of_its_source_on_its_own_names() {
        let source = DetectionSource {
            product: Some("windows".into()),
            fields: [("EventID".to_string(), "event.code".to_string())].into(),
            ..Default::default()
        };
        let mut broken = rule("broken", "product: windows", "EventID", true);
        broken.document = "not a rule".into();
        let given = [
            rule("one", "product: Windows", "EventID", true),
            rule("linux", "product: linux", "EventID", true),
            rule("service_not_told", "service: security", "EventID", true),
            rule("off", "product: windows", "EventID", false),
            rule("blind", "product: windows", "Other", true),
            broken,
        ];
        let (set, wrong) = RuleSet::new(&source, &given, "2027-03-20").unwrap();
        assert_eq!((wrong.len(), wrong[0].0.as_str()), (1, "broken"));
        assert_eq!(set.len(), 3);
        let mut unseen = set.unseen();
        // Same Sigma id: both are told, each by its own name.
        let found = set.find(br#"{"event":{"code":1102}}"#, &mut unseen);
        assert_eq!(found, ["one@3", "service_not_told@3"]);
        assert_eq!(unseen.fields, ["Other"]);
        assert_eq!(named(found[0]), Some(("one", 3)));
        // Many at once: the same answers, in order.
        let (yes, no) = (br#"{"event":{"code":1102}}"#, br#"{"Other":1}"#);
        let many: Vec<&[u8]> = (0..1000)
            .map(|i| if i % 3 == 0 { &yes[..] } else { &no[..] })
            .collect();
        let mut seen = set.unseen();
        let all = set.find_all(&many, &mut seen);
        assert_eq!(all.len(), 1000);
        assert!(all
            .iter()
            .enumerate()
            .all(|(i, f)| f.0.len() == if i % 3 == 0 { 2 } else { 0 }));
        assert!(seen.fields.is_empty(), "each thread saw its part");
        assert!(set.find_all(&[], &mut seen).is_empty());
        for none in [br#"{"EventID":1102}"#.as_slice(), b"[1]", b"{"] {
            assert!(set.find(none, &mut unseen).is_empty());
        }
    }

    #[test]
    fn an_exception_reads_the_names_of_the_stream() {
        let source = DetectionSource {
            fields: [("User".to_string(), "user.name".to_string())].into(),
            ..Default::default()
        };
        let mut r = rule("one", "product: windows", "EventID", true);
        let added = "spec:\n  exceptions:\n    - until: 2027-03-20\n      \
            filter: { selection: { User: svc }, condition: not selection }\n";
        r.document = r.document.replace("spec:\n", added);
        let found = |day: &str, user: &str| {
            let (set, wrong) = RuleSet::new(&source, std::slice::from_ref(&r), day).unwrap();
            assert!(wrong.is_empty(), "{wrong:?}");
            let event = json!({ "EventID": 1102, "user": { "name": user } }).to_string();
            set.find(event.as_bytes(), &mut set.unseen()).len()
        };
        assert_eq!(
            (found("2027-03-20", "svc"), found("2027-03-20", "eve")),
            (0, 1)
        );
        assert_eq!(found("2027-03-21", "svc"), 1);
    }

    fn named_rule(key: &str, sigma: &str) -> RunningRule {
        let doc = format!(
            "apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: {{ name: {key} }}\n\
             spec:\n  enabled: true\n  rule: |\n{}",
            sigma
                .lines()
                .map(|l| format!("    {l}\n"))
                .collect::<String>()
        );
        RunningRule {
            id: format!("id-{key}"),
            version: 1,
            document: doc,
        }
    }

    /// Ten failures then a success, for one account, with a stop in the middle (D1463).
    #[test]
    fn a_chain_goes_on_after_a_stop_in_the_time_of_the_events() {
        let source = DetectionSource {
            fields: [("User".to_string(), "user.name".to_string())].into(),
            ..Default::default()
        };
        let given = [
            named_rule("failed", "title: failed\nlogsource: { product: x }\ndetection: { s: { outcome: fail }, condition: s }"),
            named_rule("success", "title: ok\nlogsource: { product: x }\ndetection: { s: { outcome: ok }, condition: s }"),
            named_rule("many_failures", "title: many\ncorrelation:\n  type: event_count\n  rules: [failed]\n  group-by: [User]\n  timespan: 10m\n  condition: { gte: 10 }"),
            named_rule("then_success", "title: then\ncorrelation:\n  type: temporal_ordered\n  rules: [many_failures, success]\n  group-by: [User]\n  timespan: 10m"),
            named_rule("orphan", "title: orphan\ncorrelation:\n  type: event_count\n  rules: [nobody]\n  timespan: 1m\n  condition: { gte: 1 }"),
        ];
        let set = || RuleSet::new(&source, &given, "2027-03-20").unwrap();
        let (mut first, wrong) = set();
        assert_eq!(wrong.len(), 1, "{wrong:?}");
        assert_eq!(
            (wrong[0].0.as_str(), wrong[0].1[0].code.as_str()),
            ("id-orphan", "chain_rules:nobody")
        );
        assert_eq!(first.len(), 4);
        assert!(
            first.fields.contains(&"user.name".to_string()),
            "{:?}",
            first.fields
        );
        let event = |user: &str, outcome: &str| {
            json!({ "user": { "name": user }, "outcome": outcome, "secret": "stays" }).to_string()
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let t0 = now.unwrap().as_secs() as i64 - 3600;
        let mut told = Vec::new();
        let mut run = |set: &mut RuleSet, from: i64, to: i64, outcome: &str, user: &str| {
            for t in from..to {
                let mut unseen = set.unseen();
                let (names, kept) = set.find_kept(event(user, outcome).as_bytes(), &mut unseen);
                assert_eq!(names.len(), 1);
                let kept = kept.expect("the chains read this rule");
                assert!(!kept.fields.contains_key("secret"));
                told.extend(set.chains().unwrap().feed(t0 + t, kept));
            }
        };
        run(&mut first, 0, 5, "fail", "ada");
        // Eve fails ten times too, but never gets in: only her own chain grows.
        run(&mut first, 0, 10, "fail", "eve");
        let state = first.chains().unwrap().state();
        assert!(state.to_string().len() < 4096, "{state}");
        let (mut again, _) = set();
        assert!(again.chains().unwrap().restore(state));
        run(&mut again, 5, 10, "fail", "ada");
        run(&mut again, 20, 21, "ok", "ada");
        assert!(told.contains(&"id-then_success@1".to_string()), "{told:?}");
        // As in Sigma: a chain another one reads tells nothing alone, without `generate`.
        assert_eq!(told, ["id-then_success@1"]);
        assert!(!again.chains().unwrap().restore(json!({ "version": 99 })));
        // Told too early by an engine that weighs each event: refused.
        let low = [
            ("{ lt: 3 }", "event_count"),
            ("{ gte: 2, field: n }", "value_avg"),
        ];
        for (condition, kind) in low {
            let text = format!(
                "title: c\ncorrelation:\n  type: {kind}\n  rules: [failed]\n  timespan: 1m\n  \
                 condition: {condition}"
            );
            let wrong = Rule::read(&named_rule("c", &text).document).unwrap_err();
            assert_eq!(wrong[0].code, "chain_window", "{condition} {kind}");
        }
        let mut fresh = again.fresh_chains().unwrap();
        assert!(fresh.restore(again.chains().unwrap().state()));
    }

    #[test]
    fn an_unknown_naming_is_refused_and_the_known_ones_read() {
        let with = |n: &str| {
            let source = DetectionSource {
                naming: Some(n.into()),
                ..Default::default()
            };
            RuleSet::new(&source, &[], "").err().map(|v| v.path)
        };
        assert_eq!(with("nope").as_deref(), Some("naming"));
        for n in pnex_core::detection::NAMINGS {
            assert_eq!(with(n), None, "{n}");
        }
    }
}
