//! Connectors (pipelines.md D352): saved access to an outside database, the
//! password in the vault. Only the server uses one: neither the worker nor the flow
//! runtime ever sees a connector or its secret. DTOs and checks, wasm-safe.

use serde::{Deserialize, Serialize};

use crate::SecretFieldInput;

pub mod git;
pub mod mongo;
pub mod rest;
pub mod search;

pub const NAME_MAX: usize = 100;
pub const HOST_MAX: usize = 253;
pub const FIELD_MAX: usize = 255;
pub const QUERY_MAX_BYTES: usize = 64 * 1024;
/// Hosts on private addresses one org may reach.
pub const ALLOWED_HOSTS_MAX: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ConnectorKind {
    #[default]
    Postgres,
    /// An HTTP API read with GET (connectors.md D793).
    Rest,
    /// Calls an outside system sends, signed, kept until an import reads them (D795).
    Webhook,
    /// A MySQL or MariaDB database, under TLS only (D792).
    Mysql,
    /// A Microsoft SQL Server database, under TLS only (D1631).
    Sqlserver,
    /// A ClickHouse server, by its HTTP interface (D1632).
    Clickhouse,
    /// A Trino coordinator, by its HTTP interface (D1634).
    Trino,
    /// A MongoDB database, read by aggregation pipelines (D1633).
    Mongodb,
    /// An Elasticsearch or OpenSearch cluster, read by JSON searches (D1635).
    Elasticsearch,
    /// A git server read over HTTP (code-map.md D1368).
    Git,
    /// A bucket of the org's own S3 storage (catalog.md D1199, governance.md D1581).
    S3,
    /// A syslog server: RFC 5424 lines over TCP, under TLS (governance.md D1580).
    Syslog,
}

impl ConnectorKind {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Rest => "rest",
            Self::Webhook => "webhook",
            Self::Mysql => "mysql",
            Self::Sqlserver => "sqlserver",
            Self::Clickhouse => "clickhouse",
            Self::Trino => "trino",
            Self::Mongodb => "mongodb",
            Self::Elasticsearch => "elasticsearch",
            Self::Git => "git",
            Self::S3 => "s3",
            Self::Syslog => "syslog",
        }
    }

    /// A database that answers SQL.
    pub fn is_sql(self) -> bool {
        matches!(
            self,
            Self::Postgres | Self::Mysql | Self::Sqlserver | Self::Clickhouse | Self::Trino
        )
    }

    /// A database, with its name and its account.
    pub fn is_database(self) -> bool {
        self.is_sql() || self == Self::Mongodb
    }

    /// TLS is not a choice: without it the password can be read on the way.
    pub fn needs_tls(self) -> bool {
        matches!(self, Self::Mysql | Self::Sqlserver)
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "postgres" => Some(Self::Postgres),
            "rest" => Some(Self::Rest),
            "webhook" => Some(Self::Webhook),
            "mysql" => Some(Self::Mysql),
            "sqlserver" => Some(Self::Sqlserver),
            "clickhouse" => Some(Self::Clickhouse),
            "trino" => Some(Self::Trino),
            "mongodb" => Some(Self::Mongodb),
            "elasticsearch" => Some(Self::Elasticsearch),
            "git" => Some(Self::Git),
            "s3" => Some(Self::S3),
            "syslog" => Some(Self::Syslog),
            _ => None,
        }
    }
}

/// How a REST connector authenticates. Every secret value is the connector's one
/// vault secret: the token, the header value, the password or the client secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RestAuth {
    #[default]
    None,
    Bearer,
    /// The secret in the header named `header_name`.
    Header,
    /// `username` and the secret.
    Basic,
    /// `username` is the client id, the secret the client secret.
    Oauth2ClientCredentials,
}

/// What a REST connector adds to host, port and TLS.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RestSettings {
    /// Path every request starts from (`/api/v2`).
    #[serde(default = "root")]
    pub base_path: String,
    #[serde(default)]
    pub auth: RestAuth,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header_name: String,
    /// Text sent before the secret in `header_name` (`Token `), so a person pastes the
    /// key alone (D1568).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header_prefix: String,
    /// OAuth2 token endpoint, absolute.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    /// Fixed headers sent on every call (`X-Odoo-Database`), never a secret: the
    /// secret goes through `auth` and stays in the vault.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub headers: std::collections::BTreeMap<String, String>,
    /// How this service pages, for the named queries that declare no paging
    /// (connectors.md D1234). No parameter here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paging: Option<crate::named_query::QueryPaging>,
}

