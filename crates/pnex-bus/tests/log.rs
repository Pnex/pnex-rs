//! The ordered logs against a real Iggy (`PNEX_TEST_IGGY_URL`).

use std::time::{Duration, SystemTime};

use pnex_bus::log::Logs;

const KEEP: Duration = Duration::from_secs(3600);

#[tokio::test(flavor = "multi_thread")]
async fn a_log_is_read_again_by_offset_and_its_account_stays_in_it() {
    let Ok(url) = std::env::var("PNEX_TEST_IGGY_URL") else {
        eprintln!("PNEX_TEST_IGGY_URL unset — skipped");
        return;
    };
    let id = std::process::id();
    let (stream, log) = (format!("t{id}"), "rows");
    let logs = Logs::open(&url, &stream).await.unwrap();
    assert!(logs.ensure(log, KEEP).await.unwrap());
    assert!(!logs.ensure(log, KEEP).await.unwrap(), "it was there");
    assert!(logs.last(log).await.unwrap().is_none());

    let entry = |n: u32| (format!("7:{n}"), n.to_string().into());
    logs.append(log, (0..5).map(entry).collect()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let half = SystemTime::now();
    tokio::time::sleep(Duration::from_millis(50)).await;
    logs.append(log, (5..10).map(entry).collect())
        .await
        .unwrap();
    let read = logs.read(log, 3, 4).await.unwrap();
    let got: Vec<_> = read.iter().map(|e| (e.offset, &e.payload[..])).collect();
    assert_eq!(got, [(3, &b"3"[..]), (4, b"4"), (5, b"5"), (6, b"6")]);
    assert_eq!(logs.first(log).await.unwrap().unwrap().offset, 0);
    let last = logs.last(log).await.unwrap().unwrap();
    assert_eq!((last.offset, last.position.as_deref()), (9, Some("7:9")));
    assert_eq!(logs.since(log, half).await.unwrap().unwrap().offset, 5);
    let later = SystemTime::now() + Duration::from_secs(60);
    assert!(logs.since(log, later).await.unwrap().is_none());
    assert!(logs.read(log, 10, 4).await.unwrap().is_empty());

    // Its account reads and writes this stream; it makes, deletes and sees nothing else.
    let user = format!("u{id}");
    logs.account(&user, "first-password").await.unwrap();
    logs.account(&user, "a-password").await.unwrap();
    let (scheme, rest) = url.split_once("://").unwrap();
    let host = rest.rsplit_once('@').unwrap().1;
    let limited = format!("{scheme}://{user}:a-password@{host}");
    assert!(Logs::open(&limited, "another").await.is_err());
    let other = Logs::open(&url, &format!("o{id}")).await.unwrap();
    other.ensure(log, KEEP).await.unwrap();
    let mine = Logs::existing(&limited, &stream).await.unwrap();
    mine.append(log, vec![entry(10)]).await.unwrap();
    assert_eq!(mine.last(log).await.unwrap().unwrap().offset, 10);
    assert!(mine.delete(log).await.is_err());
    assert!(mine.ensure("new", KEEP).await.is_err());
    let foreign = Logs::existing(&limited, &format!("o{id}")).await.unwrap();
    assert!(foreign.read(log, 0, 1).await.is_err());
    assert!(foreign.append(log, vec![entry(0)]).await.is_err());

    logs.delete(log).await.unwrap();
    other.delete(log).await.unwrap();
    assert!(logs.names().await.unwrap().is_empty());
}
