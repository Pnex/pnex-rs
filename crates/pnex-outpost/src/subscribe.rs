//! Follows a stream of the client's Kafka and adds it up as series (live-monitoring.md
//! D1392, D1393): the events stay here, only finished steps leave.
//!
//! The position is committed to Kafka once the server kept the steps it covers, with the
//! steps closed next to it: a crash reads again and counts no event twice.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pnex_aggregate::{Aggregator, Positions};
use pnex_core::detection::DetectionFinding;
use pnex_core::outposts::{OutpostRules, OutpostSeries, OutpostSeriesRow, CHAINS_MAX_BYTES};
use pnex_detect::stream::{named, Kept, RuleSet, Unseen};
use rdkafka::consumer::{BaseConsumer, CommitMode, Consumer};
use rdkafka::error::KafkaError;
use rdkafka::{ClientConfig, Message, Offset, TopicPartitionList};

use crate::policy::{From, Kafka, Subscription, Tls};

const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// A broker that just started has no coordinator for a few seconds.
const COORDINATOR_TRIES: u32 = 10;
const CLOSE_EVERY: Duration = Duration::from_millis(250);
/// Partitions added to a topic are read from the next check.
const PARTITIONS_EVERY: Duration = Duration::from_secs(300);
/// Events the rules read together, on several processors.
pub(crate) const READ_AT_ONCE: usize = 2048;
/// A rule turned on runs after this long at most.
const RULES_EVERY: Duration = Duration::from_secs(60);

/// What a subscription tells and asks outside of Kafka.
pub trait Outside {
    /// Gives a finished step to the server, until it keeps it. `false`: stop.
    fn keep(&self, step: OutpostSeries) -> bool;
    /// Events the source dropped before they were read, when it says how many.
    fn lost(&self, events: Option<i64>);
    /// Start of the first step the server has not kept. `first`: where a subscription
    /// followed for the first time begins; none, at the oldest event.
    fn started(&self, first: Option<i64>) -> Result<Option<i64>, String>;
    /// The detection rules of the subscription; none when `digest` still names them. With
    /// `before`, the state of its chains at that time comes too.
    fn rules(
        &self,
        digest: Option<&str>,
        before: Option<i64>,
    ) -> Result<Option<OutpostRules>, String>;
    /// How many rules run from now on, and the ids of those that cannot.
    fn watching(&self, rules: usize, refused: Vec<String>);
}

/// The detection rules of one subscription, as they run on its events.
pub(crate) struct Watch {
    digest: Option<String>,
    set: Option<(RuleSet, Unseen)>,
    asked: Instant,
    /// What the chains read of the events of the open steps: their time, and their step and
    /// entity in the sums.
    pending: Vec<(i64, Kept, (i64, String))>,
}

/// Events of the open steps a chain reads, at most: past them, the chains miss events.
// shortcut: a burst of more matched events in one step is cut; keep them on disk if a
// client's chains read rules that match that often.
const PENDING_MAX: usize = 1_000_000;

impl Watch {
    /// No event passes before the rules are known, when the policy lets them run. `before`:
    /// start of the first step not kept, where the chains start again.
    pub(crate) fn start(
        sub: &Subscription,
        out: &impl Outside,
        before: i64,
    ) -> Result<Self, String> {
        let mut watch = Self {
            digest: None,
            set: None,
            asked: Instant::now(),
            pending: Vec::new(),
        };
        if sub.detections {
            watch.ask(out, Some(before))?;
        }
        Ok(watch)
    }

    fn ask(&mut self, out: &impl Outside, before: Option<i64>) -> Result<(), String> {
        self.asked = Instant::now();
        let Some(given) = out.rules(self.digest.as_deref(), before)? else {
            return Ok(());
        };
        let (mut set, refused) = RuleSet::new(&given.source, &given.rules, &given.today)
            .map_err(|v| format!("rules: {} {}", v.path, v.code))?;
        out.watching(set.len(), refused.into_iter().map(|(id, _)| id).collect());
        // The open chains go on under the new rules, or start from where the server kept them.
        let held = self.chains().map(|c| c.state()).or(given.chains);
        if let (Some(chains), Some(state)) = (set.chains(), held) {
            chains.restore(state);
        }
        let unseen = set.unseen();
        self.set = (!set.is_empty()).then_some((set, unseen));
        self.digest = Some(given.digest);
        Ok(())
    }

