//! Follows a Pulsar topic of the client with a subscription of its own (live-monitoring.md
//! D1596). Pulsar keeps an event for the subscription until it is acknowledged: it is when
//! the server kept its step.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use futures_util::{FutureExt, StreamExt};
use pulsar::consumer::{InitialPosition, Message};
use pulsar::proto::MessageIdData;
use pulsar::{
    Authentication, ConnectionRetryOptions, Consumer, ConsumerOptions, OperationRetryOptions,
    Pulsar, SubType, TokioExecutor,
};
use tokio::runtime::Handle;

use crate::feed::{self, Feed, Held, CLOSE_EVERY};
use crate::policy::{From, Subscription, Tls};
use crate::subscribe::{now, Outside, READ_AT_ONCE};

const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// No event for this long: Pulsar is asked what is left.
const QUIET: Duration = Duration::from_secs(1);
/// Unanswered events: the backlog or the steps are too long for this outpost.
const HELD_MAX: usize = 1_000_000;

type Line = Consumer<Vec<u8>, TokioExecutor>;

fn failed(e: impl std::fmt::Display) -> String {
    format!("pulsar: {e}")
}

async fn in_time<T, E: std::fmt::Display>(
    ask: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match tokio::time::timeout(ASK_TIMEOUT, ask).await {
        Ok(said) => said.map_err(failed),
        Err(_) => Err(failed("no answer")),
    }
}

async fn open(
    sub: &Subscription,
    to: &crate::policy::Pulsar,
    server: &str,
    group: &str,
) -> Result<Line, String> {
    let scheme = if to.tls == Tls::Disable {
        "pulsar"
    } else {
        crate::tls_provider();
        "pulsar+ssl"
    };
    let mut builder = Pulsar::builder(format!("{scheme}://{server}"), TokioExecutor)
        // The loop of the outpost starts again by itself, and says why.
        .with_connection_retry_options(ConnectionRetryOptions {
            max_retries: 1,
            connection_timeout: ASK_TIMEOUT,
            ..Default::default()
        })
        .with_operation_retry_options(OperationRetryOptions {
            operation_timeout: ASK_TIMEOUT,
            max_retries: Some(3),
            ..Default::default()
        });
    if let Some(file) = &to.token_file {
        builder = builder.with_auth(Authentication {
            name: "token".into(),
            data: crate::secret(file)?.into_bytes(),
        });
    }
    if let Some(file) = &to.ca_file {
        let pem = std::fs::read(file).map_err(|_| "credentials_unreadable")?;
        builder = builder.with_certificate_chain(pem);
    }
    let pulsar = in_time(builder.build()).await?;
    let first = match sub.from {
        From::Now => InitialPosition::Latest,
        From::Beginning => InitialPosition::Earliest,
    };
    let consumer = pulsar
        .consumer()
        .with_topic(&sub.topic)
        .with_subscription(group)
        // A second reader would take half of the events: Pulsar refuses it.
        .with_subscription_type(SubType::Exclusive)
        .with_options(ConsumerOptions::default().with_initial_position(first))
        .build();
    in_time(consumer).await
}

/// Where a group of events is: its topic, its ledger, its entry.
type Entry = (String, u64, u64);

struct Reader {
    line: Line,
    last_at: Instant,
    /// Nothing more was left, since the last event that waited there.
    emptied: bool,
    held: Held<Entry>,
    /// Events not answered yet of each group. Pulsar takes the answer to one event as the
    /// answer to its whole group.
    groups: HashMap<Entry, (usize, MessageIdData)>,
}

