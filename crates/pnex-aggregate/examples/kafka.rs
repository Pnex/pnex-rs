//! SV0 (live-monitoring.md): a real Kafka, a generator at the target rate and a reader
//! killed half-way. Says if the reader keeps up, how long a step takes to be known, and
//! if every event counts exactly once.
//!
//!   kafka <broker> [events per second] [seconds]
//!
//! The topic `pnex-bench-<pid>` is created, then deleted.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pnex_aggregate::{Aggregator, Positions, Spec};
use rdkafka::admin::{AdminClient, AdminOptions, NewTopic, TopicReplication};
use rdkafka::consumer::{BaseConsumer, CommitMode, Consumer};
use rdkafka::error::{KafkaError, RDKafkaErrorCode};
use rdkafka::producer::{BaseRecord, Producer, ThreadedProducer};
use rdkafka::{ClientConfig, Message, Offset, TopicPartitionList};
use serde_json::json;

const PARTITIONS: i32 = 6;
const ACCOUNTS: u64 = 10_000;
const STEP: u32 = 5;
/// Left to the events that arrive out of order.
const GRACE: f64 = 2.0;
const WAIT: Duration = Duration::from_secs(10);

fn clock() -> f64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH);
    t.expect("clock").as_secs_f64()
}

fn spec() -> Spec {
    serde_json::from_value(json!({
        "time": "at", "time_unit": "millis", "by": [{"name": "account", "field": "user.name"}], "step_secs": STEP,
        "max_entities": ACCOUNTS,
        "measures": [{"name": "events", "function": "count"}]
    }))
    .expect("spec")
}

/// What the database would hold: one value by account and step, written again by a replay.
type Written = HashMap<(String, i64), f64>;

/// Sends at `rate`, or as fast as the machine can below it; gives the events the broker
/// confirmed and the rate reached.
fn generate(broker: &str, topic: &str, rate: u64, seconds: u64) -> (u64, f64) {
    let producer: ThreadedProducer<_> = ClientConfig::new()
        .set("bootstrap.servers", broker)
        .set("linger.ms", "20")
        .set("compression.type", "lz4")
        .set("queue.buffering.max.messages", "1000000")
        .set("acks", "all")
        .create()
        .expect("producer");
    let pad = "Accepted publickey for the account, with the address, the port and the key \
        written in the other fields of this event by the agent of the host";
    let (began, total) = (Instant::now(), rate * seconds);
    for i in 0..total {
        let due = Duration::from_secs_f64(i as f64 / rate as f64);
        if i % 200 == 0 {
            std::thread::sleep(due.saturating_sub(began.elapsed()));
        }
        let account = i.wrapping_mul(7919) % ACCOUNTS;
        let event = format!(
            r#"{{"at":{},"user":{{"name":"account-{account}","domain":"corp.example.com"}},"event":{{"category":["authentication"],"action":"ssh_login","outcome":"success"}},"source":{{"ip":"10.0.{}.{}","port":{}}},"host":{{"name":"node-{}","os":{{"family":"debian","version":"13"}}}},"process":{{"name":"sshd","pid":{}}},"message":"{pad}","tags":["datacenter","linux","production"]}}"#,
            (clock() * 1e3) as u64,
            i % 250,
            i % 199,
            40_000 + i % 9_000,
            i % 400,
            i % 30_000
        );
        let record = BaseRecord::<(), _>::to(topic)
            .payload(event.as_bytes())
            .partition((i % PARTITIONS as u64) as i32);
        let mut sent = producer.send(record);
        while let Err((KafkaError::MessageProduction(RDKafkaErrorCode::QueueFull), again)) = sent {
            std::thread::sleep(Duration::from_millis(5));
            sent = producer.send(again);
        }
        sent.map_err(|(e, _)| e).expect("send");
    }
    let reached = total as f64 / began.elapsed().as_secs_f64();
    producer.flush(WAIT).expect("flush");
    (total, reached)
}

struct Reader<'a> {
    consumer: BaseConsumer,
    topic: &'a str,
    aggregator: Aggregator,
    positions: Positions,
    commit: bool,
}

