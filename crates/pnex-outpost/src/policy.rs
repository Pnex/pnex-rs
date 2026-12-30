//! The local policy (D1027): a YAML file the client reviews like code. It is read once at
//! start; nothing the server sends can change it. Any doubt refuses the whole file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use pnex_aggregate::Spec;
use pnex_core::named_query::{NamedParam, NamedQuery};
use pnex_core::outposts::{
    name_is_valid, OutpostRead, OutpostSubscription, READS_MAX, SUBSCRIPTIONS_MAX,
};
use serde::{Deserialize, Serialize};

const API_VERSION: &str = "pnex.io/outpost/v1";
const TIMEOUT_MAX_SECS: u64 = 60;
const ROWS_MAX: usize = 500;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    #[serde(rename = "apiVersion")]
    api_version: String,
    environment: String,
    server: Server,
    limits: Limits,
    targets: BTreeMap<String, Target>,
    #[serde(default)]
    actions: Vec<ActionDoc>,
    #[serde(default)]
    subscriptions: Vec<SubscriptionDoc>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub url: String,
    /// The only authority trusted for the server.
    pub ca_file: PathBuf,
    /// Client certificate and its key, in one PEM file the outpost writes and renews: the
    /// only file it needs to write.
    pub identity_file: PathBuf,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub actions_per_hour: u64,
    pub rows_per_day: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    /// Encrypted, certificate and name checked.
    #[default]
    Verify,
    Disable,
}

fn postgres_port() -> u16 {
    5432
}

fn redis_port() -> u16 {
    6379
}

fn region() -> String {
    "us-east-1".into()
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    Postgres(Database),
    S3(Bucket),
    /// Redis and Valkey.
    Redis(Cache),
    /// The cluster the outpost runs in, by its own service account.
    Kubernetes(Cluster),
    Http(Service),
    Net(Endpoint),
    Files(Folder),
    Tool(Tool),
    Kafka(Kafka),
    Nats(Nats),
    RabbitMq(RabbitMq),
    Mqtt(Mqtt),
    Kinesis(Aws),
    Sqs(Aws),
    PubSub(PubSub),
    Amqp(Amqp),
    Pulsar(Pulsar),
}

impl Target {
    /// Whether a subscription can follow it.
    fn streams(&self) -> bool {
        matches!(
            self,
            Self::Kafka(_)
                | Self::Nats(_)
                | Self::RabbitMq(_)
                | Self::Mqtt(_)
                | Self::Kinesis(_)
                | Self::Sqs(_)
                | Self::PubSub(_)
                | Self::Amqp(_)
                | Self::Pulsar(_)
        )
    }

    /// Whether following it always takes its events away.
    fn is_emptied(&self) -> bool {
        matches!(self, Self::Sqs(_) | Self::PubSub(_) | Self::Amqp(_))
    }

    /// The word of the policy.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Postgres(_) => "postgres",
            Self::S3(_) => "s3",
            Self::Redis(_) => "redis",
            Self::Kubernetes(_) => "kubernetes",
            Self::Http(_) => "http",
            Self::Net(_) => "net",
            Self::Files(_) => "files",
            Self::Tool(_) => "tool",
            Self::Kafka(_) => "kafka",
            Self::Nats(_) => "nats",
            Self::RabbitMq(_) => "rabbitmq",
            Self::Mqtt(_) => "mqtt",
            Self::Kinesis(_) => "kinesis",
            Self::Sqs(_) => "sqs",
            Self::PubSub(_) => "pubsub",
            Self::Amqp(_) => "amqp",
            Self::Pulsar(_) => "pulsar",
        }
    }
}

/// A Kafka the client runs. The account needs to read the topic, and the group
/// `pnex-outpost-<environment>-<subscription>`, where the position is kept.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kafka {
    /// `host:port`, to learn the others.
    pub brokers: Vec<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password_file: Option<PathBuf>,
    #[serde(default)]
    pub mechanism: Mechanism,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// A NATS server with JetStream. The account only reads: the state of the stream, its
/// last message, and a consumer that goes with the connection.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nats {
    /// `host:port`, to learn the others.
    pub servers: Vec<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password_file: Option<PathBuf>,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// It goes into the path of an API.
fn is_cloud_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.~+%:".contains(c);
    !name.is_empty() && !name.starts_with('.') && name.chars().all(plain)
}

fn vhost() -> String {
    "/".into()
}

/// A RabbitMQ the client runs. The account only needs to read the stream or the queue.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RabbitMq {
    /// `host:port` of AMQP: 5671 with TLS, 5672 without. The first that answers serves.
    pub servers: Vec<String>,
    #[serde(default = "vhost")]
    pub vhost: String,
    pub username: String,
    pub password_file: PathBuf,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// A MQTT 3.1.1 broker. The account only subscribes to the topics below, under the client
/// identifier `pnex-outpost-<environment>-<subscription>`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mqtt {
    /// `host:port`: 8883 with TLS, 1883 without. The first that answers serves.
    pub servers: Vec<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password_file: Option<PathBuf>,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// A broker of AMQP 1.0: Azure Service Bus, ActiveMQ. Not the AMQP 0.9.1 of `rabbitmq`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Amqp {
    /// `host:port`: 5671 with TLS, 5672 without. The first that answers serves.
    pub servers: Vec<String>,
    /// Of a Service Bus: the name of a key with the right to listen, and the key.
    pub username: String,
    pub password_file: PathBuf,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    /// How long the broker hides an event it gave, as the lock duration of a Service Bus.
    /// 0: it gives it again as soon as the line is cut.
    #[serde(default)]
    pub lock_secs: u32,
}

