//! Ordered rows kept for a while, read again by offset: the streams of Tables and the
//! results of continuous pipelines (pipelines.md D1608, D1610).

use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use iggy::prelude::{
    Consumer, GlobalPermissions, HeaderKey, HeaderValue, Identifier, IggyByteSize, IggyClient,
    IggyDuration, IggyError, IggyExpiry, IggyMessage, IggyTimestamp, MessageClient, Partitioning,
    Permissions, PollOptions, PollingStrategy, StreamClient, StreamCreateOptions,
    StreamPermissions, TopicClient, TopicCreateOptions, UserClient, UserCreateOptions, UserStatus,
};

use crate::{connect, within, BusError, PARTITION, SEGMENT_BYTES};

const POSITION_HEADER: &str = "position";
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct Entry {
    pub offset: u64,
    pub sent_at: SystemTime,
    /// What the sender wrote beside it.
    pub position: Option<String>,
    pub payload: Bytes,
}

/// The logs of one stream, on a connection of their own. After an error, open another:
/// a send without an answer may have arrived, and [`Self::last`] tells.
pub struct Logs {
    client: IggyClient,
    stream: Identifier,
    name: String,
}

impl Logs {
    pub async fn open(url: &str, stream: &str) -> Result<Self, BusError> {
        let client = connect(url).await?;
        let options = StreamCreateOptions::default();
        let created = client.create_stream(stream, &options);
        match within(CALL_TIMEOUT, created).await {
            Ok(_) | Err(BusError::Iggy(IggyError::StreamNameAlreadyExists(..))) => {}
            Err(e) => return Err(e),
        }
        Ok(Self {
            client,
            stream: Identifier::named(stream)?,
            name: stream.to_string(),
        })
    }

    /// [`Self::open`] with an account that may not make the stream.
    pub async fn existing(url: &str, stream: &str) -> Result<Self, BusError> {
        Ok(Self {
            client: connect(url).await?,
            stream: Identifier::named(stream)?,
            name: stream.to_string(),
        })
    }

    /// Makes `log` exist. `true`: it did not, so what was read of it before is gone.
    pub async fn ensure(&self, log: &str, keep: Duration) -> Result<bool, BusError> {
        let topic = Identifier::named(log)?;
        let found = within(CALL_TIMEOUT, self.client.get_topic(&self.stream, &topic)).await?;
        if found.is_some() {
            return Ok(false);
        }
        let options = TopicCreateOptions {
            partitions_count: Some(1),
            message_expiry: Some(IggyExpiry::ExpireDuration(IggyDuration::from(keep))),
            segment_size: Some(IggyByteSize::from(SEGMENT_BYTES)),
            ..Default::default()
        };
        let created = self.client.create_topic(&self.stream, log, &options);
        match within(CALL_TIMEOUT, created).await {
            Ok(_) => Ok(true),
            Err(BusError::Iggy(IggyError::TopicNameAlreadyExists(..))) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn names(&self) -> Result<Vec<String>, BusError> {
        let topics = within(CALL_TIMEOUT, self.client.get_topics(&self.stream)).await?;
        Ok(topics.into_iter().map(|t| t.name).collect())
    }

    pub async fn delete(&self, log: &str) -> Result<(), BusError> {
        let topic = Identifier::named(log)?;
        within(CALL_TIMEOUT, self.client.delete_topic(&self.stream, &topic)).await
    }

    /// Adds entries in order, each with its position: all or none.
    pub async fn append(&self, log: &str, entries: Vec<(String, Bytes)>) -> Result<(), BusError> {
        let mut messages = Vec::with_capacity(entries.len());
        for (position, payload) in entries {
            let headers = BTreeMap::from([(
                HeaderKey::from_str(POSITION_HEADER)?,
                HeaderValue::from_str(&position)?,
            )]);
            messages.push(
                IggyMessage::builder()
                    .payload(payload)
                    .user_headers(headers)
                    .build()?,
            );
        }
        let topic = Identifier::named(log)?;
        let partition = Partitioning::partition_id(PARTITION);
        let sent = self
            .client
            .send_messages(&self.stream, &topic, &partition, &mut messages);
        within(CALL_TIMEOUT, sent).await.map(drop)
    }

    /// Entries from `offset`, the oldest one still kept when it is gone.
    pub async fn read(&self, log: &str, offset: u64, count: u32) -> Result<Vec<Entry>, BusError> {
        self.poll(log, PollingStrategy::offset(offset), count).await
    }

    /// The first entry sent at `at` or after.
    pub async fn since(&self, log: &str, at: SystemTime) -> Result<Option<Entry>, BusError> {
        let at = PollingStrategy::timestamp(IggyTimestamp::from(at));
        Ok(self.poll(log, at, 1).await?.into_iter().next())
    }

    pub async fn first(&self, log: &str) -> Result<Option<Entry>, BusError> {
        let found = self.poll(log, PollingStrategy::first(), 1).await?;
        Ok(found.into_iter().next())
    }

    pub async fn last(&self, log: &str) -> Result<Option<Entry>, BusError> {
        let found = self.poll(log, PollingStrategy::last(), 1).await?;
        Ok(found.into_iter().next())
    }

    async fn poll(
        &self,
        log: &str,
        from: PollingStrategy,
        count: u32,
    ) -> Result<Vec<Entry>, BusError> {
        let topic = Identifier::named(log)?;
        let consumer = Consumer::new(Identifier::named("pnex-server")?);
        let options = PollOptions {
            count,
            ..PollOptions::default()
        };
        let read =
            self.client
                .poll_messages(&self.stream, &topic, PARTITION, &consumer, &from, options);
        let found = within(CALL_TIMEOUT, read).await?;
        let key = HeaderKey::from_str(POSITION_HEADER)?;
        Ok(found
            .messages
            .into_iter()
            .map(|m| Entry {
                offset: m.header.offset,
                sent_at: UNIX_EPOCH + Duration::from_micros(m.header.timestamp),
                position: m
                    .user_headers_map()
                    .ok()
                    .flatten()
                    .and_then(|h| Some(h.get(&key)?.as_str().ok()?.to_string())),
                payload: m.payload,
            })
            .collect())
    }

    /// An account that reads and writes the messages of this stream, and nothing else.
    pub async fn account(&self, user: &str, password: &str) -> Result<(), BusError> {
        let stream = within(CALL_TIMEOUT, self.client.get_stream(&self.stream))
            .await?
            .ok_or_else(|| BusError::Channel(self.name.clone()))?;
        let id = Identifier::named(user)?;
        // Made again rather than changed: a new password needs the former one.
        if within(CALL_TIMEOUT, self.client.get_user(&id))
            .await?
            .is_some()
        {
            within(CALL_TIMEOUT, self.client.delete_user(&id)).await?;
        }
        let on = StreamPermissions {
            manage_stream: false,
            read_stream: false,
            manage_topics: false,
            read_topics: true,
            poll_messages: true,
            send_messages: true,
            topics: None,
        };
        let permissions = Permissions {
            global: GlobalPermissions::default(),
            streams: Some(BTreeMap::from([(stream.id as usize, on)])),
        };
        let options = UserCreateOptions::default();
        let made = self.client.create_user(
            user,
            password,
            UserStatus::Active,
            Some(permissions),
            &options,
        );
        within(CALL_TIMEOUT, made).await.map(drop)
    }
}
