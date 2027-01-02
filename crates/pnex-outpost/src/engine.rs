//! Decides and plays one action at a time. Every demand gets its line in the journal
//! before anything else, refusals included; without that line nothing runs (D1325).

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use chrono::{DateTime, Duration, Utc};
use pnex_core::named_query::external::{BoundSql, Dialect};
use pnex_core::outposts::{OutpostAction, OutpostOutcome, OutpostResult, OutpostThing};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::audit::Audit;
use crate::policy::{Action, Approval, Policy, Request, Target};
use crate::sql::{self, Rows};
use crate::{files, http, identity, k8s, net, probe, redis, s3, tool};

/// An action that lives longer is refused, so the numbers to remember stay few.
fn life_max() -> Duration {
    Duration::hours(1)
}

/// A request with its values, checked.
#[derive(Debug)]
enum Call {
    Sql(BoundSql),
    Words(Request),
}

/// How much was used since the window opened.
#[derive(Default, Serialize, Deserialize)]
struct Window {
    opened: Option<DateTime<Utc>>,
    used: u64,
}

impl Window {
    fn used(&mut self, length: Duration, now: DateTime<Utc>) -> u64 {
        if self.opened.is_none_or(|o| now - o >= length) {
            self.opened = Some(now);
            self.used = 0;
        }
        self.used
    }
}

/// What a restart must not forget: a server able to crash the outpost would otherwise get
/// its limits back each time.
#[derive(Default, Serialize, Deserialize)]
struct Usage {
    /// Numbers already taken, until they expire.
    seen: HashMap<String, DateTime<Utc>>,
    hour: Window,
    day: Window,
}

pub struct Engine<W> {
    policy: Policy,
    audit: Audit<W>,
    usage: Usage,
    usage_file: PathBuf,
}