    fn chains(&mut self) -> Option<&mut pnex_detect::stream::Chains> {
        self.set.as_mut()?.0.chains()
    }

    /// Takes the rules that changed. Those it has go on running when nobody answers.
    pub(crate) fn refresh(&mut self, sub: &Subscription, out: &impl Outside) {
        if sub.detections && self.asked.elapsed() > RULES_EVERY {
            let _ = self.ask(out, None);
        }
    }

    /// Adds events up, with what the rules find in them. Gives the time of each.
    pub(crate) fn push(&mut self, events: &[&[u8]], sums: &mut Aggregator) -> Vec<Option<i64>> {
        let found = match &mut self.set {
            Some((set, unseen)) => set.find_all(events, unseen),
            None => Vec::new(),
        };
        let mut found = found.into_iter();
        let at = now();
        let each = events.iter().map(|event| {
            let time = sums.push(event, at);
            let (rules, kept) = found.next().unwrap_or_default();
            for rule in rules {
                sums.found(rule);
            }
            let event = time.zip(kept).zip(sums.last_event());
            if let Some(((time, kept), event)) = event {
                if self.pending.len() < PENDING_MAX {
                    self.pending.push((time, kept, event));
                }
            }
            time
        });
        each.collect()
    }

    /// Gives the chains the events of the steps closed before `before`, in their time. Tells
    /// their state at the end of each of these steps.
    fn chain(&mut self, sums: &mut Aggregator, step: i64) -> BTreeMap<i64, serde_json::Value> {
        let before = sums.closed_before();
        let split = {
            self.pending.sort_by_key(|p| p.0);
            self.pending.partition_point(|p| p.0 < before)
        };
        let ready: Vec<_> = self.pending.drain(..split).collect();
        let mut states = BTreeMap::new();
        let Some(chains) = self.chains() else {
            return states;
        };
        let mut steps: Vec<i64> = ready.iter().map(|p| p.2 .0).collect();
        steps.dedup();
        let mut ready = ready.into_iter().peekable();
        for at in steps {
            while let Some((time, kept, event)) = ready.next_if(|p| p.0 < at + step) {
                for chain in chains.feed(time, kept) {
                    sums.found_in(&chain, &event);
                }
            }
            let state = chains.state();
            if state.to_string().len() <= CHAINS_MAX_BYTES {
                states.insert(at, state);
            }
        }
        states
    }

    fn unseen(&self) -> Option<Vec<String>> {
        let (_, unseen) = self.set.as_ref()?;
        Some(unseen.fields.iter().take(UNSEEN_MAX).cloned().collect())
    }
}

/// Fields told as never seen: enough to see that a stream names them another way.
const UNSEEN_MAX: usize = 200;

pub(crate) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn failed(e: KafkaError) -> String {
    format!("kafka: {e}")
}

fn consumer(kafka: &Kafka, group: &str) -> Result<BaseConsumer, String> {
    let mut c = ClientConfig::new();
    c.set("bootstrap.servers", kafka.brokers.join(","))
        .set("group.id", group)
        .set("client.id", "pnex-outpost")
        .set("enable.auto.commit", "false")
        .set("enable.partition.eof", "true")
        // A position Kafka no longer keeps resumes at its oldest event, not at the newest.
        .set("auto.offset.reset", "earliest")
        .set("queued.max.messages.kbytes", "32768")
        // Else a reader that is behind rests one second each time its queue is full.
        .set("fetch.queue.backoff.ms", "10");
    let account = kafka.username.as_ref().zip(kafka.password_file.as_ref());
    c.set(
        "security.protocol",
        match (kafka.tls, account.is_some()) {
            (Tls::Verify, true) => "sasl_ssl",
            (Tls::Verify, false) => "ssl",
            (Tls::Disable, true) => "sasl_plaintext",
            (Tls::Disable, false) => "plaintext",
        },
    );
    if kafka.tls == Tls::Verify {
        let ca = kafka.ca_file.as_ref().map(|p| p.display().to_string());
        c.set("ssl.ca.location", ca.unwrap_or_else(|| "probe".into()));
    }
    if let Some((user, file)) = account {
        c.set("sasl.mechanism", kafka.mechanism.as_str())
            .set("sasl.username", user)
            .set("sasl.password", crate::secret(file)?);
    }
    c.create().map_err(failed)
}

