//! Empties a Pub/Sub subscription of the client (live-monitoring.md D1594). Google gives back
//! after a delay what was not answered: an event is answered when the server kept its step.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::prelude::{Engine, BASE64_STANDARD};
use futures_util::future::try_join_all;
use futures_util::stream::FuturesUnordered;
use futures_util::StreamExt;
use object_store::gcp::{GcpCredentialProvider, GoogleCloudStorageBuilder};
use serde_json::{json, Value};
use tokio::runtime::Handle;

use crate::aws::clock;
use crate::feed::{self, Feed, Held, CLOSE_EVERY};
use crate::policy::{PubSub, Subscription, Tls};
use crate::subscribe::Outside;

const TRIES: u32 = 4;
/// Questions left open at once: Google answers one as soon as it has an event.
const PULLS: usize = 4;
/// Open questions without an answer for this long: nothing is left to give.
const QUIET: Duration = Duration::from_secs(3);
/// Google closes an idle question before that.
const PULL_TIMEOUT: Duration = Duration::from_secs(120);
const ASK_TIMEOUT: Duration = Duration::from_secs(30);
/// Unanswered events: the backlog or the steps are too long for this outpost.
const HELD_MAX: usize = 1_000_000;
const ANSWERS_AT_ONCE: usize = 1000;

struct Event {
    id: String,
    /// What answers it.
    handle: String,
    /// Since it was sent, in seconds.
    age: i64,
    data: Vec<u8>,
}

struct Api {
    http: reqwest::Client,
    url: String,
    /// None in clear: a token never leaves without TLS.
    token: Option<GcpCredentialProvider>,
    hidden_secs: u32,
}

impl Api {
    fn new(to: &PubSub, sub: &Subscription) -> Result<Self, String> {
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        let token = if to.tls == Tls::Disable {
            None
        } else {
            // Only its reader of keys and tokens serves: no bucket is asked.
            let google = GoogleCloudStorageBuilder::new()
                .with_bucket_name("none")
                .with_service_account_key(crate::secret(&to.key_file)?)
                .build();
            let google = google.map_err(|_| "credentials_unreadable")?;
            Some(google.credentials().clone())
        };
        let host = to.endpoint.as_deref();
        let host = host.unwrap_or("https://pubsub.googleapis.com");
        Ok(Self {
            http: http.build().map_err(|_| "query_invalid")?,
            url: format!(
                "{}/v1/projects/{}/subscriptions/{}",
                host.trim_end_matches('/'),
                to.project,
                sub.topic
            ),
            token,
            hidden_secs: feed::hidden_secs(sub),
        })
    }

    /// The answer and its time, or the code Google gives: its message can quote the project.
    async fn call(
        &self,
        verb: &str,
        body: Option<Value>,
        wait: Duration,
    ) -> Result<(Value, i64), String> {
        let url = format!("{}{verb}", self.url);
        let mut tried = 1;
        loop {
            let mut ask = match &body {
                Some(body) => self.http.post(&url).json(body),
                None => self.http.get(&url),
            };
            if let Some(token) = &self.token {
                let token = token.get_credential().await;
                let token = token.map_err(|_| "pubsub: credentials_refused")?;
                ask = ask.bearer_auth(&token.bearer);
            }
            let (code, again) = match ask.timeout(wait).send().await {
                Ok(res) => {
                    let (status, at) = (res.status(), clock(&res));
                    match res.json::<Value>().await {
                        Ok(said) if status.is_success() => return Ok((said, at)),
                        _ => {
                            let again = status.is_server_error() || status.as_u16() == 429;
                            (format!("pubsub: {verb} {}", status.as_u16()), again)
                        }
                    }
                }
                Err(_) => (format!("pubsub: {verb} no answer"), true),
            };
            if !again || tried == TRIES {
                return Err(code);
            }
            tokio::time::sleep(CLOSE_EVERY * 2u32.pow(tried)).await;
            tried += 1;
        }
    }

    async fn answer(&self, handles: Vec<String>) -> Result<(), String> {
        let calls = handles.chunks(ANSWERS_AT_ONCE);
        let calls =
            calls.map(|c| self.call(":acknowledge", Some(json!({ "ackIds": c })), ASK_TIMEOUT));
        try_join_all(calls).await.map(|_| ())
    }