/// A Pulsar cluster. The outpost reads with a subscription of its own, named as the Kafka
/// group: `pnex-outpost-<environment>-<subscription>`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pulsar {
    /// `host:port`: 6651 with TLS, 6650 without. The first that answers serves.
    pub servers: Vec<String>,
    /// A JSON web token with the right to consume the topic.
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    #[serde(default)]
    pub tls: Tls,
    /// An authority to trust besides the public ones.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// Kinesis or SQS, in one account and region.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aws {
    pub region: String,
    pub access_key_file: PathBuf,
    pub secret_key_file: PathBuf,
    /// Another address than the public one, as a private endpoint. `https://`, unless
    /// `tls: disable`.
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// Google Pub/Sub. The account needs the role `roles/pubsub.subscriber` on the subscription.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PubSub {
    pub project: String,
    /// The JSON key of the service account.
    pub key_file: PathBuf,
    /// Another address than the public one. `https://`, unless `tls: disable`: then no
    /// token leaves, as an emulator wants.
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub tls: Tls,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum Mechanism {
    #[default]
    #[serde(rename = "SCRAM-SHA-512")]
    Sha512,
    #[serde(rename = "SCRAM-SHA-256")]
    Sha256,
    #[serde(rename = "PLAIN")]
    Plain,
}

impl Mechanism {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sha512 => "SCRAM-SHA-512",
            Self::Sha256 => "SCRAM-SHA-256",
            Self::Plain => "PLAIN",
        }
    }
}

/// A service seen from the inside, without any account.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// Scheme, host and port: the path belongs to the action.
    pub url: String,
    /// Authority of the service; absent, the public ones.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// One port of one host.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    /// Absent: the port is opened and closed, nothing more.
    #[serde(default)]
    pub tls: bool,
    /// Authority of the certificate; absent, the public ones.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// A folder mounted read-only for the outpost: a ConfigMap, a volume, a folder of the host.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub root: PathBuf,
}

fn memory_mb() -> u64 {
    256
}

/// A third-party program, static, next to the outpost (D1344). It starts confined: what is
/// not written here is refused to it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub path: PathBuf,
    /// SHA-256 of the program, by architecture: `x86_64`, `aarch64`.
    pub sha256: BTreeMap<String, String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Variables read from a file: its secrets. Never in the command, masked in the answer.
    #[serde(default)]
    pub env_files: BTreeMap<String, PathBuf>,
    /// Authority of the service it calls, given as `SSL_CERT_FILE`; absent, the public ones.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    /// Files and folders it may read.
    #[serde(default)]
    pub read: Vec<PathBuf>,
    /// TCP ports it may connect to. None: no network at all.
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default = "memory_mb")]
    pub memory_mb: u64,
}

impl Tool {
    fn violation(&self, identity: &Path) -> Option<&'static str> {
        let plain = |p: &PathBuf| {
            p.is_absolute() && !p.components().any(|c| c == std::path::Component::ParentDir)
        };
        let shell = |p: &Path| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_none_or(|n| SHELLS.contains(&n))
        };
        let sum = |(arch, sum): (&String, &String)| {
            ["x86_64", "aarch64"].contains(&arch.as_str())
                && sum.len() == 64
                && sum.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !plain(&self.path) {
            Some("path: the full path of a program expected")
        } else if shell(&self.path) {
            Some("path: no shell")
        } else if self.sha256.is_empty() || !self.sha256.iter().all(sum) {
            Some("sha256: x86_64 or aarch64, with 64 lowercase hexadecimal digits")
        } else if !self.read.iter().all(plain) {
            Some("read: full paths expected")
        } else if self.read.iter().any(|p| {
            // Where the outpost and the other targets keep their secrets.
            identity
                .parent()
                .is_some_and(|own| own.starts_with(p) || p.starts_with(own))
                || CLOSED
                    .iter()
                    .any(|c| p.starts_with(c) || Path::new(c).starts_with(p))
        }) {
            Some("read: not a folder of secrets nor of the system")
        } else if self.env.keys().any(|k| self.env_files.contains_key(k)) {
            Some("env, env_files: a variable declared twice")
        } else if !(16..=1024).contains(&self.memory_mb) {
            Some("memory_mb from 16 to 1024")
        } else {
            None
        }
    }
}

/// Never read by a tool.
const CLOSED: &[&str] = &[
    "/run",
    "/var/run",
    "/proc",
    "/sys",
    "/dev",
    "/etc/pnex-outpost",
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cluster {
    pub namespace: String,
}

/// One bucket of an object store that speaks S3.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bucket {
    /// `https://`, unless `tls: disable`.
    pub endpoint: String,
    pub bucket: String,
    #[serde(default = "region")]
    pub region: String,
    pub access_key_file: PathBuf,
    pub secret_key_file: PathBuf,
    #[serde(default)]
    pub tls: Tls,
    /// Authority of the store, next to the public ones.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    pub host: String,
    #[serde(default = "redis_port")]
    pub port: u16,
    #[serde(default)]
    pub database: i64,
    /// Absent: the `default` account.
    #[serde(default)]
    pub username: Option<String>,
    pub password_file: PathBuf,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    /// Reads go to a replica unless the client says otherwise.
    #[serde(default)]
    pub allow_primary: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    pub host: String,
    #[serde(default = "postgres_port")]
    pub port: u16,
    pub database: String,
    /// The account, by its name or in a file: a Secret its operator already made holds both.
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub username_file: Option<PathBuf>,
    pub password_file: PathBuf,
    #[serde(default)]
    pub tls: Tls,
    /// Authority of the database; absent, the public ones.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    /// Reads go to a replica unless the client says otherwise.
    #[serde(default)]
    pub allow_primary: bool,
}

