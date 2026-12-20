//! Client of the outpost routes: always outbound, with a client certificate, and only to a
//! server signed by the authority the policy names (D1029).

use std::time::Duration;

use pnex_core::outposts::{
    OutpostAction, OutpostCertificate, OutpostClaim, OutpostEnrol, OutpostRenew, OutpostResult,
    OutpostRules, OutpostRulesAsk, OutpostSeries, OutpostSeriesKept, OutpostSeriesStart,
};
use reqwest::{redirect, Certificate, Client, Identity, StatusCode};
use serde::{de::DeserializeOwned, Serialize};

use crate::policy::Server;

const TIMEOUT: Duration = Duration::from_secs(30);
/// What [`Api::renew`] says of an identity the server does not know any more.
pub const IDENTITY_REFUSED: &str = "renew: 401 Unauthorized";
const ANSWER_BYTES_MAX: usize = 64 * 1024;
/// Every rule an org may hold; the 3 800 published take 12 MB.
const RULES_BYTES_MAX: usize = 128 * 1024 * 1024;

pub struct Api {
    http: Client,
    base: String,
}

fn failed(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

impl Api {
    /// Without an identity, only the enrolment works.
    pub fn new(server: &Server, identity: Option<&str>) -> Result<Self, String> {
        let ca = std::fs::read(&server.ca_file)
            .map_err(|e| format!("cannot read {}: {e}", server.ca_file.display()))?;
        let mut http = Client::builder()
            .https_only(true)
            .tls_built_in_root_certs(false)
            .redirect(redirect::Policy::none())
            .timeout(TIMEOUT);
        if let Some(pem) = identity {
            http = http.identity(Identity::from_pem(pem.as_bytes()).map_err(failed)?);
        }
        for ca in Certificate::from_pem_bundle(&ca).map_err(failed)? {
            http = http.add_root_certificate(ca);
        }
        Ok(Self {
            http: http.build().map_err(failed)?,
            base: server.url.trim_end_matches('/').to_string(),
        })
    }

    /// Posts and reads a short answer; `None` for an empty one (204).
    async fn ask<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<Option<T>, String> {
        self.ask_for(path, body, ANSWER_BYTES_MAX).await
    }

    async fn ask_for<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
        max: usize,
    ) -> Result<Option<T>, String> {
        let mut res = self
            .http
            .post(format!("{}/api/v1/outpost/{path}", self.base))
            .json(body)
            .send()
            .await
            .map_err(failed)?;
        match res.status() {
            StatusCode::NO_CONTENT => return Ok(None),
            s if s.is_success() => {}
            s => return Err(format!("{path}: {s}")),
        }
        let mut answer = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(failed)? {
            if answer.len() + chunk.len() > max {
                return Err(format!("{path}: answer too large"));
            }
            answer.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&answer)
            .map(Some)
            .map_err(|_| format!("{path}: answer not understood"))
    }

    pub async fn enrol(&self, body: &OutpostEnrol) -> Result<OutpostCertificate, String> {
        self.ask("enrol", body).await?.ok_or("enrol: empty".into())
    }

    pub async fn renew(&self, body: &OutpostRenew) -> Result<OutpostCertificate, String> {
        self.ask("renew", body).await?.ok_or("renew: empty".into())
    }

    /// The next action, if one waits.
    pub async fn claim(&self, claim: &OutpostClaim) -> Result<Option<OutpostAction>, String> {
        self.ask("actions/claim", claim).await
    }

    /// Gives one finished step of a subscription.
    pub async fn series(&self, step: &OutpostSeries) -> Result<(), String> {
        self.ask::<_, serde_json::Value>("series", step)
            .await
            .map(|_| ())
    }

    /// Start of the first step of a subscription the server has not kept.
    pub async fn start(&self, ask: &OutpostSeriesStart) -> Result<Option<i64>, String> {
        let said: Option<OutpostSeriesKept> = self.ask("series/start", ask).await?;
        Ok(said.and_then(|s| s.kept_until))
    }

    /// The rules of a subscription; none when they are those it runs.
    pub async fn rules(&self, ask: &OutpostRulesAsk) -> Result<Option<OutpostRules>, String> {
        self.ask_for("rules", ask, RULES_BYTES_MAX).await
    }

    pub async fn finish(&self, result: &OutpostResult) -> Result<(), String> {
        self.ask::<_, serde_json::Value>("actions/finish", result)
            .await
            .map(|_| ())
    }
}
