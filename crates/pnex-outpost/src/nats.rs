//! Follows a JetStream stream of the client as [`crate::subscribe`] follows Kafka
//! (live-monitoring.md D1392). Nothing is written to NATS: the server knows the last step
//! it kept, and the stream is read again from the events received since that step began.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_nats::jetstream::consumer::{pull::OrderedConfig, DeliverPolicy};
use async_nats::jetstream::stream::{LastRawMessageErrorKind, Stream};
use async_nats::ConnectOptions;
use futures_util::StreamExt;
use pnex_aggregate::Aggregator;
use time::OffsetDateTime;
use tokio::runtime::Handle;

use crate::policy::{From, Nats, Subscription, Tls};
use crate::subscribe::{close, now, Outside, Watch, READ_AT_ONCE};

const CLOSE_EVERY: Duration = Duration::from_millis(250);
/// What the clock of a source may be ahead of the clock of NATS.
const SKEW_SECS: i64 = 60;

fn failed(e: impl std::fmt::Display) -> String {
    format!("nats: {e}")
}

async fn open(nats: &Nats, stream: &str) -> Result<Stream, String> {
    let mut options = ConnectOptions::new()
        .name("pnex-outpost")
        .require_tls(nats.tls == Tls::Verify);
    if let Some(ca) = &nats.ca_file {
        options = options.add_root_certificates(ca.clone());
    }
    if let Some((user, file)) = nats.username.as_ref().zip(nats.password_file.as_ref()) {
        options = options.user_and_password(user.clone(), crate::secret(file)?);
    }
    let client = options
        .connect(nats.servers.as_slice())
        .await
        .map_err(failed)?;
    let js = async_nats::jetstream::new(client);
    js.get_stream(stream).await.map_err(failed)
}

/// Whether the events read end with the last one of the stream: an idle stream, and not a
/// line that is cut.
async fn read_all(
    stream: &Stream,
    subject: &str,
    last_read: u64,
    from: i64,
) -> Result<bool, String> {
    match stream.get_last_raw_message_by_subject(subject).await {
        Ok(m) => Ok(m.sequence <= last_read || m.time.unix_timestamp() < from),
        Err(e) if e.kind() == LastRawMessageErrorKind::NoMessageFound => Ok(true),
        Err(e) => Err(failed(e)),
    }
}

/// Follows the stream until `stop`. After an error, the next call starts again from the
/// last step the server kept.
// shortcut: after a long stop, the steps of the whole backlog pass one at a time through
// one reader (33 000 events a second measured on JetStream); split by subject if a client
// needs more.
pub fn follow(
    sub: &Subscription,
    nats: &Nats,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let step = i64::from(sub.spec.step_secs);
    let over = |time: i64| (time - i64::from(sub.grace_secs)).div_euclid(step) * step;
    // The step under way was not followed from its start: its counts would be short.
    let first = (sub.from == From::Now).then(|| (now().div_euclid(step) + 1) * step);
    let kept = out.started(first)?;
    // An event is received after it happened: those of a step not kept came after it began.
    let from = kept.map_or(0, |at| at - step - SKEW_SECS);
    let subject = sub.subject.as_deref().unwrap_or(">");
    let stream = runtime.block_on(open(nats, &sub.topic))?;
    let state = &stream.cached_info().state;
    if kept.is_some_and(|at| at < now())
        && state.messages > 0
        && state.first_sequence > 1
        && state.first_timestamp.unix_timestamp() > from
    {
        out.lost(None);
    }
    let deliver_policy = match OffsetDateTime::from_unix_timestamp(from) {
        Ok(start_time) if kept.is_some() => DeliverPolicy::ByStartTime { start_time },
        _ => DeliverPolicy::All,
    };
    let messages = runtime.block_on(async {
        let consumer = stream.create_consumer(OrderedConfig {
            filter_subject: sub.subject.clone().unwrap_or_default(),
            deliver_policy,
            ..Default::default()
        });
        consumer
            .await
            .map_err(failed)?
            .messages()
            .await
            .map_err(failed)
    })?;
    let mut messages = messages.ready_chunks(READ_AT_ONCE);
    let mut sums = Aggregator::new(sub.spec.clone(), kept.unwrap_or(0))?;
    let mut watch = Watch::start(sub, out, kept.unwrap_or(0))?;
    let (mut last_read, mut high) = (0, 0);
    while !stop.load(Ordering::Relaxed) {
        let read =
            runtime.block_on(async { tokio::time::timeout(CLOSE_EVERY, messages.next()).await });
        let idle = read.is_err();
        let read: Result<Vec<_>, _> = read
            .unwrap_or_else(|_| Some(Vec::new()))
            .ok_or("nats: the stream ended")?
            .into_iter()
            .collect();
        let read = read.map_err(failed)?;
        if let Some(m) = read.last() {
            last_read = m.info().map_err(failed)?.stream_sequence;
        }
        let events: Vec<&[u8]> = read.iter().map(|m| &m.payload[..]).collect();
        for at in watch.push(&events, &mut sums).into_iter().flatten() {
            high = high.max(at);
        }
        // Read before the question: an event that arrives after the answer is not early.
        let clock = now();
        let mut time = high.min(clock);
        if idle && over(time) <= sums.closed_before() && over(clock) > sums.closed_before() {
            let all = read_all(&stream, subject, last_read, from);
            if runtime.block_on(all)? {
                time = clock;
            }
        }
        let time = time - i64::from(sub.grace_secs);
        for done in close(&sub.name, &mut sums, &mut watch, time, step) {
            if !out.keep(done) {
                return Ok(());
            }
        }
        watch.refresh(sub, out);
    }
    Ok(())
}