    /// Events, hidden for as long as they wait.
    async fn pull(self: Arc<Self>) -> Result<Vec<Event>, String> {
        let ask = json!({ "maxMessages": ANSWERS_AT_ONCE });
        let (said, at) = self.call(":pull", Some(ask), PULL_TIMEOUT).await?;
        let mut read = Vec::new();
        for r in said["receivedMessages"].as_array().into_iter().flatten() {
            let (handle, m) = (&r["ackId"], &r["message"]);
            let (Some(handle), Some(id)) = (handle.as_str(), m["messageId"].as_str()) else {
                return Err("pubsub: not an answer of Pub/Sub".into());
            };
            let data = m["data"]
                .as_str()
                .and_then(|d| BASE64_STANDARD.decode(d).ok());
            let sent = m["publishTime"].as_str();
            let sent = sent.and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
            read.push(Event {
                id: id.into(),
                handle: handle.into(),
                age: at - sent.map_or(0, |t| t.timestamp()),
                data: data.unwrap_or_default(),
            });
        }
        if !read.is_empty() {
            let handles: Vec<&String> = read.iter().map(|e| &e.handle).collect();
            let ask = json!({ "ackIds": handles, "ackDeadlineSeconds": self.hidden_secs });
            self.call(":modifyAckDeadline", Some(ask), ASK_TIMEOUT)
                .await?;
        }
        Ok(read)
    }
}

type Pull = Pin<Box<dyn Future<Output = Result<Vec<Event>, String>> + Send>>;

struct Reader {
    api: Arc<Api>,
    pulls: FuturesUnordered<Pull>,
    /// The last question opened: one is, after each answer.
    quiet_since: Instant,
    held: Held,
}

impl Feed for Reader {
    type Event = Vec<u8>;

    fn body(event: &Vec<u8>) -> &[u8] {
        event
    }

    async fn read(&mut self) -> Result<Vec<Vec<u8>>, String> {
        if !self.held.is_ready() {
            tokio::time::sleep(CLOSE_EVERY).await;
            return Ok(Vec::new());
        }
        if self.held.len() >= HELD_MAX {
            return Err("pubsub: too many events wait in this subscription".into());
        }
        while self.pulls.len() < PULLS {
            self.pulls.push(Box::pin(self.api.clone().pull()));
            self.quiet_since = Instant::now();
        }
        let Ok(Some(said)) = tokio::time::timeout(CLOSE_EVERY, self.pulls.next()).await else {
            return Ok(Vec::new());
        };
        let mut read = Vec::new();
        for e in said? {
            if self.held.take(e.id, e.handle, e.age) {
                read.push(e.data);
            }
        }
        Ok(read)
    }

    async fn placed(&mut self, times: &[Option<i64>]) -> Result<(), String> {
        let over = self.held.placed(times);
        self.api.answer(over).await
    }

    fn late_secs(&self) -> Option<i64> {
        self.held.late_secs()
    }

    /// Google does not say what is left. Questions that stay open say it, once another call
    /// shows that the line holds.
    async fn all_read(&mut self) -> Result<bool, String> {
        if self.pulls.len() < PULLS || self.quiet_since.elapsed() < QUIET {
            return Ok(false);
        }
        self.api.call("", None, ASK_TIMEOUT).await.map(|_| true)
    }

    async fn kept(&mut self, before: i64) -> Result<(), String> {
        let gone = self.held.over(before);
        self.api.answer(gone).await
    }
}

/// Empties the subscription until `stop`.
pub fn follow(
    sub: &Subscription,
    to: &PubSub,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let api = Arc::new(Api::new(to, sub)?);
    let kept = feed::begin(sub, out)?;
    let (said, _) = runtime.block_on(api.call("", None, ASK_TIMEOUT))?;
    if said["enableMessageOrdering"] == true {
        return Err("pubsub: a subscription without ordering expected".into());
    }
    // An event given to a question nobody reads any more waits for the delay set at Google.
    let theirs = said["ackDeadlineSeconds"].as_u64().unwrap_or(600);
    let theirs = u32::try_from(theirs).unwrap_or(600) + 5;
    let hidden = feed::hidden_secs(sub).max(theirs);
    let mut reader = Reader {
        api,
        pulls: FuturesUnordered::new(),
        quiet_since: Instant::now(),
        held: Held::new(kept, hidden),
    };
    feed::follow(sub, kept, &mut reader, out, stop, runtime)
}