fn partitions(c: &BaseConsumer, topic: &str) -> Result<Vec<i32>, String> {
    let found = c.fetch_metadata(Some(topic), ASK_TIMEOUT).map_err(failed)?;
    let ids = found.topics().iter().flat_map(|t| t.partitions());
    let ids: Vec<i32> = ids.map(|p| p.id()).collect();
    if ids.is_empty() {
        return Err("kafka: topic not found".into());
    }
    Ok(ids)
}

/// Commits the offset to read again from, and the steps closed, in one write.
fn commit(
    c: &BaseConsumer,
    topic: &str,
    offsets: &[(i32, i64)],
    closed_before: i64,
) -> Result<(), String> {
    if offsets.is_empty() {
        return Ok(());
    }
    let mut to = TopicPartitionList::new();
    for (p, offset) in offsets {
        let mut e = to.add_partition(topic, *p);
        e.set_offset(Offset::Offset(*offset)).map_err(failed)?;
        e.set_metadata(closed_before.to_string());
    }
    c.commit(&to, CommitMode::Sync).map_err(failed)
}

/// Where each partition starts, and the steps already closed.
fn start(
    c: &BaseConsumer,
    sub: &Subscription,
    ids: &[i32],
    out: &impl Outside,
) -> Result<(TopicPartitionList, i64), String> {
    let mut asked = TopicPartitionList::new();
    for p in ids {
        asked.add_partition(&sub.topic, *p);
    }
    let mut tried = 1;
    let known = loop {
        match c.committed_offsets(asked.clone(), ASK_TIMEOUT) {
            Ok(known) => break known,
            Err(_) if tried < COORDINATOR_TRIES => {
                tried += 1;
                std::thread::sleep(Duration::from_secs(1));
            }
            Err(e) => return Err(failed(e)),
        }
    };
    let committed = |p: i32| match known.find_partition(&sub.topic, p)?.offset() {
        Offset::Offset(o) => Some(o),
        _ => None,
    };
    let first_run = ids.iter().all(|p| committed(*p).is_none());
    let elements = known.elements();
    let closed = elements.iter().filter_map(|e| e.metadata().parse().ok());
    let closed_before = match closed.max() {
        Some(closed) => closed,
        // The step under way was not followed from its start: its counts would be short.
        None if sub.from == From::Now => {
            let step = i64::from(sub.spec.step_secs);
            (now().div_euclid(step) + 1) * step
        }
        None => 0,
    };
    let mut lost = 0;
    let mut offsets = Vec::new();
    for p in ids {
        let (low, high) = c
            .fetch_watermarks(&sub.topic, *p, ASK_TIMEOUT)
            .map_err(failed)?;
        offsets.push((
            *p,
            match committed(*p) {
                Some(o) => {
                    lost += (low - o).max(0);
                    o.max(low)
                }
                None if first_run && sub.from == From::Now => high,
                // A partition added since: everything in it is new.
                None => low,
            },
        ));
    }
    if lost > 0 {
        out.lost(Some(lost));
    }
    // Kept at once: an empty partition must not look new at the next start.
    commit(c, &sub.topic, &offsets, closed_before)?;
    let mut from = TopicPartitionList::new();
    for (p, offset) in offsets {
        from.add_partition_offset(&sub.topic, p, Offset::Offset(offset))
            .map_err(failed)?;
    }
    Ok((from, closed_before))
}

