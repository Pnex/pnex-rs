//! Empties a queue of an AMQP 1.0 broker of the client, as Azure Service Bus or ActiveMQ
//! (live-monitoring.md D1595). An event is accepted when the server kept its step; what was
//! not comes again.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use fe2o3_amqp::connection::ConnectionHandle;
use fe2o3_amqp::link::delivery::{Delivery, DeliveryInfo};
use fe2o3_amqp::link::receiver::CreditMode;
use fe2o3_amqp::sasl_profile::SaslProfile;
use fe2o3_amqp::session::SessionHandle;
use fe2o3_amqp::types::messaging::annotations::OwnedKey;
use fe2o3_amqp::types::messaging::message::__private::Deserializable;
use fe2o3_amqp::types::messaging::{
    AmqpValue, ApplicationProperties, Body, Message, Properties, Source, Target,
};
use fe2o3_amqp::types::primitives::{OrderedMap, SimpleValue, Symbol, Value};
use fe2o3_amqp::{Connection, Receiver, Sender, Session};
use futures_util::FutureExt;
use tokio::runtime::Handle;

use crate::feed::{self, Feed, Held, CLOSE_EVERY};
use crate::policy::{Amqp, Subscription};
use crate::subscribe::{now, Outside, READ_AT_ONCE};

const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// Events the broker may send before it is asked for more.
const CREDIT: u32 = 2000;
/// No event for this long with credit left: the queue is empty, or a Service Bus rests.
const QUIET: Duration = Duration::from_secs(1);
/// What a Service Bus that is asked too much wants before the next question.
const REST: Duration = Duration::from_secs(10);
/// Peeks for one question: the numbers have holes where others took events.
const PEEKS: usize = 10;
/// Events a peek gives at once.
const PEEK: i32 = 100;
/// Unanswered events: the backlog or the steps are too long for this outpost.
const HELD_MAX: usize = 1_000_000;

fn failed(e: impl std::fmt::Display) -> String {
    format!("amqp: {e}")
}

async fn in_time<T, E: std::fmt::Display>(
    ask: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match tokio::time::timeout(ASK_TIMEOUT, ask).await {
        Ok(said) => said.map_err(failed),
        Err(_) => Err(failed("no answer")),
    }
}

async fn connect(to: &Amqp, server: &str) -> Result<ConnectionHandle<()>, String> {
    let (host, _) = crate::address(server).ok_or_else(|| failed("host:port expected"))?;
    let line = in_time(crate::net::dial(server, to.tls, &to.ca_file)).await?;
    // The line is in TLS already: the scheme says how the crate would open one.
    let open = Connection::builder()
        .container_id(format!("pnex-outpost-{}", uuid::Uuid::new_v4()))
        .scheme("amqp")
        .hostname(host)
        .sasl_hostname(host)
        .idle_time_out(30_000u32)
        .sasl_profile(SaslProfile::Plain {
            username: to.username.clone(),
            password: crate::secret(&to.password_file)?,
        })
        .open_with_stream(line);
    in_time(open).await
}

/// A link to the queue, which gives nothing before it has credit.
async fn attach(session: &mut SessionHandle<()>, queue: &str) -> Result<Receiver, String> {
    // A queue, and not a copy of each event for this reader.
    let source = Source::builder()
        .address(queue)
        .capabilities(vec![Symbol::from("queue")])
        .build();
    let attach = Receiver::builder()
        .name(format!("pnex-{}", uuid::Uuid::new_v4()))
        .source(source)
        .credit_mode(CreditMode::Manual)
        .attach(session);
    in_time(attach).await
}

/// The first events of a Service Bus from the number `from`, which stay where they are:
/// their numbers, and whether each can be received. None: it is asked too much.
async fn peek(
    session: &mut SessionHandle<()>,
    queue: &str,
    from: i64,
) -> Result<Option<Vec<(i64, bool)>>, String> {
    let node = format!("{queue}/$management");
    let me = format!("pnex-{}", uuid::Uuid::new_v4());
    let answers = Receiver::builder()
        .name(format!("{me}-answers"))
        .source(node.as_str())
        .target(Target::builder().address(me.as_str()).build())
        .attach(session);
    let mut answers = in_time(answers).await?;
    let asks = Sender::builder().name(format!("{me}-asks")).target(node);
    let mut asks = in_time(asks.attach(session)).await?;
    let mut body = OrderedMap::new();
    body.insert(
        Value::String("from-sequence-number".into()),
        Value::Long(from),
    );
    body.insert(Value::String("message-count".into()), Value::Int(PEEK));
    let ask = Message::builder()
        .properties(Properties::builder().message_id(1u64).reply_to(me).build())
        .application_properties(
            ApplicationProperties::builder()
                .insert("operation", "com.microsoft:peek-message")
                .build(),
        )
        .value(Value::Map(body))
        .build();
    in_time(asks.send(ask)).await?;
    let said = in_time(answers.recv::<AmqpValue<Value>>()).await?;
    in_time(answers.accept(&said)).await?;
    let said = said.into_message();
    let code = said.application_properties.as_ref();
    let code = code.and_then(|p| p.0.get("statusCode"));
    let listed = match code {
        Some(SimpleValue::Int(204)) => Some(Vec::new()),
        Some(SimpleValue::Int(200)) => Some(numbers(&said.body.0)?),
        Some(SimpleValue::Int(503)) => None,
        _ => return Err(failed("the queue refuses a peek")),
    };
    in_time(asks.close()).await?;
    in_time(answers.close()).await?;
    Ok(listed)
}

