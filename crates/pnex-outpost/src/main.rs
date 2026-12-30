//! `pnex-outpost <policy.yaml>`: plays the actions its policy allows until stopped.
//! `pnex-outpost check <policy.yaml>`: says what is wrong with a policy, for its review.
//! The standard output is the journal; diagnostics go to the standard error.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};

use pnex_core::outposts::{
    OutpostCertificate, OutpostClaim, OutpostEnrol, OutpostOutcome, OutpostRenew, OutpostResult,
    OutpostRules, OutpostRulesAsk, OutpostSeries, OutpostSeriesStart,
};
use pnex_outpost::amqp;
use pnex_outpost::api::{Api, IDENTITY_REFUSED};
use pnex_outpost::audit::Audit;
use pnex_outpost::aws;
use pnex_outpost::engine::Engine;
use pnex_outpost::identity;
use pnex_outpost::mqtt;
use pnex_outpost::nats;
use pnex_outpost::policy::{
    Amqp, Aws, Kafka, Mqtt, Nats, Policy, PubSub, Pulsar, RabbitMq, Server, Target,
};
use pnex_outpost::pubsub;
use pnex_outpost::pulsar;
use pnex_outpost::rabbitmq;
use pnex_outpost::subscribe::{self, Outside};
use rcgen::KeyPair;
use serde_json::json;
use tokio::signal::unix::{signal, SignalKind};

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const TICK: Duration = Duration::from_secs(3);
const FINISH_TRIES: u32 = 3;
const RENEW_EVERY: Duration = Duration::from_secs(24 * 3600);
const RENEW_RETRY: Duration = Duration::from_secs(3600);
/// Single-use code of the first start, or of a new enrolment after a cut.
const CODE_ENV: &str = "PNEX_OUTPOST_CODE";

fn load(path: &str) -> Result<Policy, String> {
    let yaml = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    Policy::parse(&yaml).map_err(|bad| bad.join("\n"))
}

async fn give_back(api: &Api, result: &OutpostResult) -> Result<(), String> {
    let mut tried = 1;
    loop {
        match api.finish(result).await {
            Err(_) if tried < FINISH_TRIES => {
                tokio::time::sleep(TICK * tried).await;
                tried += 1;
            }
            done => return done,
        }
    }
}

