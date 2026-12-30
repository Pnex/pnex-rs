//! Against a real Iggy (`PNEX_TEST_IGGY_URL`, for example `iggy://iggy:iggy@127.0.0.1:8090`).

use std::time::Duration;

use pnex_bus::{Bus, Event, Subscription};

fn bus() -> Option<Bus> {
    match std::env::var("PNEX_TEST_IGGY_URL") {
        Ok(url) => Some(Bus::new(url)),
        Err(_) => {
            eprintln!("PNEX_TEST_IGGY_URL unset — skipped");
            None
        }
    }
}

async fn payload(sub: &mut Subscription) -> String {
    match tokio::time::timeout(Duration::from_secs(5), sub.next()).await {
        Ok(Some(Event::Message(m))) => String::from_utf8(m.payload.to_vec()).unwrap(),
        other => panic!("no message: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscriber_gets_its_channel_from_now_on_and_in_order() {
    let (Some(a), Some(b)) = (bus(), bus()) else {
        return;
    };
    let id = std::process::id();
    let (mine, other) = (format!("pnex:t{id}:v1:1"), format!("pnex:t{id}:v1:2"));
    a.publish(&mine, "before").await.unwrap();
    // `b` is another process: its own connections.
    let mut sub = b.subscribe(&[&mine]).await.unwrap();
    let mut both = b.subscribe(&[&mine, &other]).await.unwrap();
    a.publish(&other, "not mine").await.unwrap();
    for n in 0..50 {
        a.publish(&mine, n.to_string()).await.unwrap();
    }
    for n in 0..50 {
        assert_eq!(payload(&mut sub).await, n.to_string());
    }
    assert_eq!(payload(&mut both).await, "not mine");
    assert_eq!(payload(&mut both).await, "0");
}

#[tokio::test]
async fn a_server_that_is_away_fails_a_send_in_bounded_time() {
    let away = Bus::new("iggy://iggy:iggy@127.0.0.1:1");
    let sent = tokio::time::timeout(Duration::from_secs(8), away.publish("pnex:ctl:v1:1", "x"));
    assert!(sent.await.expect("bounded").is_err());
}
