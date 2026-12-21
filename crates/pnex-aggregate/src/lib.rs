//! Events in, series out (live-monitoring.md D1392, D1393): counts, sums, minimums and
//! maximums by entity over fixed time steps. Declared, never a script. No event is kept:
//! only the fields the declaration names are read, then added up.
//!
//! The caller owns the source and the clock. It pushes events, closes the steps that are
//! over, writes their points, and only then commits its position. After a crash it reads
//! again from that position with the same `closed_before`: an event of a step already
//! written is dropped, so no event counts twice.

mod fields;
mod positions;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fields::{Cell, Fields};
pub use positions::Positions;
use serde::{Deserialize, Serialize};

/// Longest entity value kept, in bytes: an event cannot grow the memory by its text.
const VALUE_MAX: usize = 256;
/// A larger number is no measure: added up, it would pass what a float holds.
const NUMBER_MAX: f64 = 1e200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = SeriesTimeUnit))]
#[serde(rename_all = "snake_case")]
pub enum TimeUnit {
    #[default]
    Rfc3339,
    Seconds,
    Millis,
    Micros,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = SeriesFunction))]
#[serde(rename_all = "snake_case")]
pub enum Function {
    Count,
    Sum,
    Min,
    Max,
}

/// Keeps the events whose field has one of these values, as text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = SeriesFilter))]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub field: String,
    #[serde(rename = "in")]
    pub values: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = SeriesMeasure))]
#[serde(deny_unknown_fields)]
pub struct Measure {
    pub name: String,
    pub function: Function,
    /// The number read; none for a count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Filter>,
}

/// One part of what an entity is: the column it becomes, and where it is read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = SeriesPart))]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    pub field: String,
}

/// Fields are paths with dots: `user.name`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = SeriesSpec))]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub time: String,
    #[serde(default)]
    pub time_unit: TimeUnit,
    /// What an entity is: one series per distinct values of these fields.
    pub by: Vec<Part>,
    pub step_secs: u32,
    pub measures: Vec<Measure>,
    /// Entities of one step at most; the events of the others are counted as `overflow`.
    pub max_entities: usize,
}

impl Spec {
    /// First thing wrong, as `field token`.
    pub fn violation(&self) -> Option<&'static str> {
        if self.time.is_empty() {
            return Some("time required");
        }
        if self.by.is_empty() || self.by.iter().any(|p| p.field.is_empty()) {
            return Some("by required");
        }
        if !(1..=86_400).contains(&self.step_secs) {
            return Some("step_secs range:1:86400");
        }
        if self.max_entities == 0 {
            return Some("max_entities required");
        }
        if self.measures.is_empty() {
            return Some("measures required");
        }
        let mut names = BTreeSet::new();
        let columns = self.by.iter().map(|p| &p.name);
        let mut columns = columns.chain(self.measures.iter().map(|m| &m.name));
        if !columns.all(|n| !n.is_empty() && names.insert(n)) {
            return Some("names duplicate");
        }
        let wrong = |m: &Measure| (m.function == Function::Count) == m.field.is_some();
        self.measures
            .iter()
            .any(wrong)
            .then_some("measures.field invalid")
    }
}

/// The measures of one entity over one step, which starts at `at` (Unix seconds).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub at: i64,
    /// In the order of [`Spec::by`].
    pub entity: Vec<String>,
    /// In the order of [`Spec::measures`]; none when no event of the step had the number.
    pub values: Vec<Option<f64>>,
}

/// What some events add to one entity over one step: adding it to another of the same
/// entity and step gives what all their events give together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Partial {
    pub at: i64,
    pub entity: Vec<String>,
    /// In the order of [`Spec::measures`], as the three below.
    pub counts: Vec<f64>,
    pub sums: Vec<f64>,
    /// None when no event had the number.
    pub mins: Vec<Option<f64>>,
    pub maxs: Vec<Option<f64>>,
}

impl Partial {
    pub fn row(self, measures: &[Measure]) -> Row {
        let value = |(i, m): (usize, &Measure)| match m.function {
            Function::Count => Some(self.counts[i]),
            _ if self.counts[i] == 0.0 => None,
            Function::Sum => Some(self.sums[i]),
            Function::Min => self.mins[i],
            Function::Max => self.maxs[i],
        };
        Row {
            at: self.at,
            values: measures.iter().enumerate().map(value).collect(),
            entity: self.entity,
        }
    }
}