/// Most fixed headers of a REST connector.
pub const REST_HEADERS_MAX: usize = 10;

/// Headers a fixed value may not set: credentials go through `auth`, the rest is the
/// client's.
fn header_reserved(name: &str) -> bool {
    [
        "authorization",
        "cookie",
        "host",
        "content-length",
        "proxy-authorization",
    ]
    .contains(&name.to_ascii_lowercase().as_str())
}

/// Names and values a fixed header may carry.
pub(crate) fn fixed_headers_ok(headers: &std::collections::BTreeMap<String, String>) -> bool {
    headers.len() <= REST_HEADERS_MAX
        && headers.iter().all(|(k, v)| {
            header_name_ok(k)
                && !header_reserved(k)
                && v.len() <= FIELD_MAX
                && v.chars().all(|c| c == ' ' || c.is_ascii_graphic())
        })
}

fn root() -> String {
    "/".into()
}

/// How the sender of a webhook signs its calls (connectors.md D795): HMAC-SHA256 of
/// the body, or of `<timestamp>.<body>` when a timestamp header is named, with the
/// connector's secret, hex encoded after `signature_prefix`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WebhookSettings {
    #[serde(default = "signature_header")]
    pub signature_header: String,
    #[serde(default = "signature_prefix")]
    pub signature_prefix: String,
    /// Header holding the Unix time of the call; empty = no replay window.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub timestamp_header: String,
    /// Adds the events up on receipt and drops the bodies; absent = the calls are kept
    /// until a pipeline reads them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<WebhookSeries>,
}

/// The series a webhook makes of its events (live-monitoring.md D1393).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WebhookSeries {
    /// Start of the name of each metric: `<name>_<measure>`.
    pub name: String,
    /// The `environment` label of the metrics.
    pub environment: String,
    /// Name of the Table that receives the rows.
    pub table: String,
    /// Seconds a late event is waited for after its step.
    #[serde(default)]
    pub grace_secs: u32,
    pub spec: pnex_aggregate::Spec,
    /// The rules on the same events (detection-rules.md D1453); absent, none runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detection: Option<crate::detection::StreamDetection>,
}

/// Longest wait for late events.
pub const GRACE_MAX_SECS: u32 = 3600;

impl WebhookSeries {
    /// The columns it gives, as an outpost announces them.
    pub fn subscription(&self) -> crate::outposts::OutpostSubscription {
        crate::outposts::OutpostSubscription {
            name: self.name.clone(),
            by: self.spec.by.iter().map(|p| p.name.clone()).collect(),
            measures: self.spec.measures.iter().map(|m| m.name.clone()).collect(),
            step_secs: self.spec.step_secs,
            max_entities: u32::try_from(self.spec.max_entities).unwrap_or(u32::MAX),
            detections: self.detection.is_some(),
        }
    }

    fn violation(&self) -> Option<(&'static str, String)> {
        use crate::outposts::name_is_valid;
        let invalid = |field| Some((field, "invalid".to_string()));
        if !name_is_valid(&self.name) {
            return invalid("webhook.series.name");
        }
        if !name_is_valid(&self.environment) {
            return invalid("webhook.series.environment");
        }
        if self.table.trim().is_empty() {
            return Some(("webhook.series.table", "required".into()));
        }
        if self.grace_secs > GRACE_MAX_SECS {
            return Some(("webhook.series.grace_secs", format!("max:{GRACE_MAX_SECS}")));
        }
        if self.spec.violation().is_some() || !self.subscription().is_valid() {
            return invalid("webhook.series.spec");
        }
        if let Some(d) = &self.detection {
            if d.table.trim().is_empty() {
                return Some(("webhook.series.detection.table", "required".into()));
            }
            if d.source.violation().is_some() {
                return invalid("webhook.series.detection.source");
            }
            if d.cases.violation(&self.subscription().by).is_some() {
                return invalid("webhook.series.detection.cases");
            }
        }
        None
    }
}

/// How the series of a webhook go, set by the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SeriesState {
    /// End of the last step kept.
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub kept_until: Option<String>,
    /// Machine code of what stops them, until a step passes.
    pub error: Option<String>,
    /// Fields the detection rules read that no event carried.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unseen_fields: Vec<String>,
}