/// Ends the steps over at `time`: one message each, oldest first, with what the rules found.
pub(crate) fn close(
    name: &str,
    sums: &mut Aggregator,
    watch: &mut Watch,
    time: i64,
    step: i64,
) -> Vec<OutpostSeries> {
    let mut out = BTreeMap::new();
    let unseen = watch.unseen();
    let empty = |at| OutpostSeries {
        name: name.into(),
        at,
        rows: Vec::new(),
        findings: Vec::new(),
        unseen: unseen.clone(),
        chains: None,
    };
    for row in sums.close(time) {
        let step = out.entry(row.at).or_insert_with(|| empty(row.at));
        step.rows.push(OutpostSeriesRow {
            entity: row.entity,
            values: row.values,
        });
    }
    for (at, state) in watch.chain(sums, step) {
        out.entry(at).or_insert_with(|| empty(at)).chains = Some(state);
    }
    for f in sums.close_found() {
        let Some((id, version)) = named(&f.rule) else {
            continue;
        };
        let step = out.entry(f.at).or_insert_with(|| empty(f.at));
        step.findings.push(DetectionFinding {
            rule: id.into(),
            version,
            entity: f.entity,
            count: i64::try_from(f.count).unwrap_or(i64::MAX),
        });
    }
    out.into_values().collect()
}