fn numbers(listed: &Value) -> Result<Vec<(i64, bool)>, String> {
    let named = |map: &Value, name: &str| match map {
        Value::Map(m) => m.get(&Value::String(name.into())).cloned(),
        _ => None,
    };
    let Some(Value::List(events)) = named(listed, "messages") else {
        return Err(failed("not an answer to a peek"));
    };
    let mut out = Vec::new();
    for event in &events {
        let Some(Value::Binary(event)) = named(event, "message") else {
            return Err(failed("not an answer to a peek"));
        };
        let event: Deserializable<Message<Body<Value>>> =
            serde_amqp::from_slice(&event).map_err(failed)?;
        let number = note(&event.0, "x-opt-sequence-number");
        let number = number.ok_or_else(|| failed("not an answer to a peek"))?;
        // Neither deferred nor for later.
        let comes = note(&event.0, "x-opt-message-state").unwrap_or(0) == 0;
        out.push((number, comes));
    }
    Ok(out)
}

/// A number the broker writes on an event.
fn note(message: &Message<Body<Value>>, name: &str) -> Option<i64> {
    let notes = message.message_annotations.as_ref()?;
    let named = |k: &OwnedKey| matches!(k, OwnedKey::Symbol(s) if s.as_str() == name);
    match notes.0.iter().find(|(k, _)| named(k))?.1 {
        Value::Long(n) => Some(*n),
        Value::Int(n) => Some((*n).into()),
        Value::Timestamp(t) => Some(t.milliseconds()),
        _ => None,
    }
}

fn bytes(body: Body<Value>) -> Vec<u8> {
    match body {
        Body::Data(parts) => parts.into_iter().flat_map(|d| d.0.into_vec()).collect(),
        Body::Value(v) => match v.0 {
            Value::String(s) => s.into_bytes(),
            Value::Binary(b) => b.into_vec(),
            _ => Vec::new(),
        },
        Body::Sequence(_) | Body::Empty => Vec::new(),
    }
}

/// The numbers of the events seen, as ranges: start and end, both in.
#[derive(Default)]
struct Seen(BTreeMap<i64, i64>);

impl Seen {
    fn add(&mut self, mut from: i64, mut to: i64) {
        while let Some((&a, &b)) = self.0.range(..=to + 1).next_back() {
            if b < from - 1 {
                break;
            }
            (from, to) = (from.min(a), to.max(b));
            self.0.remove(&a);
        }
        self.0.insert(from, to);
    }

    fn has(&self, n: i64) -> bool {
        self.0.range(..=n).next_back().is_some_and(|(_, b)| *b >= n)
    }

    /// The first number not seen, from `n`.
    fn next(&self, n: i64) -> i64 {
        let around = self.0.range(..=n).next_back();
        around.map_or(n, |(_, b)| n.max(b + 1))
    }
}

struct Queue<'a> {
    session: &'a mut SessionHandle<()>,
    queue: &'a str,
    /// A Service Bus, which locks what it gives and numbers it.
    locks: bool,
    seen: Seen,
    receiver: Receiver,
    read: u64,
    last_at: Instant,
    /// The queue had nothing more, since the last event that waited there.
    emptied: bool,
    held: Held<DeliveryInfo>,
}

