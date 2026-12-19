//! Follows a stream of the client's Kafka and adds it up as series (live-monitoring.md
//! D1392, D1393): the events stay here, only finished steps leave.
//!
//! The position is committed to Kafka once the server kept the steps it covers, with the
//! steps closed next to it: a crash reads again and counts no event twice.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pnex_aggregate::{Aggregator, Positions, Row};
use pnex_core::outposts::{OutpostSeries, OutpostSeriesRow};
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

/// What a subscription tells and asks outside of Kafka.
pub trait Outside {
    /// Gives a finished step to the server, until it keeps it. `false`: stop.
    fn keep(&self, step: OutpostSeries) -> bool;
    /// Events the source dropped before they were read, when it says how many.
    fn lost(&self, events: Option<i64>);
    /// Start of the first step the server has not kept. `first`: where a subscription
    /// followed for the first time begins; none, at the oldest event.
    fn started(&self, first: Option<i64>) -> Result<Option<i64>, String>;
}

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

/// The rows of `close`, oldest step first, as one message per step.
pub(crate) fn steps(name: &str, rows: Vec<Row>) -> Vec<OutpostSeries> {
    let mut out: Vec<OutpostSeries> = Vec::new();
    for row in rows {
        if out.last().is_none_or(|s| s.at != row.at) {
            out.push(OutpostSeries {
                name: name.into(),
                at: row.at,
                rows: Vec::new(),
            });
        }
        if let Some(step) = out.last_mut() {
            step.rows.push(OutpostSeriesRow {
                entity: row.entity,
                values: row.values,
            });
        }
    }
    out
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
    let mut positions = Positions::new(sub.spec.step_secs, ids.iter().copied());
    c.assign(&from).map_err(failed)?;
    let (mut closed_at, mut checked_at) = (Instant::now(), Instant::now());
    while !stop.load(Ordering::Relaxed) {
        match c.poll(Duration::from_millis(100)) {
            Some(Ok(m)) => {
                let at = sums.push(m.payload().unwrap_or_default(), now());
                positions.read(m.partition(), m.offset(), at);
            }
            Some(Err(KafkaError::PartitionEOF(p))) => positions.caught_up(p),
            Some(Err(e)) => return Err(failed(e)),
            None => {}
        }
        if closed_at.elapsed() < CLOSE_EVERY {
            continue;
        }
        closed_at = Instant::now();
        let before = sums.closed_before();
        let rows = sums.close(positions.time(now()) - i64::from(sub.grace_secs));
        if sums.closed_before() > before {
            for step in steps(&sub.name, rows) {
                if !out.keep(step) {
                    return Ok(());
                }
            }
            let closed = sums.closed_before();
            commit(&c, &sub.topic, &positions.commit(closed), closed)?;
        }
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
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use rdkafka::mocking::MockCluster;
    use rdkafka::producer::{BaseRecord, DefaultProducerContext, Producer, ThreadedProducer};
    use serde_json::json;

    use super::*;

    const STEP: i64 = 10;

    #[derive(Default)]
    struct Server {
        kept: Mutex<BTreeMap<(i64, String), f64>>,
        /// Steps taken before the line is cut.
        room: Mutex<usize>,
    }

    impl Outside for Server {
        fn keep(&self, step: OutpostSeries) -> bool {
            let mut room = self.room.lock().unwrap();
            if *room == 0 {
                return false;
            }
            *room -= 1;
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
    }

    fn sub(from: From) -> Subscription {
        Subscription {
            name: "logins".into(),
            target: "events".into(),
            topic: "auth".into(),
            subject: None,
            from,
            grace_secs: 0,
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

        // Another start takes the line where it is: nothing comes again.
        server.kept.lock().unwrap().clear();
        let began = Instant::now();
        run(&server, &kafka, From::Now, || {
            began.elapsed() > Duration::from_secs(2)
        });
        assert!(server.kept.lock().unwrap().is_empty());
    }
}
