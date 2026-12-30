//! Follows a RabbitMQ of the client (live-monitoring.md D1392). A stream keeps its events
//! and is read again by date, as a JetStream. A queue gives each event once: it is answered
//! when the server kept its step, so a cut gives back those of the steps still open.

use std::future::Future;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use futures_util::stream::ReadyChunks;
use futures_util::{FutureExt, StreamExt};
use lapin::message::Delivery;
use lapin::options::{
    BasicAckOptions, BasicCancelOptions, BasicConsumeOptions, BasicQosOptions, QueueDeclareOptions,
};
use lapin::runtime::default_runtime;
use lapin::tcp::OwnedTLSConfig;
use lapin::types::{AMQPValue, FieldTable, LongString};
use lapin::uri::{AMQPAuthority, AMQPScheme, AMQPUri, AMQPUserInfo};
use lapin::{Channel, Connection, ConnectionProperties, Consumer, Queue};
use tokio::runtime::Handle;

use crate::feed::{self, Feed, CLOSE_EVERY};
use crate::policy::{RabbitMq, Subscription, Tls};
use crate::subscribe::{now, Outside, READ_AT_ONCE};

const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// The end of a chunk of a stream: its events come together.
const CHUNK_QUIET: Duration = Duration::from_millis(300);
/// Events a consumer holds unanswered, so in memory here at most.
const PREFETCH: u16 = 10_000;
/// Events of the open steps of a queue: RabbitMQ keeps them all until they are answered.
// shortcut: a queue with more in two steps is refused with a clear reason; use a stream.
const UNANSWERED_MAX: usize = 1_000_000;
/// Only a stream puts it on its events.
const OFFSET: &str = "x-stream-offset";

fn failed(e: impl std::fmt::Display) -> String {
    format!("rabbitmq: {e}")
}

pub(crate) fn address(server: &str) -> Option<(&str, u16)> {
    let (host, port) = server.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty()).then_some((host, port.parse().ok()?))
}

/// An answer in time, or an error: a line cut in silence must not hold the subscription.
async fn ask<T>(asked: impl Future<Output = lapin::Result<T>>) -> Result<T, String> {
    match tokio::time::timeout(ASK_TIMEOUT, asked).await {
        Ok(done) => done.map_err(failed),
        Err(_) => Err("rabbitmq: no answer".into()),
    }
}

