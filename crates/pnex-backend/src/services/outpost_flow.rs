//! The `outpost_read` node of a flow (it-operations.md D1500). The runtime is untrusted: it
//! names its place in a deployed flow and gives values; the outpost and the read come from
//! the deployed graph. Same service, caps and journals as for a person.

use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::agents::canonical;
use pnex_core::err_codes;
use pnex_core::flow::{FlowGraph, FlowNodeKind, FlowViolation};
use pnex_core::ontology::proposal::ProposalStatus;
use pnex_core::outpost_read::{
    FlowOutpostRead, FlowReadReply, FlowReadState, OutpostReadConfig, CASE_KEY_MAX, RIGHT,
};
use pnex_core::outposts::{
    OutpostActionCreate, OutpostActionState, OutpostActionView, OutpostRead, OutpostView,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::ontology::flow_nodes::{actor, deployed, spend, NodeError};
use super::ontology::{cases::watch, proposals, Actor, OntologyError};
use super::outposts::{self, OutpostError};

/// A read lasts 60 s at most in a policy, and an outpost asks for work every few seconds.
const WAIT: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(500);
/// How long a decision answers the same read of the same case: a flow that comes back every
/// quarter of an hour never asks a person twice.
const DECISION_HOLDS: &str = "24 hours";
/// Room left for the name of the flow in the reason a person reads.
const TITLE_SHOWN: usize = 200;

type Res<T> = Result<T, NodeError>;

fn db_error(e: OutpostError) -> NodeError {
    match e {
        OutpostError::Db(e) => e.into(),
        _ => OntologyError::NotFound.into(),
    }
}

fn announced<'a>(outpost: &'a OutpostView, c: &OutpostReadConfig) -> Option<&'a OutpostRead> {
    outpost
        .reads
        .iter()
        .find(|r| r.name == c.read && r.version == c.version)
}

/// The live outpost of an environment.
async fn outpost_of(
    db: &DatabaseConnection,
    org_id: i64,
    environment: &str,
) -> Result<Option<OutpostView>, DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM outposts \
             WHERE org_id = $1 AND environment = $2 AND revoked_at IS NULL",
            [org_id.into(), environment.into()],
        ))
        .await?;
    let Some(row) = row else { return Ok(None) };
    match outposts::get(db, org_id, row.try_get("", "id")?).await {
        Ok(o) => Ok(Some(o)),
        Err(OutpostError::Db(e)) => Err(e),
        Err(_) => Ok(None),
    }
}

/// Deploy gate: the outpost exists, announces the read, and the person deploying may run it.
pub async fn deploy_violations(
    db: &DatabaseConnection,
    org: &crate::auth::OrgContext,
    graph: &FlowGraph,
) -> Result<Vec<FlowViolation>, DbErr> {
    let mut out = Vec::new();
    for n in &graph.nodes {
        let FlowNodeKind::OutpostRead { config } = &n.kind else {
            continue;
        };
        // The shape is the save check's to refuse.
        if config.check().is_some() {
            continue;
        }
        let (code, message, args) = if !org.can(RIGHT) {
            (
                err_codes::ACCESS_DENIED,
                "the person deploying may not run the reads of an outpost",
                json!({ "permission": RIGHT }),
            )
        } else {
            let outpost = outpost_of(db, org.org.id, &config.outpost).await?;
            if outpost.is_some_and(|o| announced(&o, config).is_some()) {
                continue;
            }
            (
                "outpost_read_unresolved",
                "no outpost of this environment announces this read at this version",
                json!({ "outpost": config.outpost, "read": config.read, "version": config.version }),
            )
        };
        out.push(FlowViolation::with_args(
            Some(n.id.as_str()),
            code,
            message,
            args,
        ));
    }
    Ok(out)
}

fn not_read(case_id: Option<Uuid>, code: &str) -> FlowReadReply {
    FlowReadReply {
        code: Some(code.into()),
        case_id: case_id.map(|c| c.to_string()),
        ..Default::default()
    }
}