/// What an action reads. Words stay apart: a value never becomes a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "use", deny_unknown_fields)]
pub enum Request {
    #[serde(rename = "sql.select")]
    Sql { sql: String },
    #[serde(rename = "s3.list")]
    S3List { prefix: String },
    #[serde(rename = "s3.stat")]
    S3Stat { key: String },
    /// The technical sheet of one media file, by an `ffprobe` that gets nothing else.
    #[serde(rename = "s3.probe")]
    S3Probe {
        key: String,
        /// The `tool` target that holds `ffprobe`.
        tool: String,
    },
    #[serde(rename = "redis.inspect")]
    Redis { command: Vec<String> },
    #[serde(rename = "k8s.list")]
    K8sList { resource: Resource },
    #[serde(rename = "k8s.logs")]
    K8sLogs {
        /// Labels of the pods, `name=value` separated by commas.
        selector: String,
        #[serde(default)]
        container: Option<String>,
        /// The container before its last restart: what it said when it died.
        #[serde(default)]
        previous: bool,
    },
    #[serde(rename = "http.get")]
    HttpGet {
        path: String,
        /// First-level fields of a JSON answer to give back. The rest of the body stays.
        #[serde(default)]
        fields: Vec<String>,
    },
    #[serde(rename = "net.check")]
    NetCheck {},
    #[serde(rename = "file.stat")]
    FileStat { path: String },
    #[serde(rename = "command.run")]
    Command {
        argv: Vec<String>,
        selector: String,
        #[serde(default)]
        container: Option<String>,
    },
    #[serde(rename = "tool.run")]
    ToolRun {
        argv: Vec<String>,
        #[serde(default)]
        output: ToolOutput,
    },
}

impl Request {
    /// The rows of a line without `rows:` (D1512): open where they are a state this outpost
    /// already pruned, closed where they are data of the business or free text.
    pub fn rows(&self) -> Rows {
        match self {
            Self::K8sList { resource } if *resource != Resource::Events => Rows::Open,
            Self::S3List { .. }
            | Self::S3Stat { .. }
            | Self::S3Probe { .. }
            | Self::Redis { .. }
            | Self::NetCheck {}
            | Self::FileStat { .. } => Rows::Open,
            Self::K8sList { .. }
            | Self::Sql { .. }
            | Self::K8sLogs { .. }
            | Self::HttpGet { .. }
            | Self::Command { .. }
            | Self::ToolRun { .. } => Rows::Closed,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolOutput {
    /// One row: date, exit code, text.
    #[default]
    Text,
    /// One JSON value: a row for each item of a list, or a single row.
    Json,
}

impl Request {
    /// The same request with each of its texts changed by `f`.
    pub fn map<E>(&self, mut f: impl FnMut(&String) -> Result<String, E>) -> Result<Self, E> {
        let mut out = self.clone();
        match &mut out {
            Self::Sql { sql: t }
            | Self::S3List { prefix: t }
            | Self::S3Stat { key: t }
            | Self::S3Probe { key: t, .. }
            | Self::HttpGet { path: t, .. }
            | Self::FileStat { path: t } => *t = f(t)?,
            Self::Redis { command: words } | Self::ToolRun { argv: words, .. } => {
                for w in words {
                    *w = f(w)?;
                }
            }
            Self::K8sList { .. } | Self::NetCheck {} => {}
            Self::K8sLogs { selector, .. } | Self::Command { selector, .. } => {
                *selector = f(selector)?
            }
        }
        Ok(out)
    }

    fn violation(&self, target: &Target) -> Option<&'static str> {
        match (self, target) {
            (Self::Sql { .. }, Target::Postgres(_))
            | (Self::S3List { .. } | Self::S3Stat { .. } | Self::S3Probe { .. }, Target::S3(_))
            | (Self::K8sList { .. }, Target::Kubernetes(_))
            | (Self::NetCheck {}, Target::Net(_)) => None,
            (Self::HttpGet { path, .. }, Target::Http(_)) => (!path.starts_with('/')
                || path.contains(['?', '#']))
            .then_some("path: from /, without a query"),
            (Self::FileStat { path }, Target::Files(_)) => (path.starts_with('/')
                || path.split('/').any(|p| p == ".."))
            .then_some("path: inside the folder"),
            (Self::ToolRun { argv, .. }, Target::Tool(_)) => argv
                .first()
                .is_none_or(|w| w.contains("{{"))
                .then_some("argv: a first word without a parameter expected"),
            (Self::Redis { command }, Target::Redis(_)) => {
                (!crate::redis::inspects(command)).then_some("command not allowed")
            }
            (Self::K8sLogs { selector, .. }, Target::Kubernetes(_)) => {
                selector.is_empty().then_some("selector: labels expected")
            }
            (Self::Command { argv, selector, .. }, Target::Kubernetes(_)) => {
                if selector.is_empty() {
                    Some("selector: labels expected")
                } else if !argv.first().is_some_and(|p| p.starts_with('/')) {
                    Some("argv: the full path of a program expected")
                } else if argv.iter().any(|w| w.contains("{{")) {
                    // The cluster compares the whole command with the declared one.
                    Some("argv: no parameter in a pod")
                } else if SHELLS.contains(&argv[0].rsplit('/').next().unwrap_or_default()) {
                    Some("argv: no shell")
                } else {
                    None
                }
            }
            _ => Some("this target does not take this kind of read"),
        }
    }
}

/// Refused as a first word. Not a guard against every interpreter: the review is.
const SHELLS: &[&str] = &[
    "sh", "bash", "ash", "dash", "zsh", "ksh", "fish", "busybox", "env",
];

/// No Secret and no ConfigMap: their list gives their values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resource {
    Pods,
    Events,
    Deployments,
    StatefulSets,
    DaemonSets,
    Jobs,
    CronJobs,
    PersistentVolumeClaims,
    Services,
}

impl Resource {
    /// One of them, as the cluster writes it.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Pods => "Pod",
            Self::Events => "Event",
            Self::Deployments => "Deployment",
            Self::StatefulSets => "StatefulSet",
            Self::DaemonSets => "DaemonSet",
            Self::Jobs => "Job",
            Self::CronJobs => "CronJob",
            Self::PersistentVolumeClaims => "PersistentVolumeClaim",
            Self::Services => "Service",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Approval {
    None,
    /// A proposal accepted in PneX: protects from the agent's mistakes, not from a
    /// compromised server (D1028).
    #[default]
    Pnex,
    Mfa,
    Signed,
}

/// Whether the AI and the flows may get the rows of a read; people always see them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rows {
    Closed,
    Open,
}

#[derive(Debug, Deserialize)]
struct ActionDoc {
    name: String,
    version: u32,
    target: String,
    #[serde(default)]
    params: Vec<NamedParam>,
    /// Parameters masked in the journal.
    #[serde(default)]
    sensitive: BTreeSet<String>,
    timeout_secs: u64,
    max_rows: usize,
    #[serde(default)]
    approval: Approval,
    /// Absent: the request decides, see [`Request::rows`].
    rows: Option<Rows>,
    /// The rest is the request, which refuses a field it does not know.
    #[serde(flatten)]
    request: serde_json::Map<String, serde_json::Value>,
}

/// Where a subscription starts the first time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    #[default]
    Now,
    /// The oldest event the source keeps.
    Beginning,
}

