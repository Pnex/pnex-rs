//! `pnex-outpost <policy.yaml>`: plays the actions its policy allows until stopped.
//! `pnex-outpost check <policy.yaml>`: says what is wrong with a policy, for its review.
//! The standard output is the journal; diagnostics go to the standard error.

use std::time::{Duration, Instant};

use pnex_core::outposts::{
    OutpostCertificate, OutpostClaim, OutpostEnrol, OutpostOutcome, OutpostRenew, OutpostResult,
};
use pnex_outpost::api::{Api, IDENTITY_REFUSED};
use pnex_outpost::audit::Audit;
use pnex_outpost::engine::Engine;
use pnex_outpost::identity;
use pnex_outpost::policy::{Policy, Server};
use rcgen::KeyPair;
use serde_json::json;
use tokio::signal::unix::{signal, SignalKind};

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
    let mut audit = Audit::new(std::io::stdout(), &policy.environment);
    let (mut api, how) = match connect(&policy).await {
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
    };
    let mut engine = Engine::new(policy, audit)?;
    let about = json!({
        "version": claim.outpost_version, "policy": claim.policy_digest,
        "actions": engine.policy().actions.len(),
    });
    engine.audit().write("started", about).map_err(lost)?;
    let mut stop = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut linked = true;
    loop {
        // An action under way always ends: the stop is read between two.
        let claimed = tokio::select! {
            _ = stop.recv() => break,
            claimed = api.claim(&claim) => claimed,
        };
        if claimed.is_ok() {
            // The server keeps them; the policy only changes with a restart.
            claim.reads = None;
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
                    api = fresh;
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