impl Default for WebhookSettings {
    fn default() -> Self {
        Self {
            signature_header: signature_header(),
            signature_prefix: signature_prefix(),
            timestamp_header: String::new(),
            series: None,
        }
    }
}

fn signature_header() -> String {
    "X-Signature".into()
}

fn signature_prefix() -> String {
    "sha256=".into()
}

/// Seconds a signed timestamp stays valid either way.
pub const WEBHOOK_SKEW_SECS: i64 = 300;
/// Bytes of one webhook call.
pub const WEBHOOK_BODY_MAX: usize = 1024 * 1024;

fn header_name_ok(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 100
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
}

impl WebhookSettings {
    fn violation(&self) -> Option<(&'static str, String)> {
        if !header_name_ok(&self.signature_header) {
            return Some(("webhook.signature_header", "invalid".into()));
        }
        if !self.timestamp_header.is_empty() && !header_name_ok(&self.timestamp_header) {
            return Some(("webhook.timestamp_header", "invalid".into()));
        }
        if self.signature_prefix.len() > 20
            || !self.signature_prefix.chars().all(|c| c.is_ascii_graphic())
        {
            return Some(("webhook.signature_prefix", "invalid".into()));
        }
        self.series.as_ref().and_then(WebhookSeries::violation)
    }

    /// The bytes the sender signed.
    pub fn signed_payload(&self, timestamp: Option<&str>, body: &[u8]) -> Vec<u8> {
        match timestamp {
            Some(t) if !self.timestamp_header.is_empty() => {
                let mut out = Vec::with_capacity(t.len() + 1 + body.len());
                out.extend_from_slice(t.as_bytes());
                out.push(b'.');
                out.extend_from_slice(body);
                out
            }
            _ => body.to_vec(),
        }
    }

    /// The signature bytes of a header value, without the prefix; `None` if malformed.
    pub fn signature(&self, header: &str) -> Option<Vec<u8>> {
        let hex = header.trim().strip_prefix(self.signature_prefix.as_str())?;
        if hex.len() % 2 != 0 || hex.len() > 256 {
            return None;
        }
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
            .collect()
    }
}

/// Whether a signed Unix timestamp is within [`WEBHOOK_SKEW_SECS`] of `now`.
pub fn webhook_fresh(timestamp: &str, now: i64) -> bool {
    timestamp
        .trim()
        .parse::<i64>()
        .is_ok_and(|t| (now - t).abs() <= WEBHOOK_SKEW_SECS)
}

/// A secret PneX generated, shown once.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectorSecret {
    pub secret: String,
}

/// A path piece: no scheme, query, fragment or whitespace to smuggle.
pub(crate) fn clean_path(p: &str) -> bool {
    p.starts_with('/')
        && p.len() <= 2048
        && !p.contains("//")
        && !p
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '?' | '#' | '\\' | '@'))
}

impl RestSettings {
    fn violation(&self, username: &str) -> Option<(&'static str, String)> {
        let invalid = |field| Some((field, "invalid".to_string()));
        let required = |field| Some((field, "required".to_string()));
        // Empty means the root.
        if !self.base_path.is_empty() && !clean_path(&self.base_path) {
            return invalid("rest.base_path");
        }
        if self.headers.len() > REST_HEADERS_MAX {
            return Some(("rest.headers", format!("max_items:{REST_HEADERS_MAX}")));
        }
        if !fixed_headers_ok(&self.headers) {
            return invalid("rest.headers");
        }
        if self.paging.as_ref().is_some_and(|p| p.check().is_some()) {
            return invalid("rest.paging");
        }
        // A prefix is text before a secret, never a line break that would add a header.
        let prefix_ok = self.header_prefix.len() <= 32
            && self
                .header_prefix
                .chars()
                .all(|c| c == ' ' || c.is_ascii_graphic());
        match self.auth {
            _ if !prefix_ok => invalid("rest.header_prefix"),
            RestAuth::Header if self.header_name.trim().is_empty() => required("rest.header_name"),
            RestAuth::Header if !header_name_ok(&self.header_name) => invalid("rest.header_name"),
            RestAuth::Basic | RestAuth::Oauth2ClientCredentials if username.trim().is_empty() => {
                required("username")
            }
            RestAuth::Oauth2ClientCredentials if self.token_url.trim().is_empty() => {
                required("rest.token_url")
            }
            RestAuth::Oauth2ClientCredentials
                if !self.token_url.starts_with("https://") || self.token_url.len() > 2048 =>
            {
                invalid("rest.token_url")
            }
            _ if self.scope.len() > FIELD_MAX => {
                Some(("rest.scope", format!("max_length:{FIELD_MAX}")))
            }
            _ => None,
        }
    }
}

