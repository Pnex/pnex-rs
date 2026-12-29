//! Chains of agent runs (agents.md D713, D716, D718, D765–D768). A chain has one
//! budget (runs, rounds of one agent, model calls of all its runs) and holds at most one
//! subject among the active chains of the org. It runs one run at a time. When a run ends,
//! its summary is published once on the org channel for the `agent_run_finished` nodes.

use std::collections::BTreeMap;

use pnex_core::agent_chains::{
    AgentChain, AgentRunFinishedEvent, ChainLimits, ChainState, EXHAUSTED_LLM_CALLS,
    EXHAUSTED_ROUNDS, EXHAUSTED_RUNS,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::services::agent_runs::AgentRunError;
use crate::services::flow_events;

const ISO: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The ticket of the chain `run` belongs to (D1054); none outside a chain.
pub async fn ticket_of_run<C: ConnectionTrait>(
    db: &C,
    run: Uuid,
) -> Result<Option<pnex_core::agent_chains::WorkTicket>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT c.ticket FROM agent_runs a JOIN agent_chains c ON c.id = a.chain_id WHERE a.id = $1",
            vec![run.into()],
        ))
        .await?;
    Ok(row
        .and_then(|r| {
            r.try_get::<Option<serde_json::Value>>("", "ticket")
                .ok()
                .flatten()
        })
        .and_then(|v| serde_json::from_value(v).ok()))
}

/// Which chain a new run goes to.
#[derive(Debug, Clone)]
pub enum ChainPick {
    Join(Uuid),
    Open {
        subject: Option<String>,
        limits: ChainLimits,
        ticket: Option<pnex_core::agent_chains::WorkTicket>,
    },
}

/// Takes a place in a chain for a run of `agent`, inside the transaction that creates the
/// run: the chain row stays locked until it commits. Returns the chain and the model calls
/// the run may make, never above what the chain has left.
pub async fn take<C: ConnectionTrait>(
    txn: &C,
    org_id: i64,
    user_id: i64,
    agent: Option<Uuid>,
    pick: &ChainPick,
    llm_calls_max: i32,
) -> Result<(Uuid, i32), AgentRunError> {
    match pick {
        ChainPick::Open {
            subject,
            limits,
            ticket,
        } => {
            let id = Uuid::new_v4();
            let row = txn
                .query_one_raw(stmt(
                    "INSERT INTO agent_chains (id, org_id, subject, runs_max, llm_calls_max, rounds_max, created_by, ticket) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                     ON CONFLICT (org_id, subject) WHERE state = 'active' AND subject IS NOT NULL DO NOTHING \
                     RETURNING id",
                    vec![
                        id.into(),
                        org_id.into(),
                        subject.clone().into(),
                        limits.runs_max.into(),
                        limits.llm_calls_max.into(),
                        limits.rounds_max.into(),
                        user_id.into(),
                        ticket.as_ref().map(|t| serde_json::json!(t)).into(),
                    ],
                ))
                .await?;
            if row.is_some() {
                return Ok((id, llm_calls_max.min(limits.llm_calls_max)));
            }
            // The subject has its chain already: a repeated report joins it (D718).
            let held = txn
                .query_one_raw(stmt(
                    "SELECT id FROM agent_chains WHERE org_id = $1 AND subject = $2 AND state = 'active'",
                    vec![org_id.into(), subject.clone().into()],
                ))
                .await?
                .ok_or(AgentRunError::ChainBusy)?;
            Err(AgentRunError::SubjectTaken {
                chain_id: held.try_get("", "id")?,
            })
        }
        ChainPick::Join(id) => {
            let chain = txn
                .query_one_raw(stmt(
                    "SELECT state, runs_max, llm_calls_max, rounds_max FROM agent_chains \
                     WHERE org_id = $1 AND id = $2 FOR UPDATE",
                    vec![org_id.into(), (*id).into()],
                ))
                .await?
                .ok_or(AgentRunError::ChainNotFound)?;
            if chain.try_get::<String>("", "state")? != ChainState::Active.as_str() {
                return Err(AgentRunError::ChainClosed);
            }
            let used = txn
                .query_one_raw(stmt(
                    "SELECT count(*) AS runs, coalesce(sum(a.llm_calls), 0)::bigint AS llm_calls, \
                       count(*) FILTER (WHERE a.agent_id = $2) AS rounds, \
                       count(*) FILTER (WHERE j.state IN ('queued', 'running')) AS busy \
                     FROM agent_runs a JOIN runner_jobs j ON j.id = a.job_id WHERE a.chain_id = $1",
                    vec![(*id).into(), agent.into()],
                ))
                .await?
                .ok_or(AgentRunError::ChainNotFound)?;
            let n = |k: &str| used.try_get::<i64>("", k);
            if n("busy")? > 0 {
                return Err(AgentRunError::ChainBusy);
            }
            let max = |k: &str| chain.try_get::<i32>("", k).map(i64::from);
            let exhausted = |reason: &'static str| AgentRunError::ChainExhausted { reason };
            if n("runs")? >= max("runs_max")? {
                return Err(exhausted(EXHAUSTED_RUNS));
            }
            if agent.is_some() && n("rounds")? >= max("rounds_max")? {
                return Err(exhausted(EXHAUSTED_ROUNDS));
            }
            // No run of the chain is running: what the ended ones used is final.
            let left = max("llm_calls_max")? - n("llm_calls")?;
            if left <= 0 {
                return Err(exhausted(EXHAUSTED_LLM_CALLS));
            }
            Ok((*id, i64::from(llm_calls_max).min(left) as i32))
        }
    }
}

