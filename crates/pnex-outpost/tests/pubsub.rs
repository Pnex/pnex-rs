//! A Pub/Sub subscription emptied, cut and followed again, on the emulator of Google.
//! `PNEX_TEST_PUBSUB=http://127.0.0.1:8681 cargo test -p pnex-outpost --test pubsub -- --ignored`

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::prelude::{Engine, BASE64_STANDARD};
use pnex_outpost::policy::{From, PubSub, Subscription, Tls};
use pnex_outpost::pubsub::follow;
use serde_json::{json, Value};
use support::{Server, STEP};
use tokio::runtime::Runtime;

fn call(runtime: &Runtime, url: String, body: Value, put: bool) -> Value {
    let http = reqwest::Client::new();
    let ask = if put { http.put(&url) } else { http.post(&url) };
    runtime.block_on(async {
        let res = ask.json(&body).send().await.unwrap();
        assert!(res.status().is_success(), "{url} {}", res.status());
        res.json().await.unwrap()
    })
}

#[test]
#[ignore = "needs a Pub/Sub emulator"]
fn a_subscription_loses_and_doubles_nothing() {
    let host = std::env::var("PNEX_TEST_PUBSUB").expect("PNEX_TEST_PUBSUB=url");
    let runtime = Runtime::new().unwrap();
    let name = format!("t{}", uuid::Uuid::new_v4().simple());
    let topic = format!("projects/test/topics/{name}");
    let taken = format!("projects/test/subscriptions/{name}");
    call(&runtime, format!("{host}/v1/{topic}"), json!({}), true);
    let made = json!({ "topic": topic, "ackDeadlineSeconds": 10 });
    call(&runtime, format!("{host}/v1/{taken}"), made, true);
    let send = |at: i64, account: &str, n: usize| {
        let data = BASE64_STANDARD.encode(json!({ "t": at, "a": account }).to_string());
        let messages = vec![json!({ "data": data }); n];
        let url = format!("{host}/v1/{topic}:publish");
        call(&runtime, url, json!({ "messages": messages }), false);
    };
    let to = PubSub {
        project: "test".into(),
        key_file: "/none".into(),
        endpoint: Some(host.clone()),
        tls: Tls::Disable,
    };
    let sub = Subscription {
        name: "logins".into(),
        target: "events".into(),
        topic: name.clone(),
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
    };
    let server = Server::default();
    let run = |room: usize, want: f64| {
        *server.room.lock().unwrap() = room;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let reader = s.spawn(|| follow(&sub, &to, &server, &stop, runtime.handle()));
            let end = Instant::now() + Duration::from_secs(35);
            while server.total() < want && Instant::now() < end && !reader.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_secs(1));
            stop.store(true, Ordering::Relaxed);
            reader.join().unwrap().unwrap();
        });
    };
    for _ in 0..3 {
        let at = chrono::Utc::now().timestamp();
        send(at, "ada", 600);
        send(at, "bob", 10);
        std::thread::sleep(Duration::from_secs(2));
    }
    run(1, f64::INFINITY);
    assert!(server.total() < 1830.0, "cut too late");
    run(usize::MAX, 1830.0);
    assert_eq!(server.total(), 1830.0);
    send(chrono::Utc::now().timestamp(), "ada", 7);
    run(usize::MAX, 1837.0);
    assert_eq!(server.total(), 1837.0);
}
