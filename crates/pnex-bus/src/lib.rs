//! Live messages between the processes of PNeX, over Apache Iggy (runtime.md D1128).
//!
//! A channel is named `pnex:<family>:…`. A family is one Iggy topic, and the name of the
//! channel travels in a header. One reader per family serves every subscriber of a process.
//! A subscriber gets what comes after it subscribed; [`Event::Gap`] says that messages may
//! be missing, so a subscriber with a state reads it again.
//!
//! Iggy writes every message to its disk (SEC-162). A payload is sealed before it leaves
//! the process (SEC-165), so that disk holds no screen, key or mail in clear. See [`seal`].

pub mod log;

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
pub use iggy::prelude::Stats;
use iggy::prelude::{
    Client, Consumer, HeaderKey, HeaderValue, Identifier, IggyByteSize, IggyClient,
    IggyClientBuilder, IggyDuration, IggyError, IggyExpiry, IggyMessage, MessageClient,
    PartitionReader, Partitioning, PollOptions, PollingStrategy, StreamClient, StreamCreateOptions,
    SystemClient, TopicClient, TopicCreateOptions,
};
use tokio::sync::{broadcast, Mutex};

const STREAM: &str = "pnex-live";
const CHANNEL_HEADER: &str = "channel";
/// Live topics have one partition: the order of a channel is the order of the sends.
const PARTITION: u32 = 0;
/// A call that lasts longer fails: the client itself would retry forever.
const CALL_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a read waits on the server for a message.
const POLL_WAIT: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(10);
/// Messages a slow subscriber may be late by before it gets a gap.
const QUEUE: usize = 1024;
/// Nobody reads the past of a live topic. Only a full segment expires, so segments are small.
const KEEP: Duration = Duration::from_secs(600);
/// The least Iggy accepts: an expired message leaves the disk with its full segment only.
const SEGMENT_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
pub enum BusError {
    /// The name is not `pnex:<family>:…`.
    Channel(String),
    Timeout,
    Iggy(IggyError),
}

impl std::fmt::Display for BusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Channel(c) => write!(f, "invalid bus channel: {c}"),
            Self::Timeout => write!(f, "the message bus did not answer in time"),
            Self::Iggy(e) => write!(f, "message bus: {e}"),
        }
    }
}

impl std::error::Error for BusError {}

impl From<IggyError> for BusError {
    fn from(e: IggyError) -> Self {
        Self::Iggy(e)
    }
}

#[derive(Debug, Clone)]
pub struct Message {
    pub channel: Arc<str>,
    pub payload: Bytes,
    /// When the server received it.
    pub sent_at: std::time::SystemTime,
}

#[derive(Debug, Clone)]
pub enum Event {
    Message(Message),
    /// Messages may have been lost since the last event.
    Gap,
}

/// A handle to the bus of a process. Clones share the connections.
#[derive(Clone)]
pub struct Bus(Arc<Inner>);

struct Inner {
    url: String,
    key: ring::hkdf::Prk,
    /// Dropped after a failed send: an unknown outcome blocks the later sends of a client.
    sender: Mutex<Option<Sender>>,
    readers: Mutex<HashMap<String, broadcast::Sender<Event>>>,
}

struct Sender {
    client: IggyClient,
    topics: HashMap<String, Identifier>,
}

impl Inner {
    /// Under the lock that `subscribe` takes, so no new subscriber is missed.
    async fn forget_unused(&self, family: &str, tx: &broadcast::Sender<Event>) -> bool {
        let mut readers = self.readers.lock().await;
        let unused = tx.receiver_count() == 0;
        if unused {
            readers.remove(family);
        }
        unused
    }
}

impl Bus {
    /// Opens no connection: the first message or subscription does.
    pub fn new(url: impl Into<String>) -> Self {
        let url = url.into();
        Self(Arc::new(Inner {
            key: bus_key(&url),
            url,
            sender: Mutex::new(None),
            readers: Mutex::new(HashMap::new()),
        }))
    }

    /// The bus of this process, from `IGGY_URL`: every caller shares its readers.
    pub fn from_env() -> Option<Self> {
        static BUS: OnceLock<Option<Bus>> = OnceLock::new();
        BUS.get_or_init(|| {
            let url = std::env::var("IGGY_URL").ok()?;
            Some(url.trim()).filter(|u| !u.is_empty()).map(Self::new)
        })
        .clone()
    }

