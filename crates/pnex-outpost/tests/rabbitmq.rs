//! A stream and a queue followed, cut and followed again: no step is missing, none differs.
//! `PNEX_TEST_RABBITMQ=127.0.0.1:5672 cargo test -p pnex-outpost --test rabbitmq -- --ignored`
//! `PNEX_TEST_RABBITMQ_TLS=localhost:5671` and `PNEX_TEST_RABBITMQ_CA=ca.pem` for the last one.

mod support;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lapin::options::{BasicPublishOptions, ConfirmSelectOptions, QueueDeclareOptions};
use lapin::types::{AMQPValue, FieldTable};
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties};
use pnex_outpost::policy::{From, RabbitMq, Subscription, Tls};
use pnex_outpost::rabbitmq::follow;
use serde_json::json;
use support::{Server, STEP};
use tokio::runtime::Runtime;

struct Bench {
    runtime: Runtime,
    /// Closes with it.
    _connection: Connection,
    channel: Channel,
    to: RabbitMq,
    name: String,
    _password: tempfile::NamedTempFile,
}

impl Bench {
    fn new(kind: &str) -> Self {
        let server = std::env::var("PNEX_TEST_RABBITMQ").expect("PNEX_TEST_RABBITMQ=host:port");
        let runtime = Runtime::new().unwrap();
        let name = format!("{kind}-{}", uuid::Uuid::new_v4());
        let (connection, channel) = runtime.block_on(async {
            let uri = format!("amqp://guest:guest@{server}/%2f");
            let c = Connection::connect(&uri, ConnectionProperties::default());
            let c = c.await.unwrap();
            let channel = c.create_channel().await.unwrap();
            let confirm = ConfirmSelectOptions::default();
            channel.confirm_select(confirm).await.unwrap();
            let mut args = FieldTable::default();
            args.insert("x-queue-type".into(), AMQPValue::LongString(kind.into()));
            let durable = QueueDeclareOptions::durable();
            let made = channel.queue_declare(name.as_str().into(), durable, args);
            made.await.unwrap();
            (c, channel)
        });
        let mut password = tempfile::NamedTempFile::new().unwrap();
        writeln!(password, "guest").unwrap();
        let to = RabbitMq {
            servers: vec![server],
            vhost: "/".into(),
            username: "guest".into(),
            password_file: password.path().into(),
            tls: Tls::Disable,
            ca_file: None,
        };
        Self {
            runtime,
            _connection: connection,
            channel,
            to,
            name,
            _password: password,
        }
    }

    fn send(&self, at: i64, account: &str, n: usize) {
        self.runtime.block_on(async {
            let body = json!({ "t": at, "a": account }).to_string();
            let mut sent = Vec::new();
            for _ in 0..n {
                let options = BasicPublishOptions::default();
                let event = BasicProperties::default();
                let name = self.name.as_str().into();
                let one =
                    self.channel
                        .basic_publish("".into(), name, options, body.as_bytes(), event);
                sent.push(one.await.unwrap());
            }
            for one in sent {
                one.await.unwrap();
            }
        });
    }

    fn left(&self) -> u32 {
        let passive = QueueDeclareOptions {
            passive: true,
            ..Default::default()
        };
        let name = self.name.as_str().into();
        let asked = self
            .channel
            .queue_declare(name, passive, FieldTable::default());
        self.runtime.block_on(asked).unwrap().message_count()
    }

