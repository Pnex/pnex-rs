//! `pnex-outpost <policy.yaml>`: plays the actions its policy allows until stopped.
//! `pnex-outpost check <policy.yaml>`: says what is wrong with a policy, for its review.
//! The standard output is the journal; diagnostics go to the standard error.

use std::time::{Duration, Instant};

use pnex_core::outposts::{
    OutpostClaim, OutpostEnrol, OutpostOutcome, OutpostRenew, OutpostResult,
};
use pnex_outpost::api::Api;
use pnex_outpost::audit::Audit;
use pnex_outpost::engine::Engine;
use pnex_outpost::identity;
use pnex_outpost::policy::{Policy, Server};
use serde_json::json;
use tokio::signal::unix::{signal, SignalKind};

const TICK: Duration = Duration::from_secs(3);
const FINISH_TRIES: u32 = 3;
const RENEW_EVERY: Duration = Duration::from_secs(24 * 3600);
const RENEW_RETRY: Duration = Duration::from_secs(3600);
/// Single-use code of the first start; useless afterwards.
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

/// First start: has the server sign a key made here.
async fn enrol(policy: &Policy) -> Result<(), String> {
    let code = std::env::var(CODE_ENV).map_err(|_| {
        let file = policy.server.identity_file.display();
        format!("no identity at {file}: set {CODE_ENV} to the enrolment code")
    })?;
    let (key, csr_pem) = identity::request()?;
    let body = OutpostEnrol {
        environment: policy.environment.clone(),
        code: code.trim().into(),
        csr_pem,
    };
    let signed = Api::new(&policy.server, false)?.enrol(&body).await?;
    identity::save(&policy.server.identity_file, &signed.cert_pem, &key)
}

/// A new key and certificate; the old ones serve until this one is written.
async fn renew(api: &Api, server: &Server) -> Result<Api, String> {
    let (key, csr_pem) = identity::request()?;
    let signed = api.renew(&OutpostRenew { csr_pem }).await?;
    identity::save(&server.identity_file, &signed.cert_pem, &key)?;
    Api::new(server, true)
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
    if !policy.server.identity_file.exists() {
        let done = enrol(&policy).await;
        let (event, why) = match &done {
            Ok(()) => ("enrolled", json!({})),
            Err(e) => ("enrolment_failed", json!({ "reason": e })),
        };
        audit.write(event, why).map_err(lost)?;
        done?;
    }
    let mut api = Api::new(&policy.server, true)?;
    let mut renew_at = Instant::now();
    let claim = OutpostClaim {
        environment: policy.environment.clone(),
        policy_digest: policy.digest.clone(),
        outpost_version: env!("CARGO_PKG_VERSION").into(),
    };
    let mut engine = Engine::new(policy, audit);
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
    tracing_subscriber::fmt()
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
}