    /// The server refuses an empty payload.
    pub async fn publish(&self, channel: &str, payload: impl Into<Bytes>) -> Result<(), BusError> {
        let family = family_of(channel)?;
        let headers = BTreeMap::from([(
            HeaderKey::from_str(CHANNEL_HEADER)?,
            HeaderValue::from_str(channel)?,
        )]);
        let message = IggyMessage::builder()
            .payload(seal(&self.0.key, channel, &payload.into()))
            .user_headers(headers)
            .build()?;
        let mut guard = self.0.sender.lock().await;
        let mut sender = match guard.take() {
            Some(s) => s,
            None => Sender {
                client: connect(&self.0.url).await?,
                topics: HashMap::new(),
            },
        };
        within(CALL_TIMEOUT, async {
            let topic = match sender.topics.get(family) {
                Some(t) => t.clone(),
                None => {
                    let t = topic(&sender.client, family).await?;
                    sender.topics.insert(family.to_string(), t.clone());
                    t
                }
            };
            sender
                .client
                .send_messages(
                    &Identifier::named(STREAM)?,
                    &topic,
                    &Partitioning::partition_id(PARTITION),
                    &mut [message],
                )
                .await
                .map(drop)
        })
        .await?;
        *guard = Some(sender);
        Ok(())
    }

    /// Asks the server for its state, on a connection of its own.
    pub async fn stats(&self) -> Result<Stats, BusError> {
        let client = connect(&self.0.url).await?;
        within(CALL_TIMEOUT, client.get_stats()).await
    }

