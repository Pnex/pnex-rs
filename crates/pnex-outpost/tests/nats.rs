//! A JetStream followed, cut and followed again: no step is missing, none differs.
//! `PNEX_TEST_NATS=127.0.0.1:4222 cargo test -p pnex-outpost --test nats -- --ignored`

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, stream::Config};
use pnex_core::outposts::{OutpostRules, OutpostSeries};
use pnex_outpost::nats::follow;
use pnex_outpost::policy::{From, Nats, Subscription, Tls};
use pnex_outpost::subscribe::Outside;
use serde_json::json;

const STEP: i64 = 2;

#[derive(Default)]
struct Server {
    rows: Mutex<BTreeMap<(i64, String), f64>>,
    until: Mutex<Option<i64>>,
    /// Steps taken before the line is cut.
    room: Mutex<usize>,
    lost: AtomicBool,
}

impl Outside for Server {
    fn keep(&self, step: OutpostSeries) -> bool {
        let mut room = self.room.lock().unwrap();
        if *room == 0 {
            return false;
        }
        *room -= 1;
        let mut until = self.until.lock().unwrap();
        // As the server does: a step already kept changes nothing.
        if until.is_none_or(|u| step.at >= u) {
            *until = Some(step.at + STEP);
            for r in step.rows {
                let key = (step.at, r.entity[0].clone());
                self.rows.lock().unwrap().insert(key, r.values[0].unwrap());
            }
        }
        true
    }
    fn lost(&self, _: Option<i64>) {
        self.lost.store(true, Ordering::Relaxed);
    }
    fn started(&self, first: Option<i64>) -> Result<Option<i64>, String> {
        let mut until = self.until.lock().unwrap();
        *until = until.or(first);
        Ok(*until)
    }
    fn rules(&self, _: Option<&str>, _: Option<i64>) -> Result<Option<OutpostRules>, String> {
        unreachable!("the policy lets no rule run")
    }
    fn watching(&self, _: usize, _: Vec<String>) {}
}

impl Server {
    fn total(&self) -> f64 {
        self.rows.lock().unwrap().values().sum()
    }
}

#[test]
#[ignore = "needs a NATS server with JetStream"]
fn a_stream_cut_and_followed_again_loses_and_doubles_nothing() {
    let url = std::env::var("PNEX_TEST_NATS").expect("PNEX_TEST_NATS=host:port");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let name = format!("t{}", chrono::Utc::now().timestamp_millis());
    let js = runtime.block_on(async {
        let js = jetstream::new(async_nats::connect(&url).await.unwrap());
        let config = Config {
            name: name.clone(),
            subjects: vec![format!("{name}.>")],
            ..Default::default()
        };
        js.create_stream(config).await.unwrap();
        js
    });
    let send = |subject: &str, at: i64, account: &str, n: usize| {
        runtime.block_on(async {
            for _ in 0..n {
                let body = json!({ "t": at, "a": account }).to_string();
                let subject = format!("{name}.{subject}");
                js.publish(subject, body.into())
                    .await
                    .unwrap()
                    .await
                    .unwrap();
            }
        });
    };
    let nats = Nats {
        servers: vec![url],
        username: None,
        password_file: None,
        tls: Tls::Disable,
        ca_file: None,
    };
    let sub = Subscription {
        name: "logins".into(),
        target: "events".into(),
        topic: name.clone(),
        subject: Some(format!("{name}.auth")),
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
    let server = Server::default();
    let run = |room: usize, want: f64| {
        *server.room.lock().unwrap() = room;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let reader = s.spawn(|| follow(&sub, &nats, &server, &stop, runtime.handle()));
            let end = Instant::now() + Duration::from_secs(20);
            while server.total() < want && Instant::now() < end && !reader.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
            }
            stop.store(true, Ordering::Relaxed);
            reader.join().unwrap().unwrap();
        });
    };

    // Events of three steps, and some of another subject.
    let start = chrono::Utc::now().timestamp() / STEP * STEP;
    for _ in 0..3 {
        let at = chrono::Utc::now().timestamp();
        send("auth", at, "ada", 30);
        send("auth", at, "bob", 10);
        send("other", at, "eve", 5);
        std::thread::sleep(Duration::from_secs(2));
    }
    // One step kept, then the line is cut; the rest comes after the restart, and the last
    // step closes although no later event pushes it.
    run(1, f64::INFINITY);
    assert!(server.total() < 120.0, "cut too late");
    run(usize::MAX, 120.0);
    assert_eq!(server.total(), 120.0);
    // Again: what was kept is read again and changes nothing.
    send("auth", chrono::Utc::now().timestamp(), "ada", 7);
    run(usize::MAX, 127.0);
    assert_eq!(server.total(), 127.0);
    let rows = server.rows.lock().unwrap();
    assert!(rows.keys().all(|(at, who)| *at >= start && who != "eve"));
    assert!(!server.lost.load(Ordering::Relaxed));
    runtime.block_on(js.delete_stream(&name)).unwrap();
}
