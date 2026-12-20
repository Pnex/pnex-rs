//! The rules of an org over one stream (detection-rules.md D1472): all in one engine, whose
//! index tries on an event only the rules it may match.

use std::sync::atomic::{AtomicUsize, Ordering};

use pnex_core::detection::{DetectionSource, DetectionViolation, RunningRule};
use rsigma_eval::pipeline::{builtin, parse_pipeline, Pipeline};
use rsigma_eval::{Engine, Event, JsonEvent};
use serde_json::{json, Value};

use crate::Rule;

/// Memory the regular expressions of all the rules of a stream may take.
const REGEX_BYTES_MAX: usize = 128 * 1024 * 1024;
/// The first events are searched for the fields not seen yet, then one in `LOOK_EVERY`.
const LOOK_FIRST: u32 = 1000;
const LOOK_EVERY: u32 = 64;
/// Events a thread takes at once.
const EVENTS_A_PART: usize = 64;

/// A part the stream does not tell keeps the rule: one finding too many rather than a blind
/// spot.
pub fn may_carry(source: &DetectionSource, rule: &Rule) -> bool {
    let asked = &rule.sigma.logsource;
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
    engine: Engine,
    /// `<id>@<version>` of each rule.
    names: Vec<String>,
    fields: Vec<String>,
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
        let mut fields = std::collections::BTreeSet::new();
        let mut regex_bytes = 0;
        for r in given {
            let rule = match Rule::read_for(&r.document, &naming, today) {
                Ok(rule) => rule,
                Err(v) => {
                    wrong.push((r.id.clone(), v));
                    continue;
                }
            };
            if !rule.doc.spec.enabled || !may_carry(source, &rule) {
                continue;
            }
            if regex_bytes + rule.regex_bytes > REGEX_BYTES_MAX {
                let v = DetectionViolation::new("spec.rule", "max_regex_memory");
                wrong.push((r.id.clone(), vec![v]));
                continue;
            }
            regex_bytes += rule.regex_bytes;
            // The number stands for the rule: two may hold the same Sigma id.
            let mut one = rule.engine.rules()[0].clone();
            one.id = Some(names.len().to_string());
            compiled.push(one);
            fields.extend(rule.fields);
            names.push(name(&r.id, r.version));
        }
        let mut engine = Engine::new();
        engine.extend_compiled_rules(compiled);
        let set = Self {
            engine,
            names,
            fields: fields.into_iter().collect(),
        };
        Ok((set, wrong))
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn unseen(&self) -> Unseen {
        Unseen {
            fields: self.fields.clone(),
            events: 0,
        }
    }

    /// [`Self::find`] for each event, on every processor there is.
    pub fn find_all(&self, events: &[&[u8]], unseen: &mut Unseen) -> Vec<Vec<&str>> {
        if self.is_empty() {
            return vec![Vec::new(); events.len()];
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
                let found: Vec<_> = part.iter().map(|e| self.find(e, &mut seen)).collect();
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
        if self.is_empty() {
            return Vec::new();
        }
        let Ok(event @ Value::Object(_)) = serde_json::from_slice(event) else {
            return Vec::new();
        };
        let event = JsonEvent::borrow(&event);
        unseen.look(&event);
        let found = self.engine.evaluate(&event);
        let numbers = found
            .iter()
            .filter_map(|r| r.header.rule_id.as_ref()?.parse::<usize>().ok());
        numbers
            .filter_map(|n| Some(self.names.get(n)?.as_str()))
            .collect()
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
            .all(|(i, f)| f.len() == if i % 3 == 0 { 2 } else { 0 }));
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