    /// [`Self::subscribe`], tried again until the server answers. `None` for an invalid name.
    pub async fn subscribe_when_up(&self, channels: &[&str]) -> Option<Subscription> {
        let mut backoff = Duration::from_millis(500);
        loop {
            match self.subscribe(channels).await {
                Ok(s) => return Some(s),
                Err(e @ BusError::Channel(_)) => {
                    tracing::error!(error = %e, "message bus: cannot subscribe");
                    return None;
                }
                Err(e) => tracing::warn!(error = %e, "message bus: cannot subscribe yet"),
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    /// The messages of `channels`, all of one family, from now on.
    pub async fn subscribe(&self, channels: &[&str]) -> Result<Subscription, BusError> {
        let first = channels
            .first()
            .ok_or_else(|| BusError::Channel(String::new()))?;
        let family = family_of(first)?;
        if let Some(other) = channels.iter().find(|c| family_of(c).ok() != Some(family)) {
            return Err(BusError::Channel(other.to_string()));
        }
        let channels = channels.iter().map(|c| c.to_string()).collect();
        let mut readers = self.0.readers.lock().await;
        if let Some(tx) = readers.get(family) {
            return Ok(Subscription {
                channels,
                events: tx.subscribe(),
            });
        }
        // Positioned before this returns: a message sent right after is received.
        let source = Source::open(&self.0.url, family).await?;
        let (tx, events) = broadcast::channel(QUEUE);
        readers.insert(family.to_string(), tx.clone());
        tokio::spawn(follow(self.0.clone(), family.to_string(), source, tx));
        Ok(Subscription { channels, events })
    }
}

pub struct Subscription {
    channels: Vec<String>,
    events: broadcast::Receiver<Event>,
}

impl Subscription {
    /// Cancel safe. `None` when the reader stopped: subscribe again.
    pub async fn next(&mut self) -> Option<Event> {
        loop {
            match self.events.recv().await {
                Ok(Event::Message(m)) if !self.channels.iter().any(|c| **c == *m.channel) => {}
                Ok(event) => return Some(event),
                Err(broadcast::error::RecvError::Lagged(_)) => return Some(Event::Gap),
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// `ctl` of `pnex:ctl:v1:3`.
fn family_of(channel: &str) -> Result<&str, BusError> {
    channel
        .strip_prefix("pnex:")
        .and_then(|rest| rest.split_once(':'))
        .map(|(family, _)| family)
        .filter(|f| !f.is_empty())
        .ok_or_else(|| BusError::Channel(channel.to_string()))
}

async fn within<T>(
    limit: Duration,
    call: impl Future<Output = Result<T, IggyError>>,
) -> Result<T, BusError> {
    match tokio::time::timeout(limit, call).await {
        Ok(r) => Ok(r?),
        Err(_) => Err(BusError::Timeout),
    }
}

async fn connect(url: &str) -> Result<IggyClient, BusError> {
    let client = IggyClientBuilder::from_connection_string(url)?.build()?;
    within(CONNECT_TIMEOUT, client.connect()).await?;
    Ok(client)
}

/// Another process may create the same stream or topic at the same time.
async fn topic(client: &IggyClient, family: &str) -> Result<Identifier, IggyError> {
    let (stream, topic) = (Identifier::named(STREAM)?, Identifier::named(family)?);
    if client.get_topic(&stream, &topic).await?.is_some() {
        return Ok(topic);
    }
    match client
        .create_stream(STREAM, &StreamCreateOptions::default())
        .await
    {
        Ok(_) | Err(IggyError::StreamNameAlreadyExists(..)) => {}
        Err(e) => return Err(e),
    }
    let options = TopicCreateOptions {
        partitions_count: Some(1),
        message_expiry: Some(IggyExpiry::ExpireDuration(IggyDuration::from(KEEP))),
        segment_size: Some(IggyByteSize::from(SEGMENT_BYTES)),
        ..Default::default()
    };
    match client.create_topic(&stream, family, &options).await {
        Ok(_) | Err(IggyError::TopicNameAlreadyExists(..)) => Ok(topic),
        Err(e) => Err(e),
    }
}

struct Source {
    /// Keeps the connection of the reader.
    _client: IggyClient,
    reader: PartitionReader,
}

impl Source {
    /// A reader placed after the last message.
    async fn open(url: &str, family: &str) -> Result<Self, BusError> {
        let client = connect(url).await?;
        let reader = within(CALL_TIMEOUT, async {
            let topic = topic(&client, family).await?;
            let stream = Identifier::named(STREAM)?;
            let end = client
                .get_topic(&stream, &topic)
                .await?
                .and_then(|t| t.partitions.into_iter().find(|p| p.id == PARTITION))
                // An empty partition gives the same offset as one that holds one message.
                .map_or(0, |p| match (p.messages_count, p.current_offset) {
                    (0, 0) => 0,
                    (_, last) => last + 1,
                });
            client
                .reader(
                    &stream,
                    &topic,
                    &Consumer::new(Identifier::named("pnex-live")?),
                )
                .partitions([PARTITION])
                .start(PollingStrategy::offset(end))
                .options(PollOptions::wait(IggyDuration::from(POLL_WAIT)))
                .build()
                .await
        })
        .await?;
        Ok(Self {
            _client: client,
            reader,
        })
    }
}

/// A live message older than this is not delivered: a reader cut from the server gets what
/// it missed once it is back, and an order must never run late (D1340).
const TOO_LATE: Duration = Duration::from_secs(10);

/// Hands the messages of a family to its subscribers until the last one leaves.
async fn follow(bus: Arc<Inner>, family: String, source: Source, tx: broadcast::Sender<Event>) {
    let mut source = Some(source);
    let mut backoff = Duration::from_millis(500);
    let mut behind = false;
    loop {
        let Some(open) = &mut source else {
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(BACKOFF_MAX);
            if bus.forget_unused(&family, &tx).await {
                return;
            }
            match Source::open(&bus.url, &family).await {
                Ok(s) => {
                    source = Some(s);
                    let _ = tx.send(Event::Gap);
                }
                Err(e) => tracing::warn!(family, error = %e, "message bus: cannot read"),
            }
            continue;
        };
        tokio::select! {
            batch = open.reader.next() => match batch {
                Ok(batch) => {
                    backoff = Duration::from_millis(500);
                    for m in batch.messages {
                        let Some(mut m) = message_of(m) else { continue };
                        let Some(payload) = open_sealed(&bus.key, &m.channel, &m.payload) else {
                            // A process on another key, or a version from before SEC-165.
                            tracing::warn!(family, "message bus: unreadable message left out");
                            let _ = tx.send(Event::Gap);
                            continue;
                        };
                        m.payload = payload;
                        if m.sent_at.elapsed().is_ok_and(|age| age > TOO_LATE) {
                            if !behind {
                                tracing::warn!(family, "message bus: late messages left out");
                                let _ = tx.send(Event::Gap);
                            }
                            behind = true;
                            continue;
                        }
                        behind = false;
                        let _ = tx.send(Event::Message(m));
                    }
                }
                Err(e) => {
                    tracing::warn!(family, error = %e, "message bus: reader lost, opening another");
                    source = None;
                }
            },
            () = tokio::time::sleep(POLL_WAIT) => {
                if bus.forget_unused(&family, &tx).await {
                    return;
                }
            }
        }
    }
}

/// `None` for a message without a channel: PNeX did not send it.
fn message_of(m: IggyMessage) -> Option<Message> {
    let headers = m.user_headers_map().ok().flatten()?;
    let channel = headers
        .get(&HeaderKey::from_str(CHANNEL_HEADER).ok()?)?
        .as_str()
        .ok()?
        .into();
    Some(Message {
        channel,
        sent_at: std::time::UNIX_EPOCH + Duration::from_micros(m.header.timestamp),
        payload: m.payload,
    })
}

const SEALED_V1: u8 = 1;
const SALT_LEN: usize = 16;

/// The key of the bus comes from the credentials of the Iggy URL, shared by every process of
/// a deployment: the host differs between them (`iggy`, `127.0.0.1`). Iggy keeps only a hash
/// of that password, so its disk alone does not open the messages.
fn bus_key(url: &str) -> ring::hkdf::Prk {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let credentials = rest.rsplit_once('@').map_or("", |(c, _)| c);
    ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, b"pnex-bus live v1")
        .extract(credentials.as_bytes())
}

/// One key per message, from a random salt: a nonce never repeats under a key, whatever the
/// volume. The channel is authenticated, so a message cannot move to another channel.
fn message_key(bus: &ring::hkdf::Prk, salt: &[u8]) -> ring::aead::LessSafeKey {
    let info = [salt];
    let okm = bus
        .expand(&info, &ring::aead::AES_256_GCM)
        .expect("AES-256-GCM key length is valid for HKDF-SHA256");
    ring::aead::LessSafeKey::new(okm.into())
}

/// `[1][salt 16][ciphertext][tag 16]`.
fn seal(bus: &ring::hkdf::Prk, channel: &str, payload: &[u8]) -> Bytes {
    use ring::rand::SecureRandom;
    let mut salt = [0u8; SALT_LEN];
    ring::rand::SystemRandom::new()
        .fill(&mut salt)
        .expect("the system random source is available");
    let mut body = payload.to_vec();
    message_key(bus, &salt)
        .seal_in_place_append_tag(
            ring::aead::Nonce::assume_unique_for_key([0; 12]),
            ring::aead::Aad::from(channel.as_bytes()),
            &mut body,
        )
        .expect("a live message is far below the AES-GCM limit");
    let mut out = Vec::with_capacity(1 + SALT_LEN + body.len());
    out.push(SEALED_V1);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&body);
    out.into()
}

/// `None` when the message was not sealed with this key for this channel.
fn open_sealed(bus: &ring::hkdf::Prk, channel: &str, sealed: &[u8]) -> Option<Bytes> {
    let (&version, rest) = sealed.split_first()?;
    if version != SEALED_V1 || rest.len() < SALT_LEN + ring::aead::AES_256_GCM.tag_len() {
        return None;
    }
    let (salt, body) = rest.split_at(SALT_LEN);
    let mut body = body.to_vec();
    let plain = message_key(bus, salt)
        .open_in_place(
            ring::aead::Nonce::assume_unique_for_key([0; 12]),
            ring::aead::Aad::from(channel.as_bytes()),
            &mut body,
        )
        .ok()?;
    Some(Bytes::copy_from_slice(plain))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_message_opens_only_with_its_key_and_channel() {
        let key = bus_key("iggy://pnex:secret@iggy:8090");
        let sealed = seal(&key, "pnex:station:1:up", b"RFB 003.008\n");
        assert!(
            !sealed.windows(3).any(|w| w == b"RFB"),
            "no clear text on the bus"
        );
        let same_creds = bus_key("iggy://pnex:secret@127.0.0.1:8090");
        assert_eq!(
            open_sealed(&same_creds, "pnex:station:1:up", &sealed).as_deref(),
            Some(&b"RFB 003.008\n"[..])
        );
        assert!(open_sealed(&key, "pnex:station:2:up", &sealed).is_none());
        assert!(open_sealed(
            &bus_key("iggy://pnex:other@iggy:8090"),
            "pnex:station:1:up",
            &sealed
        )
        .is_none());
        let mut tampered = sealed.to_vec();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(open_sealed(&key, "pnex:station:1:up", &tampered).is_none());
        assert!(open_sealed(&key, "pnex:station:1:up", b"plain").is_none());
        assert_ne!(seal(&key, "pnex:a:b", b"x"), seal(&key, "pnex:a:b", b"x"));
    }

    #[test]
    fn the_family_is_the_second_part_of_a_channel() {
        assert_eq!(family_of("pnex:ctl:v1:3").unwrap(), "ctl");
        assert_eq!(family_of("pnex:run-now:v1:3").unwrap(), "run-now");
        for bad in ["", "pnex:", "pnex:ctl", "pnex::v1", "other:ctl:v1"] {
            assert!(matches!(family_of(bad), Err(BusError::Channel(_))), "{bad}");
        }
    }
}