/// Settings of an `s3` connector. Its bucket is `database`, its access key id is
/// `username`, and its secret key is the connector's vault secret.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct S3Settings {
    /// The region the signature names; `us-east-1` for most self-hosted servers.
    pub region: String,
}

impl S3Settings {
    fn violation(&self) -> Option<(&'static str, String)> {
        let ok = !self.region.is_empty()
            && self.region.len() <= 64
            && self
                .region
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        (!ok).then(|| ("region", "invalid".to_string()))
    }
}

/// An S3 bucket name: 3 to 63 lowercase letters, digits, dots and dashes.
fn bucket_ok(b: &str) -> bool {
    (3..=63).contains(&b.len())
        && b.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-'))
        && !b.starts_with(['.', '-'])
        && !b.ends_with(['.', '-'])
}

/// A connector as read: never its password (R4, R16).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Connector {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub name: String,
    pub kind: ConnectorKind,
    pub host: String,
    pub port: i32,
    pub database: String,
    pub username: String,
    /// Whether the connection requires TLS.
    pub tls: bool,
    /// Settings of a `rest` connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<RestSettings>,
    /// Settings of a `webhook` connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<WebhookSettings>,
    /// Settings of an `s3` connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3: Option<S3Settings>,
    /// For a `webhook` connector that adds its events up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_state: Option<SeriesState>,
    /// Whether a password is set.
    pub has_password: bool,
    /// Vault reference of the password, never its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<crate::SecretFieldView>,
    /// The collection of named requests it serves (D1292): the id of one of the org's,
    /// or the key of a pack; empty = none.
    #[serde(default)]
    pub collection: String,
    pub version: i32,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

/// A connector as written. An absent `password` keeps the current one.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectorInput {
    pub name: String,
    #[serde(default)]
    pub kind: ConnectorKind,
    /// Empty for a webhook.
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: i32,
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub username: String,
    #[serde(default = "default_tls")]
    pub tls: bool,
    /// Required for a `rest` connector, ignored otherwise.
    #[serde(default)]
    pub rest: Option<RestSettings>,
    /// For a `webhook` connector; absent = the defaults.
    #[serde(default)]
    pub webhook: Option<WebhookSettings>,
    /// Required for an `s3` connector, ignored otherwise.
    #[serde(default)]
    pub s3: Option<S3Settings>,
    #[serde(default)]
    pub password: Option<SecretFieldInput>,
    /// The collection of named requests it serves (D1292); empty = none.
    #[serde(default)]
    pub collection: String,
    /// The version read, on an update.
    #[serde(default)]
    pub expected_version: Option<i32>,
}

fn default_tls() -> bool {
    true
}

/// A connector a pack ships (connectors.md D1232), created at install when the org has
/// none of that name. It has no field for a secret, and an unknown field is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PackConnector {
    pub name: String,
    #[serde(default)]
    pub kind: ConnectorKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(default)]
    pub port: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub database: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default = "default_tls")]
    pub tls: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<RestSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<WebhookSettings>,
}

impl From<PackConnector> for ConnectorInput {
    fn from(c: PackConnector) -> Self {
        Self {
            name: c.name,
            kind: c.kind,
            host: c.host,
            port: c.port,
            database: c.database,
            username: c.username,
            tls: c.tls,
            rest: c.rest,
            webhook: c.webhook,
            s3: None,
            password: None,
            collection: String::new(),
            expected_version: None,
        }
    }
}

