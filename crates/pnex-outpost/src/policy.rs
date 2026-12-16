//! The local policy (D1027): a YAML file the client reviews like code. It is read once at
//! start; nothing the server sends can change it. Any doubt refuses the whole file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use pnex_core::named_query::{NamedParam, NamedQuery};
use pnex_core::outposts::name_is_valid;
use serde::Deserialize;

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
    actions: Vec<ActionDoc>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
enum ActionKind {
    #[serde(rename = "sql.select")]
    SqlSelect,
    #[serde(rename = "s3.list")]
    S3List,
    #[serde(rename = "s3.stat")]
    S3Stat,
    #[serde(rename = "redis.inspect")]
    RedisInspect,
}

/// What an action reads. The words of `Redis` stay apart: a value never becomes a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read<T = String> {
    Sql(T),
    S3List(String),
    S3Stat(String),
    Redis(Vec<String>),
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionDoc {
    r#use: ActionKind,
    name: String,
    version: u32,
    target: String,
    // The text of the request: the one its kind wants, and no other.
    sql: Option<String>,
    prefix: Option<String>,
    key: Option<String>,
    command: Option<Vec<String>>,
    #[serde(default)]
    params: Vec<NamedParam>,
    /// Parameters masked in the journal.
    #[serde(default)]
    sensitive: BTreeSet<String>,
    timeout_secs: u64,
    max_rows: usize,
    #[serde(default)]
    approval: Approval,
}

/// A read the policy allows.
#[derive(Debug)]
pub struct Action {
    pub name: String,
    pub version: u32,
    pub target: String,
    pub read: Read,
    pub query: NamedQuery,
    /// SHA-256 of the text of the request.
    pub digest: String,
    pub sensitive: BTreeSet<String>,
    pub timeout_secs: u64,
    pub max_rows: usize,
    pub approval: Approval,
}

#[derive(Debug)]
pub struct Policy {
    pub environment: String,
    pub server: Server,
    pub limits: Limits,
    pub targets: BTreeMap<String, Target>,
    pub actions: Vec<Action>,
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
        if doc.actions.is_empty() {
            bad.push("actions: none allowed".into());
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
            let fits = match doc.targets.get(&a.target) {
                None => {
                    bad.push(format!("{at}: unknown target {}", a.target));
                    true
                }
                Some(Target::Postgres(_)) => a.r#use == ActionKind::SqlSelect,
                Some(Target::S3(_)) => matches!(a.r#use, ActionKind::S3List | ActionKind::S3Stat),
                Some(Target::Redis(_)) => a.r#use == ActionKind::RedisInspect,
            };
            if !fits {
                bad.push(format!("{at}: this target does not take this kind of read"));
            }
            let (read, text) = match (a.r#use, a.sql, a.prefix, a.key, a.command) {
                (ActionKind::SqlSelect, Some(t), None, None, None) => (Read::Sql(t.clone()), t),
                (ActionKind::S3List, None, Some(t), None, None) => (Read::S3List(t.clone()), t),
                (ActionKind::S3Stat, None, None, Some(t), None) => (Read::S3Stat(t.clone()), t),
                (ActionKind::RedisInspect, None, None, None, Some(words)) => {
                    if !crate::redis::inspects(&words) {
                        bad.push(format!("{at}: command not allowed"));
                    }
                    let text = words.join(" ");
                    (Read::Redis(words), text)
                }
                _ => {
                    bad.push(format!(
                        "{at}: one request: sql, prefix, key or command, as its kind wants"
                    ));
                    continue;
                }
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
                // SQL must be one SELECT; another text only has its parameters checked.
                connector: match read {
                    Read::Sql(_) => String::new(),
                    _ => a.target.clone(),
                },
                sql: text,
                ..Default::default()
            };
            bad.extend(
                query
                    .saved_violations()
                    .into_iter()
                    .map(|v| format!("{at}: {v}")),
            );
            actions.push(Action {
                digest: crate::sha256(query.sql.as_bytes()),
                name: a.name,
                version: a.version,
                target: a.target,
                read,
                query,
                sensitive: a.sensitive,
                timeout_secs: a.timeout_secs,
                max_rows: a.max_rows,
                approval: a.approval,
            });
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
            digest: crate::sha256(yaml.as_bytes()),
        })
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
        assert!(refused("use: s3.list", "use: s3.stat").contains("one request"));
        assert!(refused("use: s3.list", "use: s3.list\n    sql: SELECT 1").contains("one request"));
        assert!(refused("target: backups", "target: cache").contains("kind of read"));
        assert!(refused("https://s3", "http://s3").contains("https:// expected"));
        assert!(refused("{{day}}", "{{other}}").contains("unknown_param:other"));
        assert!(refused("[INFO, memory]", "[FLUSHALL]").contains("not allowed"));
        let both = "username: pnex_reader\n    username_file: /run/secrets/db/username";
        assert!(refused("username: pnex_reader", both).contains("one of them"));
        assert!(refused("    username: pnex_reader\n", "").contains("one of them"));
        assert!(refused("sensitive: []", "sensitive: [email]").contains("sensitive"));
    }
}