/// Follows the stream until `stop`, or until its partitions change. An error leaves the
/// position where the last kept step put it.
// shortcut: a catch-up over days keeps in memory the steps one partition read ahead of the
// slowest; pause the partitions ahead when a client has enough history for it to matter.
pub fn follow(
    sub: &Subscription,
    kafka: &Kafka,
    group: &str,
    out: &impl Outside,
    stop: &AtomicBool,
) -> Result<(), String> {
    let c = consumer(kafka, group)?;
    let ids = partitions(&c, &sub.topic)?;
    let (from, closed_before) = start(&c, sub, &ids, out)?;
    let mut sums = Aggregator::new(sub.spec.clone(), closed_before)?;
    let mut watch = Watch::start(sub, out, closed_before)?;
    let mut positions = Positions::new(sub.spec.step_secs, ids.iter().copied());
    c.assign(&from).map_err(failed)?;
    let (mut closed_at, mut checked_at) = (Instant::now(), Instant::now());
    while !stop.load(Ordering::Relaxed) {
        let mut read = Vec::new();
        let mut wait = Duration::from_millis(100);
        let other = loop {
            match c.poll(wait) {
                Some(Ok(m)) => read.push(m),
                other => break other,
            }
            if read.len() == READ_AT_ONCE {
                break None;
            }
            wait = Duration::ZERO;
        };
        let events: Vec<&[u8]> = read
            .iter()
            .map(|m| m.payload().unwrap_or_default())
            .collect();
        for (m, at) in read.iter().zip(watch.push(&events, &mut sums)) {
            positions.read(m.partition(), m.offset(), at);
        }
        match other {
            Some(Err(KafkaError::PartitionEOF(p))) => positions.caught_up(p),
            Some(Err(e)) => return Err(failed(e)),
            _ => {}
        }
        if closed_at.elapsed() < CLOSE_EVERY {
            continue;
        }
        closed_at = Instant::now();
        let before = sums.closed_before();
        let time = positions.time(now()) - i64::from(sub.grace_secs);
        let step = i64::from(sub.spec.step_secs);
        let over = close(&sub.name, &mut sums, &mut watch, time, step);
        if sums.closed_before() > before {
            for step in over {
                if !out.keep(step) {
                    return Ok(());
                }
            }
            let closed = sums.closed_before();
            commit(&c, &sub.topic, &positions.commit(closed), closed)?;
        }
        watch.refresh(sub, out);
        if checked_at.elapsed() > PARTITIONS_EVERY {
            checked_at = Instant::now();
            if partitions(&c, &sub.topic)? != ids {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rdkafka::mocking::MockCluster;
    use rdkafka::producer::{BaseRecord, DefaultProducerContext, Producer, ThreadedProducer};
    use serde_json::json;

    use super::*;

    const STEP: i64 = 10;

    #[derive(Default)]
    struct Server {
        kept: Mutex<BTreeMap<(i64, String), f64>>,
        /// Events the rule matched, by step and entity.
        found: Mutex<BTreeMap<(i64, String), i64>>,
        /// Steps taken before the line is cut.
        room: Mutex<usize>,
        /// State of the chains at the end of each step, and what they found.
        chains: Mutex<BTreeMap<i64, serde_json::Value>>,
        chained: Mutex<Vec<(String, i64)>>,
    }

    impl Outside for Server {
        fn keep(&self, step: OutpostSeries) -> bool {
            let mut room = self.room.lock().unwrap();
            if *room == 0 {
                return false;
            }
            *room -= 1;
            assert_eq!(
                step.unseen.as_deref(),
                Some(["never".to_string()].as_slice())
            );
            if let Some(state) = step.chains {
                self.chains.lock().unwrap().insert(step.at + STEP, state);
            }
            for f in step.findings {
                if f.rule != "r1" {
                    self.chained.lock().unwrap().push((f.rule, f.count));
                    continue;
                }
                assert_eq!((f.rule.as_str(), f.version), ("r1", 2));
                let key = (step.at, f.entity[0].clone());
                let again = self.found.lock().unwrap().insert(key, f.count);
                assert!(again.is_none_or(|n| n == f.count));
            }
            for r in step.rows {
                let again = self
                    .kept
                    .lock()
                    .unwrap()
                    .insert((step.at, r.entity[0].clone()), r.values[0].unwrap());
                // The server drops a step it has: here the same values must come back.
                assert!(again.is_none_or(|v| Some(v) == r.values[0]));
            }
            true
        }
        fn lost(&self, events: Option<i64>) {
            panic!("{events:?} lost");
        }
        fn started(&self, _: Option<i64>) -> Result<Option<i64>, String> {
            unreachable!("Kafka keeps its own position");
        }
        fn rules(
            &self,
            digest: Option<&str>,
            before: Option<i64>,
        ) -> Result<Option<OutpostRules>, String> {
            assert_eq!(digest, None, "asked once in a test this short");
            let document = "apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: { name: r }\n\
                spec:\n  enabled: true\n  rule: |\n    title: Ada\n    logsource: { product: x }\n    \
                detection:\n      a: { User: ada }\n      n: { never: 1 }\n      condition: a and not n\n";
            // Counted once each, through the cut: the 25th event of Ada, never a 26th.
            let chain = |key: &str, n: u32| pnex_core::detection::RunningRule {
                id: key.into(),
                version: 1,
                document: format!(
                    "apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: {{ name: {key} }}\n\
                     spec:\n  enabled: true\n  rule: |\n    title: {key}\n    correlation:\n      \
                     type: event_count\n      rules: [r]\n      group-by: [User]\n      \
                     timespan: 1h\n      condition: {{ gte: {n} }}\n"
                ),
            };
            let held = self.chains.lock().unwrap();
            let mut given = OutpostRules {
                digest: "d".into(),
                rules: vec![
                    pnex_core::detection::RunningRule {
                        id: "r1".into(),
                        version: 2,
                        document: document.into(),
                    },
                    chain("all_of_them", 25),
                    chain("one_too_many", 26),
                ],
                chains: before.and_then(|b| held.range(..=b).next_back().map(|(_, s)| s.clone())),
                ..Default::default()
            };
            given.source.fields.insert("User".into(), "user".into());
            Ok(Some(given))
        }
        fn watching(&self, rules: usize, refused: Vec<String>) {
            assert_eq!((rules, refused.len()), (3, 0), "{refused:?}");
        }
    }

    fn sub(from: From) -> Subscription {
        Subscription {
            name: "logins".into(),
            target: "events".into(),
            topic: "auth".into(),
            subject: None,
            queue: false,
            from,
            grace_secs: 0,
            detections: true,
            spec: serde_json::from_value(json!({
                "time": "at", "time_unit": "seconds", "step_secs": STEP, "max_entities": 10,
                "by": [{ "name": "account", "field": "user" }],
                "measures": [{ "name": "events", "function": "count" }]
            }))
            .unwrap(),
        }
    }

    /// Follows until `done`, as a process that is then killed.
    fn run(server: &Server, kafka: &Kafka, from: From, done: impl Fn() -> bool + Sync) {
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let end = Instant::now() + Duration::from_secs(30);
                while !done() && !stop.load(Ordering::Relaxed) && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(50));
                }
                stop.store(true, Ordering::Relaxed);
            });
            follow(&sub(from), kafka, "g", server, &stop).expect("followed");
            stop.store(true, Ordering::Relaxed);
        });
    }

    /// A stop after two steps were kept: the next process takes their chains, then reads
    /// again the events of the step that was open (D1463).
    #[test]
    fn chains_start_again_where_the_steps_were_kept() {
        let server = Server::default();
        *server.room.lock().unwrap() = 100;
        let s = sub(From::Beginning);
        let base = now().div_euclid(STEP) * STEP - 10 * STEP;
        let events: Vec<String> = (0..25)
            .map(|i| json!({ "at": base + i / 5 * STEP + i % 5, "user": "ada" }).to_string())
            .collect();
        let read = |from: usize, to: usize| -> Vec<&[u8]> {
            events[from..to].iter().map(|e| e.as_bytes()).collect()
        };
        let mut sums = Aggregator::new(s.spec.clone(), 0).unwrap();
        let mut watch = Watch::start(&s, &server, 0).unwrap();
        watch.push(&read(0, 13), &mut sums);
        for step in close(&s.name, &mut sums, &mut watch, base + 2 * STEP, STEP) {
            assert!(server.keep(step));
        }
        let kept = sums.closed_before();
        assert_eq!(kept, base + 2 * STEP);

        let mut sums = Aggregator::new(s.spec.clone(), kept).unwrap();
        let mut watch = Watch::start(&s, &server, kept).unwrap();
        watch.push(&read(10, 25), &mut sums);
        for step in close(&s.name, &mut sums, &mut watch, base + 6 * STEP, STEP) {
            assert!(server.keep(step));
        }
        let chained = server.chained.lock().unwrap().clone();
        assert_eq!(chained, [("all_of_them".to_string(), 1)]);
    }

    #[test]
    fn a_cut_line_loses_and_doubles_nothing() {
        let cluster = MockCluster::<DefaultProducerContext>::new(1).unwrap();
        cluster.create_topic("auth", 2, 1).unwrap();
        let kafka = Kafka {
            brokers: vec![cluster.bootstrap_servers()],
            username: None,
            password_file: None,
            mechanism: Default::default(),
            tls: Tls::Disable,
            ca_file: None,
        };
        let producer: ThreadedProducer<_> = ClientConfig::new()
            .set("bootstrap.servers", cluster.bootstrap_servers())
            .create()
            .unwrap();
        let send = |at: i64, user: &str, partition: i32| {
            let event = json!({ "at": at, "user": user }).to_string();
            let record = BaseRecord::<(), _>::to("auth").payload(&event);
            producer.send(record.partition(partition)).ok().unwrap();
        };
        let base = now().div_euclid(STEP) * STEP - 10 * STEP;
        for step in 0..5 {
            for i in 0..4 {
                send(base + step * STEP + i, "ada", (i % 2) as i32);
            }
            // Out of order: an event of this step after one of the next.
            send(base + (step + 1) * STEP, "bob", 0);
            send(base + step * STEP, "ada", 0);
        }
        producer.flush(ASK_TIMEOUT).unwrap();

        let server = Server::default();
        // The line breaks after two of the steps that were to leave together.
        *server.room.lock().unwrap() = 2;
        run(&server, &kafka, From::Beginning, || false);
        assert!(server.kept.lock().unwrap().len() < 10);

        *server.room.lock().unwrap() = 100;
        let all = || server.kept.lock().unwrap().len() == 10;
        run(&server, &kafka, From::Beginning, all);
        let kept = server.kept.lock().unwrap().clone();
        let of = |who: &str| -> Vec<f64> {
            kept.iter()
                .filter(|(k, _)| k.1 == who)
                .map(|(_, v)| *v)
                .collect()
        };
        assert_eq!(of("ada"), [5.0; 5]);
        assert_eq!(of("bob"), [1.0; 5]);
        // What the rule found is told as often as the events: through the cut too.
        let found = server.found.lock().unwrap().clone();
        assert!(found.keys().all(|k| k.1 == "ada"), "{found:?}");
        assert_eq!(found.into_values().collect::<Vec<_>>(), [5; 5]);
        let chained = server.chained.lock().unwrap().clone();
        assert_eq!(chained, [("all_of_them".to_string(), 1)]);

        // Another start takes the line where it is: nothing comes again.
        server.kept.lock().unwrap().clear();
        let began = Instant::now();
        run(&server, &kafka, From::Now, || {
            began.elapsed() > Duration::from_secs(2)
        });
        assert!(server.kept.lock().unwrap().is_empty());
    }
}