async fn connect(to: &RabbitMq) -> Result<Connection, String> {
    crate::tls_provider();
    let password = crate::secret(&to.password_file)?;
    let ca = to.ca_file.as_ref().map(std::fs::read_to_string);
    let ca = ca
        .transpose()
        .map_err(|e| failed(format!("ca_file: {e}")))?;
    let mut last = String::new();
    for (host, port) in to.servers.iter().filter_map(|s| address(s)) {
        let uri = AMQPUri {
            scheme: match to.tls {
                Tls::Verify => AMQPScheme::AMQPS,
                Tls::Disable => AMQPScheme::AMQP,
            },
            authority: AMQPAuthority {
                userinfo: AMQPUserInfo {
                    username: to.username.clone(),
                    password: password.clone(),
                },
                host: host.into(),
                port,
            },
            vhost: to.vhost.clone(),
            query: Default::default(),
        };
        let named = ConnectionProperties::default().with_connection_name("pnex-outpost".into());
        let tls = OwnedTLSConfig {
            identity: None,
            cert_chain: ca.clone(),
        };
        let runtime = default_runtime().map_err(failed)?;
        match ask(Connection::connect_uri_with_config(
            uri, named, tls, runtime,
        ))
        .await
        {
            Ok(connection) => return Ok(connection),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn channel(connection: &Connection, prefetch: u16) -> Result<Channel, String> {
    let channel = ask(connection.create_channel()).await?;
    ask(channel.basic_qos(prefetch, BasicQosOptions::default())).await?;
    Ok(channel)
}

async fn consume(
    channel: &Channel,
    name: &str,
    from: Option<AMQPValue>,
) -> Result<Consumer, String> {
    let mut args = FieldTable::default();
    if let Some(from) = from {
        args.insert(OFFSET.into(), from);
    }
    let options = BasicConsumeOptions::default();
    ask(channel.basic_consume(name.into(), "".into(), options, args)).await
}

/// Asks about the queue or the stream, and creates nothing.
async fn state(channel: &Channel, name: &str) -> Result<Queue, String> {
    let options = QueueDeclareOptions {
        passive: true,
        ..Default::default()
    };
    ask(channel.queue_declare(name.into(), options, FieldTable::default())).await
}

async fn answer(channel: &Channel, tag: u64, multiple: bool) -> Result<(), String> {
    ask(channel.basic_ack(tag, BasicAckOptions { multiple })).await
}

fn offset(d: &Delivery) -> Option<i64> {
    match d.properties.headers().as_ref()?.inner().get(OFFSET)? {
        AMQPValue::LongLongInt(o) => Some(*o),
        _ => None,
    }
}

async fn next(messages: &mut ReadyChunks<Consumer>) -> Result<Vec<Delivery>, String> {
    let Ok(read) = tokio::time::timeout(CLOSE_EVERY, messages.next()).await else {
        return Ok(Vec::new());
    };
    let read = read.ok_or("rabbitmq: the source is gone")?.into_iter();
    read.collect::<Result<_, _>>().map_err(failed)
}

fn named(from: &str) -> AMQPValue {
    AMQPValue::LongString(LongString::from(from))
}

struct Stream<'a> {
    connection: &'a Connection,
    channel: Channel,
    name: &'a str,
    messages: ReadyChunks<Consumer>,
    last_read: i64,
    /// Told once, when the stream starts again after what is not read yet.
    lost: Option<&'a dyn Fn()>,
}

impl Stream<'_> {
    /// First and last offset of the chunk at `from`: `first` or `last` of the stream.
    async fn chunk(&self, from: &str) -> Result<Option<(i64, i64)>, String> {
        let channel = channel(self.connection, u16::MAX).await?;
        let mut messages = consume(&channel, self.name, Some(named(from))).await?;
        let mut found: Option<(i64, i64)> = None;
        // An empty stream says nothing: only the first event is worth the long wait.
        let mut wait = Duration::from_secs(2);
        while let Ok(Some(read)) = tokio::time::timeout(wait, messages.next()).await {
            if let Some(o) = offset(&read.map_err(failed)?) {
                found = Some(found.map_or((o, o), |(first, last)| (first.min(o), last.max(o))));
            }
            wait = CHUNK_QUIET;
            // The start of a stream says enough with its first event, and goes on for long.
            if from == "first" {
                break;
            }
        }
        ask(channel.close(200, "read".into())).await?;
        Ok(found)
    }
}

impl Feed for Stream<'_> {
    type Event = Delivery;

    fn body(event: &Delivery) -> &[u8] {
        &event.data
    }

    async fn read(&mut self) -> Result<Vec<Delivery>, String> {
        let read = next(&mut self.messages).await?;
        if let Some((first, last)) = read.first().zip(read.last()) {
            // Before the first answer: on a queue, an answer removes the event.
            self.last_read = offset(last)
                .ok_or("rabbitmq: this is a queue, not a stream; `queue: true` would empty it")?;
            if let Some((lost, first)) = self.lost.take().zip(offset(first)) {
                let oldest = self.chunk("first").await?;
                if first > 0 && oldest.is_some_and(|(oldest, _)| oldest == first) {
                    lost();
                }
            }
            // On a stream an answer only asks for more.
            answer(&self.channel, last.delivery_tag, true).await?;
        }
        Ok(read)
    }

    async fn all_read(&mut self) -> Result<bool, String> {
        match self.chunk("last").await? {
            Some((_, last)) => Ok(last <= self.last_read),
            None => Ok(state(&self.channel, self.name).await?.message_count() == 0),
        }
    }
}

struct Waiting<'a> {
    channel: Channel,
    name: &'a str,
    messages: ReadyChunks<Consumer>,
    /// Read by `all_read` while it asked.
    ahead: Vec<Delivery>,
    /// Tags of the events just read, then the unanswered ones with their time, by tag.
    just: Vec<u64>,
    open: Vec<(i64, u64)>,
    /// Last tag of the consumers before the one in place.
    before: u64,
    last: u64,
    tag: String,
}

impl Waiting<'_> {
    /// A consumer that holds all it may gets nothing more, and its step could never end:
    /// another takes its place. It starts once the first is empty, so the order stays.
    async fn go_on(&mut self) -> Result<(), String> {
        if self.open.len() >= UNANSWERED_MAX {
            return Err("rabbitmq: too many events in a step for a queue, use a stream".into());
        }
        let fresh = consume(&self.channel, self.name, None).await?;
        let full = std::mem::replace(&mut self.tag, fresh.tag().to_string());
        self.messages = fresh.ready_chunks(READ_AT_ONCE);
        self.before = self.last;
        // After the new one: a queue may delete itself with its last consumer.
        ask(self
            .channel
            .basic_cancel(full.as_str().into(), BasicCancelOptions::default()))
        .await
    }
}