/// Has the server sign a key made here, with the single-use code.
async fn enrol(policy: &Policy, code: &str) -> Result<Api, String> {
    let file = &policy.server.identity_file;
    // The code serves once: a folder closed to writing must show before it is spent.
    if !file.exists() {
        identity::save(file, "")?;
        std::fs::remove_file(file).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    let (key, csr_pem) = identity::request()?;
    let body = OutpostEnrol {
        environment: policy.environment.clone(),
        code: code.trim().into(),
        csr_pem,
    };
    let signed = Api::new(&policy.server, None)?.enrol(&body).await?;
    adopt(&policy.server, &signed, &key)
}

/// A new key and certificate; the old ones serve until this one is written.
async fn renew(api: &Api, server: &Server) -> Result<Api, String> {
    let (key, csr_pem) = identity::request()?;
    let signed = api.renew(&OutpostRenew { csr_pem }).await?;
    adopt(server, &signed, &key)
}

/// Writes an identity only once it makes a client: a bad answer spoils nothing.
fn adopt(server: &Server, signed: &OutpostCertificate, key: &KeyPair) -> Result<Api, String> {
    let pem = format!("{}{}", signed.cert_pem, key.serialize_pem());
    let api = Api::new(server, Some(&pem))?;
    identity::save(&server.identity_file, &pem)?;
    Ok(api)
}

/// The client of this outpost, and the event that tells how it got it. A code serves when
/// there is no identity, or when the server does not know this one any more.
async fn connect(policy: &Policy) -> Result<(Api, Option<&'static str>), String> {
    let server = &policy.server;
    let code = std::env::var(CODE_ENV)
        .ok()
        .filter(|c| !c.trim().is_empty());
    let known = identity::load(&server.identity_file).and_then(|pem| Api::new(server, Some(&pem)));
    match (known, code) {
        (Ok(api), None) => Ok((api, None)),
        (Ok(api), Some(code)) => match renew(&api, server).await {
            Ok(fresh) => Ok((fresh, Some("identity_renewed"))),
            Err(e) if e == IDENTITY_REFUSED => Ok((enrol(policy, &code).await?, Some("enrolled"))),
            // The server may be away: the loop waits for it.
            Err(_) => Ok((api, None)),
        },
        (Err(_), Some(code)) => Ok((enrol(policy, &code).await?, Some("enrolled"))),
        (Err(e), None) => Err(format!("{e}; set {CODE_ENV} to an enrolment code")),
    }
}

/// Between two tries of a subscription, or of a step the server does not take.
const AGAIN: Duration = Duration::from_secs(10);

/// The client in force: a renewal changes it under the subscriptions.
type Shared = Arc<RwLock<Arc<Api>>>;

enum Source {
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

struct Line {
    name: String,
    api: Shared,
    audit: Audit<std::io::Stdout>,
    runtime: tokio::runtime::Handle,
}

impl Outside for Line {
    fn keep(&self, step: OutpostSeries) -> bool {
        let about = json!({
            "subscription": self.name, "at": step.at, "rows": step.rows.len(),
            "findings": step.findings.len(),
        });
        if self.audit.write("series_leaving", about).is_err() {
            return false;
        }
        let mut last = String::new();
        loop {
            let api = self
                .api
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let Err(e) = self.runtime.block_on(api.series(&step)) else {
                return true;
            };
            // Once by reason: a Table not chosen yet can wait for days.
            if e != last {
                let why = json!({ "subscription": self.name, "reason": e });
                if self.audit.write("series_waiting", why).is_err() {
                    return false;
                }
                last = e;
            }
            std::thread::sleep(AGAIN);
        }
    }

    fn started(&self, first: Option<i64>) -> Result<Option<i64>, String> {
        let api = self.api.read().unwrap_or_else(PoisonError::into_inner);
        let (api, ask) = (
            api.clone(),
            OutpostSeriesStart {
                name: self.name.clone(),
                first,
            },
        );
        self.runtime.block_on(api.start(&ask))
    }

    fn rules(
        &self,
        digest: Option<&str>,
        before: Option<i64>,
    ) -> Result<Option<OutpostRules>, String> {
        let api = self.api.read().unwrap_or_else(PoisonError::into_inner);
        let (api, ask) = (
            api.clone(),
            OutpostRulesAsk {
                name: self.name.clone(),
                digest: digest.map(Into::into),
                before,
            },
        );
        self.runtime.block_on(api.rules(&ask))
    }

    fn watching(&self, rules: usize, refused: Vec<String>) {
        let about = json!({ "subscription": self.name, "rules": rules, "refused": refused });
        let _ = self.audit.write("rules_running", about);
    }

    fn lost(&self, events: Option<i64>) {
        let about = json!({ "subscription": self.name, "events": events });
        let _ = self.audit.write("events_lost", about);
    }
}

/// One thread by subscription. It ends only when the journal does.
fn follow(
    policy: &Policy,
    api: &Shared,
    audit: &Audit<std::io::Stdout>,
) -> Vec<std::thread::JoinHandle<()>> {
    let start = |s: &pnex_outpost::policy::Subscription| {
        let source = match policy.targets.get(&s.target) {
            Some(Target::Kafka(k)) => Source::Kafka(k.clone()),
            Some(Target::Nats(n)) => Source::Nats(n.clone()),
            Some(Target::RabbitMq(r)) => Source::RabbitMq(r.clone()),
            Some(Target::Mqtt(m)) => Source::Mqtt(m.clone()),
            Some(Target::Kinesis(a)) => Source::Kinesis(a.clone()),
            Some(Target::Sqs(a)) => Source::Sqs(a.clone()),
            Some(Target::Amqp(a)) => Source::Amqp(a.clone()),
            Some(Target::Pulsar(p)) => Source::Pulsar(p.clone()),
            Some(Target::PubSub(p)) => Source::PubSub(p.clone()),
            _ => unreachable!("checked with the policy"),
        };
        let sub = s.clone();
        let group = format!("pnex-outpost-{}-{}", policy.environment, s.name);
        let line = Line {
            name: s.name.clone(),
            api: api.clone(),
            audit: audit.clone(),
            runtime: tokio::runtime::Handle::current(),
        };
        std::thread::spawn(move || {
            let never = AtomicBool::new(false);
            let mut last = String::new();
            loop {
                let done = match &source {
                    Source::Kafka(k) => subscribe::follow(&sub, k, &group, &line, &never),
                    Source::Nats(n) => nats::follow(&sub, n, &line, &never, &line.runtime),
                    Source::Mqtt(m) => mqtt::follow(&sub, m, &group, &line, &never, &line.runtime),
                    Source::Kinesis(a) => {
                        aws::follow_kinesis(&sub, a, &line, &never, &line.runtime)
                    }
                    Source::Sqs(a) => aws::follow_sqs(&sub, a, &line, &never, &line.runtime),
                    Source::Amqp(a) => amqp::follow(&sub, a, &line, &never, &line.runtime),
                    Source::Pulsar(p) => {
                        pulsar::follow(&sub, p, &group, &line, &never, &line.runtime)
                    }
                    Source::PubSub(p) => pubsub::follow(&sub, p, &line, &never, &line.runtime),
                    Source::RabbitMq(r) => rabbitmq::follow(&sub, r, &line, &never, &line.runtime),
                };
                if let Err(e) = done {
                    let why = json!({ "subscription": sub.name, "reason": e });
                    if e != last && line.audit.write("subscription_failed", why).is_err() {
                        return;
                    }
                    last = e;
                }
                std::thread::sleep(AGAIN);
            }
        })
    };
    policy.subscriptions.iter().map(start).collect()
}

async fn serve(path: &str) -> Result<(), String> {
    let lost = |e: std::io::Error| format!("journal: {e}");
    let policy = match load(path) {
        Ok(p) => p,
        Err(e) => {
            Audit::new(std::io::stdout(), "")
                .write("policy_refused", json!({ "reason": e }))
                .map_err(lost)?;
            return Err(e);
        }
    };
    let audit = Audit::new(std::io::stdout(), &policy.environment);
    let (api, how) = match connect(&policy).await {
        Ok(done) => done,
        Err(e) => {
            let why = json!({ "reason": e });
            audit.write("enrolment_failed", why).map_err(lost)?;
            return Err(e);
        }
    };
    if let Some(event) = how {
        audit.write(event, json!({})).map_err(lost)?;
    }
    let mut renew_at = Instant::now();
    let mut claim = OutpostClaim {
        environment: policy.environment.clone(),
        policy_digest: policy.digest.clone(),
        outpost_version: env!("CARGO_PKG_VERSION").into(),
        reads: Some(policy.reads()),
        subscriptions: Some(policy.announced_subscriptions()),
    };
    let mut engine = Engine::new(policy, audit)?;
    let about = json!({
        "version": claim.outpost_version, "policy": claim.policy_digest,
        "actions": engine.policy().actions.len(),
        "subscriptions": engine.policy().subscriptions.len(),
    });
    engine.audit().write("started", about).map_err(lost)?;
    let mut api = Arc::new(api);
    let shared: Shared = Arc::new(RwLock::new(api.clone()));
    let followers = follow(engine.policy(), &shared, engine.audit());
    let mut stop = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut linked = true;
    loop {
        // Started again whole, by what keeps this process alive.
        if followers.iter().any(|f| f.is_finished()) {
            return Err("a subscription stopped".into());
        }
        // An action under way always ends: the stop is read between two.
        let claimed = tokio::select! {
            _ = stop.recv() => break,
            claimed = api.claim(&claim) => claimed,
        };
        if claimed.is_ok() {
            // The server keeps them; the policy only changes with a restart.
            claim.reads = None;
            claim.subscriptions = None;
        }
        if claimed.is_ok() != linked {
            linked = claimed.is_ok();
            let event = if linked { "server_back" } else { "server_lost" };
            let why = json!({ "reason": claimed.as_ref().err() });
            engine.audit().write(event, why).map_err(lost)?;
        }
        if linked && Instant::now() >= renew_at {
            let (event, why, wait) = match renew(&api, &engine.policy().server).await {
                Ok(fresh) => {
                    api = Arc::new(fresh);
                    *shared.write().unwrap_or_else(PoisonError::into_inner) = api.clone();
                    ("identity_renewed", json!({}), RENEW_EVERY)
                }
                Err(e) => ("renewal_failed", json!({ "reason": e }), RENEW_RETRY),
            };
            engine.audit().write(event, why).map_err(lost)?;
            renew_at = Instant::now() + wait;
        }
        if let Ok(Some(action)) = claimed {
            let result = engine.handle(&action, chrono::Utc::now()).await;
            if let Err(e) = give_back(&api, &result).await {
                let line = json!({ "action": action.id, "reason": e });
                engine.audit().write("result_lost", line).map_err(lost)?;
            }
            // A refusal waits like an idle turn: a hostile server cannot flood the journal.
            if result.outcome != OutpostOutcome::Refused {
                continue;
            }
        }
        tokio::select! {
            _ = stop.recv() => break,
            _ = tokio::time::sleep(TICK) => {}
        }
    }
    engine.audit().write("stopped", json!({})).map_err(lost)
}

#[tokio::main]
async fn main() {
    // Kubernetes mixes both outputs: each line stays JSON, and only the journal has a `hash`.
    tracing_subscriber::fmt()
        .json()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["check", path] => load(path).map(|p| eprintln!("valid, sha256 {}", p.digest)),
        [path] if !path.starts_with('-') => serve(path).await,
        _ => Err("usage: pnex-outpost [check] <policy.yaml>".into()),
    };
    if let Err(e) = done {
        tracing::error!("{e}");
        std::process::exit(1);
    }
    // A read stuck on a dead network volume must not hold the stop.
    std::process::exit(0);
}