impl Queue<'_> {
    fn take(&mut self, event: Delivery<Body<Value>>) -> Result<Option<Vec<u8>>, String> {
        self.last_at = Instant::now();
        self.read += 1;
        let (info, message) = event.into_parts();
        // Service Bus numbers its events: one whose lock ended comes with its number.
        let id = match note(&message, "x-opt-sequence-number") {
            // Each partition has its own numbers and its own order.
            Some(n) if n >> 48 != 0 => {
                return Err(failed("a queue without partitions expected"));
            }
            Some(n) => {
                self.seen.add(n, n);
                format!("n{n}")
            }
            None => format!("r{}", self.read),
        };
        // Without a date, the queue is taken in its order.
        let sent = note(&message, "x-opt-enqueued-time");
        let age = sent.map_or(0, |ms| now() - ms / 1000);
        let new = self.held.take(id, info, age);
        self.emptied &= self.held.late_secs().is_some();
        Ok(new.then(|| bytes(message.body)))
    }

    /// Whether every event a Service Bus lists was seen. None: it is asked too much. Asked
    /// too much, it also rests with events left, and it gives those whose lock ended in no
    /// order: neither its silence nor the last number says anything.
    async fn is_all_seen(&mut self) -> Result<Option<bool>, String> {
        for _ in 0..PEEKS {
            let from = self.seen.next(1);
            let Some(listed) = peek(self.session, self.queue, from).await? else {
                return Ok(None);
            };
            let Some((last, _)) = listed.last() else {
                return Ok(Some(true));
            };
            if listed.iter().any(|(n, comes)| *comes && !self.seen.has(*n)) {
                return Ok(Some(false));
            }
            self.seen.add(from, *last);
        }
        Ok(Some(false))
    }

    /// Whether the queue has nothing more. An answer also shows that the line holds.
    async fn is_empty(&mut self) -> Result<bool, String> {
        if self.last_at.elapsed() < QUIET {
            return Ok(false);
        }
        if self.locks {
            let said = self.is_all_seen().await?;
            // Each question counts against the limit of the Service Bus.
            self.last_at = Instant::now() + if said.is_none() { REST } else { QUIET };
            return Ok(said == Some(true));
        }
        let asked = attach(self.session, self.queue).await?;
        in_time(asked.close()).await?;
        Ok(true)
    }

    async fn accept(&self, events: Vec<DeliveryInfo>) -> Result<(), String> {
        let answers = self.receiver.disposer();
        for event in events {
            answers.accept(event).await.map_err(failed)?;
        }
        Ok(())
    }
}

impl Feed for Queue<'_> {
    type Event = Vec<u8>;

    fn body(event: &Vec<u8>) -> &[u8] {
        event
    }

    async fn read(&mut self) -> Result<Vec<Vec<u8>>, String> {
        if !self.held.is_ready() {
            tokio::time::sleep(CLOSE_EVERY).await;
            self.last_at = Instant::now();
            return Ok(Vec::new());
        }
        if self.held.len() >= HELD_MAX {
            return Err(failed("too many events wait in this queue"));
        }
        if self.receiver.credit() < CREDIT / 2 {
            self.receiver.set_credit(CREDIT).await.map_err(failed)?;
        }
        let mut out = Vec::new();
        let first = tokio::time::timeout(CLOSE_EVERY, self.receiver.recv()).await;
        let mut next = first.ok();
        while let Some(event) = next {
            out.extend(self.take(event.map_err(failed)?)?);
            if out.len() >= READ_AT_ONCE {
                break;
            }
            next = self.receiver.recv::<Body<Value>>().now_or_never();
        }
        if out.is_empty() && !self.emptied && self.held.late_secs().is_some() {
            self.emptied = self.is_empty().await?;
        }
        Ok(out)
    }

    async fn placed(&mut self, times: &[Option<i64>]) -> Result<(), String> {
        let over = self.held.placed(times);
        self.accept(over).await
    }

    fn late_secs(&self) -> Option<i64> {
        self.held.late_secs().filter(|_| self.emptied)
    }

    async fn all_read(&mut self) -> Result<bool, String> {
        self.is_empty().await
    }

    async fn kept(&mut self, before: i64) -> Result<(), String> {
        let gone = self.held.over(before);
        self.accept(gone).await
    }
}

/// Empties the queue until `stop`.
pub fn follow(
    sub: &Subscription,
    to: &Amqp,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let kept = feed::begin(sub, out)?;
    let mut opened = Err(failed("no server"));
    for server in &to.servers {
        opened = runtime.block_on(connect(to, server));
        if opened.is_ok() {
            break;
        }
    }
    let mut connection = opened?;
    let done = runtime.block_on(async {
        let mut session = in_time(Session::begin(&mut connection)).await?;
        let receiver = attach(&mut session, &sub.topic).await?;
        Ok::<_, String>((receiver, session))
    });
    let done = done.and_then(|(receiver, mut session)| {
        let mut queue = Queue {
            session: &mut session,
            queue: &sub.topic,
            locks: to.lock_secs > 0,
            seen: Seen::default(),
            receiver,
            read: 0,
            last_at: Instant::now(),
            emptied: false,
            held: Held::new(kept, to.lock_secs),
        };
        feed::follow(sub, kept, &mut queue, out, stop, runtime)
    });
    // Said, not only dropped: the broker gives back at once what waits.
    let _ = runtime.block_on(in_time(connection.close()));
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hole_in_the_numbers_is_found_and_filled() {
        let mut seen = Seen::default();
        for n in [5, 1, 2, 9, 3, 3] {
            seen.add(n, n);
        }
        assert_eq!(seen.0, BTreeMap::from([(1, 3), (5, 5), (9, 9)]));
        assert_eq!((seen.next(1), seen.next(4), seen.next(5)), (4, 4, 6));
        assert!(seen.has(5) && !seen.has(4) && !seen.has(10));
        seen.add(4, 5);
        assert_eq!(seen.next(1), 6);
        seen.add(6, 9);
        assert_eq!(seen.0, BTreeMap::from([(1, 9)]));
    }
}
