//! Follows a Kinesis stream or empties a SQS queue of the client (live-monitoring.md D1593).
//! A stream is read again by date, its shards merged by arrival. A queue gives back what was
//! not deleted, after a delay: an event is deleted when the server kept its step.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use base64::prelude::{Engine, BASE64_STANDARD};
use futures_util::future::try_join_all;
use object_store::aws::{AwsAuthorizer, AwsCredential};
use object_store::client::{HttpRequest, HttpRequestBody};
use serde_json::{json, Value};
use tokio::runtime::Handle;

use crate::feed::{self, Feed, CLOSE_EVERY};
use crate::policy::{Aws, Subscription};
use crate::subscribe::{now, Outside};

const TRIES: u32 = 4;
/// AWS answers five reads a second for one shard.
const SHARD_EVERY: Duration = Duration::from_millis(250);
/// A shard with nothing more to give is asked less often.
const SHARD_IDLE: Duration = Duration::from_secs(1);
/// Receives of a busy queue at once, ten events each.
const LANES_MAX: usize = 32;
/// Unanswered events of a queue that stops giving: AWS holds 120 000 at most.
const HELD_MAX: usize = 100_000;

#[derive(Clone, Copy)]
enum Service {
    Kinesis,
    Sqs,
}

struct Api {
    http: reqwest::Client,
    url: String,
    service: Service,
    region: String,
    credential: AwsCredential,
}

impl Api {
    fn new(to: &Aws, service: Service) -> Result<Self, String> {
        let name = match service {
            Service::Kinesis => "kinesis",
            Service::Sqs => "sqs",
        };
        let mut http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none());
        if let Some(file) = &to.ca_file {
            let pem = std::fs::read(file).map_err(|_| "credentials_unreadable")?;
            let ca = reqwest::Certificate::from_pem(&pem).map_err(|_| "credentials_unreadable")?;
            http = http.add_root_certificate(ca);
        }
        let public = || format!("https://{name}.{}.amazonaws.com", to.region);
        let url = to.endpoint.clone().unwrap_or_else(public);
        Ok(Self {
            http: http.build().map_err(|_| "query_invalid")?,
            url: format!("{}/", url.trim_end_matches('/')),
            service,
            region: to.region.clone(),
            credential: AwsCredential {
                key_id: crate::secret(&to.access_key_file)?,
                secret_key: crate::secret(&to.secret_key_file)?,
                token: None,
            },
        })
    }

    fn signed(&self, action: &str, body: &Value) -> Result<reqwest::Request, String> {
        let (service, target, version) = match self.service {
            Service::Kinesis => ("kinesis", "Kinesis_20131202", "1.1"),
            Service::Sqs => ("sqs", "AmazonSQS", "1.0"),
        };
        let bad = |_| "aws: invalid request".to_string();
        let text = body.to_string();
        let mut request = HttpRequest::new(HttpRequestBody::from(text.clone()));
        *request.method_mut() = reqwest::Method::POST;
        *request.uri_mut() = self.url.parse().map_err(|_| bad(()))?;
        for (name, value) in [
            ("content-type", format!("application/x-amz-json-{version}")),
            ("x-amz-target", format!("{target}.{action}")),
        ] {
            let value = value.parse().map_err(|_| bad(()))?;
            request.headers_mut().insert(name, value);
        }
        AwsAuthorizer::new(&self.credential, service, &self.region).authorize(&mut request, None);
        let request = request.map(|_| reqwest::Body::from(text));
        reqwest::Request::try_from(request).map_err(|_| bad(()))
    }

    /// The answer, or the code AWS gives: its message can quote the account.
    async fn call(&self, action: &str, body: Value) -> Result<Value, String> {
        let mut tried = 1;
        loop {
            let (code, again) = match self.http.execute(self.signed(action, &body)?).await {
                Ok(res) => {
                    let status = res.status();
                    let text = res.bytes().await.map_err(|_| "aws: no answer")?;
                    let said: Value = serde_json::from_slice(&text).unwrap_or_default();
                    if status.is_success() {
                        return Ok(said);
                    }
                    let kind = said["__type"].as_str().unwrap_or_default();
                    let kind = kind.rsplit(['#', '.']).next().unwrap_or_default();
                    let slow = kind.contains("Throughput") || kind.contains("Throttl");
                    let again = status.is_server_error() || slow;
                    (format!("aws: {action}: {} {kind}", status.as_u16()), again)
                }
                Err(_) => (format!("aws: {action}: no answer"), true),
            };
            if !again || tried == TRIES {
                return Err(code);
            }
            tokio::time::sleep(SHARD_EVERY * 2u32.pow(tried)).await;
            tried += 1;
        }
    }
}

