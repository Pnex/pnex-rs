//! Follows a JetStream stream of the client as [`crate::subscribe`] follows Kafka
//! (live-monitoring.md D1392). Nothing is written to NATS: the server knows the last step
//! it kept, and the stream is read again from the events received since that step began.

use std::sync::atomic::AtomicBool;

use async_nats::jetstream::consumer::pull::{Ordered, OrderedConfig};
use async_nats::jetstream::consumer::DeliverPolicy;
use async_nats::jetstream::stream::{LastRawMessageErrorKind, Stream};
use async_nats::ConnectOptions;
use futures_util::stream::ReadyChunks;
use futures_util::StreamExt;
use time::OffsetDateTime;
use tokio::runtime::Handle;

use crate::feed::{self, Feed, CLOSE_EVERY};
use crate::policy::{Nats, Subscription, Tls};
use crate::subscribe::{now, Outside, READ_AT_ONCE};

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

struct Reader<'a> {
    stream: Stream,
    subject: &'a str,
    messages: ReadyChunks<Ordered>,
    last_read: u64,
    from: i64,
}

impl Feed for Reader<'_> {
    type Event = async_nats::jetstream::message::Message;

    fn body(event: &Self::Event) -> &[u8] {
        &event.payload
    }

    async fn read(&mut self) -> Result<Vec<Self::Event>, String> {
        let Ok(read) = tokio::time::timeout(CLOSE_EVERY, self.messages.next()).await else {
            return Ok(Vec::new());
        };
        let read = read.ok_or("nats: the stream ended")?.into_iter();
        let read: Vec<_> = read.collect::<Result<_, _>>().map_err(failed)?;
        if let Some(m) = read.last() {
            self.last_read = m.info().map_err(failed)?.stream_sequence;
        }
        Ok(read)
    }

    async fn all_read(&mut self) -> Result<bool, String> {
        let last = self.stream.get_last_raw_message_by_subject(self.subject);
        match last.await {
            Ok(m) => Ok(m.sequence <= self.last_read || m.time.unix_timestamp() < self.from),
            Err(e) if e.kind() == LastRawMessageErrorKind::NoMessageFound => Ok(true),
            Err(e) => Err(failed(e)),
        }
    }
}

/// Follows the stream until `stop`.
pub fn follow(
    sub: &Subscription,
    nats: &Nats,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let kept = feed::begin(sub, out)?;
    let from = kept.map_or(0, |at| feed::since(sub, at));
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
    let mut reader = Reader {
        stream,
        subject: sub.subject.as_deref().unwrap_or(">"),
        messages: messages.ready_chunks(READ_AT_ONCE),
        last_read: 0,
        from,
    };
    feed::follow(sub, kept, &mut reader, out, stop, runtime)
}