impl<W: Write> Engine<W> {
    /// The usage is kept next to the identity. One that cannot be read stops the start: the
    /// limits are never guessed.
    pub fn new(policy: Policy, audit: Audit<W>) -> Result<Self, String> {
        let usage_file = policy.server.identity_file.with_file_name("usage.json");
        let usage = match std::fs::read(&usage_file) {
            Ok(text) => serde_json::from_slice(&text).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Usage::default()),
            Err(e) => Err(e.to_string()),
        }
        .map_err(|e| format!("{}: {e}", usage_file.display()))?;
        Ok(Self {
            policy,
            audit,
            usage,
            usage_file,
        })
    }

    fn keep_usage(&self) -> Result<(), &'static str> {
        let text = serde_json::to_string(&self.usage).map_err(|_| "usage_not_kept")?;
        identity::save(&self.usage_file, &text).map_err(|e| {
            tracing::error!("{e}");
            "usage_not_kept"
        })
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn audit(&self) -> &Audit<W> {
        &self.audit
    }

    /// The place of the action in the policy and its bound request, or why it is refused.
    fn check(
        &mut self,
        a: &OutpostAction,
        now: DateTime<Utc>,
    ) -> Result<(usize, Call), &'static str> {
        uuid::Uuid::parse_str(&a.id).map_err(|_| "id_invalid")?;
        if a.environment != self.policy.environment {
            return Err("wrong_environment");
        }
        let expires = DateTime::parse_from_rfc3339(&a.expires_at)
            .map_err(|_| "expiry_invalid")?
            .with_timezone(&Utc);
        if expires <= now {
            return Err("expired");
        }
        if expires > now + life_max() {
            return Err("expiry_too_far");
        }
        self.usage.seen.retain(|_, until| *until > now);
        if self.usage.seen.insert(a.id.clone(), expires).is_some() {
            return Err("already_seen");
        }
        if a.requested_by.trim().is_empty() || a.case_id.trim().is_empty() {
            return Err("origin_missing");
        }
        let at = self
            .policy
            .actions
            .iter()
            .position(|p| p.name == a.name && p.version == a.version)
            .ok_or("not_in_policy")?;
        let action = &self.policy.actions[at];
        let accepted = a.proposal_id.as_ref().is_some_and(|p| !p.trim().is_empty());
        if action.approval != Approval::None && !accepted {
            return Err("approval_required");
        }
        // An empty value or a slash would list another folder than the one the policy wrote.
        if matches!(self.policy.targets[&action.target], Target::S3(_))
            && a.params.values().any(|v| {
                v.as_str()
                    .is_some_and(|s| s.trim().is_empty() || s.contains('/'))
            })
        {
            return Err("param_invalid");
        }
        // A comma, a slash or a question mark would widen what the value names, and a dash
        // would make an option of it.
        if matches!(
            self.policy.targets[&action.target],
            Target::Kubernetes(_) | Target::Http(_) | Target::Files(_) | Target::Tool(_)
        ) && !a.params.values().all(|v| match v {
            Value::String(s) => k8s::is_label(s),
            other => k8s::is_label(&other.to_string()),
        }) {
            return Err("param_invalid");
        }
        let call = match &action.request {
            Request::Sql { .. } => action
                .query
                .bound(&a.params, Dialect::Postgres)
                .map(Call::Sql),
            other => other
                .map(|t| action.query.plain(t, &a.params))
                .map(Call::Words),
        }
        .map_err(|_| "param_invalid")?;
        let usage = &mut self.usage;
        if usage.hour.used(Duration::hours(1), now) >= self.policy.limits.actions_per_hour {
            return Err("actions_limit");
        }
        if usage.day.used(Duration::days(1), now) >= self.policy.limits.rows_per_day {
            return Err("rows_limit");
        }
        usage.hour.used += 1;
        // All the rows it may give, until their number is known: a crash counts them all.
        usage.day.used += self.policy.actions[at].max_rows as u64;
        Ok((at, call))
    }

    pub async fn handle(&mut self, a: &OutpostAction, now: DateTime<Utc>) -> OutpostResult {
        let started = Instant::now();
        let (outcome, code, rows) = match self.play(a, now).await {
            Ok(rows) => (OutpostOutcome::Succeeded, None, rows),
            Err((outcome, code)) => (outcome, Some(code.to_string()), Rows::default()),
        };
        OutpostResult {
            id: a.id.clone(),
            outcome,
            code,
            rows: rows.rows,
            truncated: rows.truncated,
            things: rows.things,
            duration_ms: started.elapsed().as_millis() as u64,
        }
    }

    async fn play(
        &mut self,
        a: &OutpostAction,
        now: DateTime<Utc>,
    ) -> Result<Rows, (OutpostOutcome, &'static str)> {
        use OutpostOutcome::{Failed, Refused};
        let no_journal = |_| "audit_unavailable";
        self.audit
            .write(
                "action_requested",
                json!({
                    "action": a.id, "name": a.name, "version": a.version,
                    "requested_by": a.requested_by, "on_behalf_of": a.on_behalf_of,
                    "case": a.case_id, "proposal": a.proposal_id,
                }),
            )
            .map_err(|e| (Refused, no_journal(e)))?;
        let checked = self.check(a, now);
        let checked = checked.and_then(|found| self.keep_usage().map(|()| found));
        let (at, call) = match checked {
            Ok(found) => found,
            Err(code) => {
                self.audit
                    .write("action_refused", json!({ "action": a.id, "code": code }))
                    .map_err(|e| (Refused, no_journal(e)))?;
                return Err((Refused, code));
            }
        };
        let action = &self.policy.actions[at];
        let target = &self.policy.targets[&action.target];
        self.audit
            .write(
                "action_started",
                json!({
                    "action": a.id, "target": action.target, "digest": action.digest,
                    "params": masked(action, &a.params),
                }),
            )
            .map_err(|e| (Refused, no_journal(e)))?;
        let started = Instant::now();
        let done = match (target, &call) {
            (Target::Postgres(t), Call::Sql(sql)) => sql::select(t, action, sql, &a.id).await,
            (Target::S3(t), Call::Words(Request::S3Probe { key, tool })) => {
                match self.policy.targets.get(tool) {
                    Some(Target::Tool(tool)) => probe::read(t, tool, action, key).await,
                    _ => Err("not_in_policy"),
                }
            }
            (Target::S3(t), Call::Words(r)) => s3::read(t, action, r).await,
            (Target::Redis(t), Call::Words(r)) => redis::read(t, action, r).await,
            (Target::Kubernetes(t), Call::Words(r)) => k8s::read(t, action, r).await,
            (Target::Http(t), Call::Words(r)) => http::read(t, action, r).await,
            (Target::Net(t), Call::Words(_)) => net::check(t, action).await,
            (Target::Files(t), Call::Words(r)) => files::read(t, action, r).await,
            (Target::Tool(t), Call::Words(r)) => tool::run(t, action, r).await,
            // The policy already refused such a pair.
            _ => Err("not_in_policy"),
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        let count = done.as_ref().map_or(0, |r| r.rows.len() as u64);
        let day = &mut self.usage.day;
        day.used = (day.used + count).saturating_sub(action.max_rows as u64);
        // Not kept: the file still holds the higher number.
        let _ = self.keep_usage();
        let line = match &done {
            Ok(r) => {
                json!({
                    "action": a.id, "outcome": "succeeded", "rows": count,
                    "bytes": r.bytes, "truncated": r.truncated, "duration_ms": duration_ms,
                })
            }
            Err(code) => json!({
                "action": a.id, "outcome": "failed", "code": code, "duration_ms": duration_ms,
            }),
        };
        // The rows stay here when their line cannot be written.
        self.audit
            .write("action_finished", line)
            .map_err(|e| (Failed, no_journal(e)))?;
        done.map(|mut rows| {
            rows.things = placed(&action.target, target.kind(), rows.things);
            rows
        })
        .map_err(|code| (Failed, code))
    }
}