impl Feed for Waiting<'_> {
    type Event = Delivery;

    fn body(event: &Delivery) -> &[u8] {
        &event.data
    }

    async fn read(&mut self) -> Result<Vec<Delivery>, String> {
        // Those it still holds, not all it gave: what it has not given yet would be lost.
        let others = self.open.partition_point(|(_, tag)| *tag <= self.before);
        if self.open.len() - others >= usize::from(PREFETCH) {
            self.go_on().await?;
        }
        let read = match std::mem::take(&mut self.ahead) {
            ahead if ahead.is_empty() => next(&mut self.messages).await?,
            ahead => ahead,
        };
        if read.iter().any(|d| offset(d).is_some()) {
            return Err("rabbitmq: this is a stream, not a queue; remove `queue`".into());
        }
        self.last = read.last().map_or(self.last, |d| d.delivery_tag);
        self.just = read.iter().map(|d| d.delivery_tag).collect();
        Ok(read)
    }

    async fn placed(&mut self, times: &[Option<i64>]) -> Result<(), String> {
        for (tag, time) in self.just.drain(..).zip(times) {
            match time {
                Some(time) => self.open.push((*time, tag)),
                None => answer(&self.channel, tag, false).await?,
            }
        }
        Ok(())
    }

    async fn all_read(&mut self) -> Result<bool, String> {
        let left = state(&self.channel, self.name).await?.message_count();
        // What left the queue before the answer is already here.
        if let Some(read) = self.messages.next().now_or_never() {
            let read = read.ok_or("rabbitmq: the source is gone")?.into_iter();
            self.ahead = read.collect::<Result<_, _>>().map_err(failed)?;
        }
        Ok(left == 0 && self.ahead.is_empty())
    }

    async fn kept(&mut self, before: i64) -> Result<(), String> {
        // In the order of their tags: the first ones leave in one answer.
        let first = self.open.iter().take_while(|(time, _)| *time < before);
        let first = first.count();
        if let Some((_, tag)) = first.checked_sub(1).map(|last| self.open[last]) {
            answer(&self.channel, tag, true).await?;
        }
        let mut open = Vec::new();
        for (time, tag) in self.open.drain(..).skip(first) {
            if time < before {
                answer(&self.channel, tag, false).await?;
            } else {
                open.push((time, tag));
            }
        }
        self.open = open;
        Ok(())
    }
}

/// Follows the stream or the queue until `stop`.
pub fn follow(
    sub: &Subscription,
    to: &RabbitMq,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let kept = feed::begin(sub, out)?;
    let connection = runtime.block_on(connect(to))?;
    let done = read(sub, kept, &connection, out, stop, runtime);
    // Else the queue still has this reader when the next one comes.
    let _ = runtime.block_on(ask(connection.close(200, "done".into())));
    done
}

fn read(
    sub: &Subscription,
    kept: Option<i64>,
    connection: &Connection,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let name = sub.topic.as_str();
    if sub.queue {
        let mut waiting = runtime.block_on(async {
            let channel = channel(connection, PREFETCH).await?;
            // It would take a part of the events, and lose those we take.
            if state(&channel, name).await?.consumer_count() > 0 {
                return Err("rabbitmq: another program reads this queue".to_string());
            }
            let messages = consume(&channel, name, None).await?;
            Ok(Waiting {
                tag: messages.tag().to_string(),
                messages: messages.ready_chunks(READ_AT_ONCE),
                channel,
                name,
                ahead: Vec::new(),
                just: Vec::new(),
                open: Vec::new(),
                before: 0,
                last: 0,
            })
        })?;
        return feed::follow(sub, kept, &mut waiting, out, stop, runtime);
    }
    let lost = || out.lost(None);
    let resumed = kept.is_some_and(|at| at < now());
    let mut stream = runtime.block_on(async {
        let channel = channel(connection, PREFETCH).await?;
        let from = kept.and_then(|at| u64::try_from(feed::since(sub, at)).ok());
        let from = from.map_or_else(|| named("first"), AMQPValue::Timestamp);
        let messages = consume(&channel, name, Some(from)).await?;
        Ok::<_, String>(Stream {
            connection,
            channel,
            name,
            messages: messages.ready_chunks(READ_AT_ONCE),
            last_read: -1,
            lost: resumed.then_some(&lost),
        })
    })?;
    feed::follow(sub, kept, &mut stream, out, stop, runtime)
}
