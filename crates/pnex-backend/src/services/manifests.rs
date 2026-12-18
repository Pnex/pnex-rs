//! Manifests on the server (api.md §3.5): the engine of `pnex_manifests` on the app's
//! own routes, replayed in-process with the caller's credentials, so with exactly the
//! caller's rights and the handlers' validation.

use std::sync::LazyLock;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use pnex_manifests::{Contract, Org};
use serde_json::Value;
use tower::ServiceExt;

const ORG_HEADER: &str = "X-Org-Id";
/// Bytes of all the answers one piece of work reads. Anyone can fill an org.
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(20);

/// The work read more than [`MAX_BYTES`], or lasted more than [`MAX_TIME`].
#[derive(Debug)]
pub struct TooLarge;

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "too much to read for one manifest")
    }
}

impl std::error::Error for TooLarge {}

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
    let permit = super::compute_limits::manifest().acquire().await?;
    let runtime = tokio::runtime::Handle::current();
    // The engine is synchronous: it runs beside the runtime, which plays its calls.
    tokio::task::spawn_blocking(move || {
        // Held here: the work goes on when the client hangs up.
        let _permit = permit;
        let deadline = tokio::time::Instant::now() + MAX_TIME;
        let mut left = MAX_BYTES;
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
            let answer = async {
                let res = (*router).clone().oneshot(req).await?;
                let status = res.status();
                let bytes = axum::body::to_bytes(res.into_body(), left)
                    .await
                    .map_err(|_| TooLarge)?;
                left -= bytes.len();
                let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                match status.is_success() {
                    true => Ok(body),
                    false => Err(anyhow::Error::from(Refused { status, body })),
                }
            };
            runtime.block_on(async {
                tokio::time::timeout_at(deadline, answer)
                    .await
                    .map_err(|_| TooLarge)?
            })
        };
        work(&mut Org::new(CONTRACT.clone(), &mut call))
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list that never ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_read_stops_at_its_budget() {
        let page = || async {
            let row = serde_json::json!({ "id": 1, "name": "x".repeat(1024 * 1024) });
            axum::Json(serde_json::json!({ "count": 1_000_000, "results": [row] }))
        };
        let router = axum::Router::new().route("/api/v1/rules", axum::routing::get(page));
        let read = with_org(router.into(), &HeaderMap::new(), |org| {
            let shape = pnex_manifests::Shape::new(&org.contract, "Rule")?;
            org.list(&shape).map(|rows| rows.len())
        })
        .await;
        assert!(read.unwrap_err().is::<TooLarge>());
    }
}
