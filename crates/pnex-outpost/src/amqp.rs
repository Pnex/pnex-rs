//! Empties a queue of an AMQP 1.0 broker of the client, as Azure Service Bus or ActiveMQ
//! (live-monitoring.md D1595). An event is accepted when the server kept its step; what was
//! not comes again.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use fe2o3_amqp::connection::ConnectionHandle;
use fe2o3_amqp::link::delivery::DeliveryInfo;
use fe2o3_amqp::link::receiver::CreditMode;
use fe2o3_amqp::sasl_profile::SaslProfile;
use fe2o3_amqp::types::messaging::annotations::OwnedKey;
use fe2o3_amqp::types::messaging::{Body, Message, Source};
use fe2o3_amqp::types::primitives::{Symbol, Value};
use fe2o3_amqp::{Connection, Receiver, Session};
use futures_util::FutureExt;
use tokio::runtime::Handle;

use crate::feed::{self, Feed, Held, CLOSE_EVERY};
use crate::policy::{Amqp, Subscription};
use crate::subscribe::{now, Outside, READ_AT_ONCE};

const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// Events the broker may send before it is asked for more.
const CREDIT: u32 = 2000;
/// No event for this long with credit left: the queue is empty.
const QUIET: Duration = Duration::from_secs(1);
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

/// A number the broker writes on an event.
fn note(message: &Message<Body<Value>>, name: &str) -> Option<i64> {
    let notes = message.message_annotations.as_ref()?;
    let named = |k: &OwnedKey| matches!(k, OwnedKey::Symbol(s) if s.as_str() == name);
    match notes.0.iter().find(|(k, _)| named(k))?.1 {
        Value::Long(n) => Some(*n),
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

struct Queue<'a> {
    connection: &'a mut ConnectionHandle<()>,
    receiver: Receiver,
    read: u64,
    last_at: Instant,
    held: Held<DeliveryInfo>,
}

impl Queue<'_> {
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
        let first = tokio::time::timeout(CLOSE_EVERY, self.receiver.recv()).await;
        let mut next = first.ok();
        let mut out = Vec::new();
        while let Some(event) = next {
            let event = event.map_err(failed)?;
            self.last_at = Instant::now();
            self.read += 1;
            let (info, message) = event.into_parts();
            // Service Bus numbers its events: one whose lock ended comes with its number.
            let id = match note(&message, "x-opt-sequence-number") {
                Some(n) => format!("n{n}"),
                None => format!("r{}", self.read),
            };
            // Without a date, the queue is taken in its order.
            let sent = note(&message, "x-opt-enqueued-time");
            let age = sent.map_or(0, |ms| now() - ms / 1000);
            if self.held.take(id, info, age) {
                out.push(bytes(message.body));
            }
            if out.len() >= READ_AT_ONCE {
                break;
            }
            next = self.receiver.recv::<Body<Value>>().now_or_never();
        }
        Ok(out)
    }

    async fn placed(&mut self, times: &[Option<i64>]) -> Result<(), String> {
        let over = self.held.placed(times);
        self.accept(over).await
    }

    fn late_secs(&self) -> Option<i64> {
        self.held.late_secs()
    }

    /// The broker does not say what is left: it has credit and sends nothing, and a session
    /// opened and ended shows that the line holds.
    async fn all_read(&mut self) -> Result<bool, String> {
        if self.last_at.elapsed() < QUIET {
            return Ok(false);
        }
        let mut asked = in_time(Session::begin(self.connection)).await?;
        in_time(asked.end()).await?;
        Ok(true)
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
        // A queue, and not a copy of each event for this reader.
        let source = Source::builder()
            .address(sub.topic.as_str())
            .capabilities(vec![Symbol::from("queue")])
            .build();
        let attach = Receiver::builder()
            .name(format!("pnex-{}", uuid::Uuid::new_v4()))
            .source(source)
            .credit_mode(CreditMode::Manual)
            .attach(&mut session);
        Ok::<_, String>((in_time(attach).await?, session))
    });
    let done = done.and_then(|(receiver, session)| {
        let mut queue = Queue {
            connection: &mut connection,
            receiver,
            read: 0,
            last_at: Instant::now(),
            held: Held::new(kept, to.lock_secs),
        };
        let done = feed::follow(sub, kept, &mut queue, out, stop, runtime);
        drop(session);
        done
    });
    // Said, not only dropped: the broker gives back at once what waits.
    let _ = runtime.block_on(in_time(connection.close()));
    done
}
