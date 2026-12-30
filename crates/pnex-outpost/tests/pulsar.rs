//! A Pulsar topic followed, cut and followed again, with one partition and with three.
//! `PNEX_TEST_PULSAR=127.0.0.1:6650 PNEX_TEST_PULSAR_ADMIN=http://127.0.0.1:8080
//! cargo test -p pnex-outpost --test pulsar -- --ignored`
//! `PNEX_TEST_PULSAR_CA=ca.pem` and `PNEX_TEST_PULSAR_TOKEN=token` (files) for a broker with
//! TLS and accounts, with `a_topic_loses`: the partitions are made without an account.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pnex_outpost::policy::{From, Pulsar, Subscription, Tls};
use pnex_outpost::pulsar::follow;
use pulsar::{Producer, ProducerOptions, TokioExecutor};
use serde_json::json;
use support::{Server, STEP};
use tokio::runtime::Runtime;

struct Bench {
    runtime: Runtime,
    to: Pulsar,
    sub: Subscription,
    producer: Producer<TokioExecutor>,
}

impl Bench {
    fn new(partitions: usize) -> Self {
        let server = std::env::var("PNEX_TEST_PULSAR").expect("PNEX_TEST_PULSAR=host:port");
        let admin = std::env::var("PNEX_TEST_PULSAR_ADMIN").expect("PNEX_TEST_PULSAR_ADMIN=url");
        let topic = format!("t{}", uuid::Uuid::new_v4().simple());
        let file = |name| std::env::var_os(name).map(std::path::PathBuf::from);
        let (ca, token) = (file("PNEX_TEST_PULSAR_CA"), file("PNEX_TEST_PULSAR_TOKEN"));
        let runtime = Runtime::new().unwrap();
        let producer = runtime.block_on(async {
            if partitions > 1 {
                let url = format!("{admin}/admin/v2/persistent/public/default/{topic}/partitions");
                let made = reqwest::Client::new()
                    .put(url)
                    .json(&partitions)
                    .send()
                    .await;
                let made = made.unwrap();
                assert!(made.status().is_success(), "{}", made.status());
            }
            let scheme = if ca.is_some() { "pulsar+ssl" } else { "pulsar" };
            let mut pulsar = pulsar::Pulsar::builder(format!("{scheme}://{server}"), TokioExecutor);
            if let Some(ca) = &ca {
                let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
                pulsar = pulsar.with_certificate_chain_file(ca).unwrap();
            }
            if let Some(token) = &token {
                pulsar = pulsar.with_auth(pulsar::Authentication {
                    name: "token".into(),
                    data: std::fs::read(token).unwrap(),
                });
            }
            let options = ProducerOptions {
                // Groups that a step can end in the middle of.
                batch_size: Some(64),
                ..Default::default()
            };
            let pulsar = pulsar.build().await.unwrap();
            let producer = pulsar.producer().with_topic(&topic).with_options(options);
            producer.build().await.unwrap()
        });
        Self {
            runtime,
            to: Pulsar {
                servers: vec![server],
                token_file: token,
                tls: if ca.is_some() {
                    Tls::Verify
                } else {
                    Tls::Disable
                },
                ca_file: ca,
            },
            sub: Subscription {
                name: "logins".into(),
                target: "events".into(),
                topic,
                subject: None,
                queue: false,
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
            producer,
        }
    }

    fn send(&mut self, events: &[(i64, &str, usize)]) {
        self.runtime.block_on(async {
            let mut asked = Vec::new();
            for (at, account, n) in events {
                let body = json!({ "t": at, "a": account }).to_string();
                for _ in 0..*n {
                    asked.push(self.producer.send_non_blocking(body.clone()).await.unwrap());
                }
            }
            self.producer.send_batch().await.unwrap();
            for one in asked {
                one.await.unwrap();
            }
        });
    }

    fn run(&self, server: &Server, room: usize, want: f64) -> Result<(), String> {
        *server.room.lock().unwrap() = room;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let handle = self.runtime.handle();
            let reader = s.spawn(|| follow(&self.sub, &self.to, "test", server, &stop, handle));
            let end = Instant::now() + Duration::from_secs(20);
            while server.total() < want && Instant::now() < end && !reader.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_secs(1));
            stop.store(true, Ordering::Relaxed);
            reader.join().unwrap()
        })
    }

    fn cut_and_followed_again(mut self) {
        let handle = self.runtime.handle().clone();
        let _inside = handle.enter();
        let server = Server::default();
        let at = chrono::Utc::now().timestamp() - 20;
        // Each group of 64 holds events of two steps: the end of one must not answer it.
        let steps: Vec<_> = (0..3000)
            .map(|i| (at + (i / 1000) * STEP + (i % 2) * STEP, "ada", 1))
            .collect();
        self.send(&steps);
        self.run(&server, 1, f64::INFINITY).unwrap();
        assert!(server.total() < 3000.0, "cut too late");
        self.run(&server, usize::MAX, 3000.0).unwrap();
        assert_eq!(server.total(), 3000.0);
        self.send(&[(chrono::Utc::now().timestamp(), "ada", 7)]);
        self.run(&server, usize::MAX, 3007.0).unwrap();
        assert_eq!(server.total(), 3007.0);
        // Everything was answered: a server that knows nothing receives nothing.
        let after = Server::default();
        self.run(&after, usize::MAX, 0.0).unwrap();
        assert_eq!(after.total(), 0.0);
        // The producer starts a task when it is dropped: still inside of the runtime.
        drop(self);
    }
}

#[test]
#[ignore = "needs a Pulsar"]
fn a_topic_loses_and_doubles_nothing() {
    Bench::new(1).cut_and_followed_again();
}

#[test]
#[ignore = "needs a Pulsar"]
fn a_topic_of_three_partitions_loses_and_doubles_nothing() {
    Bench::new(3).cut_and_followed_again();
}