/// What a rule matched, over one step for one entity: adding the counts of two of the same
/// gives what all their events give together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub at: i64,
    pub rule: String,
    /// In the order of [`Spec::by`]; empty where the events had no value.
    pub entity: Vec<String>,
    pub count: u64,
}

/// Entities a step keeps for its findings. Past them a rule still tells what it found,
/// without the entity.
const FOUND_MAX: usize = 10_000;

/// What became of the events, since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub counted: u64,
    /// No JSON, no time, or no entity.
    pub unreadable: u64,
    /// Of a step already closed.
    pub late: u64,
    /// Dated after the clock of the caller.
    pub future: u64,
    /// Of an entity past [`Spec::max_entities`].
    pub overflow: u64,
}

#[derive(Debug, Clone, Copy)]
struct Sum {
    count: u64,
    sum: f64,
    min: f64,
    max: f64,
}

const EMPTY: Sum = Sum {
    count: 0,
    sum: 0.0,
    min: f64::INFINITY,
    max: f64::NEG_INFINITY,
};

impl Sum {
    fn add(&mut self, v: f64) {
        self.count += 1;
        self.sum += v;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
    }

    /// `None` when no event of the step had the measure. A count of none is 0.
    fn value(&self, f: Function) -> Option<f64> {
        match f {
            Function::Count => Some(self.count as f64),
            _ if self.count == 0 => None,
            Function::Sum => Some(self.sum),
            Function::Min => Some(self.min),
            Function::Max => Some(self.max),
        }
    }
}

pub struct Aggregator {
    spec: Spec,
    fields: Fields,
    /// Where each measure reads its number and its filter.
    reads: Vec<(Option<usize>, Option<usize>)>,
    steps: BTreeMap<i64, HashMap<String, Vec<Sum>>>,
    closed_before: i64,
    stats: Stats,
    /// Reused between events.
    key: String,
    /// The open step of the last event pushed.
    last: Option<i64>,
    /// By step, then by rule and entity.
    found: BTreeMap<i64, HashMap<(String, String), u64>>,
}

