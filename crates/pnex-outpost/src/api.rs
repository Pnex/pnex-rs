//! Client of the outpost routes: always outbound, with a client certificate, and only to a
//! server signed by the authority the policy names (D1029).

use std::time::Duration;

use pnex_core::outposts::{OutpostAction, OutpostClaim, OutpostResult};
use reqwest::{redirect, Certificate, Client, Identity, StatusCode};

use crate::policy::Server;

const TIMEOUT: Duration = Duration::from_secs(30);
const ACTION_BYTES_MAX: usize = 64 * 1024;

pub struct Api {
    http: Client,
    base: String,
}

fn failed(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

impl Api {
    pub fn new(server: &Server) -> Result<Self, String> {
        let read = |p: &std::path::Path| {
            std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()))
        };
        let mut http = Client::builder()
            .https_only(true)
            .tls_built_in_root_certs(false)
            .redirect(redirect::Policy::none())
            .timeout(TIMEOUT)
            .identity(Identity::from_pem(&read(&server.identity_file)?).map_err(failed)?);
        for ca in Certificate::from_pem_bundle(&read(&server.ca_file)?).map_err(failed)? {
            http = http.add_root_certificate(ca);
        }
        Ok(Self {
            http: http.build().map_err(failed)?,
            base: server.url.trim_end_matches('/').to_string(),
        })
    }

    /// The next action, if one waits.
    pub async fn claim(&self, claim: &OutpostClaim) -> Result<Option<OutpostAction>, String> {
        let mut res = self
            .http
            .post(format!("{}/api/v1/outpost/actions/claim", self.base))
            .json(claim)
            .send()
            .await
            .map_err(failed)?;
        match res.status() {
            StatusCode::NO_CONTENT => return Ok(None),
            s if s.is_success() => {}
            s => return Err(format!("claim: {s}")),
        }
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > ACTION_BYTES_MAX {
                return Err("claim: answer too large".into());
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| "claim: answer not understood".into())
    }

    pub async fn finish(&self, result: &OutpostResult) -> Result<(), String> {
        let res = self
            .http
            .post(format!("{}/api/v1/outpost/actions/finish", self.base))
            .json(result)
            .send()
            .await
            .map_err(failed)?;
        if res.status().is_success() {
            Ok(())
        } else {
            Err(format!("finish: {}", res.status()))
        }
    }
}
