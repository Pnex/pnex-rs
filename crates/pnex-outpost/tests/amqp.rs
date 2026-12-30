//! A queue of an AMQP 1.0 broker emptied, cut and followed again.
//! `PNEX_TEST_AMQP=127.0.0.1:5672 cargo test -p pnex-outpost --test amqp -- --ignored`
//! (guest/guest). `PNEX_TEST_AMQP_QUEUE=/queues/name` for a broker that creates no queue by
//! itself. `PNEX_TEST_AMQP_USER`, `PNEX_TEST_AMQP_PASSWORD` and `PNEX_TEST_AMQP_LOCK=60` for
//! the emulator of Service Bus, which slows down past 1200 events: `PNEX_TEST_AMQP_EVENTS=700`.
//! `PNEX_TEST_AMQP_TLS=localhost:5671` and `PNEX_TEST_AMQP_CA=ca.pem` for TLS.

mod support;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fe2o3_amqp::connection::ConnectionHandle;
use fe2o3_amqp::sasl_profile::SaslProfile;
use fe2o3_amqp::session::SessionHandle;
use fe2o3_amqp::types::messaging::{Data, Message, Target};
use fe2o3_amqp::types::primitives::{Binary, Symbol};
use fe2o3_amqp::{Connection, Sender, Session};
use pnex_outpost::amqp::follow;
use pnex_outpost::policy::{Amqp, From, Subscription, Tls};
use serde_json::json;
use support::{Server, STEP};
use tokio::runtime::Runtime;

struct Bench {
    runtime: Runtime,
    to: Amqp,
    sub: Subscription,
    sender: Sender,
    _line: (ConnectionHandle<()>, SessionHandle<()>),
    _secret: tempfile::NamedTempFile,
}

impl Bench {
    fn new() -> Self {
        let server = std::env::var("PNEX_TEST_AMQP").expect("PNEX_TEST_AMQP=host:port");
        let queue = std::env::var("PNEX_TEST_AMQP_QUEUE");
        let queue = queue.unwrap_or_else(|_| format!("t{}", uuid::Uuid::new_v4().simple()));
        let or = |name: &str, other: &str| std::env::var(name).unwrap_or_else(|_| other.into());
        let user = or("PNEX_TEST_AMQP_USER", "guest");
        let password = or("PNEX_TEST_AMQP_PASSWORD", "guest");
        let runtime = Runtime::new().unwrap();
        let (sender, line) = runtime.block_on(async {
            let open = Connection::builder()
                .container_id("test")
                .scheme("amqp")
                .hostname("localhost")
                .sasl_profile(SaslProfile::Plain {
                    username: user.clone(),
                    password: password.clone(),
                });
            let tcp = tokio::net::TcpStream::connect(&server).await.unwrap();
            let mut connection = open.open_with_stream(tcp).await.unwrap();
            let mut session = Session::begin(&mut connection).await.unwrap();
            let target = Target::builder()
                .address(queue.as_str())
                .capabilities(vec![Symbol::from("queue")])
                .build();
            let sender = Sender::builder().name("test").target(target);
            let sender = sender.attach(&mut session).await.unwrap();
            (sender, (connection, session))
        });
        let mut secret = tempfile::NamedTempFile::new().unwrap();
        writeln!(secret, "{password}").unwrap();
        Self {
            runtime,
            to: Amqp {
                servers: vec![server],
                username: user,
                password_file: secret.path().into(),
                tls: Tls::Disable,
                ca_file: None,
                lock_secs: or("PNEX_TEST_AMQP_LOCK", "0").parse().unwrap(),
            },
            sub: Subscription {
                name: "logins".into(),
                target: "events".into(),
                topic: queue,
                subject: None,
                queue: true,
                from: From::Beginning,
                grace_secs: 1,
                detections: false,
                spec: serde_json::from_value(json!({
                    "time": "t", "time_unit": "seconds", "step_secs": STEP,
                    "by": [{ "name": "account", "field": "a" }],
                    "measures": [{ "name": "n", "function": "count" }], "max_entities": 10
                }))
                .unwrap(),
            },
            sender,
            _line: line,
            _secret: secret,
        }
    }

    fn send(&mut self, at: i64, account: &str, n: usize) {
        let body = json!({ "t": at, "a": account }).to_string().into_bytes();
        self.runtime.block_on(async {
            let mut left = n;
            while left > 0 {
                let mut asked = Vec::new();
                for _ in 0..left {
                    let data = Data(Binary::from(body.clone()));
                    let message = Message::builder().data(data).build();
                    asked.push(self.sender.send_batchable(message).await.unwrap());
                }
                for one in asked {
                    // A Service Bus asked too much refuses events: they are sent again.
                    left -= usize::from(one.await.unwrap().is_accepted());
                }
                if left > 0 {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        });
    }

    fn run(&self, server: &Server, room: usize, want: f64) -> Result<(), String> {
        *server.room.lock().unwrap() = room;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let handle = self.runtime.handle();
            let reader = s.spawn(|| follow(&self.sub, &self.to, server, &stop, handle));
            let end = Instant::now() + Duration::from_secs(150);
            while server.total() < want && Instant::now() < end && !reader.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_secs(1));
            stop.store(true, Ordering::Relaxed);
            reader.join().unwrap()
        })
    }
}

#[test]
#[ignore = "needs an AMQP 1.0 broker"]
fn a_queue_loses_and_doubles_nothing() {
    let mut bench = Bench::new();
    let n = std::env::var("PNEX_TEST_AMQP_EVENTS").map_or(2100, |n| n.parse().unwrap());
    let all = 3.0 * (n + 10) as f64;
    let server = Server::default();
    for _ in 0..3 {
        let at = chrono::Utc::now().timestamp();
        // More than the credit: the broker must be asked again while the events wait.
        bench.send(at, "ada", n);
        bench.send(at, "bob", 10);
        std::thread::sleep(Duration::from_secs(2));
    }
    bench.run(&server, 1, f64::INFINITY).unwrap();
    assert!(server.total() < all, "cut too late");
    bench.run(&server, usize::MAX, all).unwrap();
    assert_eq!(server.total(), all);
    bench.send(chrono::Utc::now().timestamp(), "ada", 7);
    bench.run(&server, usize::MAX, all + 7.0).unwrap();
    assert_eq!(server.total(), all + 7.0);
    // Everything was accepted: a new reader finds nothing.
    let after = Server::default();
    bench.run(&after, usize::MAX, 0.0).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(after.total(), 0.0);
}

#[test]
#[ignore = "needs an AMQP 1.0 broker with TLS"]
fn the_server_shows_a_certificate_of_the_authority() {
    let mut bench = Bench::new();
    bench.send(chrono::Utc::now().timestamp() - 60, "ada", 5);
    bench.to.servers = vec![std::env::var("PNEX_TEST_AMQP_TLS").expect("host:port")];
    bench.to.tls = Tls::Verify;
    let said = bench.run(&Server::default(), 9, 5.0).unwrap_err();
    assert!(said.to_lowercase().contains("cert"), "{said}");
    let ca = std::env::var("PNEX_TEST_AMQP_CA").expect("a file");
    bench.to.ca_file = Some(ca.into());
    let server = Server::default();
    bench.run(&server, 9, 5.0).unwrap();
    assert_eq!(server.total(), 5.0);
}