impl ConnectorInput {
    /// `(field, token)` of what is wrong.
    pub fn violation(&self) -> Option<(&'static str, String)> {
        let long = |field, s: &str, max: usize| {
            (s.chars().count() > max).then(|| (field, format!("max_length:{max}")))
        };
        let required =
            |field, s: &str| s.trim().is_empty().then(|| (field, "required".to_string()));
        let named = required("name", &self.name).or_else(|| long("name", &self.name, NAME_MAX));
        // A webhook is called, it calls nothing: no host, port or user.
        if self.kind == ConnectorKind::Webhook {
            return named.or_else(|| self.webhook.clone().unwrap_or_default().violation());
        }
        named
            .or_else(|| required("host", &self.host))
            .or_else(|| long("host", &self.host, HOST_MAX))
            .or_else(|| {
                // A host only: no scheme, path, credentials or port to smuggle.
                let ok = self
                    .host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_'));
                (!ok).then(|| ("host", "invalid".to_string()))
            })
            .or_else(|| {
                (!(1..=65535).contains(&self.port)).then(|| ("port", "invalid".to_string()))
            })
            .or_else(|| long("database", &self.database, FIELD_MAX))
            .or_else(|| long("username", &self.username, FIELD_MAX))
            .or_else(|| match self.kind {
                ConnectorKind::Postgres
                | ConnectorKind::Clickhouse
                | ConnectorKind::Trino
                | ConnectorKind::Mongodb => required("database", &self.database)
                    .or_else(|| required("username", &self.username)),
                // Without TLS, sqlx encrypts the password with RSA (D792), and SQL
                // Server gets it in a form anyone can read.
                ConnectorKind::Mysql | ConnectorKind::Sqlserver => {
                    required("database", &self.database)
                        .or_else(|| required("username", &self.username))
                        .or_else(|| (!self.tls).then(|| ("tls", "required".to_string())))
                }
                ConnectorKind::Rest => match &self.rest {
                    None => Some(("rest", "required".to_string())),
                    Some(r) => r.violation(&self.username),
                },
                // The bucket in `database`, the access key id in `username`.
                ConnectorKind::S3 => required("database", &self.database)
                    .or_else(|| {
                        (!bucket_ok(&self.database)).then(|| ("database", "invalid".to_string()))
                    })
                    .or_else(|| required("username", &self.username))
                    .or_else(|| match &self.s3 {
                        None => Some(("s3", "required".to_string())),
                        Some(s) => s.violation(),
                    }),
                // Public repositories need no user, nor does an API key.
                ConnectorKind::Git
                | ConnectorKind::Elasticsearch
                | ConnectorKind::Webhook
                | ConnectorKind::Syslog => None,
            })
    }
}

/// Outcome of a connection test: no data, and no text from the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectorTest {
    pub ok: bool,
    /// Machine code of the failure.
    pub code: Option<String>,
}

/// Hosts on private addresses an org may reach, set by the platform admin (Q-P2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectorHosts {
    pub hosts: Vec<String>,
}

/// The rule for a connection: private addresses stay refused unless the platform
/// admin listed the host, and what no policy may reach (loopback, cloud metadata)
/// stays refused even then.
pub fn egress_policy(
    listed: bool,
    process: crate::egress::EgressPolicy,
) -> crate::egress::EgressPolicy {
    use crate::egress::EgressPolicy::{Lan, Open, Public};
    match (process, listed) {
        (Open, _) => Open,
        (_, true) => Lan,
        (_, false) => Public,
    }
}

/// Placeholder of the cursor in a SQL query, replaced by a literal the source quotes.
pub const CURSOR_PLACEHOLDER: &str = "{{cursor}}";

/// An incremental read (connectors.md D794).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CursorSpec {
    /// SQL: a column of the result. REST: a JSON pointer inside a record.
    pub column: String,
    /// REST: the query parameter that receives the last value.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub param: String,
    /// The value of a full read. Required for SQL; for REST, empty sends no parameter.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub start: String,
    /// Read everything again after this many incremental reads; absent = never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_every: Option<u32>,
}

impl CursorSpec {
    pub fn check(&self, sql: bool, query: &str) -> Option<&'static str> {
        if self.column.trim().is_empty() || self.column.len() > 200 {
            return Some("a cursor needs a column, 200 characters at most");
        }
        if self.start.len() > 200 || self.param.len() > 100 {
            return Some("the cursor start is 200 characters at most, its parameter 100");
        }
        if self.full_every == Some(0) {
            return Some("full_every must be positive");
        }
        if sql && (!query.contains(CURSOR_PLACEHOLDER) || self.start.is_empty()) {
            return Some("a SQL cursor needs {{cursor}} in the query and a start value");
        }
        if !sql && (!self.column.starts_with('/') || self.param.trim().is_empty()) {
            return Some("a REST cursor needs a JSON pointer and a parameter");
        }
        None
    }

    /// Whether this run reads everything: no value yet, or `full_every` reached.
    pub fn full(&self, stored: Option<&str>, runs_since_full: u32) -> bool {
        stored.is_none_or(str::is_empty) || self.full_every.is_some_and(|n| runs_since_full >= n)
    }
}

