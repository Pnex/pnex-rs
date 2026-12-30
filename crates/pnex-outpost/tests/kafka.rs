//! A topic cut and followed again, on Azure Event Hubs or another broker with an account.
//! `PNEX_TEST_KAFKA=localhost:9092 PNEX_TEST_KAFKA_TOPIC=eh1 PNEX_TEST_KAFKA_USER='$ConnectionString'
//! PNEX_TEST_KAFKA_PASSWORD=... cargo test -p pnex-outpost --test kafka -- --ignored`

mod support;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pnex_outpost::policy::{From, Kafka, Mechanism, Subscription, Tls};
use pnex_outpost::subscribe::follow;
use rdkafka::producer::{BaseProducer, BaseRecord, Producer};
use rdkafka::ClientConfig;
use serde_json::json;
use support::{Server, STEP};

#[test]
#[ignore = "needs an Event Hubs"]
fn a_topic_loses_and_doubles_nothing() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name}"));
    let (broker, topic) = (var("PNEX_TEST_KAFKA"), var("PNEX_TEST_KAFKA_TOPIC"));
    let (user, password) = (var("PNEX_TEST_KAFKA_USER"), var("PNEX_TEST_KAFKA_PASSWORD"));
    let mut secret = tempfile::NamedTempFile::new().unwrap();
    writeln!(secret, "{password}").unwrap();
    let producer: BaseProducer = ClientConfig::new()
        .set("bootstrap.servers", &broker)
        .set("security.protocol", "sasl_plaintext")
        .set("sasl.mechanism", "PLAIN")
        .set("sasl.username", &user)
        .set("sasl.password", &password)
        .create()
        .unwrap();
    let send = |at: i64, account: &str, n: usize| {
        let body = json!({ "t": at, "a": account }).to_string();
        for i in 0..n {
            let key = i.to_string();
            let record = BaseRecord::to(&topic).key(&key).payload(&body);
            producer.send(record).map_err(|(e, _)| e).unwrap();
        }
        producer.flush(Duration::from_secs(20)).unwrap();
    };
    let to = Kafka {
        brokers: vec![broker.clone()],
        username: Some(user.clone()),
        password_file: Some(secret.path().into()),
        mechanism: Mechanism::Plain,
        tls: Tls::Disable,
        ca_file: None,
    };
    let sub = Subscription {
        name: "logins".into(),
        target: "events".into(),
        topic: topic.clone(),
        subject: None,
        queue: false,
        from: From::Now,
        grace_secs: 1,
        detections: false,
        spec: serde_json::from_value(json!({
            "time": "t", "time_unit": "seconds", "step_secs": STEP,
            "by": [{ "name": "account", "field": "a" }],
            "measures": [{ "name": "n", "function": "count" }], "max_entities": 10
        }))
        .unwrap(),
    };
    let group = format!("t{}", uuid::Uuid::new_v4().simple());
    let server = Server::default();
    let run = |room: usize, want: f64, secs: u64| {
        *server.room.lock().unwrap() = room;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let reader = s.spawn(|| follow(&sub, &to, &group, &server, &stop));
            let end = Instant::now() + Duration::from_secs(secs);
            while server.total() < want && Instant::now() < end && !reader.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_secs(1));
            stop.store(true, Ordering::Relaxed);
            reader.join().unwrap().unwrap();
        });
    };
    // Its place is kept from here: what other tests left in the topic does not count.
    run(usize::MAX, f64::INFINITY, 8);
    for _ in 0..3 {
        let at = chrono::Utc::now().timestamp();
        send(at, "ada", 600);
        send(at, "bob", 10);
        std::thread::sleep(Duration::from_secs(2));
    }
    run(1, f64::INFINITY, 20);
    assert!(server.total() < 1830.0, "cut too late");
    run(usize::MAX, 1830.0, 20);
    assert_eq!(server.total(), 1830.0);
    send(chrono::Utc::now().timestamp(), "ada", 7);
    run(usize::MAX, 1837.0, 20);
    assert_eq!(server.total(), 1837.0);
    assert!(!server.lost.load(Ordering::Relaxed));
}