/// The target under its name in the policy, never its address (D1490), then what it holds.
fn placed(target: &str, kind: &str, things: Vec<OutpostThing>) -> Vec<OutpostThing> {
    let within = |id: &str| format!("{target}/{id}");
    let root = OutpostThing {
        id: target.into(),
        kind: kind.into(),
        name: target.into(),
        inside: None,
    };
    let held = things.into_iter().map(|t| OutpostThing {
        id: within(&t.id),
        inside: Some(t.inside.as_deref().map_or(target.into(), within)),
        ..t
    });
    std::iter::once(root).chain(held).collect()
}

fn masked(action: &Action, params: &Map<String, Value>) -> Map<String, Value> {
    params
        .iter()
        .map(|(k, v)| {
            let v = if action.sensitive.contains(k) {
                json!("***")
            } else {
                v.clone()
            };
            (k.clone(), v)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/outpost/policy.example.yaml");

    fn engine(yaml: &str) -> Engine<Vec<u8>> {
        let mut policy = Policy::parse(yaml).expect("a valid policy");
        let dir = std::env::temp_dir().join(format!("outpost-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        policy.server.identity_file = dir.join("identity.pem");
        let audit = Audit::new(Vec::new(), &policy.environment);
        Engine::new(policy, audit).expect("no usage yet")
    }

    fn action(now: DateTime<Utc>) -> OutpostAction {
        OutpostAction {
            id: uuid::Uuid::new_v4().to_string(),
            environment: "example-prod".into(),
            name: "licence-by-site".into(),
            version: 1,
            params: json!({ "site_id": 14 }).as_object().unwrap().clone(),
            requested_by: "agent:7@run".into(),
            on_behalf_of: Some("user:1".into()),
            case_id: "case-1".into(),
            proposal_id: None,
            expires_at: (now + Duration::minutes(5)).to_rfc3339(),
        }
    }

    fn refusal(e: &mut Engine<Vec<u8>>, a: &OutpostAction, now: DateTime<Utc>) -> &'static str {
        e.check(a, now).expect_err("a refusal")
    }

    #[tokio::test]
    async fn a_restart_gives_no_limit_back() {
        let now = Utc::now();
        // Nothing listens there: the read fails, and still counts.
        let yaml = EXAMPLE.replace("actions_per_hour: 200", "actions_per_hour: 1");
        assert_ne!(yaml, EXAMPLE);
        let mut e = engine(&yaml);
        let first = action(now);
        assert_eq!(e.handle(&first, now).await.outcome, OutpostOutcome::Failed);
        assert_eq!(e.usage.day.used, 0, "a failed read gave no row");
        let file = e.usage_file.clone();
        let again = |e: Engine<Vec<u8>>| Engine::new(e.policy, Audit::new(Vec::new(), "x"));
        let mut e = again(e).unwrap();
        assert_eq!(refusal(&mut e, &first, now), "already_seen");
        assert_eq!(refusal(&mut e, &action(now), now), "actions_limit");
        std::fs::write(&file, "spoiled").unwrap();
        assert!(again(e).is_err());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_value_never_widens_a_folder() {
        let now = Utc::now();
        let mut e = engine(&EXAMPLE.replace("name: day, type: date", "name: day, type: text"));
        for (value, allowed) in [
            ("2026-12-16", true),
            ("", false),
            (" ", false),
            ("a/b", false),
        ] {
            let mut a = action(now);
            a.name = "backups-of-day".into();
            a.params = Map::from_iter([("day".to_string(), json!(value))]);
            assert_eq!(e.check(&a, now).is_ok(), allowed, "{value:?}");
        }
    }

    #[test]
    fn a_value_never_becomes_an_option_of_a_tool() {
        let now = Utc::now();
        let mut e = engine(&EXAMPLE.replace("name: day, type: date", "name: day, type: text"));
        for (value, allowed) in [
            ("2026-12-16", true),
            ("--config", false),
            ("../other", false),
            ("", false),
        ] {
            let mut a = action(now);
            a.name = "encrypted-backups".into();
            a.params = Map::from_iter([("day".to_string(), json!(value))]);
            assert_eq!(e.check(&a, now).is_ok(), allowed, "{value:?}");
        }
    }

    #[test]
    fn a_value_is_bound_and_never_becomes_sql() {
        let now = Utc::now();
        let mut e = engine(EXAMPLE);
        let (_, call) = e.check(&action(now), now).expect("allowed");
        let Call::Sql(sql) = call else {
            panic!("a SQL read");
        };
        assert!(sql.text.contains("$1"));
        assert_eq!(sql.values[0].1.as_deref(), Some("14"));
        let mut a = action(now);
        a.params.insert("site_id".into(), json!("1 OR 1=1"));
        assert_eq!(refusal(&mut e, &a, now), "param_invalid");
        let mut a = action(now);
        a.params.insert("sql".into(), json!("DELETE FROM licenses"));
        assert_eq!(refusal(&mut e, &a, now), "param_invalid");
    }

    #[test]
    fn what_a_hostile_server_sends_is_refused() {
        let now = Utc::now();
        let mut e = engine(EXAMPLE);
        type Change = fn(&mut OutpostAction, DateTime<Utc>);
        let cases: [(&str, Change); 8] = [
            ("not_in_policy", |a, _| a.name = "all-users".into()),
            ("not_in_policy", |a, _| a.version = 2),
            ("wrong_environment", |a, _| a.environment = "other".into()),
            ("id_invalid", |a, _| a.id = "1".into()),
            ("expired", |a, now| a.expires_at = now.to_rfc3339()),
            ("expiry_too_far", |a, now| {
                a.expires_at = (now + Duration::days(1)).to_rfc3339()
            }),
            ("origin_missing", |a, _| a.case_id = " ".into()),
            ("origin_missing", |a, _| a.requested_by = String::new()),
        ];
        for (code, change) in cases {
            let mut a = action(now);
            change(&mut a, now);
            assert_eq!(refusal(&mut e, &a, now), code);
        }
        // The text of a request has no place in the contract.
        let mut raw = serde_json::to_value(action(now)).unwrap();
        raw["sql"] = json!("SELECT 1");
        assert!(serde_json::from_value::<OutpostAction>(raw).is_err());
    }

    #[test]
    fn a_number_plays_once() {
        let now = Utc::now();
        let mut e = engine(EXAMPLE);
        let a = action(now);
        assert!(e.check(&a, now).is_ok());
        assert_eq!(refusal(&mut e, &a, now), "already_seen");
    }

    #[test]
    fn an_action_waits_for_its_proposal() {
        let now = Utc::now();
        let mut e = engine(&EXAMPLE.replace("approval: none", "approval: pnex"));
        let mut a = action(now);
        assert_eq!(refusal(&mut e, &a, now), "approval_required");
        a.id = uuid::Uuid::new_v4().to_string();
        a.proposal_id = Some("42".into());
        assert!(e.check(&a, now).is_ok());
    }

    #[test]
    fn the_hourly_limit_holds_then_opens_again() {
        let now = Utc::now();
        let mut e = engine(&EXAMPLE.replace("actions_per_hour: 200", "actions_per_hour: 1"));
        assert!(e.check(&action(now), now).is_ok());
        assert_eq!(refusal(&mut e, &action(now), now), "actions_limit");
        let later = now + Duration::hours(1);
        assert!(e.check(&action(later), later).is_ok());
    }

    #[tokio::test]
    async fn a_refusal_is_in_the_journal() {
        let now = Utc::now();
        let mut e = engine(EXAMPLE);
        let mut a = action(now);
        a.name = "all-users".into();
        let r = e.handle(&a, now).await;
        assert_eq!(r.outcome, OutpostOutcome::Refused);
        let text = String::from_utf8(e.audit.out()).unwrap();
        assert!(text.contains("action_requested") && text.contains("not_in_policy"));
        assert!(text.contains("agent:7@run") && text.contains("case-1"));
    }

    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn without_a_journal_nothing_runs() {
        let now = Utc::now();
        let policy = Policy::parse(EXAMPLE).unwrap();
        let mut e = Engine::new(policy, Audit::new(Broken, "example-prod")).unwrap();
        let r = e.handle(&action(now), now).await;
        assert_eq!(r.outcome, OutpostOutcome::Refused);
        assert_eq!(r.code.as_deref(), Some("audit_unavailable"));
        assert!(e.usage.seen.is_empty());
    }

    #[test]
    fn a_sensitive_value_is_masked() {
        let e = engine(&EXAMPLE.replace("sensitive: []", "sensitive: [site_id]"));
        let params = json!({ "site_id": 14 }).as_object().unwrap().clone();
        let shown = masked(&e.policy.actions[0], &params);
        assert_eq!(shown["site_id"], json!("***"));
    }
}
