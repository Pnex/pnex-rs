//! The `named_request` node of a flow (connectors.md D1165, D1237–D1239, pipelines.md D1240). The runtime is
//! untrusted: it names its place in a deployed flow and gives values, nothing else. The
//! request, its address and its secrets are read in the deployed graph.

use pnex_core::err_codes;
use pnex_core::flow::{flow_source_ref, FlowGraph, FlowNodeKind, FlowViolation};
use pnex_core::named_query::node::{right, DirectTarget, FlowNamedRequest, NamedRequestConfig};
use pnex_core::named_query::{NamedQuery, NamedRequestResult, ParamKind, QueryKind};
use sea_orm::DatabaseConnection;
use serde_json::{json, Value};

use super::run::{self, Ask, RunError, To};
use super::tables::{self, Reader};
use super::RequestError;
use crate::services::artifact_store::S3Store;
use crate::services::iam;
use crate::services::ontology::flow_nodes::{deployed, NodeError};
use crate::services::ontology::redact::Redaction;
use crate::services::secrets::Keyring;

pub enum CallError {
    NotDeployed,
    /// The person who deployed the flow, or the caller of its run, lacks this right.
    Denied(&'static str),
    /// A node of an exposed flow outside a live run (business-automation.md D1422).
    OutsideRun,
    Request(RequestError),
    Run(RunError),
    Db(sea_orm::DbErr),
}

impl From<sea_orm::DbErr> for CallError {
    fn from(e: sea_orm::DbErr) -> Self {
        Self::Db(e)
    }
}

impl From<RunError> for CallError {
    fn from(e: RunError) -> Self {
        Self::Run(e)
    }
}

/// The request of a node, its version, and its own address if it has one.
async fn request_of(
    db: &DatabaseConnection,
    org_id: i64,
    config: NamedRequestConfig,
) -> Result<(NamedQuery, Option<i32>, Option<DirectTarget>), RequestError> {
    match (config.saved, config.inline) {
        (Some(s), _) => {
            let mut found = super::at_version(db, org_id, &s.id, s.version).await?;
            // The node may send it to another instance of the same system (D1291): never
            // a question on the Tables to the outside, nor a database query to an address.
            let http = matches!(found.kind, QueryKind::Http | QueryKind::Graphql);
            if (s.connector.is_some() || s.target.is_some()) && found.on_tables()
                || s.target.is_some() && !http
            {
                return Err(RequestError::Invalid(vec!["connector mismatch".into()]));
            }
            if let Some(c) = s.connector {
                found.connector = c;
            }
            Ok((found, s.version, s.target))
        }
        (None, Some(i)) => Ok((i.definition, None, i.target)),
        (None, None) => Err(RequestError::NotFound),
    }
}

pub async fn call(
    db: &DatabaseConnection,
    ring: &Keyring,
    store: Option<&S3Store>,
    req: &FlowNamedRequest,
) -> Result<NamedRequestResult, CallError> {
    let node = &req.node;
    let org_id = node.org_id;
    let FlowNodeKind::NamedRequest { config } = deployed(db, node)
        .await
        .map_err(|_| CallError::NotDeployed)?
    else {
        return Err(CallError::NotDeployed);
    };
    let written = config.params.clone();
    let saved_id = config.saved.as_ref().map(|s| s.id.clone());
    let (request, version, direct) = request_of(db, org_id, config)
        .await
        .map_err(CallError::Request)?;
    let source = flow_source_ref(node.flow_id, node.version, &node.node_id);
    // In an exposed flow, the caller of the run: even a request with its own address needs
    // their right to run requests (business-automation.md D1422).
    let caller = match crate::services::flow_runs::caller_of(db, node).await {
        Ok(c) => c,
        Err(NodeError::Onto(crate::services::ontology::OntologyError::Db(e))) => {
            return Err(e.into())
        }
        Err(_) => return Err(CallError::OutsideRun),
    };
    let right = right(&request, direct.is_some()).or(caller.map(|_| "named-requests:run"));
    // The right of the person who deployed, as it is now (D1239).
    if let Some(right) = right {
        let user = match caller {
            Some(u) => u,
            None => match crate::services::provenance::launcher(db, &source).await? {
                Some(u) => u,
                None => return Err(CallError::Denied(right)),
            },
        };
        // A service account of a run holds its own rights, as over the API (D1422).
        let held = match caller {
            Some(_) => crate::services::flow_runs::holder_grants(db, org_id, user)
                .await?
                .filter(|(_, service)| !service || crate::services::flow_runs::service_may(right))
                .map(|(g, _)| g),
            None => iam::store::member_grants(db, org_id, user).await?,
        };
        let Some(grants) = held.filter(|g| g.can(right)) else {
            return Err(CallError::Denied(right));
        };
        if request.on_tables() {
            let reader = Reader {
                org_id,
                user,
                hide: Redaction::of(|p| grants.can(p))
                    .with_markings(db, org_id, user)
                    .await?,
                origin: &source,
            };
            let after = req.after.as_deref();
            // The Table is the one written in the node: a message never chooses what the
            // right of the person who deployed opens (D1374).
            let mut params = req.params.clone();
            for p in request.params.iter().filter(|p| p.kind == ParamKind::Table) {
                params.remove(&p.name);
                if let Some(table) = written.get(&p.name) {
                    params.insert(p.name.clone(), table.clone());
                }
            }
            return Ok(tables::run(db, store, reader, &request, &params, after).await?);
        }
    }
    let ask = Ask {
        source: &source,
        request_id: saved_id.as_deref().unwrap_or_default(),
        version,
        to: direct.as_ref().map_or(To::Connector, To::Direct),
        params: &req.params,
        after: req.after.as_deref(),
        undo: false,
    };
    Ok(run::run(db, ring, org_id, &request, ask).await?)
}

/// Deploy gate: the saved request and the connector exist, and the person deploying may
/// play them.
pub async fn deploy_violations(
    db: &DatabaseConnection,
    org: &crate::auth::OrgContext,
    graph: &FlowGraph,
) -> Result<Vec<FlowViolation>, sea_orm::DbErr> {
    let mut out = Vec::new();
    for n in &graph.nodes {
        let FlowNodeKind::NamedRequest { config } = &n.kind else {
            continue;
        };
        let mut wrong = |code: &str, message: &str, args: Value| {
            out.push(FlowViolation::with_args(
                Some(n.id.as_str()),
                code,
                message,
                args,
            ));
        };
        // The shape is the save check's to refuse.
        if config.check().is_some() {
            continue;
        }
        // An org's request changes under the flow unless its version is pinned (D1163).
        let unpinned = config
            .saved
            .as_ref()
            .is_some_and(|s| s.version.is_none() && uuid::Uuid::parse_str(&s.id).is_ok());
        let (request, _, direct) = match request_of(db, org.org.id, config.clone()).await {
            Ok(found) if !unpinned => found,
            Err(RequestError::Db(e)) => return Err(e),
            Err(RequestError::Invalid(_)) => {
                wrong(
                    "named_request_invalid",
                    "the node sends this request where it cannot go",
                    Value::Null,
                );
                continue;
            }
            _ => {
                wrong(
                    "named_request_unresolved",
                    "the node names no request of the organization at that version",
                    Value::Null,
                );
                continue;
            }
        };
        let from_message = |p: &&pnex_core::named_query::NamedParam| {
            let value = config.params.get(&p.name).and_then(Value::as_str);
            p.kind == ParamKind::Table && value.is_some_and(|v| v.starts_with('$'))
        };
        if request.params.iter().find(from_message).is_some() {
            wrong(
                "named_request_invalid",
                "the Table of a request is written in the node, a message never chooses it",
                Value::Null,
            );
            continue;
        }
        let Some(right) = right(&request, direct.is_some()) else {
            continue;
        };
        if !org.can(right) {
            wrong(
                err_codes::ACCESS_DENIED,
                "the person deploying may not play this request",
                json!({ "permission": right }),
            );
            continue;
        }
        if !request.on_tables() && !super::connector_fits(db, org.org.id, &request).await? {
            wrong(
                err_codes::NAMED_REQUEST_CONNECTOR_MISSING,
                "the organization has no connector of this name for this request",
                json!({ "connector": request.connector }),
            );
        }
    }
    Ok(out)
}