/// A queue waits 30 minutes for the answer to an event, by default, then takes it back. An
/// event may wait here for its step and the one before.
const QUEUE_STEP_MAX: u32 = 600;
/// Pub/Sub waits 10 minutes at most for the answer to an event.
const PUBSUB_STEP_MAX: u32 = 295;

fn grace_secs() -> u32 {
    5
}

#[derive(Debug, Deserialize)]
struct SubscriptionDoc {
    name: String,
    target: String,
    /// The topic of a Kafka, the stream of a NATS, the stream or the queue of a RabbitMQ,
    /// the filter of a MQTT, the name of a Kinesis or of a SQS.
    topic: String,
    /// Of a NATS stream: the subjects read, all when absent.
    #[serde(default)]
    subject: Option<String>,
    /// `topic` is a queue, or a subscription of Pub/Sub, made for this outpost: it empties it.
    #[serde(default)]
    queue: bool,
    #[serde(default)]
    from: From,
    #[serde(default = "grace_secs")]
    grace_secs: u32,
    /// Lets the detection rules of the org run here on these events; what they find leaves,
    /// the events do not (detection-rules.md D1459).
    #[serde(default)]
    detections: bool,
    /// The rest says what is added up, and refuses a field it does not know.
    #[serde(flatten)]
    spec: serde_json::Map<String, serde_json::Value>,
}

/// A stream followed here: only its series leave (live-monitoring.md D1393).
#[derive(Debug, Clone)]
pub struct Subscription {
    pub name: String,
    pub target: String,
    pub topic: String,
    pub subject: Option<String>,
    pub queue: bool,
    pub from: From,
    /// Left to the events that arrive out of order, once a step is over.
    pub grace_secs: u32,
    pub detections: bool,
    pub spec: Spec,
}

impl Subscription {
    /// What the server learns: no topic, no field of the events.
    fn announced(&self) -> OutpostSubscription {
        OutpostSubscription {
            name: self.name.clone(),
            by: self.spec.by.iter().map(|p| p.name.clone()).collect(),
            measures: self.spec.measures.iter().map(|m| m.name.clone()).collect(),
            step_secs: self.spec.step_secs,
            max_entities: u32::try_from(self.spec.max_entities).unwrap_or(u32::MAX),
            detections: self.detections,
        }
    }
}

/// A read the policy allows.
#[derive(Debug)]
pub struct Action {
    pub name: String,
    pub version: u32,
    pub target: String,
    pub request: Request,
    pub query: NamedQuery,
    /// SHA-256 of the text of the request.
    pub digest: String,
    pub sensitive: BTreeSet<String>,
    pub timeout_secs: u64,
    pub max_rows: usize,
    pub approval: Approval,
    pub rows: Rows,
}

#[derive(Debug)]
pub struct Policy {
    pub environment: String,
    pub server: Server,
    pub limits: Limits,
    pub targets: BTreeMap<String, Target>,
    pub actions: Vec<Action>,
    pub subscriptions: Vec<Subscription>,
    /// SHA-256 of the file.
    pub digest: String,
}