impl Aggregator {
    /// `closed_before`: what [`Self::closed_before`] said when the position the caller
    /// reads from was committed; 0 for a first run.
    pub fn new(spec: Spec, closed_before: i64) -> Result<Self, &'static str> {
        if let Some(v) = spec.violation() {
            return Err(v);
        }
        let mut fields = Fields::default();
        fields.slot(&spec.time);
        for b in &spec.by {
            fields.slot(&b.field);
        }
        let reads = spec
            .measures
            .iter()
            .map(|m| {
                let only = m.only.as_ref().map(|f| fields.slot(&f.field));
                (m.field.as_ref().map(|f| fields.slot(f)), only)
            })
            .collect();
        Ok(Self {
            spec,
            fields,
            reads,
            steps: BTreeMap::new(),
            closed_before,
            stats: Stats::default(),
            key: String::new(),
            last: None,
            found: BTreeMap::new(),
        })
    }

    /// Adds one event; `now` is the clock, in Unix seconds. An event dated after the step
    /// that follows is refused: it would close every step before it. Gives the time of the
    /// event when its step is open, for [`Positions::read`].
    pub fn push(&mut self, event: &[u8], now: i64) -> Option<i64> {
        self.last = None;
        let Some(cells) = self.fields.read(event) else {
            self.stats.unreadable += 1;
            return None;
        };
        let cell = |path: &str| cells[self.fields.known(path)].as_ref();
        let Some(at) = cell(&self.spec.time).and_then(|c| c.time(self.spec.time_unit)) else {
            self.stats.unreadable += 1;
            return None;
        };
        let step = i64::from(self.spec.step_secs);
        let start = at.div_euclid(step) * step;
        if start < self.closed_before {
            self.stats.late += 1;
            return None;
        }
        if start > now + step {
            self.stats.future += 1;
            return None;
        }
        self.key.clear();
        let mut named = true;
        for b in &self.spec.by {
            match cell(&b.field) {
                Some(c) => c.with_text(|t| push_part(&mut self.key, t)),
                None => {
                    named = false;
                    push_part(&mut self.key, "");
                }
            }
        }
        self.last = Some(start);
        if !named {
            self.stats.unreadable += 1;
            return Some(at);
        }
        let entities = self.steps.entry(start).or_default();
        if !entities.contains_key(&self.key) {
            if entities.len() >= self.spec.max_entities {
                self.stats.overflow += 1;
                return Some(at);
            }
            entities.insert(self.key.clone(), vec![EMPTY; self.spec.measures.len()]);
        }
        let sums = entities.get_mut(&self.key).expect("inserted above");
        for ((m, (number, only)), sum) in self.spec.measures.iter().zip(&self.reads).zip(sums) {
            if let (Some(f), Some(slot)) = (&m.only, only) {
                let kept = cells[*slot]
                    .as_ref()
                    .is_some_and(|c| c.with_text(|t| f.values.contains(t)));
                if !kept {
                    continue;
                }
            }
            match number {
                None => sum.add(1.0),
                Some(slot) => {
                    let number = cells[*slot].as_ref().and_then(Cell::number);
                    if let Some(v) = number.filter(|v| v.abs() <= NUMBER_MAX) {
                        sum.add(v);
                    }
                }
            }
        }
        self.stats.counted += 1;
        Some(at)
    }

    /// Notes that a rule matched the last event pushed, even one whose entity is not
    /// counted: hiding behind many entities hides nothing. An event of a closed step is
    /// dropped, as in the sums.
    pub fn found(&mut self, rule: &str) {
        if let Some(event) = self.last_event() {
            self.found_in(rule, &event);
        }
    }

    /// The step and the entity of the last event pushed, for [`Self::found_in`].
    pub fn last_event(&self) -> Option<(i64, String)> {
        Some((self.last?, self.key.clone()))
    }

    /// [`Self::found`] for an event pushed before, until [`Self::close_found`] takes its step.
    pub fn found_in(&mut self, rule: &str, (at, entity): &(i64, String)) {
        let step = self.found.entry(*at).or_default();
        let mut key = (rule.to_string(), entity.clone());
        if step.len() >= FOUND_MAX && !step.contains_key(&key) {
            key.1 = "0:".repeat(self.spec.by.len());
        }
        *step.entry(key).or_default() += 1;
    }

    /// What the rules found in the steps closed so far, oldest first.
    pub fn close_found(&mut self) -> Vec<Found> {
        let open = self.found.split_off(&self.closed_before);
        let over = std::mem::replace(&mut self.found, open);
        Self::all_found(over)
    }

    /// What the rules found, for a caller that keeps the open steps itself.
    pub fn take_found(&mut self) -> Vec<Found> {
        Self::all_found(std::mem::take(&mut self.found))
    }

    fn all_found(steps: BTreeMap<i64, HashMap<(String, String), u64>>) -> Vec<Found> {
        let each = steps.into_iter();
        let each = each.flat_map(|(at, found)| found.into_iter().map(move |f| (at, f)));
        each.map(|(at, ((rule, key), count))| Found {
            at,
            rule,
            entity: parts(&key),
            count,
        })
        .collect()
    }

    /// Ends the steps that are over at `time` (Unix seconds) and gives their rows, oldest
    /// first. A later event of one of them is late.
    pub fn close(&mut self, time: i64) -> Vec<Row> {
        let step = i64::from(self.spec.step_secs);
        let before = time.div_euclid(step) * step;
        if before <= self.closed_before {
            return Vec::new();
        }
        self.closed_before = before;
        let open = self.steps.split_off(&before);
        let over = std::mem::replace(&mut self.steps, open);
        let mut out = Vec::new();
        for (at, entities) in over {
            out.extend(entities.into_iter().map(|(key, sums)| {
                Row {
                    at,
                    entity: parts(&key),
                    values: self
                        .spec
                        .measures
                        .iter()
                        .zip(&sums)
                        .map(|(m, sum)| sum.value(m.function))
                        .collect(),
                }
            }));
        }
        out
    }

    /// What the events pushed add up to, for a caller that keeps the open steps itself.
    pub fn take(&mut self) -> Vec<Partial> {
        let steps = std::mem::take(&mut self.steps).into_iter();
        let all = steps.flat_map(|(at, entities)| entities.into_iter().map(move |e| (at, e)));
        all.map(|(at, (key, sums))| Partial {
            at,
            entity: parts(&key),
            counts: sums.iter().map(|s| s.count as f64).collect(),
            sums: sums.iter().map(|s| s.sum).collect(),
            mins: sums
                .iter()
                .map(|s| (s.count > 0).then_some(s.min))
                .collect(),
            maxs: sums
                .iter()
                .map(|s| (s.count > 0).then_some(s.max))
                .collect(),
        })
        .collect()
    }

    /// Start of the first step still open to events: committed with the position.
    pub fn closed_before(&self) -> i64 {
        self.closed_before
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }
}

