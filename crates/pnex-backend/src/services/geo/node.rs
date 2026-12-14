//! The `geo_geocode` node (geo-layers.md L20): a place name → the best hit of
//! the org's geocoder. Writes nothing.

use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::flow::FlowNodeKind;
use pnex_core::geo::{GeoCapability, GeocodeNodeReply, GeocodeNodeRequest};

use super::providers;
use super::proxy::{self, Deps, ProxyError};
use crate::services::ontology::flow_nodes::{deployed, NodeError};
use crate::services::secrets::Keyring;

/// Longest wait for the provider's rate; the node gives the call 20 s.
const RATE_WAIT: Duration = Duration::from_secs(8);

#[derive(Debug)]
pub enum GeoNodeError {
    Node(NodeError),
    Proxy(ProxyError),
    /// The org's geocoder does not allow keeping its answers.
    StoreForbidden,
}

/// One lookup of the deployed node `req.node`.
pub async fn run(
    ctx: &AppContext,
    ring: &Keyring,
    req: &GeocodeNodeRequest,
) -> Result<GeocodeNodeReply, GeoNodeError> {
    let org_id = req.node.org_id;
    match deployed(&ctx.db, &req.node).await {
        Ok(FlowNodeKind::GeoGeocode { .. }) => {}
        Ok(_) => return Err(GeoNodeError::Node(NodeError::NotDeployed)),
        Err(e) => return Err(GeoNodeError::Node(e)),
    }
    // A flow keeps what it reads: refused before any call when the provider
    // forbids it (L22). No provider at all is said by the proxy.
    if providers::default_for(&ctx.db, org_id, GeoCapability::Geocode)
        .await
        .map_err(|e| GeoNodeError::Proxy(e.into()))?
        .is_some_and(|p| !p.store_allowed)
    {
        return Err(GeoNodeError::StoreForbidden);
    }
    let deps = Deps {
        db: &ctx.db,
        config: &ctx.config,
        ring,
    };
    let until = tokio::time::Instant::now() + RATE_WAIT;
    let hits = loop {
        match proxy::geocode(&deps, org_id, &req.query, 1).await {
            Err(ProxyError::RateLimited(after)) if tokio::time::Instant::now() + after < until => {
                tokio::time::sleep(after.max(Duration::from_millis(50))).await;
            }
            r => break r.map_err(GeoNodeError::Proxy)?,
        }
    };
    Ok(GeocodeNodeReply {
        query: req.query.clone(),
        place: hits.into_iter().next(),
    })
}