impl Policy {
    pub fn parse(yaml: &str) -> Result<Self, Vec<String>> {
        let one = |e: String| vec![e];
        let value: serde_json::Value =
            serde_saphyr::from_str(yaml).map_err(|e| one(format!("yaml: {e}")))?;
        let doc: Document = serde_json::from_value(value).map_err(|e| one(e.to_string()))?;
        let mut bad = Vec::new();
        if doc.api_version != API_VERSION {
            bad.push(format!("apiVersion: expected {API_VERSION}"));
        }
        if !name_is_valid(&doc.environment) {
            bad.push("environment: invalid name".into());
        }
        if !doc.server.url.starts_with("https://") {
            bad.push("server.url: https only".into());
        }
        if doc.limits.actions_per_hour == 0 || doc.limits.rows_per_day == 0 {
            bad.push("limits: must be above zero".into());
        }
        if doc.actions.is_empty() && doc.subscriptions.is_empty() {
            bad.push("actions, subscriptions: none allowed".into());
        }
        if doc.actions.len() > READS_MAX {
            bad.push(format!("actions: {READS_MAX} at most"));
        }
        for (name, t) in &doc.targets {
            match t {
                Target::Postgres(d) if d.username.is_some() == d.username_file.is_some() => {
                    bad.push(format!(
                        "targets.{name}: username or username_file, one of them"
                    ));
                }
                Target::S3(b) => {
                    let scheme = match b.tls {
                        Tls::Verify => "https://",
                        Tls::Disable => "http://",
                    };
                    if !b.endpoint.starts_with(scheme) {
                        bad.push(format!("targets.{name}: endpoint: {scheme} expected"));
                    }
                }
                Target::Http(h) if !crate::http::is_base(&h.url) => {
                    bad.push(format!("targets.{name}: url: scheme, host and port only"));
                }
                // It goes into the path of the API.
                Target::Kubernetes(c) if !crate::k8s::is_label(&c.namespace) => {
                    bad.push(format!("targets.{name}: namespace: invalid name"));
                }
                Target::Tool(t) => {
                    let wrong = t.violation(&doc.server.identity_file);
                    bad.extend(wrong.map(|v| format!("targets.{name}: {v}")));
                }
                Target::Kafka(k) => {
                    if k.brokers.is_empty() || k.brokers.iter().any(|b| b.contains(',')) {
                        bad.push(format!("targets.{name}: brokers: a list of host:port"));
                    }
                    if k.username.is_some() != k.password_file.is_some() {
                        bad.push(format!(
                            "targets.{name}: username and password_file go together"
                        ));
                    }
                }
                Target::RabbitMq(r) => {
                    let port = |s: &String| crate::address(s).is_some();
                    if r.servers.is_empty() || !r.servers.iter().all(port) {
                        bad.push(format!("targets.{name}: servers: a list of host:port"));
                    }
                }
                Target::Kinesis(a) | Target::Sqs(a) => {
                    let secure = |e: &String| a.tls == Tls::Disable || e.starts_with("https://");
                    if !a.endpoint.as_ref().is_none_or(secure) {
                        bad.push(format!("targets.{name}: endpoint: https:// expected"));
                    }
                }
                Target::PubSub(p) => {
                    let secure = |e: &String| p.tls == Tls::Disable || e.starts_with("https://");
                    if !p.endpoint.as_ref().is_none_or(secure) {
                        bad.push(format!("targets.{name}: endpoint: https:// expected"));
                    }
                    if !is_cloud_name(&p.project) {
                        bad.push(format!("targets.{name}: project: invalid name"));
                    }
                }
                Target::Amqp(a) => {
                    let port = |s: &String| crate::address(s).is_some();
                    if a.servers.is_empty() || !a.servers.iter().all(port) {
                        bad.push(format!("targets.{name}: servers: a list of host:port"));
                    }
                    // Without it, the steps after a cut would be short.
                    let locks = |s: &String| s.contains(".servicebus.");
                    if a.lock_secs == 0 && a.servers.iter().any(locks) {
                        bad.push(format!(
                            "targets.{name}: lock_secs: the lock duration of the queue expected"
                        ));
                    }
                }
                Target::Pulsar(p) => {
                    let port = |s: &String| crate::address(s).is_some();
                    if p.servers.is_empty() || !p.servers.iter().all(port) {
                        bad.push(format!("targets.{name}: servers: a list of host:port"));
                    }
                }
                Target::Mqtt(m) => {
                    let port = |s: &String| crate::address(s).is_some();
                    if m.servers.is_empty() || !m.servers.iter().all(port) {
                        bad.push(format!("targets.{name}: servers: a list of host:port"));
                    }
                    if m.username.is_some() != m.password_file.is_some() {
                        bad.push(format!(
                            "targets.{name}: username and password_file go together"
                        ));
                    }
                }
                Target::Nats(n) => {
                    if n.servers.is_empty() {
                        bad.push(format!("targets.{name}: servers: a list of host:port"));
                    }
                    if n.username.is_some() != n.password_file.is_some() {
                        bad.push(format!(
                            "targets.{name}: username and password_file go together"
                        ));
                    }
                }
                _ => {}
            }
        }
        let mut seen = BTreeSet::new();
        let mut actions = Vec::new();
        for a in doc.actions {
            let at = format!("actions.{}@{}", a.name, a.version);
            if !name_is_valid(&a.name) || a.version == 0 {
                bad.push(format!("{at}: invalid name or version"));
            }
            if !seen.insert((a.name.clone(), a.version)) {
                bad.push(format!("{at}: declared twice"));
            }
            let request: Request = match serde_json::from_value(a.request.into()) {
                Ok(request) => request,
                Err(e) => {
                    bad.push(format!("{at}: {e}"));
                    continue;
                }
            };
            let rows = a.rows.unwrap_or_else(|| request.rows());
            match doc.targets.get(&a.target) {
                None => bad.push(format!("{at}: unknown target {}", a.target)),
                Some(target) => {
                    bad.extend(request.violation(target).map(|v| format!("{at}: {v}")));
                }
            }
            if let Request::S3Probe { tool, .. } = &request {
                if !matches!(doc.targets.get(tool), Some(Target::Tool(_))) {
                    bad.push(format!("{at}: tool: a target of kind tool expected"));
                }
            }
            // SQL must be one SELECT; another request only has its parameters checked.
            let (connector, text) = match &request {
                Request::Sql { sql } => (String::new(), sql.clone()),
                other => (a.target.clone(), serde_json::json!(other).to_string()),
            };
            if !(1..=TIMEOUT_MAX_SECS).contains(&a.timeout_secs) {
                bad.push(format!("{at}: timeout_secs from 1 to {TIMEOUT_MAX_SECS}"));
            }
            if !(1..=ROWS_MAX).contains(&a.max_rows) {
                bad.push(format!("{at}: max_rows from 1 to {ROWS_MAX}"));
            }
            if let Some(s) = a
                .sensitive
                .iter()
                .find(|s| !a.params.iter().any(|p| &p.name == *s))
            {
                bad.push(format!("{at}: sensitive names no parameter: {s}"));
            }
            // Asked for a proof this version cannot check: refusing is the only safe answer.
            if matches!(a.approval, Approval::Mfa | Approval::Signed) {
                bad.push(format!("{at}: approval not supported yet"));
            }
            let query = NamedQuery {
                name: a.name.clone(),
                params: a.params,
                connector,
                sql: text,
                ..Default::default()
            };
            bad.extend(
                query
                    .saved_violations()
                    .into_iter()
                    .map(|v| format!("{at}: {v}")),
            );
            if !announced(&a.name, a.version, &query.params, a.approval, rows).is_valid() {
                bad.push(format!(
                    "{at}: params: a text or a list of values is too long"
                ));
            }
            actions.push(Action {
                digest: crate::sha256(query.sql.as_bytes()),
                name: a.name,
                version: a.version,
                target: a.target,
                request,
                query,
                sensitive: a.sensitive,
                timeout_secs: a.timeout_secs,
                max_rows: a.max_rows,
                approval: a.approval,
                rows,
            });
        }
        if doc.subscriptions.len() > SUBSCRIPTIONS_MAX {
            bad.push(format!("subscriptions: {SUBSCRIPTIONS_MAX} at most"));
        }
        let mut seen = BTreeSet::new();
        let mut subscriptions = Vec::new();
        for s in doc.subscriptions {
            let at = format!("subscriptions.{}", s.name);
            if !seen.insert(s.name.clone()) {
                bad.push(format!("{at}: declared twice"));
            }
            match doc.targets.get(&s.target) {
                Some(t) if t.streams() => {
                    if s.from == From::Beginning && matches!(t, Target::Mqtt(_)) {
                        bad.push(format!("{at}: from: a mqtt keeps nothing, now only"));
                    }
                    if s.subject.is_some() && !matches!(t, Target::Nats(_)) {
                        bad.push(format!("{at}: subject: for a nats target only"));
                    }
                    if s.queue && !t.is_emptied() && !matches!(t, Target::RabbitMq(_)) {
                        bad.push(format!("{at}: queue: for a target that is a queue only"));
                    }
                    if t.is_emptied() && !s.queue {
                        bad.push(format!("{at}: queue: true expected, the queue is emptied"));
                    }
                    // It gives no more of a group whose events wait for their step.
                    if matches!(t, Target::Sqs(_)) && s.topic.ends_with(".fifo") {
                        bad.push(format!("{at}: topic: a FIFO queue cannot be followed"));
                    }
                    if matches!(t, Target::PubSub(_)) && !is_cloud_name(&s.topic) {
                        bad.push(format!("{at}: topic: the name of a subscription expected"));
                    }
                }
                Some(_) => bad.push(format!("{at}: target: a kind that streams expected")),
                None => bad.push(format!("{at}: unknown target {}", s.target)),
            }
            if s.grace_secs > 3600 {
                bad.push(format!("{at}: grace_secs up to 3600"));
            }
            let spec: Spec = match serde_json::from_value(s.spec.into()) {
                Ok(spec) => spec,
                Err(e) => {
                    bad.push(format!("{at}: {e}"));
                    continue;
                }
            };
            let longest = match doc.targets.get(&s.target) {
                Some(Target::PubSub(_)) => PUBSUB_STEP_MAX,
                // An event stays locked for its step and the one before.
                Some(Target::Amqp(a)) if a.lock_secs > 0 => {
                    (a.lock_secs.saturating_sub(10) / 2).min(QUEUE_STEP_MAX)
                }
                _ => QUEUE_STEP_MAX,
            };
            let sub = Subscription {
                name: s.name,
                target: s.target,
                topic: s.topic,
                subject: s.subject,
                queue: s.queue,
                from: s.from,
                grace_secs: s.grace_secs,
                detections: s.detections,
                spec,
            };
            if let Some(v) = sub.spec.violation() {
                bad.push(format!("{at}: {v}"));
            } else if sub.queue && sub.spec.step_secs + sub.grace_secs.min(3600) > longest {
                bad.push(format!(
                    "{at}: step_secs and grace_secs up to {longest} together with a queue"
                ));
            } else if !sub.announced().is_valid() {
                bad.push(format!(
                    "{at}: name, column names (a-z, 0-9, _) or more than {} series",
                    pnex_core::outposts::SERIES_MAX
                ));
            }
            subscriptions.push(sub);
        }
        if !bad.is_empty() {
            return Err(bad);
        }
        Ok(Self {
            environment: doc.environment,
            server: doc.server,
            limits: doc.limits,
            targets: doc.targets,
            actions,
            subscriptions,
            digest: crate::sha256(yaml.as_bytes()),
        })
    }