struct Shard {
    id: String,
    /// None once the shard is closed and read whole.
    iterator: Option<String>,
    /// Arrival of the last event given; what the others may give goes no further.
    seen: f64,
    /// When it was last known to have nothing more.
    caught_up: Option<Instant>,
    ahead: Vec<(f64, Vec<u8>)>,
    ask_at: Instant,
}

struct Stream<'a> {
    api: &'a Api,
    name: &'a str,
    shards: Vec<Shard>,
    known: HashSet<String>,
    asked: Option<Instant>,
}

impl Stream<'_> {
    /// Adds the shards not read yet, from `from`.
    async fn add_shards(&mut self, from: Value) -> Result<(), String> {
        let mut ids = Vec::new();
        let mut ask = json!({ "StreamName": self.name });
        loop {
            let said = self.api.call("ListShards", ask).await?;
            let shards = said["Shards"].as_array().into_iter().flatten();
            ids.extend(shards.filter_map(|s| Some(s["ShardId"].as_str()?.to_string())));
            match said["NextToken"].as_str() {
                Some(next) => ask = json!({ "NextToken": next }),
                None => break,
            }
        }
        for id in ids {
            if !self.known.insert(id.clone()) {
                continue;
            }
            let mut ask = json!({ "StreamName": self.name, "ShardId": id });
            for (k, v) in from.as_object().into_iter().flatten() {
                ask[k] = v.clone();
            }
            let said = self.api.call("GetShardIterator", ask).await?;
            self.shards.push(Shard {
                id,
                iterator: said["ShardIterator"].as_str().map(Into::into),
                seen: 0.0,
                caught_up: None,
                ahead: Vec::new(),
                ask_at: Instant::now(),
            });
        }
        Ok(())
    }
}

/// What a shard gives next, or nothing when AWS wants fewer questions.
async fn more(api: &Api, shard: &mut Shard) -> Result<(), String> {
    let Some(iterator) = &shard.iterator else {
        return Ok(());
    };
    let asked = Instant::now();
    let said = api
        .call(
            "GetRecords",
            json!({ "ShardIterator": iterator, "Limit": 2000 }),
        )
        .await
        .map_err(|e| format!("{e} ({})", shard.id))?;
    for r in said["Records"].as_array().into_iter().flatten() {
        let data = r["Data"]
            .as_str()
            .and_then(|d| BASE64_STANDARD.decode(d).ok());
        let at = r["ApproximateArrivalTimestamp"]
            .as_f64()
            .unwrap_or(shard.seen);
        shard.seen = shard.seen.max(at);
        shard.ahead.push((shard.seen, data.unwrap_or_default()));
    }
    shard.iterator = said["NextShardIterator"].as_str().map(Into::into);
    let last = said["MillisBehindLatest"].as_i64() == Some(0);
    shard.caught_up = last.then_some(asked);
    shard.ask_at = asked + if last { SHARD_IDLE } else { SHARD_EVERY };
    Ok(())
}

/// The events every shard has passed, in their order of arrival.
fn merged(shards: &mut [Shard]) -> Vec<Vec<u8>> {
    let behind = shards
        .iter()
        .filter(|s| s.caught_up.is_none() && s.iterator.is_some());
    let until = behind.map(|s| s.seen).fold(f64::INFINITY, f64::min);
    let mut out = Vec::new();
    for s in shards {
        let ready = s.ahead.partition_point(|(at, _)| *at <= until);
        out.extend(s.ahead.drain(..ready));
    }
    // Stable: the order of a shard stays.
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|(_, data)| data).collect()
}