impl<'a> Reader<'a> {
    /// Starts where the last commit says, with the steps it had closed.
    fn new(broker: &str, topic: &'a str) -> Self {
        let consumer: BaseConsumer = ClientConfig::new()
            .set("bootstrap.servers", broker)
            .set("group.id", topic)
            .set("enable.auto.commit", "false")
            .set("enable.partition.eof", "true")
            // Else a reader that is behind rests one second each time its queue is full.
            .set("fetch.queue.backoff.ms", "10")
            .create()
            .expect("consumer");
        let mut from = TopicPartitionList::new();
        for p in 0..PARTITIONS {
            from.add_partition(topic, p);
        }
        // A broker that just started has no coordinator yet.
        let from = (0..20)
            .find_map(|_| match consumer.committed_offsets(from.clone(), WAIT) {
                Ok(found) => Some(found),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(500));
                    None
                }
            })
            .expect("committed");
        let closed = from
            .elements()
            .iter()
            .filter_map(|e| e.metadata().parse().ok())
            .max();
        for p in 0..PARTITIONS {
            let mut e = from.find_partition(topic, p).expect("partition");
            if e.offset() == Offset::Invalid {
                e.set_offset(Offset::Beginning).expect("offset");
            }
        }
        consumer.assign(&from).expect("assign");
        Self {
            consumer,
            topic,
            aggregator: Aggregator::new(spec(), closed.unwrap_or(0)).expect("aggregator"),
            positions: Positions::new(STEP, 0..PARTITIONS),
            commit: true,
        }
    }

    /// Reads until `stop`, told if nothing waits; gives the delays between the end of a step and its points.
    fn run(
        &mut self,
        written: &mut Written,
        read: &AtomicU64,
        stop: impl Fn(bool) -> bool,
    ) -> Vec<f64> {
        let mut delays = Vec::new();
        let mut checked = Instant::now();
        while !stop(self.positions.time(i64::MAX) == i64::MAX) {
            match self.consumer.poll(Duration::from_millis(100)) {
                Some(Ok(m)) => {
                    let at = self
                        .aggregator
                        .push(m.payload().unwrap_or_default(), clock() as i64);
                    self.positions.read(m.partition(), m.offset(), at);
                    read.fetch_add(1, Ordering::Relaxed);
                }
                Some(Err(KafkaError::PartitionEOF(p))) => self.positions.caught_up(p),
                Some(Err(e)) => panic!("{e}"),
                None => {}
            }
            if checked.elapsed() < Duration::from_millis(100) {
                continue;
            }
            checked = Instant::now();
            let time = self.positions.time(clock() as i64) - GRACE as i64;
            let points = self.aggregator.close(time);
            if points.is_empty() {
                continue;
            }
            let last = points.iter().map(|p| p.at).max().expect("not empty");
            delays.push(clock() - (last + i64::from(STEP)) as f64);
            for p in points {
                written.insert((p.entity[0].clone(), p.at), p.values[0].unwrap_or_default());
            }
            if self.commit {
                self.save();
            }
        }
        delays
    }

    /// The position and the steps closed go together, in one commit.
    fn save(&mut self) {
        let closed = self.aggregator.closed_before();
        let mut to = TopicPartitionList::new();
        for (p, offset) in self.positions.commit(closed) {
            let mut e = to.add_partition(self.topic, p);
            e.set_offset(Offset::Offset(offset)).expect("offset");
            e.set_metadata(closed.to_string());
        }
        self.consumer.commit(&to, CommitMode::Sync).expect("commit");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let broker = args
        .get(1)
        .expect("kafka <broker> [events per second] [seconds]")
        .as_str();
    let number = |i: usize, or| args.get(i).map_or(or, |a| a.parse().expect("number"));
    let (rate, seconds) = (number(2, 100_000), number(3, 45));
    let topic = &format!("pnex-bench-{}", std::process::id());

    let admin: AdminClient<_> = ClientConfig::new()
        .set("bootstrap.servers", broker)
        .create()
        .expect("admin");
    let new = NewTopic::new(topic, PARTITIONS, TopicReplication::Fixed(1));
    let made = futures_executor::block_on(admin.create_topics(&[new], &AdminOptions::new()));
    made.expect("topic")[0].as_ref().expect("topic");

    let (read, done) = (AtomicU64::new(0), AtomicBool::new(false));
    let mut written = Written::new();
    let mut delays = Vec::new();
    let (sent, reached) = std::thread::scope(|s| {
        let generator = s.spawn(|| {
            let out = generate(broker, topic, rate, seconds);
            done.store(true, Ordering::SeqCst);
            out
        });
        // Dies in the middle, after a write it had no time to commit.
        let half = Instant::now() + Duration::from_secs(seconds / 2);
        let mut first = Reader::new(broker, topic);
        delays.extend(first.run(&mut written, &read, |_| Instant::now() > half));
        first.commit = false;
        let steps = written.len();
        let lost = AtomicU64::new(0);
        let cut = Instant::now() + Duration::from_secs(u64::from(STEP) + 5);
        first.run(&mut written, &lost, |_| Instant::now() > cut);
        assert!(
            written.len() > steps,
            "the uncommitted write did not happen"
        );
        println!(
            "killed after {} events, {} of them uncommitted or to read again",
            read.load(Ordering::Relaxed) + lost.load(Ordering::Relaxed),
            lost.load(Ordering::Relaxed)
        );
        drop(first);

        let mut second = Reader::new(broker, topic);
        let again = AtomicU64::new(0);
        let began = Instant::now();
        second.run(&mut written, &again, |caught_up| caught_up);
        let (n, took) = (again.load(Ordering::Relaxed), began.elapsed().as_secs_f64());
        println!(
            "restarted: {n} events read again or late in {took:.1} s, {:.0}/s",
            n as f64 / took
        );
        // A step may straddle the catch-up: the delays count from the next one.
        let skip = clock() + f64::from(STEP) * 2.0;
        second.run(&mut written, &again, |_| clock() > skip);
        delays.extend(second.run(&mut written, &again, |caught_up| {
            caught_up && done.load(Ordering::SeqCst)
        }));
        let end = clock() + f64::from(STEP) + GRACE + 2.0;
        delays.extend(second.run(&mut written, &again, |_| clock() > end));
        println!("{:?}", second.aggregator.stats());
        generator.join().expect("generator")
    });
    let counted: f64 = written.values().sum();
    let wrong = futures_executor::block_on(admin.delete_topics(&[topic], &AdminOptions::new()));
    wrong.expect("delete");
    let worst = delays.iter().copied().fold(0.0, f64::max);
    let mean = delays.iter().sum::<f64>() / delays.len().max(1) as f64;
    println!(
        "sent {sent} at {reached:.0}/s, counted {counted}, difference {}",
        counted - sent as f64
    );
    println!(
        "points known after the end of their step, {} steps: mean {mean:.2} s, worst {worst:.2} s",
        delays.len()
    );
    assert_eq!(counted, sent as f64, "an event was lost or counted twice");
}