    /// The streams the server is told of.
    pub fn announced_subscriptions(&self) -> Vec<OutpostSubscription> {
        self.subscriptions
            .iter()
            .map(Subscription::announced)
            .collect()
    }

    /// What the server learns of this policy (D1334).
    pub fn reads(&self) -> Vec<OutpostRead> {
        self.actions
            .iter()
            .map(|a| announced(&a.name, a.version, &a.query.params, a.approval, a.rows))
            .collect()
    }
}

/// A default value stays here: the parameter only becomes optional.
fn announced(
    name: &str,
    version: u32,
    params: &[NamedParam],
    approval: Approval,
    rows: Rows,
) -> OutpostRead {
    let params = params.iter().cloned().map(|p| NamedParam {
        optional: p.optional || p.default.is_some(),
        default: None,
        ..p
    });
    OutpostRead {
        name: name.into(),
        version,
        params: params.collect(),
        approval: approval != Approval::None,
        rows_open: rows == Rows::Open,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/outpost/policy.example.yaml");

    fn refused(from: &str, to: &str) -> String {
        assert!(EXAMPLE.contains(from), "the example has no {from:?}");
        Policy::parse(&EXAMPLE.replace(from, to))
            .expect_err("a refused policy")
            .join("\n")
    }

    #[test]
    fn the_shipped_example_is_valid() {
        let p = Policy::parse(EXAMPLE).expect("the example");
        assert_eq!(p.actions[0].name, "licence-by-site");
        assert_eq!(p.actions[0].approval, Approval::None);
        let Target::Postgres(db) = &p.targets["main-db"] else {
            panic!("a database");
        };
        assert_eq!(db.tls, Tls::Verify);
        assert!(!db.allow_primary);
    }

    /// The AI and the flows get the rows of a read only where its line, or its kind, opens them.
    #[test]
    fn the_rows_of_a_read_follow_its_line_then_its_kind() {
        let p = Policy::parse(EXAMPLE).expect("the example");
        let by_name = |p: &Policy, n: &str| p.actions.iter().find(|a| a.name == n).unwrap().rows;
        // The example closes its SQL read by hand; a state is open, a log closed, by default.
        assert_eq!(by_name(&p, "licence-by-site"), Rows::Closed);
        assert_eq!(by_name(&p, "pods"), Rows::Open);
        assert_eq!(by_name(&p, "logs-before-restart"), Rows::Closed);
        let events = Request::K8sList {
            resource: Resource::Events,
        };
        assert_eq!(events.rows(), Rows::Closed);
        let open = EXAMPLE.replacen("    rows: closed\n", "    rows: open\n", 1);
        let reads = Policy::parse(&open).expect("valid").reads();
        assert!(reads[0].rows_open);
        let shut = EXAMPLE.replacen(
            "    resource: pods\n",
            "    resource: pods\n    rows: closed\n",
            1,
        );
        assert_eq!(
            by_name(&Policy::parse(&shut).expect("valid"), "pods"),
            Rows::Closed
        );
        assert!(refused("    rows: closed\n", "    rows: maybe\n").contains("maybe"));
    }

    /// The server learns names and parameters, nothing of where or how (D1334).
    #[test]
    fn the_announcement_tells_no_text_target_nor_default() {
        let with_default = EXAMPLE.replacen(
            "{ name: site_id, type: integer }",
            "{ name: site_id, type: integer, default: 4242 }",
            1,
        );
        let p = Policy::parse(&with_default).expect("valid");
        let reads = p.reads();
        assert_eq!(reads.len(), p.actions.len());
        assert!(reads.iter().all(OutpostRead::is_valid));
        assert_eq!(
            (reads[0].name.as_str(), reads[0].approval),
            ("licence-by-site", false)
        );
        assert!(reads[0].params[0].optional);
        let said = serde_json::to_string(&reads).expect("json");
        for word in [
            "4242",
            "SELECT",
            "main-db",
            "pnex_reader",
            "example.com",
            "/run/secrets",
            "app.svc",
        ] {
            assert!(!said.contains(word), "{word}");
        }
    }

    #[test]
    fn a_subscription_tells_its_columns_only() {
        let p = Policy::parse(EXAMPLE).expect("the example");
        let said = p.announced_subscriptions();
        assert_eq!(said[0].by, ["account"]);
        assert!(said.iter().all(OutpostSubscription::is_valid));
        let said = serde_json::to_string(&said).expect("json");
        for word in ["user.name", "auth-events", "kafka", "9093"] {
            assert!(!said.contains(word), "{word}");
        }
        assert!(refused("target: events", "target: api").contains("a kind that streams expected"));
        assert!(refused(
            "topic: auth-events",
            "topic: auth-events\n    subject: auth.>"
        )
        .contains("for a nats target only"));
        assert!(refused("target: events", "target: gone").contains("unknown target"));
        assert!(
            refused("topic: auth-events", "topic: auth-events\n    queue: true")
                .contains("for a target that is a queue only")
        );
        assert!(
            refused("topic: auth-events", "topic: auth-events\n    sql: x")
                .contains("unknown field `sql`")
        );
        assert!(refused("name: account,", "name: series,").contains("column names"));
        assert!(refused("max_entities: 5000", "max_entities: 5001").contains("more than"));
        assert!(
            refused("function: sum, field: network.bytes", "function: sum")
                .contains("measures.field")
        );
        assert!(refused("    username: pnex_stream\n", "").contains("go together"));
    }

    #[test]
    fn a_sqs_is_emptied_on_purpose() {
        let doc = |kind: &str, topic: &str, more: &str| {
            let (head, rest) = EXAMPLE.split_once("  events:\n    kind: kafka\n").unwrap();
            let (_, rest) = rest.split_once("  # The same with a NATS").unwrap();
            let target = format!(
                "  events:\n    kind: {kind}\n    region: eu-west-3\n    access_key_file: /run/a\n    \
                 secret_key_file: /run/s\n{more}"
            );
            let doc = format!("{head}{target}  # The same with a NATS{rest}");
            Policy::parse(&doc.replacen("topic: auth-events", topic, 1))
        };
        doc("kinesis", "topic: a", "").expect("a stream");
        doc("sqs", "topic: a\n    queue: true", "").expect("a queue");
        let said = |d: Result<Policy, Vec<String>>| d.unwrap_err().join(" ");
        assert!(said(doc("sqs", "topic: a", "")).contains("emptied"));
        let fifo = doc("sqs", "topic: a.fifo\n    queue: true", "");
        assert!(said(fifo).contains("FIFO"));
        let clear = doc("kinesis", "topic: a", "    endpoint: http://k\n");
        assert!(said(clear).contains("https:// expected"));
    }

    #[test]
    fn a_pubsub_stays_in_its_path() {
        let doc = |project: &str, topic: &str, step: u32| {
            let (head, rest) = EXAMPLE.split_once("  events:\n    kind: kafka\n").unwrap();
            let (_, rest) = rest.split_once("  # The same with a NATS").unwrap();
            let target = format!(
                "  events:\n    kind: pubsub\n    project: {project}\n    key_file: /run/k\n"
            );
            let doc = format!("{head}{target}  # The same with a NATS{rest}");
            let topic = format!("topic: {topic}\n    queue: true");
            let doc = doc.replacen("topic: auth-events", &topic, 1);
            let step = format!("step_secs: {step}\n");
            Policy::parse(&doc.replacen("step_secs: 60\n", &step, 1))
        };
        doc("acme-1", "logins", 290).expect("valid");
        let said = |d: Result<Policy, Vec<String>>| d.unwrap_err().join(" ");
        assert!(said(doc("a/b", "logins", 60)).contains("invalid name"));
        assert!(said(doc("acme", "../x", 60)).contains("name of a subscription"));
        assert!(said(doc("acme", "logins", 291)).contains("up to 295"));
    }

    #[test]
    fn the_lock_of_a_queue_is_said_and_holds_its_steps() {
        let doc = |server: &str, lock: u32| {
            let (head, rest) = EXAMPLE.split_once("  events:\n    kind: kafka\n").unwrap();
            let (_, rest) = rest.split_once("  # The same with a NATS").unwrap();
            let target = format!(
                "  events:\n    kind: amqp\n    servers: [{server}]\n    username: u\n    \
                 password_file: /run/p\n    lock_secs: {lock}\n"
            );
            let doc = format!("{head}{target}  # The same with a NATS{rest}");
            let topic = "topic: logins\n    queue: true";
            Policy::parse(&doc.replacen("topic: auth-events", topic, 1))
        };
        let azure = "acme.servicebus.windows.net:5671";
        doc("mq:5671", 0).expect("given again at once");
        doc(azure, 300).expect("a lock long enough");
        let said = |d: Result<Policy, Vec<String>>| d.unwrap_err().join(" ");
        assert!(said(doc(azure, 0)).contains("lock duration"));
        assert!(said(doc(azure, 60)).contains("up to 25 together"));
    }

    #[test]
    fn a_mqtt_starts_now() {
        let doc = |from: &str| {
            let (head, rest) = EXAMPLE.split_once("  events:\n    kind: kafka\n").unwrap();
            let (_, rest) = rest.split_once("  # The same with a NATS").unwrap();
            let target = "  events:\n    kind: mqtt\n    servers: [mqtt:8883]\n";
            let doc = format!("{head}{target}  # The same with a NATS{rest}");
            Policy::parse(&doc.replacen("from: now", from, 1))
        };
        doc("from: now").expect("valid");
        assert!(doc("from: beginning").unwrap_err()[0].contains("keeps nothing"));
    }

    #[test]
    fn a_queue_is_said_and_its_steps_are_short() {
        let rabbit = |server: &str, topic: &str, step: u32| {
            let (head, rest) = EXAMPLE.split_once("  events:\n    kind: kafka\n").unwrap();
            let (_, rest) = rest.split_once("  # The same with a NATS").unwrap();
            let target = format!(
                "  events:\n    kind: rabbitmq\n    servers: [{server}]\n    username: u\n    \
                 password_file: /run/secrets/r\n"
            );
            let doc = format!("{head}{target}  # The same with a NATS{rest}");
            let doc = doc.replacen("topic: auth-events", topic, 1);
            let step = format!("step_secs: {step}\n");
            Policy::parse(&doc.replacen("step_secs: 60\n", &step, 1))
        };
        let good = "rabbitmq-0:5671";
        let p = rabbit(good, "topic: auth-events", 600).expect("a stream");
        assert!(!p.subscriptions[0].queue);
        let p = rabbit(good, "topic: q\n    queue: true", 595).expect("a queue");
        assert!(p.subscriptions[0].queue);
        assert!(rabbit("rabbitmq-0", "topic: q", 60).unwrap_err()[0].contains("host:port"));
        let slow = rabbit(good, "topic: q\n    queue: true", 596).unwrap_err();
        assert!(slow[0].contains("up to 600"), "{slow:?}");
    }

    #[test]
    fn an_action_without_approval_wants_a_proposal() {
        let p = Policy::parse(&EXAMPLE.replace("    approval: none\n", "")).expect("valid");
        assert_eq!(p.actions[0].approval, Approval::Pnex);
    }

    #[test]
    fn a_doubtful_policy_is_refused() {
        assert!(Policy::parse("").is_err());
        assert!(Policy::parse("actions: [").is_err());
        refused("sql.select", "sql.write");
        refused("kind: postgres", "kind: shell");
        refused("max_rows: 20", "max_rows: 20\n    shell: true");
        assert!(refused("https://", "http://").contains("https only"));
        assert!(refused("target: main-db", "target: other").contains("unknown target"));
        assert!(refused("approval: none", "approval: mfa").contains("not supported"));
        assert!(refused("{{site_id}}", "{{other}}").contains("unknown_param:other"));
        assert!(refused("SELECT", "DELETE").contains("select_only"));
        assert!(refused("max_rows: 20", "max_rows: 100000").contains("max_rows"));
        assert!(refused("use: s3.list", "use: s3.stat").contains("unknown field `prefix`"));
        assert!(refused("tool: ffprobe", "tool: main-db").contains("kind tool"));
        assert!(refused("tool: ffprobe", "tool: \"{{file}}\"").contains("kind tool"));
        assert!(refused("use: s3.list", "use: s3.list\n    sql: SELECT 1")
            .contains("unknown field `sql`"));
        assert!(refused("target: backups", "target: cache").contains("kind of read"));
        assert!(refused("https://s3", "http://s3").contains("https:// expected"));
        assert!(refused("{{day}}", "{{other}}").contains("unknown_param:other"));
        assert!(refused("[INFO, memory]", "[FLUSHALL]").contains("not allowed"));
        assert!(refused("resource: pods", "resource: secrets").contains("unknown variant"));
        assert!(refused("[/usr/bin/sha256sum,", "[/bin/sh, -c,").contains("no shell"));
        assert!(refused("[/usr/bin/sha256sum,", "[sha256sum,").contains("full path"));
        assert!(refused("/etc/app/config.yaml", "\"{{app}}\"").contains("no parameter"));
        assert!(refused("namespace: app", "namespace: ../x").contains("invalid name"));
        assert!(refused("path: /health", "path: \"/health?x={{y}}\"").contains("without a query"));
        assert!(refused("http://api.app.svc:8080", "http://u:p@api/x").contains("scheme, host"));
        assert!(refused("path: config.yaml", "path: ../config.yaml").contains("inside"));
        let both = "username: pnex_reader\n    username_file: /run/secrets/db/username";
        assert!(refused("username: pnex_reader", both).contains("one of them"));
        assert!(refused("    username: pnex_reader\n", "").contains("one of them"));
        assert!(refused("sensitive: []", "sensitive: [email]").contains("sensitive"));
        assert!(refused("/opt/tools/rclone", "rclone").contains("full path"));
        assert!(refused("/opt/tools/rclone", "/bin/busybox").contains("no shell"));
        assert!(refused("x86_64: ", "x86_64: 0").contains("sha256"));
        assert!(refused("[lsjson,", "[\"{{day}}\",").contains("first word"));
        assert!(refused("memory_mb: 256", "memory_mb: 4096").contains("memory_mb"));
        let open = |p: &str| {
            refused(
                "memory_mb: 256",
                &format!("memory_mb: 256\n    read: [{p}]"),
            )
        };
        for closed in [
            "/",
            "/etc",
            "/run/secrets/db",
            "/proc",
            "/var/lib",
            "/var/lib/pnex-outpost",
        ] {
            assert!(open(closed).contains("not a folder of secrets"), "{closed}");
        }
        assert!(open("../x").contains("full paths"));
    }
}