/// Whether cursor value `a` comes after `b`: as numbers when both are, as text
/// otherwise (ISO 8601 dates of one format sort as text).
pub fn cursor_after(a: &str, b: &str) -> bool {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => x > y,
        _ => a > b,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cursor_reads_past_the_last_value() {
        let sql = CursorSpec {
            column: "updated_at".into(),
            start: "1970-01-01".into(),
            ..Default::default()
        };
        assert!(sql
            .check(true, "SELECT 1 WHERE updated_at > {{cursor}}")
            .is_none());
        assert!(sql.check(true, "SELECT 1").is_some());
        let no_start = CursorSpec {
            start: String::new(),
            ..sql.clone()
        };
        assert!(no_start.check(true, "x {{cursor}}").is_some());
        let rest = CursorSpec {
            column: "/updated".into(),
            param: "since".into(),
            ..Default::default()
        };
        assert!(rest.check(false, "").is_none());
        assert!(CursorSpec {
            param: String::new(),
            ..rest.clone()
        }
        .check(false, "")
        .is_some());
        assert!(sql.full(None, 0) && sql.full(Some(""), 0) && !sql.full(Some("5"), 9));
        let every = CursorSpec {
            full_every: Some(3),
            ..sql
        };
        assert!(!every.full(Some("5"), 2) && every.full(Some("5"), 3));
        assert!(cursor_after("10", "9") && !cursor_after("9", "10"));
        assert!(cursor_after("2026-11-08T00:00:00Z", "2026-11-07T23:59:59Z"));
        assert!(!cursor_after("5", "5"));
    }

    use super::*;
    use crate::egress::EgressPolicy::{Lan, Open, Public};

    fn input() -> ConnectorInput {
        ConnectorInput {
            name: "erp".into(),
            kind: ConnectorKind::Postgres,
            host: "db.example.org".into(),
            port: 5432,
            database: "erp".into(),
            username: "reader".into(),
            tls: true,
            rest: None,
            webhook: None,
            s3: None,
            password: None,
            collection: String::new(),
            expected_version: None,
        }
    }

    #[test]
    fn an_s3_connector_names_a_bucket_a_key_and_a_region() {
        let s3 = |bucket: &str, user: &str, region: Option<&str>| {
            ConnectorInput {
                kind: ConnectorKind::S3,
                port: 443,
                database: bucket.into(),
                username: user.into(),
                s3: region.map(|r| S3Settings { region: r.into() }),
                ..input()
            }
            .violation()
            .map(|(f, _)| f)
        };
        assert_eq!(s3("audit-logs", "AKIA1", Some("eu-west-3")), None);
        for bad in ["Audit", "ab", "-a-b", "a_b", "a/b"] {
            assert_eq!(
                s3(bad, "AKIA1", Some("eu-west-3")),
                Some("database"),
                "{bad}"
            );
        }
        assert_eq!(s3("audit-logs", "", Some("eu-west-3")), Some("username"));
        assert_eq!(s3("audit-logs", "AKIA1", None), Some("s3"));
        assert_eq!(s3("audit-logs", "AKIA1", Some("eu west")), Some("region"));
    }

    #[test]
    fn a_rest_connector_names_a_path_and_its_auth() {
        let rest = |r: RestSettings| ConnectorInput {
            kind: ConnectorKind::Rest,
            database: String::new(),
            username: String::new(),
            port: 443,
            rest: Some(r),
            ..input()
        };
        assert!(rest(RestSettings::default()).violation().is_none());
        let none = ConnectorInput {
            rest: None,
            ..rest(RestSettings::default())
        };
        assert_eq!(none.violation().unwrap().0, "rest");
        for bad in ["api", "/a?x=1", "/a#f", "//evil.org/x", "/a b", "/u@h"] {
            let c = rest(RestSettings {
                base_path: bad.into(),
                ..Default::default()
            });
            assert_eq!(c.violation().unwrap().0, "rest.base_path", "{bad}");
        }
        let header = rest(RestSettings {
            auth: RestAuth::Header,
            header_name: "X-Api-Key\r\nHost".into(),
            ..Default::default()
        });
        assert_eq!(header.violation().unwrap().0, "rest.header_name");
        let prefix = rest(RestSettings {
            auth: RestAuth::Header,
            header_name: "Authorization".into(),
            header_prefix: "Token\r\nHost: x".into(),
            ..Default::default()
        });
        assert_eq!(prefix.violation().unwrap().0, "rest.header_prefix");
        let basic = rest(RestSettings {
            auth: RestAuth::Basic,
            ..Default::default()
        });
        assert_eq!(basic.violation().unwrap().0, "username");
        let oauth = ConnectorInput {
            username: "client".into(),
            ..rest(RestSettings {
                auth: RestAuth::Oauth2ClientCredentials,
                token_url: "http://idp.example.org/token".into(),
                ..Default::default()
            })
        };
        assert_eq!(oauth.violation().unwrap().0, "rest.token_url");
        // Fixed headers: never credentials, never a line break to smuggle another one.
        for (k, v) in [
            ("Authorization", "Bearer x"),
            ("X-Db", "a\r\nHost: e"),
            ("X Db", "a"),
        ] {
            let c = rest(RestSettings {
                headers: [(k.to_string(), v.to_string())].into(),
                ..Default::default()
            });
            assert_eq!(c.violation().unwrap().0, "rest.headers", "{k}");
        }
        let ok = rest(RestSettings {
            headers: [("X-Odoo-Database".to_string(), "acme".to_string())].into(),
            ..Default::default()
        });
        assert!(ok.violation().is_none());
    }

    #[test]
    fn a_connector_names_a_host_nothing_else() {
        assert!(input().violation().is_none());
        for bad in [
            "postgres://u:p@db/x",
            "db/x",
            "u@db",
            "db example",
            "db;x",
            "db?sslmode=disable",
        ] {
            let c = ConnectorInput {
                host: bad.into(),
                ..input()
            };
            assert_eq!(c.violation().unwrap().0, "host", "{bad}");
        }
        let c = ConnectorInput { port: 0, ..input() };
        assert_eq!(c.violation().unwrap().0, "port");
        let c = ConnectorInput {
            name: " ".into(),
            ..input()
        };
        assert_eq!(c.violation().unwrap(), ("name", "required".to_string()));
    }

    #[test]
    fn a_private_address_needs_the_list() {
        assert_eq!(egress_policy(false, Lan), Public);
        assert_eq!(egress_policy(true, Lan), Lan);
        assert_eq!(egress_policy(true, Public), Lan);
        assert_eq!(egress_policy(false, Public), Public);
        assert_eq!(egress_policy(false, Open), Open);
    }

    #[test]
    fn a_webhook_checks_its_signature_headers() {
        let hook = ConnectorInput {
            kind: ConnectorKind::Webhook,
            host: String::new(),
            port: 0,
            database: String::new(),
            username: String::new(),
            ..input()
        };
        assert!(hook.violation().is_none());
        let bad = ConnectorInput {
            webhook: Some(WebhookSettings {
                signature_header: "X-Sig\r\nHost".into(),
                ..Default::default()
            }),
            ..hook.clone()
        };
        assert_eq!(bad.violation().unwrap().0, "webhook.signature_header");

        let w = WebhookSettings::default();
        assert_eq!(w.signature("sha256=0aff"), Some(vec![0x0a, 0xff]));
        assert_eq!(w.signature("0aff"), None);
        assert_eq!(w.signature("sha256=0af"), None);
        assert_eq!(w.signature("sha256=zz"), None);
        assert_eq!(w.signed_payload(Some("17"), b"{}"), b"{}");
        let ts = WebhookSettings {
            timestamp_header: "X-Timestamp".into(),
            series: None,
            ..w
        };
        assert_eq!(ts.signed_payload(Some("17"), b"{}"), b"17.{}");
        assert!(webhook_fresh("1000", 1200) && !webhook_fresh("1000", 1400));
        assert!(!webhook_fresh("soon", 1000));
    }

    #[test]
    fn a_mysql_connector_requires_tls() {
        let my = ConnectorInput {
            kind: ConnectorKind::Mysql,
            port: 3306,
            ..input()
        };
        assert!(my.violation().is_none());
        let clear = ConnectorInput { tls: false, ..my };
        assert_eq!(clear.violation().unwrap(), ("tls", "required".to_string()));
    }
}
