//! Topics followed, cut and followed again: a hole, and no step that is short.
//! `PNEX_TEST_MQTT=127.0.0.1:1883 cargo test -p pnex-outpost --test mqtt -- --ignored`, with
//! `PNEX_TEST_MQTT_TLS=localhost:8883` and `PNEX_TEST_MQTT_CA=ca.pem`. Events are sent with
//! `mosquitto_pub`, run by `PNEX_TEST_MQTT_PUB` (`docker exec -i <container> mosquitto_pub`).

mod support;

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pnex_outpost::mqtt::follow;
use pnex_outpost::policy::{From, Mqtt, Subscription, Tls};
use serde_json::json;
use support::{Server, STEP};

fn publisher(topic: &str, more: &[&str]) -> Child {
    let command = std::env::var("PNEX_TEST_MQTT_PUB").expect("PNEX_TEST_MQTT_PUB");
    let mut words = command.split_whitespace();
    Command::new(words.next().unwrap())
        .args(words)
        .args(["-q", "1", "-t", topic])
        .args(more)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap()
}

fn sub(topic: &str) -> Subscription {
    Subscription {
        name: "values".into(),
        target: "events".into(),
        topic: topic.into(),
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
    }
}

fn run(topic: &str, to: &Mqtt, server: &Server, room: usize, secs: u64) -> Result<(), String> {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    *server.room.lock().unwrap() = room;
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        let reader = s.spawn(|| follow(&sub(topic), to, topic, server, &stop, runtime.handle()));
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end && !reader.is_finished() {
            std::thread::sleep(Duration::from_millis(50));
        }
        stop.store(true, Ordering::Relaxed);
        reader.join().unwrap()
    })
}

fn broker(name: &str) -> Mqtt {
    Mqtt {
        servers: vec![std::env::var(name).unwrap_or_else(|_| panic!("{name}=host:port"))],
        username: None,
        password_file: None,
        tls: Tls::Disable,
        ca_file: None,
    }
}

#[test]
#[ignore = "needs a MQTT broker"]
fn a_cut_leaves_a_hole_and_no_short_step() {
    let topic = format!("t{}", chrono::Utc::now().timestamp_micros());
    let to = broker("PNEX_TEST_MQTT");
    let mut old = publisher(&format!("{topic}/old"), &["-r", "-s"]);
    let at = chrono::Utc::now().timestamp() + 2 * STEP;
    let retained = json!({ "t": at, "a": "retained" }).to_string();
    old.stdin
        .take()
        .unwrap()
        .write_all(retained.as_bytes())
        .unwrap();
    old.wait().unwrap();

    // One line, one event, with the count of each second kept on this side.
    let done = AtomicBool::new(false);
    let mut child = publisher(&format!("{topic}/live"), &["-l"]);
    let mut pipe = child.stdin.take().unwrap();
    let server = Server::default();
    let sent = std::thread::scope(|s| {
        let sender = s.spawn(|| {
            let mut sent: BTreeMap<i64, f64> = BTreeMap::new();
            while !done.load(Ordering::Relaxed) {
                let at = chrono::Utc::now().timestamp();
                for _ in 0..20 {
                    writeln!(pipe, "{}", json!({ "t": at, "a": "ada" })).unwrap();
                }
                *sent.entry(at / STEP * STEP).or_default() += 20.0;
                std::thread::sleep(Duration::from_millis(20));
            }
            drop(pipe);
            sent
        });
        run(&format!("{topic}/#"), &to, &server, 2, 15).unwrap();
        assert!(!server.lost.load(Ordering::Relaxed));
        std::thread::sleep(Duration::from_secs(3));
        run(&format!("{topic}/#"), &to, &server, usize::MAX, 9).unwrap();
        done.store(true, Ordering::Relaxed);
        sender.join().unwrap()
    });
    child.wait().unwrap();
    assert!(server.lost.load(Ordering::Relaxed), "the hole is told");
    let rows = server.rows.lock().unwrap();
    assert!(rows.len() >= 4, "{rows:?}");
    for ((at, who), n) in rows.iter() {
        assert_eq!((who.as_str(), n), ("ada", &sent[at]), "step {at}");
    }
}

#[test]
#[ignore = "needs a MQTT broker"]
fn the_last_step_closes_without_a_later_event() {
    let topic = format!("t{}", chrono::Utc::now().timestamp_micros());
    let to = broker("PNEX_TEST_MQTT");
    let server = Server::default();
    std::thread::scope(|s| {
        let reader = s.spawn(|| run(&topic, &to, &server, usize::MAX, 10));
        std::thread::sleep(Duration::from_secs(3));
        let mut child = publisher(&topic, &["-s"]);
        let event = json!({ "t": chrono::Utc::now().timestamp(), "a": "ada" }).to_string();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(event.as_bytes())
            .unwrap();
        child.wait().unwrap();
        reader.join().unwrap().unwrap();
    });
    assert_eq!(server.total(), 1.0);
}

#[test]
#[ignore = "needs a MQTT broker with TLS"]
fn the_broker_shows_a_certificate_of_the_authority() {
    let mut to = broker("PNEX_TEST_MQTT_TLS");
    to.tls = Tls::Verify;
    let topic = format!("t{}", chrono::Utc::now().timestamp_micros());
    let said = run(&topic, &to, &Server::default(), 1, 5).unwrap_err();
    assert!(said.to_lowercase().contains("cert"), "{said}");
    to.ca_file = Some(std::env::var("PNEX_TEST_MQTT_CA").expect("a file").into());
    run(&topic, &to, &Server::default(), 1, 2).unwrap();
}