/// `3:abc`: no value can pass for two.
fn push_part(key: &mut String, value: &str) {
    use std::fmt::Write;
    let end = value.floor_char_boundary(VALUE_MAX);
    let _ = write!(key, "{end}:");
    // PostgreSQL refuses a NUL, and with it every row of the step.
    key.extend(
        value[..end]
            .chars()
            .map(|c| if c == '\0' { ' ' } else { c }),
    );
}

fn parts(mut key: &str) -> Vec<String> {
    let mut out = Vec::new();
    while let Some((len, rest)) = key.split_once(':') {
        let (value, next) = rest.split_at(len.parse().unwrap_or(rest.len()));
        out.push(value.to_string());
        key = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const T: i64 = 1_797_674_400;

    fn spec(v: Value) -> Spec {
        serde_json::from_value(v).unwrap()
    }

    fn logins() -> Spec {
        spec(json!({
            "time": "at", "time_unit": "seconds", "by": [{"name": "account", "field": "user.name"}, {"name": "host", "field": "host"}],
            "step_secs": 60, "max_entities": 3,
            "measures": [
                {"name": "failures", "function": "count",
                 "only": {"field": "outcome", "in": ["failure", "denied"]}},
                {"name": "bytes", "function": "sum", "field": "bytes"},
                {"name": "slowest", "function": "max", "field": "ms"},
                {"name": "fastest", "function": "min", "field": "ms"}
            ]
        }))
    }

    fn push(a: &mut Aggregator, v: Value) {
        a.push(v.to_string().as_bytes(), T + 60);
    }

    fn values(rows: &[Row], measure: &str) -> Vec<(String, i64, f64)> {
        let i = logins()
            .measures
            .iter()
            .position(|m| m.name == measure)
            .unwrap();
        let mut out: Vec<_> = rows
            .iter()
            .filter_map(|r| Some((r.entity.join("/"), r.at - T, r.values[i]?)))
            .collect();
        out.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
        out
    }

    #[test]
    fn events_add_up_by_entity_and_step() {
        let mut a = Aggregator::new(logins(), 0).unwrap();
        let event = |s: i64, user: &str, outcome: &str, ms: f64| {
            json!({"noise": {"user": [1, {"name": "x"}]},
            "at": T + s, "user": {"name": user, "id": 4}, "host": "h1", "outcome": outcome,
            "bytes": 10, "ms": ms})
        };
        push(&mut a, event(0, "ada", "failure", 5.0));
        push(&mut a, event(59, "ada", "denied", 1.5));
        push(&mut a, event(30, "bob", "success", 9.0));
        push(&mut a, event(60, "ada", "failure", 2.0));
        let first = a.close(T + 119);
        let (ada, bob) = ("ada/h1".to_string(), "bob/h1".to_string());
        // A count of none is a point: the series goes on at 0.
        let failures = [(ada.clone(), 0, 2.0), (bob.clone(), 0, 0.0)];
        assert_eq!(values(&first, "failures"), failures);
        assert_eq!(
            values(&first, "bytes"),
            [(ada.clone(), 0, 20.0), (bob.clone(), 0, 10.0)]
        );
        assert_eq!(
            values(&first, "slowest"),
            [(ada.clone(), 0, 5.0), (bob.clone(), 0, 9.0)]
        );
        assert_eq!(
            values(&first, "fastest"),
            [(ada.clone(), 0, 1.5), (bob, 0, 9.0)]
        );
        assert!(a.close(T + 119).is_empty(), "closed once");
        assert_eq!(values(&a.close(T + 120), "failures"), [(ada, 60, 1.0)]);
        assert_eq!(a.stats().counted, 4);
    }

    #[test]
    fn what_a_rule_finds_follows_the_steps() {
        let mut a = Aggregator::new(logins(), T).unwrap();
        let event = |at: i64, user: &str| json!({"at": at, "user": {"name": user}, "host": "h"});
        for (at, user) in [
            (T, "ada"),
            (T, "ada"),
            (T + 60, "ada"),
            (T - 1, "late"),
            (T, "b"),
            (T, "c"),
            // Past the entities counted, and without a name: still found.
            (T, "hidden"),
        ] {
            push(&mut a, event(at, user));
            a.found("r1");
        }
        push(&mut a, json!({"at": T, "host": "h"}));
        a.found("r1");
        push(&mut a, json!({"user": {"name": "no time"}}));
        a.found("r1");
        assert!(a.close_found().is_empty(), "the step is open");
        a.close(T + 60);
        let mut found: Vec<_> = a
            .close_found()
            .into_iter()
            .map(|f| (f.at - T, f.rule, f.entity.join("/"), f.count))
            .collect();
        found.sort();
        let one = |who: &str, n| (0, "r1".to_string(), format!("{who}/h"), n);
        assert_eq!(
            found,
            [
                one("", 1),
                one("ada", 2),
                one("b", 1),
                one("c", 1),
                one("hidden", 1)
            ]
        );
        assert_eq!(a.take_found().len(), 1);
        assert!(a.close_found().is_empty());
    }

    #[test]
    fn many_entities_never_hide_a_rule() {
        let mut a = Aggregator::new(logins(), 0).unwrap();
        for i in 0..FOUND_MAX + 5 {
            push(
                &mut a,
                json!({"at": T, "user": {"name": i.to_string()}, "host": "h"}),
            );
            a.found("r1");
        }
        let found = a.take_found();
        let total: u64 = found.iter().map(|f| f.count).sum();
        assert_eq!(total as usize, FOUND_MAX + 5);
        assert!(found.iter().any(|f| f.entity == ["", ""] && f.count == 5));
    }

    #[test]
    fn sums_taken_give_the_rows_of_the_same_events() {
        let event =
            json!({"at": T, "user": {"name": "ada"}, "host": "h", "outcome": "failure", "ms": 3});
        let (mut whole, mut open) = (
            Aggregator::new(logins(), 0).unwrap(),
            Aggregator::new(logins(), 0).unwrap(),
        );
        push(&mut whole, event.clone());
        push(&mut open, event);
        let taken = open.take().into_iter().map(|p| p.row(&logins().measures));
        assert_eq!(taken.collect::<Vec<_>>(), whole.close(T + 60));
        assert!(open.close(T + 60).is_empty(), "taken once");
    }

    #[test]
    fn a_crash_neither_loses_nor_doubles_an_event() {
        let event = |s: i64| json!({"at": T + s, "user": {"name": "ada"}, "host": "h", "outcome": "failure"});
        // Out of order around the limit of the step.
        let log = [event(10), event(61), event(20), event(70), event(80)];
        let mut a = Aggregator::new(logins(), 0).unwrap();
        log[..4].iter().for_each(|e| push(&mut a, e.clone()));
        assert_eq!(values(&a.close(T + 60), "failures")[0].2, 2.0);
        // Crash. The position committed is before the first event of the open step: the
        // events from 61 come again, one of them of the step already written.
        let mut b = Aggregator::new(logins(), a.closed_before()).unwrap();
        log[1..].iter().for_each(|e| push(&mut b, e.clone()));
        let again = values(&b.close(T + 120), "failures");
        assert_eq!(again, [("ada/h".to_string(), 60, 3.0)]);
        assert_eq!(b.stats().late, 1);
    }

    #[test]
    fn what_cannot_count_is_counted_apart() {
        let mut a = Aggregator::new(logins(), T).unwrap();
        let event = |s: i64, user: Value| json!({"at": T + s, "user": {"name": user}, "host": "h"});
        a.push(b"not json", T);
        a.push(b"[1]", T);
        push(&mut a, json!({"at": T, "host": "h"}));
        push(
            &mut a,
            json!({"at": "soon", "user": {"name": "a"}, "host": "h"}),
        );
        push(&mut a, event(-1, json!("a")));
        push(&mut a, event(86_400 * 365, json!("a")));
        for i in 0..5 {
            push(&mut a, event(0, json!(i)));
        }
        // The entities that were there still count.
        push(&mut a, event(0, json!(0)));
        let want = Stats {
            counted: 4,
            unreadable: 4,
            late: 1,
            future: 1,
            overflow: 2,
        };
        assert_eq!(a.stats(), want);
    }

    #[test]
    fn an_entity_value_never_passes_for_another() {
        let mut a = Aggregator::new(logins(), 0).unwrap();
        for (user, host) in [("a", "b1:c"), ("a1:b", "c"), ("é:\"\\\n", "")] {
            push(
                &mut a,
                json!({"at": T, "user": {"name": user}, "host": host}),
            );
        }
        let points = a.close(T + 60);
        let mut seen: Vec<_> = points.iter().map(|p| p.entity.clone()).collect();
        seen.sort();
        assert_eq!(seen, [["a", "b1:c"], ["a1:b", "c"], ["é:\"\\\n", ""]]);
        // A long one is cut, on a character.
        push(
            &mut a,
            json!({"at": T + 60, "user": {"name": "é".repeat(500)}, "host": "h"}),
        );
        assert_eq!(a.close(T + 120)[0].entity[0], "é".repeat(128));
    }

    #[test]
    fn no_event_makes_a_step_the_database_refuses() {
        let mut a = Aggregator::new(logins(), 0).unwrap();
        for bytes in [
            json!(1e308),
            json!(-1e308),
            json!("inf"),
            json!("NaN"),
            json!(4),
        ] {
            let user = json!({"name": "a\0b"});
            push(
                &mut a,
                json!({"at": T, "user": user, "host": "h", "bytes": bytes}),
            );
        }
        let rows = a.close(T + 60);
        assert_eq!(values(&rows, "bytes"), [("a b/h".to_string(), 0, 4.0)]);
    }

    #[test]
    fn times_are_read_in_their_unit() {
        for (unit, at) in [
            ("rfc3339", json!("2026-12-19T11:00:00.5+01:00")),
            ("seconds", json!(T as f64 + 0.5)),
            ("millis", json!(T * 1000)),
            ("micros", json!(T * 1_000_000)),
        ] {
            let mut s = logins();
            s.time_unit = serde_json::from_value(json!(unit)).unwrap();
            let mut a = Aggregator::new(s, 0).unwrap();
            push(
                &mut a,
                json!({"at": at, "user": {"name": "a"}, "host": "h"}),
            );
            assert_eq!(a.close(T + 60)[0].at, T, "{unit}");
        }
    }

    #[test]
    fn numbers_survive_arbitrary_precision() {
        let n = |t: &str| json!({"$serde_json::private::Number": t});
        let mut a = Aggregator::new(logins(), 0).unwrap();
        let event = |ms: &str| {
            json!({"at": n(&T.to_string()), "user": {"name": n("42")}, "host": "h",
            "bytes": n("-3"), "ms": n(ms)})
        };
        push(&mut a, event("1.5"));
        push(&mut a, event("7"));
        let points = a.close(T + 60);
        let one = |m: &str| values(&points, m)[0].clone();
        assert_eq!(one("slowest"), ("42/h".into(), 0, 7.0));
        assert_eq!(one("bytes").2, -6.0);
    }

    #[test]
    fn a_wrong_declaration_is_refused() {
        let with = |k: &str, v: Value| {
            let mut s = serde_json::to_value(logins()).unwrap();
            s[k] = v;
            Aggregator::new(spec(s), 0).err()
        };
        assert_eq!(with("by", json!([])), Some("by required"));
        assert_eq!(with("step_secs", json!(0)), Some("step_secs range:1:86400"));
        assert_eq!(with("measures", json!([])), Some("measures required"));
        let twice = json!([{"name": "host", "function": "count"}]);
        assert_eq!(with("measures", twice), Some("names duplicate"));
        let no_field = json!([{"name": "x", "function": "sum"}]);
        assert_eq!(with("measures", no_field), Some("measures.field invalid"));
        assert_eq!(with("step_secs", json!(60)), None);
    }
}