fn view(r: &QueryResult) -> Result<AgentChain, DbErr> {
    let state: String = r.try_get("", "state")?;
    Ok(AgentChain {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        subject: r.try_get("", "subject")?,
        state: ChainState::parse(&state)
            .ok_or_else(|| DbErr::Custom(format!("unknown chain state {state}")))?,
        limits: ChainLimits {
            runs_max: r.try_get("", "runs_max")?,
            llm_calls_max: r.try_get("", "llm_calls_max")?,
            rounds_max: r.try_get("", "rounds_max")?,
        },
        runs: r.try_get("", "runs")?,
        llm_calls: r.try_get("", "llm_calls")?,
        created_at: r.try_get("", "created_at")?,
        closed_at: r.try_get("", "closed_at")?,
    })
}

pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<AgentChain, AgentRunError> {
    let row = db
        .query_one_raw(stmt(
            &format!(
                "SELECT c.id, c.subject, c.state, c.runs_max, c.llm_calls_max, c.rounds_max, \
                   (SELECT count(*) FROM agent_runs a WHERE a.chain_id = c.id) AS runs, \
                   (SELECT coalesce(sum(a.llm_calls), 0)::bigint FROM agent_runs a WHERE a.chain_id = c.id) AS llm_calls, \
                   to_char(c.created_at AT TIME ZONE 'UTC', {ISO}) AS created_at, \
                   to_char(c.closed_at AT TIME ZONE 'UTC', {ISO}) AS closed_at \
                 FROM agent_chains c WHERE c.org_id = $1 AND c.id = $2"
            ),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(AgentRunError::ChainNotFound)?;
    Ok(view(&row)?)
}

/// A person's gesture: the chain takes no more runs and its subject is free (D718). A run
/// still running goes on; stopping it is its own gesture.
pub async fn close(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<AgentChain, AgentRunError> {
    let chain = get(db, org_id, id).await?;
    if chain.state == ChainState::Closed {
        return Err(AgentRunError::ChainClosed);
    }
    db.execute_raw(stmt(
        "UPDATE agent_chains SET state = 'closed', closed_at = now() \
         WHERE org_id = $1 AND id = $2 AND state = 'active'",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    get(db, org_id, id).await
}

/// The summary of the run behind ended job `job`, claimed once: `None` when it has no run,
/// has not ended, or was already published (D398 anti-storm).
pub async fn claim_finished<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    job: Uuid,
) -> Result<Option<AgentRunFinishedEvent>, DbErr> {
    let Some(r) = db
        .query_one_raw(stmt(
            "UPDATE agent_runs a SET finished_event_at = now() FROM runner_jobs j \
             WHERE j.id = a.job_id AND a.org_id = $1 AND a.job_id = $2 \
               AND a.finished_event_at IS NULL AND j.state NOT IN ('queued', 'running') \
             RETURNING a.id, a.agent_id, a.chain_id, a.llm_calls, a.error, a.merge_requests, j.state, j.outcome, j.exit_code, \
               a.flow_run_id, (SELECT f.flow_id FROM flow_runs f WHERE f.id = a.flow_run_id) AS flow_id",
            vec![org_id.into(), job.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    let run: Uuid = r.try_get("", "id")?;
    let chain: Option<Uuid> = r.try_get("", "chain_id")?;
    let subject = match chain {
        Some(c) => db
            .query_one_raw(stmt(
                "SELECT subject FROM agent_chains WHERE id = $1",
                vec![c.into()],
            ))
            .await?
            .map(|s| s.try_get::<Option<String>>("", "subject"))
            .transpose()?
            .flatten(),
        None => None,
    };
    let outputs: BTreeMap<String, String> = db
        .query_all_raw(stmt(
            "SELECT id, name FROM agent_artifacts WHERE org_id = $1 AND run_id = $2 AND state = 'ready'",
            vec![org_id.into(), run.into()],
        ))
        .await?
        .iter()
        .map(|o| Ok((o.try_get("", "name")?, o.try_get::<Uuid>("", "id")?.to_string())))
        .collect::<Result<_, DbErr>>()?;
    Ok(Some(AgentRunFinishedEvent {
        run_id: run.to_string(),
        agent_id: r
            .try_get::<Option<Uuid>>("", "agent_id")?
            .map(|u| u.to_string()),
        chain_id: chain.map(|u| u.to_string()),
        subject,
        state: r.try_get("", "state")?,
        outcome: r.try_get("", "outcome")?,
        exit_code: r.try_get("", "exit_code")?,
        error: r.try_get("", "error")?,
        llm_calls: r.try_get("", "llm_calls")?,
        outputs,
        recipe_id: None,
        extracts: BTreeMap::new(),
        texts: BTreeMap::new(),
        merge_requests: serde_json::from_value(r.try_get("", "merge_requests")?)
            .unwrap_or_default(),
        flow_id: r.try_get("", "flow_id")?,
        flow_run_id: r
            .try_get::<Option<Uuid>>("", "flow_run_id")?
            .map(|u| u.to_string()),
        ts_ms: chrono::Utc::now().timestamp_millis(),
    }))
}

/// Publishes the end of the run behind `job` to the deployed flows of the org.
pub async fn publish_finished(
    db: &DatabaseConnection,
    valkey: Option<redis::aio::ConnectionManager>,
    store: Option<&crate::services::artifact_store::S3Store>,
    org_id: i64,
    job: Uuid,
) -> Result<(), DbErr> {
    // Claimed and recorded together: a server that stops in between loses no end (D1294).
    let txn = db.begin().await?;
    let Some(mut event) = claim_finished(&txn, org_id, job).await? else {
        return Ok(());
    };
    if let Some(store) = store {
        event.texts = output_texts(store, org_id, &event).await;
    }
    flow_events::record(&txn, org_id, flow_events::AGENT_RUN, &event).await?;
    txn.commit().await?;
    flow_events::publish(db, valkey, org_id).await
}

/// Largest output a flow receives as text (D1053), as the `texts` of an `agent_run` node.
const OUTPUT_TEXT_MAX: u64 = 64 * 1024;

/// The outputs of the run that are short UTF-8 text, read from the store (D1053). An
/// output that is larger, binary or unreadable stays an artifact id only.
async fn output_texts(
    store: &crate::services::artifact_store::S3Store,
    org_id: i64,
    event: &AgentRunFinishedEvent,
) -> BTreeMap<String, String> {
    let run = Uuid::parse_str(&event.run_id).ok();
    let mut texts = BTreeMap::new();
    for (name, id) in &event.outputs {
        let Ok(id) = Uuid::parse_str(id) else {
            continue;
        };
        let key = crate::services::agent_artifacts::storage_key(org_id, run, id);
        if !matches!(store.size(&key).await, Ok(Some(n)) if n <= OUTPUT_TEXT_MAX) {
            continue;
        }
        if let Some(text) = store.get_bytes(&key).await.ok().flatten().and_then(as_text) {
            texts.insert(name.clone(), text);
        }
    }
    texts
}

/// UTF-8 without NUL: a tar output has NUL bytes in its headers.
fn as_text(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes).ok().filter(|t| !t.contains('\0'))
}

/// One message of a deployed `agent_run` node (D713). The runtime is untrusted: the agent,
/// the chain bounds and the deployer come from the database, the message gives values
/// only. The run acts within the rights of the person who deployed the flow, re-read now:
/// one who lost `agents:run` since then starts nothing (D757, R2).
pub async fn run_node(
    db: &DatabaseConnection,
    artifacts: crate::services::agent_artifacts::ArtifactSettings,
    store: Option<&crate::services::artifact_store::S3Store>,
    req: &pnex_core::agent_chains::AgentRunNodeRequest,
) -> Result<
    pnex_core::agent_chains::AgentRunNodeReply,
    crate::services::ontology::flow_nodes::NodeError,
> {
    use crate::services::agents::AgentError;
    use crate::services::ontology::flow_nodes::{deployed, NodeError};
    use pnex_core::agent_chains::{AgentRunNodeReply, NODE_PORT_REFUSED, NODE_PORT_STARTED};
    use pnex_core::err_codes;
    let pnex_core::FlowNodeKind::AgentRun { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    let refused = |code: &str, args: serde_json::Value| AgentRunNodeReply {
        port: NODE_PORT_REFUSED,
        code: Some(code.to_string()),
        args,
        ..Default::default()
    };
    let org_id = req.node.org_id;
    let deployer: Option<i64> = db
        .query_one_raw(stmt(
            "SELECT deployed_by FROM flows WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), req.node.flow_id.into()],
        ))
        .await?
        .map(|r| r.try_get("", "deployed_by"))
        .transpose()?
        .flatten();
    let grants = match deployer {
        Some(user) => crate::services::iam::store::member_grants(db, org_id, user).await?,
        None => None,
    };
    let (Some(user), Some(grants)) = (deployer, grants) else {
        return Ok(refused(err_codes::ACCESS_DENIED, serde_json::json!({})));
    };
    if !grants.can("agents:run") {
        return Ok(refused(
            err_codes::ACCESS_DENIED,
            serde_json::json!({ "permission": "agents:run" }),
        ));
    }
    let Ok(agent) = Uuid::parse_str(&config.agent_id) else {
        return Err(NodeError::NotDeployed);
    };
    // In a run of an exposed flow, the agent run answers its caller: it holds what both
    // hold (business-automation.md D1419).
    let flow_run = match crate::services::flow_runs::caller_of(db, &req.node).await {
        Ok(holder) => holder.zip(
            req.node
                .run_id
                .as_deref()
                .and_then(|r| Uuid::parse_str(r).ok()),
        ),
        Err(NodeError::OutsideRun) => {
            return Ok(refused(
                err_codes::FLOW_API_OUTSIDE_RUN,
                serde_json::json!({}),
            ))
        }
        Err(e) => return Err(e),
    }
    .map(|(holder, run)| (run, holder));
    crate::services::ontology::flow_nodes::spend(org_id)?;
    // Only the inputs the deployed node maps; the run checks they are ready artifacts.
    let mut inputs: Vec<pnex_core::agent_runs::ArtifactInput> = config
        .inputs
        .keys()
        .filter_map(|name| {
            req.inputs
                .get(name)
                .map(|id| pnex_core::agent_runs::ArtifactInput {
                    name: name.clone(),
                    artifact_id: id.clone(),
                })
        })
        .collect();
    // A text the deployed node maps becomes an input artifact, written by the deployer.
    for name in config.texts.keys() {
        let Some(text) = req.texts.get(name) else {
            continue;
        };
        if text.len() > pnex_core::agent_chains::TEXT_INPUT_MAX {
            return Ok(refused(
                err_codes::FIELD_INVALID_BODY,
                serde_json::json!({ "field": format!("texts.{name}"), "token": "too_large" }),
            ));
        }
        let Some(store) = store else {
            return Ok(refused(err_codes::FLOW_RUNTIME, serde_json::json!({})));
        };
        let body = futures_util::stream::iter([Ok::<_, std::io::Error>(bytes::Bytes::from(
            text.clone().into_bytes(),
        ))]);
        let artifact = match crate::services::agent_artifacts::upload(
            db,
            store,
            artifacts,
            org_id,
            user,
            name,
            pnex_core::agent_runs::ArtifactForm::File,
            body,
        )
        .await
        {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!(org_id, error = ?e, "agent_run node text not kept");
                return Ok(refused(err_codes::FLOW_RUNTIME, serde_json::json!({})));
            }
        };
        inputs.push(pnex_core::agent_runs::ArtifactInput {
            name: name.clone(),
            artifact_id: artifact.id.to_string(),
        });
    }
    let joins = req.chain_id.is_some();
    // Only when the deployed node maps a ticket; a joined chain keeps its own.
    let ticket = match (&req.ticket, config.ticket_from.is_empty() || joins) {
        (Some(v), false) => match serde_json::from_value(v.clone()) {
            Ok(t) => Some(t),
            Err(_) => {
                return Ok(refused(
                    err_codes::FIELD_INVALID_BODY,
                    serde_json::json!({ "field": "ticket", "token": "invalid" }),
                ))
            }
        },
        _ => None,
    };
    // Only the parameters the deployed node maps (R5).
    let prompts = config
        .prompts
        .iter()
        .filter_map(|mapped| {
            let sent = req
                .prompts
                .iter()
                .find(|p| p.prompt_id == mapped.prompt_id)?;
            let mut sent = sent.clone();
            sent.params.retain(|k, _| mapped.params.contains_key(k));
            Some(sent)
        })
        .collect();
    let start = pnex_core::agents::AgentRunStart {
        inputs,
        prompts,
        chain_id: req.chain_id.clone(),
        subject: if joins { None } else { req.subject.clone() },
        chain_limits: if joins { None } else { Some(config.limits) },
        ticket,
        ..Default::default()
    };
    let started = crate::services::agents::start_run(
        db,
        artifacts,
        org_id,
        user,
        agent,
        &start,
        flow_run,
        (config.types.clone(), config.actions.clone()),
    )
    .await;
    let (code, args) = match started {
        Ok(run) => {
            return Ok(AgentRunNodeReply {
                port: NODE_PORT_STARTED,
                run_id: Some(run.id),
                chain_id: run.chain_id,
                ..Default::default()
            });
        }
        Err(AgentError::Run(AgentRunError::SubjectTaken { chain_id })) => {
            return Ok(AgentRunNodeReply {
                port: NODE_PORT_STARTED,
                chain_id: Some(chain_id.to_string()),
                joined: true,
                ..Default::default()
            });
        }
        Err(AgentError::Invalid { field, token }) => (
            err_codes::FIELD_INVALID_BODY,
            serde_json::json!({ "field": field, "token": token }),
        ),
        Err(AgentError::Run(AgentRunError::Invalid { field, token })) => (
            err_codes::FIELD_INVALID_BODY,
            serde_json::json!({ "field": field, "token": token }),
        ),
        Err(AgentError::NotFound) => (err_codes::AGENT_NOT_FOUND, serde_json::json!({})),
        Err(AgentError::ProviderNotFound) => {
            (err_codes::AGENT_PROVIDER_NOT_FOUND, serde_json::json!({}))
        }
        Err(AgentError::Run(e)) => match e {
            AgentRunError::ChainNotFound => {
                (err_codes::AGENT_CHAIN_NOT_FOUND, serde_json::json!({}))
            }
            AgentRunError::ChainClosed => (err_codes::AGENT_CHAIN_CLOSED, serde_json::json!({})),
            AgentRunError::ChainExhausted { reason } => (
                err_codes::AGENT_CHAIN_EXHAUSTED,
                serde_json::json!({ "reason": reason }),
            ),
            AgentRunError::ChainBusy => (err_codes::AGENT_CHAIN_BUSY, serde_json::json!({})),
            AgentRunError::ArtifactNotFound => {
                (err_codes::AGENT_ARTIFACT_NOT_FOUND, serde_json::json!({}))
            }
            AgentRunError::EnvironmentNotFound => {
                (err_codes::ENVIRONMENT_NOT_FOUND, serde_json::json!({}))
            }
            AgentRunError::NoActiveBuild => {
                (err_codes::AGENT_RUN_NO_ACTIVE_BUILD, serde_json::json!({}))
            }
            AgentRunError::ScanRefused { breaches } => (
                err_codes::ENVIRONMENT_SCAN_REFUSED,
                serde_json::json!({ "breaches": breaches.to_string() }),
            ),
            AgentRunError::Db(e) => return Err(e.into()),
            other => {
                tracing::warn!(org_id, error = ?other, "agent_run node refused");
                (err_codes::AGENT_RUN_NOT_FOUND, serde_json::json!({}))
            }
        },
        Err(AgentError::Db(e)) => return Err(e.into()),
        Err(other) => {
            tracing::warn!(org_id, error = ?other, "agent_run node refused");
            (err_codes::AGENT_NOT_FOUND, serde_json::json!({}))
        }
    };
    Ok(refused(code, args))
}

#[cfg(test)]
mod tests {
    use super::as_text;

    #[test]
    fn only_utf8_without_nul_is_text() {
        assert_eq!(
            as_text(b"Which status code?".to_vec()).as_deref(),
            Some("Which status code?")
        );
        assert_eq!(as_text(vec![0xff, 0xfe]), None);
        assert_eq!(as_text(b"report\0\0ustar".to_vec()), None);
    }
}