impl Feed for Stream<'_> {
    type Event = Vec<u8>;

    fn body(event: &Vec<u8>) -> &[u8] {
        event
    }

    async fn read(&mut self) -> Result<Vec<Vec<u8>>, String> {
        let api = self.api;
        let due = self.shards.iter_mut();
        let due = due.filter(|s| s.ahead.is_empty() && s.ask_at <= Instant::now());
        try_join_all(due.map(|s| more(api, s))).await?;
        // Split or merged: its children go on where it ended, before anything passes them.
        if self.shards.iter().any(|s| s.iterator.is_none()) {
            let oldest = json!({ "ShardIteratorType": "TRIM_HORIZON" });
            self.add_shards(oldest).await?;
        }
        let read = merged(&mut self.shards);
        self.shards
            .retain(|s| s.iterator.is_some() || !s.ahead.is_empty());
        if read.is_empty() {
            tokio::time::sleep(CLOSE_EVERY).await;
        } else {
            self.asked = None;
        }
        Ok(read)
    }

    async fn all_read(&mut self) -> Result<bool, String> {
        let asked = *self.asked.get_or_insert_with(Instant::now);
        let since = |s: &Shard| s.ahead.is_empty() && s.caught_up.is_some_and(|at| at >= asked);
        let all = self.shards.iter().all(since);
        if all {
            self.asked = None;
        }
        Ok(all)
    }
}

/// An event received and not deleted yet.
struct Held {
    handle: String,
    /// None until it is placed.
    time: Option<i64>,
}

struct Queue<'a> {
    api: &'a Api,
    url: String,
    /// How long AWS hides an event it gave: past it, it gives it again.
    hidden_secs: i64,
    /// What a reader before this one held is given again by then.
    ready_at: Instant,
    lanes: usize,
    held: HashMap<String, Held>,
    just: Vec<String>,
}

impl Queue<'_> {
    async fn delete(&self, handles: Vec<String>) -> Result<(), String> {
        let batch = |handles: &[String]| {
            let entries = handles.iter().enumerate();
            let entries = entries.map(|(i, h)| json!({ "Id": i.to_string(), "ReceiptHandle": h }));
            let entries: Vec<Value> = entries.collect();
            json!({ "QueueUrl": self.url, "Entries": entries })
        };
        // One that fails comes back, and its step is closed: it counts for nothing.
        for some in handles.chunks(10 * LANES_MAX) {
            let calls = some
                .chunks(10)
                .map(|ten| self.api.call("DeleteMessageBatch", batch(ten)));
            try_join_all(calls).await?;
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
        self.just.clear();
        if Instant::now() < self.ready_at {
            tokio::time::sleep(CLOSE_EVERY).await;
            return Ok(Vec::new());
        }
        let ask = json!({
            "QueueUrl": self.url, "MaxNumberOfMessages": 10,
            "VisibilityTimeout": self.hidden_secs, "WaitTimeSeconds": 1,
        });
        let calls = (0..self.lanes).map(|_| self.api.call("ReceiveMessage", ask.clone()));
        let said = try_join_all(calls).await?;
        let (mut read, mut count) = (Vec::new(), 0);
        for m in said
            .iter()
            .filter_map(|s| s["Messages"].as_array())
            .flatten()
        {
            count += 1;
            let part = |name: &str| m[name].as_str().map(str::to_string);
            let (Some(id), Some(handle)) = (part("MessageId"), part("ReceiptHandle")) else {
                return Err("aws: ReceiveMessage: not an answer of SQS".into());
            };
            // Given twice, it counts once.
            if let Some(held) = self.held.get_mut(&id) {
                held.handle = handle;
                continue;
            }
            self.held.insert(id.clone(), Held { handle, time: None });
            self.just.push(id);
            read.push(part("Body").unwrap_or_default().into_bytes());
        }
        // A question costs money: many at once only while the queue is full.
        self.lanes = if count == 10 * self.lanes {
            (2 * self.lanes).min(LANES_MAX)
        } else {
            1
        };
        Ok(read)
    }

    async fn placed(&mut self, times: &[Option<i64>]) -> Result<(), String> {
        let mut over = Vec::new();
        for (id, time) in self.just.drain(..).zip(times) {
            match time {
                Some(_) => {
                    if let Some(held) = self.held.get_mut(&id) {
                        held.time = *time;
                    }
                }
                None => over.extend(self.held.remove(&id).map(|h| h.handle)),
            }
        }
        self.delete(over).await
    }

    async fn all_read(&mut self) -> Result<bool, String> {
        if Instant::now() < self.ready_at {
            return Ok(false);
        }
        let name = "ApproximateNumberOfMessages";
        let ask = json!({ "QueueUrl": self.url, "AttributeNames": [name] });
        let said = self.api.call("GetQueueAttributes", ask).await?;
        let left = said["Attributes"][name].as_str() != Some("0");
        if left && self.held.len() >= HELD_MAX {
            return Err("aws: too many events in a step for a queue".into());
        }
        Ok(!left)
    }

    async fn kept(&mut self, before: i64) -> Result<(), String> {
        let over = |h: &Held| h.time.is_some_and(|t| t < before);
        let gone = self.held.extract_if(|_, h| over(h)).map(|(_, h)| h.handle);
        let gone = gone.collect();
        self.delete(gone).await
    }
}

