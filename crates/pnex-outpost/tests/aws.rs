//! A Kinesis stream and a SQS queue followed, cut and followed again, on emulators.
//! `PNEX_TEST_KINESIS=http://127.0.0.1:4568 PNEX_TEST_SQS=http://127.0.0.1:9324
//! cargo test -p pnex-outpost --test aws -- --ignored`

mod support;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::prelude::{Engine, BASE64_STANDARD};
use pnex_outpost::aws::{follow_kinesis, follow_sqs};
use pnex_outpost::policy::{Aws, From, Subscription, Tls};
use serde_json::{json, Value};
use support::{Server, STEP};
use tokio::runtime::Runtime;

struct Bench {
    runtime: Runtime,
    kinesis: bool,
    to: Aws,
    name: String,
    _secret: tempfile::NamedTempFile,
}

impl Bench {
    fn new(kinesis: bool) -> Self {
        let var = if kinesis {
            "PNEX_TEST_KINESIS"
        } else {
            "PNEX_TEST_SQS"
        };
        let mut secret = tempfile::NamedTempFile::new().unwrap();
        writeln!(secret, "test").unwrap();
        Self {
            runtime: Runtime::new().unwrap(),
            kinesis,
            to: Aws {
                region: "us-east-1".into(),
                access_key_file: secret.path().into(),
                secret_key_file: secret.path().into(),
                endpoint: Some(std::env::var(var).unwrap_or_else(|_| panic!("{var}=url"))),
                tls: Tls::Disable,
                ca_file: None,
            },
            name: format!("t{}", uuid::Uuid::new_v4().simple()),
            _secret: secret,
        }
    }

    fn call(&self, action: &str, body: Value) -> Value {
        let (target, version) = match self.kinesis {
            true => ("Kinesis_20131202", "1.1"),
            false => ("AmazonSQS", "1.0"),
        };
        let sent = reqwest::Client::new()
            .post(self.to.endpoint.as_ref().unwrap())
            .header("content-type", format!("application/x-amz-json-{version}"))
            .header("x-amz-target", format!("{target}.{action}"))
            .header("x-amz-date", "20260101T000000Z")
            .header("authorization", "AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/x/aws4_request, SignedHeaders=host, Signature=00")
            .body(body.to_string())
            .send();
        self.runtime.block_on(async {
            let res = sent.await.unwrap();
            let status = res.status();
            let text = res.text().await.unwrap();
            assert!(status.is_success(), "{action}: {status} {text}");
            serde_json::from_str(&text).unwrap_or_default()
        })
    }

    fn sub(&self) -> Subscription {
        Subscription {
            name: "logins".into(),
            target: "events".into(),
            topic: self.name.clone(),
            subject: None,
            queue: !self.kinesis,
            from: From::Beginning,
            grace_secs: 1,
            detections: false,
            spec: serde_json::from_value(json!({
                "time": "t", "time_unit": "seconds", "step_secs": STEP,
                "by": [{ "name": "account", "field": "a" }],
                "measures": [{ "name": "n", "function": "count" }], "max_entities": 10
            }))
            .unwrap(),
        }
    }

    fn run(&self, server: &Server, room: usize, want: f64) {
        *server.room.lock().unwrap() = room;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let handle = self.runtime.handle();
            let reader = s.spawn(|| match self.kinesis {
                true => follow_kinesis(&self.sub(), &self.to, server, &stop, handle),
                false => follow_sqs(&self.sub(), &self.to, server, &stop, handle),
            });
            let end = Instant::now() + Duration::from_secs(35);
            while server.total() < want && Instant::now() < end && !reader.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_secs(2));
            stop.store(true, Ordering::Relaxed);
            reader.join().unwrap().unwrap();
        });
    }

    fn send(&self, at: i64, account: &str, n: usize) {
        let body = json!({ "t": at, "a": account }).to_string();
        for some in (0..n).collect::<Vec<_>>().chunks(10) {
            if self.kinesis {
                let data = BASE64_STANDARD.encode(&body);
                let key = |i: &usize| format!("{i}-{}", uuid::Uuid::new_v4());
                let records = some
                    .iter()
                    .map(|i| json!({ "Data": data, "PartitionKey": key(i) }));
                let records: Vec<Value> = records.collect();
                let said = self.call(
                    "PutRecords",
                    json!({ "StreamName": self.name, "Records": records }),
                );
                assert_eq!(said["FailedRecordCount"], 0);
            } else {
                let entries = some.iter();
                let entries = entries.map(|i| json!({ "Id": i.to_string(), "MessageBody": body }));
                let entries: Vec<Value> = entries.collect();
                self.call(
                    "SendMessageBatch",
                    json!({ "QueueUrl": self.url(), "Entries": entries }),
                );
            }
        }
    }

    fn url(&self) -> String {
        let said = self.call("GetQueueUrl", json!({ "QueueName": self.name }));
        said["QueueUrl"].as_str().unwrap().into()
    }

    fn cut_and_followed_again(&self) {
        let server = Server::default();
        for _ in 0..3 {
            let at = chrono::Utc::now().timestamp();
            self.send(at, "ada", 60);
            self.send(at, "bob", 10);
            std::thread::sleep(Duration::from_secs(2));
        }
        self.run(&server, 1, f64::INFINITY);
        assert!(server.total() < 210.0, "cut too late");
        self.run(&server, usize::MAX, 210.0);
        assert_eq!(server.total(), 210.0);
        self.send(chrono::Utc::now().timestamp(), "ada", 7);
        self.run(&server, usize::MAX, 217.0);
        assert_eq!(server.total(), 217.0);
        assert!(!server.lost.load(Ordering::Relaxed));
    }
}

#[test]
#[ignore = "needs a Kinesis"]
fn a_stream_of_several_shards_loses_and_doubles_nothing() {
    let bench = Bench::new(true);
    bench.call(
        "CreateStream",
        json!({ "StreamName": bench.name, "ShardCount": 3 }),
    );
    let ready = |b: &Bench| {
        let said = b.call("DescribeStreamSummary", json!({ "StreamName": b.name }));
        said["StreamDescriptionSummary"]["StreamStatus"] == "ACTIVE"
    };
    while !ready(&bench) {
        std::thread::sleep(Duration::from_millis(200));
    }
    bench.cut_and_followed_again();
}

#[test]
#[ignore = "needs a SQS"]
fn a_queue_loses_and_doubles_nothing() {
    let bench = Bench::new(false);
    bench.call("CreateQueue", json!({ "QueueName": bench.name }));
    bench.cut_and_followed_again();
    let names = [
        "ApproximateNumberOfMessages",
        "ApproximateNumberOfMessagesNotVisible",
    ];
    let ask = json!({ "QueueUrl": bench.url(), "AttributeNames": names });
    let said = bench.call("GetQueueAttributes", ask);
    for name in names {
        assert_eq!(said["Attributes"][name], "0", "{name}");
    }
}