pub async fn read(ctx: &AppContext, req: &FlowOutpostRead) -> Res<FlowReadReply> {
    let (db, org_id) = (&ctx.db, req.node.org_id);
    let FlowNodeKind::OutpostRead { config } = deployed(db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    let actor = actor(db, &req.node).await?;
    // The right of the person who deployed, as it is now.
    let Some(user) = super::provenance::launcher(db, &actor.source_ref).await? else {
        return Ok(not_read(None, err_codes::ACCESS_DENIED));
    };
    let grants = super::iam::store::member_grants(db, org_id, user).await?;
    if !grants.is_some_and(|g| g.can(RIGHT)) {
        return Ok(not_read(None, err_codes::ACCESS_DENIED));
    }
    let key = req.case_key.trim();
    if key.is_empty() || key.chars().count() > CASE_KEY_MAX || key.contains('\0') {
        return Ok(not_read(None, "outpost-read-case-key"));
    }
    spend(org_id)?;
    let title: String = req
        .case_title
        .replace('\0', "")
        .trim()
        .chars()
        .take(CASE_KEY_MAX)
        .collect();
    let case_id = watch::case_of_key(db, org_id, &actor, key, &title).await?;
    // A marked case the deployer may not see: refused, and its id never leaves.
    if outposts::case_hidden(db, org_id, user, case_id).await? {
        return Ok(not_read(None, err_codes::ACCESS_DENIED));
    }
    let refused = |code: &str| Ok(not_read(Some(case_id), code));

    let Some(outpost) = outpost_of(db, org_id, &config.outpost).await? else {
        return refused(err_codes::OUTPOST_NOT_FOUND);
    };
    let Some(announced) = announced(&outpost, &config) else {
        return refused(pnex_core::err_codes::OUTPOST_READ_UNKNOWN);
    };
    let body = OutpostActionCreate {
        name: config.read.clone(),
        version: config.version,
        case_id: case_id.to_string(),
        params: req.params.clone(),
    };
    if outposts::check_read(db, org_id, user, &body)
        .await?
        .is_err()
    {
        return refused(pnex_core::err_codes::OUTPOST_READ_PARAMS);
    }
    let action = if announced.approval {
        let about = if title.is_empty() { key } else { &title };
        match approved(ctx, req, &outpost, &actor, user, &body, about).await? {
            Ok(action) => action,
            Err(reply) => return Ok(*reply),
        }
    } else if !outpost.online {
        return refused(pnex_core::err_codes::OUTPOST_OFFLINE);
    } else {
        let id = Uuid::parse_str(&outpost.id).map_err(|_| OntologyError::NotFound)?;
        match outposts::ask(db, org_id, id, &actor.source_ref, case_id, &body).await {
            Ok(a) => a,
            // A rule of the org came in between: the next message files the request.
            Err(OutpostError::ApprovalRequired) => {
                return refused(err_codes::OUTPOST_APPROVAL_REQUIRED)
            }
            Err(e) => return Err(db_error(e)),
        }
    };
    let id = Uuid::parse_str(&action.id).map_err(|_| OntologyError::NotFound)?;
    let ended = ended(db, org_id, id, action).await?;
    // As the setting is now: it may have been closed during the wait.
    let now = outpost_of(db, org_id, &config.outpost).await?;
    let open = now.is_some_and(|o| o.rows_open(&ended.name, ended.version));
    Ok(reply(ended, open))
}

/// Waits for the end of a read, `WAIT` at most.
async fn ended(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    mut action: OutpostActionView,
) -> Res<OutpostActionView> {
    use OutpostActionState::{Claimed, Queued};
    let deadline = tokio::time::Instant::now() + WAIT;
    while matches!(action.state, Queued | Claimed) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
        action = outposts::get_action(db, org_id, id)
            .await
            .map_err(db_error)?;
    }
    Ok(action)
}

/// What the flow may know of a read: never its rows, nor the names of what it looked at,
/// while the outpost keeps them from the AI.
fn reply(a: OutpostActionView, rows_open: bool) -> FlowReadReply {
    use OutpostActionState::{Claimed, Expired, Failed, Lost, Queued, Refused, Succeeded};
    let why = match a.state {
        Succeeded => None,
        Queued | Claimed => Some("outpost-read-timeout"),
        Expired => Some("outpost-read-expired"),
        Lost => Some("outpost-read-lost"),
        Refused => Some("outpost-read-refused"),
        Failed => Some("outpost-read-failed"),
    };
    let rows = a.rows.filter(|_| rows_open && why.is_none());
    FlowReadReply {
        state: if why.is_none() {
            FlowReadState::Succeeded
        } else {
            FlowReadState::NotRead
        },
        // The outpost says it better when it says it.
        code: why.map(|w| a.code.unwrap_or_else(|| w.into())),
        case_id: Some(a.case_id),
        read_id: Some(a.id),
        proposal_id: a.proposal_id,
        row_count: a.row_count,
        truncated: a.truncated,
        rows_withheld: why.is_none() && rows.is_none(),
        rows,
    }
}

/// The last request of this flow for the same read of the same case, and whether it still
/// answers: open, or decided a short time ago.
async fn last_request(
    db: &DatabaseConnection,
    req: &FlowOutpostRead,
    outpost: &OutpostView,
    body: &OutpostActionCreate,
) -> Result<Option<(Uuid, bool)>, DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                "SELECT id, status = 'proposed' OR (status IN ('accepted', 'rejected') \
                   AND coalesce(decided_at > now() - interval '{DECISION_HOLDS}', false)) AS still_answers \
                 FROM proposals \
                 WHERE org_id = $1 AND kind = 'outpost_read' AND type_key = $2 \
                   AND target_id = $3 AND origin LIKE $4 AND vals->>'outpost_id' = $5 \
                   AND vals->'version' = $6 AND vals->'params' = $7 \
                 ORDER BY created_at DESC LIMIT 1"
            ),
            [
                req.node.org_id.into(),
                body.name.clone().into(),
                body.case_id.clone().into(),
                format!("flow:{}@%", req.node.flow_id).into(),
                outpost.id.clone().into(),
                json!(body.version).into(),
                json!(body.params).into(),
            ],
        ))
        .await?;
    row.map(|r| Ok((r.try_get("", "id")?, r.try_get("", "still_answers")?)))
        .transpose()
}