impl Reader {
    fn take(&mut self, event: Message<Vec<u8>>) -> Option<Vec<u8>> {
        self.last_at = Instant::now();
        let id = event.message_id.id.clone();
        let entry = (event.topic, id.ledger_id, id.entry_id);
        let one = id.batch_index.unwrap_or(-1);
        let name = format!("{}/{}/{}/{one}", entry.0, entry.1, entry.2);
        let sent = event.payload.metadata.publish_time / 1000;
        let age = now() - i64::try_from(sent).unwrap_or(i64::MAX);
        let new = self.held.take(name, entry.clone(), age);
        self.emptied &= self.held.late_secs().is_some();
        if !new {
            return None;
        }
        let size = event.payload.metadata.num_messages_in_batch;
        let size = size.filter(|_| one >= 0).unwrap_or(1).max(1);
        let whole = MessageIdData {
            batch_index: None,
            ..id
        };
        let size = usize::try_from(size).unwrap_or(1);
        self.groups.entry(entry).or_insert((size, whole));
        Some(event.payload.data)
    }

    async fn answer(&mut self, events: Vec<Entry>) -> Result<(), String> {
        for entry in events {
            let Some((left, _)) = self.groups.get_mut(&entry) else {
                continue;
            };
            *left -= 1;
            if *left == 0 {
                if let Some((_, id)) = self.groups.remove(&entry) {
                    let said = self.line.ack_with_id(&entry.0, id).await;
                    said.map_err(failed)?;
                }
            }
        }
        Ok(())
    }

    /// Whether Pulsar has nothing more than what is held here.
    async fn is_empty(&mut self) -> Result<bool, String> {
        if self.last_at.elapsed() < QUIET {
            return Ok(false);
        }
        self.last_at = Instant::now();
        let said = in_time(self.line.get_stats()).await?;
        let left: u64 = said.iter().map(|s| s.msg_backlog.unwrap_or(u64::MAX)).sum();
        Ok(left <= self.groups.len() as u64)
    }
}

impl Feed for Reader {
    type Event = Vec<u8>;

    fn body(event: &Vec<u8>) -> &[u8] {
        event
    }

    async fn read(&mut self) -> Result<Vec<Vec<u8>>, String> {
        if self.held.len() >= HELD_MAX {
            return Err(failed("too many events wait in this subscription"));
        }
        let mut next = tokio::time::timeout(CLOSE_EVERY, self.line.next())
            .await
            .ok();
        let mut out = Vec::new();
        while let Some(event) = next {
            let event = event.ok_or_else(|| failed("the line is cut"))?;
            out.extend(self.take(event.map_err(failed)?));
            if out.len() >= READ_AT_ONCE {
                break;
            }
            next = self.line.next().now_or_never();
        }
        if out.is_empty() && !self.emptied && self.held.late_secs().is_some() {
            self.emptied = self.is_empty().await?;
        }
        Ok(out)
    }

    async fn placed(&mut self, times: &[Option<i64>]) -> Result<(), String> {
        let over = self.held.placed(times);
        self.answer(over).await
    }

    fn late_secs(&self) -> Option<i64> {
        self.held.late_secs().filter(|_| self.emptied)
    }

    async fn all_read(&mut self) -> Result<bool, String> {
        self.is_empty().await
    }

    async fn kept(&mut self, before: i64) -> Result<(), String> {
        let gone = self.held.over(before);
        self.answer(gone).await
    }
}

/// Follows the topic until `stop`, with the subscription `group`.
pub fn follow(
    sub: &Subscription,
    to: &crate::policy::Pulsar,
    group: &str,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    // The client starts a task when it is dropped, and panics outside of a runtime.
    let _inside = runtime.enter();
    let kept = feed::begin(sub, out)?;
    let mut opened = Err(failed("no server"));
    for server in &to.servers {
        opened = runtime.block_on(open(sub, to, server, group));
        if opened.is_ok() {
            break;
        }
    }
    let mut reader = Reader {
        line: opened?,
        last_at: Instant::now(),
        emptied: false,
        held: Held::new(kept, 0),
        groups: HashMap::new(),
    };
    let done = feed::follow(sub, kept, &mut reader, out, stop, runtime);
    // Said, not only dropped: the next reader is refused while this one holds its place.
    let _ = runtime.block_on(in_time(reader.line.close()));
    done
}
