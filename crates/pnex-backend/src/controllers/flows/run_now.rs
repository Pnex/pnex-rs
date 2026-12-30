//! `POST /flows/{id}/nodes/{node}/run` — fires one Inject trigger of the
//! deployed version now (pnex-core `flow::run_now`), instead of waiting for
//! its interval or cron.

use super::*;

use pnex_core::err_codes;
use pnex_core::flow::{run_now_channel, FlowNodeKind, RunNowEvent};

use crate::controllers::coded_error;
use crate::services::flow_cluster::{store, ClusterSettings};

#[utoipa::path(
    post,
    path = "/api/v1/flows/{id}/nodes/{node}/run",
    tag = "flows",
    operation_id = "flows_nodes_run",
    summary = "Run a flow now from one of its Inject triggers",
    description = "Fires the Inject node `node` of the deployed version once, as its interval or cron would: its payload and topic go down its wires. Accepted once the runtime received it; what the flow then does is seen in its debug feed and node statuses. Requires the flow deploy permission (owner, admin or member).",
    params(
        ("id" = i64, Path, description = "Flow id"),
        ("node" = String, Path, description = "Canvas id of an Inject node of the deployed version")
    ),
    responses(
        (status = 202, body = FlowRunNowResult),
        (status = 400, description = "The node is not an Inject of the deployed version (`flow-inject-node`)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail),
        (status = 409, description = "The flow is not deployed (`flow-inject-not-deployed`)", body = crate::openapi::ErrorDetail),
        (status = 503, description = "No runtime received it (`flow-inject-unavailable`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn run_now(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, node)): Path<(i64, String)>,
) -> Result<Response> {
    // `flows:deploy` is checked by the extractor.
    let Some(flow) = find_flow(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let not_deployed = || {
        coded_error(
            StatusCode::CONFLICT,
            err_codes::FLOW_INJECT_NOT_DEPLOYED,
            "Deploy the flow before running it.",
            None,
        )
    };
    if flow.status != pnex_core::FLOW_STATUS_DEPLOYED {
        return Err(not_deployed());
    }
    let Some(version_id) = flow.deployed_version_id else {
        return Err(not_deployed());
    };
    let version = flow_versions::Entity::find_by_id(version_id)
        .one(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
        .filter(|v| v.flow_id == flow.id)
        .ok_or_else(not_deployed)?;
    let graph: FlowGraph =
        serde_json::from_value(version.graph).map_err(|_| Error::InternalServerError)?;
    let is_inject = graph
        .nodes
        .iter()
        .any(|n| n.id == node && matches!(n.kind, FlowNodeKind::Inject { .. }));
    if !is_inject {
        return Err(coded_error(
            StatusCode::BAD_REQUEST,
            err_codes::FLOW_INJECT_NODE,
            "This node is not an Inject trigger of the deployed version.",
            None,
        ));
    }
    let event = RunNowEvent {
        flow_id: flow.id,
        node_id: node.clone(),
        by: Some(org.auth.user.email.clone()),
        ts_ms: chrono::Utc::now().timestamp_millis(),
    };
    let unavailable = || {
        coded_error(
            StatusCode::SERVICE_UNAVAILABLE,
            err_codes::FLOW_INJECT_UNAVAILABLE,
            "The flow runtime is not answering: the flow was not run.",
            None,
        )
    };
    // The bus does not say who reads it: without a live runtime for the org, refuse
    // rather than accept a click nothing will act on.
    let ttl = ClusterSettings::from_config(&ctx.config).worker_ttl_ms;
    let worker = match store::placement(&ctx.db, org.org.id).await? {
        Some(p) => store::worker(&ctx.db, &p.worker_id).await?,
        None => None,
    };
    if !worker.is_some_and(|w| store::is_alive(&w, ttl)) {
        return Err(unavailable());
    }
    let bus = crate::services::live_bus::bus(&ctx.config).ok_or_else(unavailable)?;
    let frame = serde_json::to_string(&event).map_err(|_| Error::InternalServerError)?;
    if let Err(e) = bus.publish(&run_now_channel(org.org.id), frame).await {
        tracing::warn!(error = %e, "run now: not published");
        return Err(unavailable());
    }
    Ok((
        StatusCode::ACCEPTED,
        format::json(FlowRunNowResult {
            flow_id: flow.id,
            node_id: node,
        }),
    )
        .into_response())
}