/// A read that wants an approval: what its last request became, or a new one in the inbox.
async fn approved(
    ctx: &AppContext,
    req: &FlowOutpostRead,
    outpost: &OutpostView,
    actor: &Actor,
    user: i64,
    body: &OutpostActionCreate,
    about: &str,
) -> Res<Result<OutpostActionView, Box<FlowReadReply>>> {
    let (db, org_id) = (&ctx.db, req.node.org_id);
    let sql = |text: String, values: Vec<sea_orm::Value>| {
        Statement::from_sql_and_values(DatabaseBackend::Postgres, text, values)
    };
    let waiting = |proposal: String| {
        Ok(Err(Box::new(FlowReadReply {
            state: FlowReadState::WaitingForApproval,
            code: Some(err_codes::OUTPOST_APPROVAL_REQUIRED.into()),
            case_id: Some(body.case_id.clone()),
            proposal_id: Some(proposal),
            ..Default::default()
        })))
    };
    let last = last_request(db, req, outpost, body).await?;
    if let Some((id, _)) = last.as_ref().filter(|(_, answers)| *answers) {
        let p = proposals::get(db, org_id, *id).await?;
        match p.status {
            ProposalStatus::Proposed => return waiting(p.id),
            ProposalStatus::Accepted => {
                let action = db
                    .query_one_raw(sql(
                        "SELECT id FROM outpost_actions WHERE org_id = $1 AND proposal_id = $2"
                            .into(),
                        vec![org_id.into(), (*id).into()],
                    ))
                    .await?;
                if let Some(a) = action {
                    use OutpostActionState::{Claimed, Queued, Succeeded};
                    let read = outposts::get_action(db, org_id, a.try_get("", "id")?)
                        .await
                        .map_err(db_error)?;
                    // An agreement whose read brought no answer is spent: ask again.
                    if matches!(read.state, Queued | Claimed | Succeeded) {
                        return Ok(Ok(read));
                    }
                }
            }
            _ => {
                return Ok(Err(Box::new(FlowReadReply {
                    code: Some("outpost-read-rejected".into()),
                    case_id: Some(body.case_id.clone()),
                    proposal_id: Some(p.id),
                    ..Default::default()
                })))
            }
        }
    }
    let name: String = db
        .query_one_raw(sql(
            "SELECT name FROM flows WHERE id = $1".into(),
            vec![req.node.flow_id.into()],
        ))
        .await?
        .ok_or(NodeError::NotDeployed)?
        .try_get("", "name")?;
    let short = |s: &str| s.chars().take(TITLE_SHOWN).collect::<String>();
    let reason = format!("{} · {}", short(&name), short(about));
    // Two messages at once follow the same request: the table keeps one of their successors.
    let same = json!([
        req.node.flow_id,
        outpost.id,
        body.name,
        body.version,
        canonical(&json!(body.params)),
        last.map(|(id, _)| id),
    ]);
    let scope = format!("|{}", hex::encode(Sha256::digest(same.to_string())));
    let origin = &actor.source_ref;
    let p = match outposts::propose(db, org_id, outpost, user, origin, body, &reason, &scope).await
    {
        Err(OntologyError::NotFound) => {
            let (id, _) = last_request(db, req, outpost, body)
                .await?
                .ok_or(OntologyError::NotFound)?;
            return waiting(id.to_string());
        }
        p => p?,
    };
    outposts::hand_to_validator(db, Some(ctx), org_id, outpost, &p).await?;
    waiting(p.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(state: OutpostActionState, code: Option<&str>) -> OutpostActionView {
        serde_json::from_value(json!({
            "id": "r", "outpost_id": "o", "environment": "client-a", "name": "pods", "version": 1,
            "params": {}, "requested_by": "flow:1@1:n", "case_id": "c", "state": state,
            "code": code, "row_count": 0, "truncated": false, "rows": [], "duration_ms": 1,
            "created_at": "", "finished_at": null,
        }))
        .unwrap()
    }

    #[test]
    fn nothing_found_is_not_nothing_read() {
        use OutpostActionState::{Failed, Lost, Succeeded};
        let found = reply(action(Succeeded, None), true);
        assert_eq!(
            (found.state, found.code, found.rows),
            (FlowReadState::Succeeded, None, Some(vec![]))
        );
        let hidden = reply(action(Succeeded, None), false);
        assert_eq!(
            (hidden.row_count, hidden.rows, hidden.rows_withheld),
            (Some(0), None, true)
        );
        let lost = reply(action(Lost, None), true);
        assert_eq!(
            (lost.state, lost.code.as_deref()),
            (FlowReadState::NotRead, Some("outpost-read-lost"))
        );
        let failed = reply(action(Failed, Some("target_down")), true);
        assert_eq!(failed.code.as_deref(), Some("target_down"));
    }
}