/// Follows a Kinesis stream until `stop`.
pub fn follow_kinesis(
    sub: &Subscription,
    to: &Aws,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let api = Api::new(to, Service::Kinesis)?;
    let kept = feed::begin(sub, out)?;
    let mut stream = Stream {
        api: &api,
        name: &sub.topic,
        shards: Vec::new(),
        known: HashSet::new(),
        asked: None,
    };
    let from = match kept {
        Some(at) => json!({
            "ShardIteratorType": "AT_TIMESTAMP", "Timestamp": feed::since(sub, at).min(now()),
        }),
        None => json!({ "ShardIteratorType": "TRIM_HORIZON" }),
    };
    let hours = runtime.block_on(async {
        stream.add_shards(from).await?;
        let ask = json!({ "StreamName": sub.topic });
        let said = api.call("DescribeStreamSummary", ask).await?;
        Ok::<_, String>(said["StreamDescriptionSummary"]["RetentionPeriodHours"].as_i64())
    })?;
    if let Some((at, hours)) = kept.zip(hours) {
        if at < now() - hours * 3600 {
            out.lost(None);
        }
    }
    feed::follow(sub, kept, &mut stream, out, stop, runtime)
}

/// Empties a SQS queue until `stop`.
pub fn follow_sqs(
    sub: &Subscription,
    to: &Aws,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let api = Api::new(to, Service::Sqs)?;
    let kept = feed::begin(sub, out)?;
    let ask = json!({ "QueueName": sub.topic });
    let said = runtime.block_on(api.call("GetQueueUrl", ask))?;
    let url = said["QueueUrl"].as_str().ok_or("aws: no such queue")?;
    // An event waits for its step and the one before.
    let hidden_secs = 2 * i64::from(sub.spec.step_secs + sub.grace_secs) + 10;
    let resumed = kept.is_some_and(|at| at <= now());
    let wait = if resumed {
        hidden_secs.unsigned_abs()
    } else {
        0
    };
    let mut queue = Queue {
        api: &api,
        url: url.into(),
        hidden_secs,
        ready_at: Instant::now() + Duration::from_secs(wait),
        lanes: 1,
        held: HashMap::new(),
        just: Vec::new(),
    };
    feed::follow(sub, kept, &mut queue, out, stop, runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shard(seen: f64, caught_up: bool, ahead: &[(f64, u8)]) -> Shard {
        Shard {
            id: "s".into(),
            iterator: Some("i".into()),
            seen,
            caught_up: caught_up.then(Instant::now),
            ahead: ahead.iter().map(|(at, n)| (*at, vec![*n])).collect(),
            ask_at: Instant::now(),
        }
    }

    #[test]
    fn a_shard_that_is_behind_holds_the_others() {
        let mut shards = [
            shard(9.0, true, &[(1.0, 1), (5.0, 5), (9.0, 9)]),
            shard(5.0, false, &[(2.0, 2), (5.0, 6)]),
        ];
        assert_eq!(merged(&mut shards), [[1], [2], [5], [6]]);
        assert!(merged(&mut shards).is_empty());
        shards[1].caught_up = Some(Instant::now());
        assert_eq!(merged(&mut shards), [[9]]);
        // One that has given nothing yet holds everything.
        let mut shards = [shard(3.0, true, &[(3.0, 3)]), shard(0.0, false, &[])];
        assert!(merged(&mut shards).is_empty());
    }
}
