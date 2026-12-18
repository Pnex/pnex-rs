//! Manifests on the server (api.md §3.5): the engine of `pnex_manifests` on the app's
//! own routes, replayed in-process with the caller's credentials, so with exactly the
//! caller's rights and the handlers' validation.

use std::sync::LazyLock;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use pnex_manifests::{Contract, Org};
use serde_json::Value;
use tower::ServiceExt;

const ORG_HEADER: &str = "X-Org-Id";
/// Largest answer of one route; a flow graph is the biggest object.
const MAX_ANSWER: usize = 32 * 1024 * 1024;

static CONTRACT: LazyLock<Contract> = LazyLock::new(|| {
    Contract::new(serde_json::from_str(&crate::openapi::spec_json()).expect("spec parses"))
});

/// A route that refused, as it answered.
#[derive(Debug)]
pub struct Refused {
    pub status: StatusCode,
    pub body: Value,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}: {}", self.status.as_u16(), self.body)
    }
}

impl std::error::Error for Refused {}

/// Runs `work` on the organisation of the request, as its caller.
pub async fn with_org<T: Send + 'static>(
    router: std::sync::Arc<axum::Router>,
    headers: &HeaderMap,
    work: impl FnOnce(&mut Org) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let kept: Vec<_> = [header::AUTHORIZATION.as_str(), ORG_HEADER]
        .into_iter()
        .filter_map(|h| Some((h, headers.get(h)?.clone())))
        .collect();
    let runtime = tokio::runtime::Handle::current();
    // The engine is synchronous: it runs beside the runtime, which plays its calls.
    tokio::task::spawn_blocking(move || {
        let mut call = |method: Method, path: &str, body: Option<&Value>| {
            let mut req = Request::builder().method(method).uri(path);
            for (name, value) in &kept {
                req = req.header(*name, value);
            }
            let req = match body {
                Some(b) => req
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(b.to_string())),
                None => req.body(Body::empty()),
            }?;
            runtime.block_on(async {
                let res = (*router).clone().oneshot(req).await?;
                let status = res.status();
                let bytes = axum::body::to_bytes(res.into_body(), MAX_ANSWER).await?;
                let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                match status.is_success() {
                    true => Ok(body),
                    false => Err(Refused { status, body }.into()),
                }
            })
        };
        work(&mut Org::new(CONTRACT.clone(), &mut call))
    })
    .await?
}