    fn run(&self, server: &Server, queue: bool, room: usize, want: f64) -> Result<(), String> {
        let sub = Subscription {
            name: "logins".into(),
            target: "events".into(),
            topic: self.name.clone(),
            subject: None,
            queue,
            from: From::Beginning,
            grace_secs: 0,
            detections: false,
            spec: serde_json::from_value(json!({
                "time": "t", "time_unit": "seconds", "step_secs": STEP,
                "by": [{ "name": "account", "field": "a" }],
                "measures": [{ "name": "n", "function": "count" }], "max_entities": 10
            }))
            .unwrap(),
        };
        *server.room.lock().unwrap() = room;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let handle = self.runtime.handle();
            let reader = s.spawn(|| follow(&sub, &self.to, server, &stop, handle));
            let end = Instant::now() + Duration::from_secs(20);
            while server.total() < want && Instant::now() < end && !reader.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
            }
            // The answers of the last step follow it.
            std::thread::sleep(Duration::from_millis(500));
            stop.store(true, Ordering::Relaxed);
            let done = reader.join().unwrap();
            // The queue forgets its reader a moment later; the outpost waits longer.
            std::thread::sleep(Duration::from_secs(1));
            done
        })
    }

    fn cut_and_followed_again(&self, queue: bool, n: usize) {
        let server = Server::default();
        for _ in 0..3 {
            let at = chrono::Utc::now().timestamp();
            self.send(at, "ada", n);
            self.send(at, "bob", 10);
            std::thread::sleep(Duration::from_secs(2));
        }
        // One step kept, then the line is cut; the rest comes after the restart, and the
        // last step closes although no later event pushes it.
        let all = (3 * (n + 10)) as f64;
        self.run(&server, queue, 1, f64::INFINITY).unwrap();
        assert!(server.total() < all, "cut too late");
        self.run(&server, queue, usize::MAX, all).unwrap();
        assert_eq!(server.total(), all);
        self.send(chrono::Utc::now().timestamp(), "ada", 7);
        self.run(&server, queue, usize::MAX, all + 7.0).unwrap();
        assert_eq!(server.total(), all + 7.0);
        assert!(!server.lost.load(Ordering::Relaxed));
    }
}

#[test]
#[ignore = "needs a RabbitMQ"]
fn a_stream_loses_and_doubles_nothing() {
    let bench = Bench::new("stream");
    bench.cut_and_followed_again(false, 30);
    // Read as a queue, a stream gives its next event only.
    let said = std::thread::scope(|s| {
        let reader = s.spawn(|| bench.run(&Server::default(), true, 9, f64::INFINITY));
        while !reader.is_finished() {
            bench.send(chrono::Utc::now().timestamp(), "ada", 1);
            std::thread::sleep(Duration::from_millis(200));
        }
        reader.join().unwrap().unwrap_err()
    });
    assert!(said.contains("not a queue"), "{said}");
}

/// More events in a step than one consumer may hold.
#[test]
#[ignore = "needs a RabbitMQ"]
fn a_quorum_queue_loses_and_doubles_nothing() {
    queue_cut_and_followed_again("quorum");
}

#[test]
#[ignore = "needs a RabbitMQ"]
fn a_classic_queue_loses_and_doubles_nothing() {
    queue_cut_and_followed_again("classic");
}

fn queue_cut_and_followed_again(kind: &str) {
    let bench = Bench::new(kind);
    bench.cut_and_followed_again(true, 12_000);
    // The connection is closed: an event left without an answer is back in the queue.
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(bench.left(), 0, "every event of a kept step is answered");
}

/// A queue named as a stream, or read by the client: nothing leaves it.
#[test]
#[ignore = "needs a RabbitMQ"]
fn a_queue_of_the_client_keeps_its_events() {
    let bench = Bench::new("quorum");
    bench.send(chrono::Utc::now().timestamp(), "ada", 5);
    let said = bench.run(&Server::default(), false, 9, 1.0).unwrap_err();
    assert!(
        said.contains("not a stream") || said.contains("x-stream-offset"),
        "{said}"
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(bench.left(), 5);

    let name = bench.name.as_str().into();
    let theirs =
        bench
            .channel
            .basic_consume(name, "".into(), Default::default(), Default::default());
    let _theirs = bench.runtime.block_on(theirs).unwrap();
    let said = bench.run(&Server::default(), true, 9, 1.0).unwrap_err();
    assert!(said.contains("another program"), "{said}");
}

/// TLS with the authority of the client, and nothing sent to a server it did not sign.
#[test]
#[ignore = "needs a RabbitMQ with TLS"]
fn the_server_shows_a_certificate_of_the_authority() {
    let mut bench = Bench::new("stream");
    bench.send(chrono::Utc::now().timestamp() - 60, "ada", 5);
    bench.to.servers = vec![std::env::var("PNEX_TEST_RABBITMQ_TLS").expect("host:port")];
    bench.to.tls = Tls::Verify;
    let said = bench.run(&Server::default(), false, 9, 5.0).unwrap_err();
    assert!(said.to_lowercase().contains("cert"), "{said}");
    bench.to.ca_file = Some(
        std::env::var("PNEX_TEST_RABBITMQ_CA")
            .expect("a file")
            .into(),
    );
    let server = Server::default();
    bench.run(&server, false, 9, 5.0).unwrap();
    assert_eq!(server.total(), 5.0);
}
