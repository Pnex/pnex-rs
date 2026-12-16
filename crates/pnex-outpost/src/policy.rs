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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum TargetKind {
    Postgres,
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    #[allow(dead_code)] // One kind so far: an unknown one refuses the file.
    kind: TargetKind,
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
    #[allow(dead_code)] // One kind so far: an unknown one refuses the file.
    r#use: ActionKind,
    name: String,
    version: u32,
    target: String,
    sql: String,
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
            if t.username.is_some() == t.username_file.is_some() {
                bad.push(format!(
                    "targets.{name}: username or username_file, one of them"
                ));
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
            if !doc.targets.contains_key(&a.target) {
                bad.push(format!("{at}: unknown target {}", a.target));
            }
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
                sql: a.sql,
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
        assert_eq!(p.targets["main-db"].tls, Tls::Verify);
        assert!(!p.targets["main-db"].allow_primary);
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
        let both = "username: pnex_reader\n    username_file: /run/secrets/db/username";
        assert!(refused("username: pnex_reader", both).contains("one of them"));
        assert!(refused("    username: pnex_reader\n", "").contains("one of them"));
        assert!(refused("sensitive: []", "sensitive: [email]").contains("sensitive"));
    }
}
