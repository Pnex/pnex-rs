//! Who decides a proposal and by when (proposals.md D1063): the assignee a producer
//! names, the due date and its escalation, the expiry, and a hand-over by a person.

use std::collections::HashMap;
use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::proposal::{Assignee, AssigneeKind, AssigneeView, Routing, RoutingUpdate};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

use super::{invalid, OntologyError, Result};
use crate::services::iam::managed_roles;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// Refuses delays out of order and anyone who is not of the org. A validator agent is named
/// by a setting of the org only (`agents`, D563).
pub async fn check<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    routing: &Routing,
    agents: bool,
) -> Result<()> {
    if let Some(f) = routing.check() {
        return Err(invalid(format!("routing.{f}"), FIELD_INVALID));
    }
    for (field, a) in [
        ("routing.assignee", &routing.assignee),
        ("routing.escalate_to", &routing.escalate_to),
    ] {
        if let Some(a) = a {
            check_assignee(db, org_id, a, field).await?;
        }
    }
    for s in &routing.approval {
        if s.who.kind == AssigneeKind::Agent && !agents {
            return Err(invalid("routing.approval", FIELD_INVALID));
        }
        check_assignee(db, org_id, &s.who, "routing.approval").await?;
    }
    Ok(())
}

/// Forgets who is told when they left the org since the rule was set: the request still
/// waits in the inbox. An approval step never goes away alone: filing is refused until an
/// admin names someone else.
pub async fn forget_gone<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    routing: &mut Routing,
) -> Result<()> {
    for told in [&mut routing.assignee, &mut routing.escalate_to] {
        let Some(who) = told.as_ref() else { continue };
        match check_assignee(db, org_id, who, "routing").await {
            Err(OntologyError::Invalid { .. }) => *told = None,
            checked => checked?,
        }
    }
    Ok(())
}

/// Refuses an assignee that is not a member, a team or a role of the org (`field`).
pub async fn check_assignee<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    a: &Assignee,
    field: &str,
) -> Result<()> {
    let r = a.reference.trim();
    let found =
        match a.kind {
            AssigneeKind::User => match r.parse::<i64>() {
                Ok(user) => exists(
                    db,
                    "SELECT 1 AS x FROM organization_members WHERE org_id = $1 AND user_id = $2",
                    vec![org_id.into(), user.into()],
                )
                .await?,
                Err(_) => false,
            },
            AssigneeKind::Team => match Uuid::parse_str(r) {
                Ok(team) => {
                    exists(
                        db,
                        "SELECT 1 AS x FROM iam_teams WHERE org_id = $1 AND id = $2",
                        vec![org_id.into(), team.into()],
                    )
                    .await?
                }
                Err(_) => false,
            },
            AssigneeKind::Role => {
                managed_roles().iter().any(|m| m.key == r)
                    || exists(
                        db,
                        "SELECT 1 AS x FROM iam_roles WHERE org_id = $1 AND key = $2",
                        vec![org_id.into(), r.into()],
                    )
                    .await?
            }
            AssigneeKind::Agent => match Uuid::parse_str(r) {
                Ok(agent) => {
                    exists(
                        db,
                        "SELECT 1 AS x FROM agents WHERE org_id = $1 AND id = $2 \
                           AND spec->>'level' = 'internal'",
                        vec![org_id.into(), agent.into()],
                    )
                    .await?
                }
                Err(_) => false,
            },
        };
    if found {
        Ok(())
    } else {
        Err(invalid(field, FIELD_INVALID))
    }
}

async fn exists<C: ConnectionTrait>(
    db: &C,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> Result<bool> {
    Ok(db.query_one_raw(stmt(sql, values)).await?.is_some())
}

/// Current names of the assignees, by kind and reference. A managed role is named by
/// its key (the UI translates it); a removed member, team or role keeps its reference.
pub async fn names<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    refs: &[(AssigneeKind, String)],
) -> Result<HashMap<(AssigneeKind, String), String>> {
    let pick = |k: AssigneeKind| -> Vec<String> {
        refs.iter()
            .filter(|(kind, _)| *kind == k)
            .map(|(_, r)| r.clone())
            .collect()
    };
    let mut out = HashMap::new();
    let mut read = |kind: AssigneeKind, rows: Vec<sea_orm::QueryResult>| {
        for row in rows {
            if let (Ok(r), Ok(n)) = (
                row.try_get::<String>("", "r"),
                row.try_get::<String>("", "n"),
            ) {
                out.insert((kind, r), n);
            }
        }
    };
    let users: Vec<i64> = pick(AssigneeKind::User)
        .iter()
        .filter_map(|r| r.parse().ok())
        .collect();
    if !users.is_empty() {
        read(
            AssigneeKind::User,
            db.query_all_raw(stmt(
                "SELECT u.id::text AS r, u.full_name AS n FROM users u \
                 JOIN organization_members m ON m.user_id = u.id AND m.org_id = $1 \
                 WHERE u.id = ANY($2)",
                vec![org_id.into(), users.into()],
            ))
            .await?,
        );
    }
    let teams: Vec<Uuid> = pick(AssigneeKind::Team)
        .iter()
        .filter_map(|r| Uuid::parse_str(r).ok())
        .collect();
    if !teams.is_empty() {
        read(
            AssigneeKind::Team,
            db.query_all_raw(stmt(
                "SELECT id::text AS r, name AS n FROM iam_teams WHERE org_id = $1 AND id = ANY($2)",
                vec![org_id.into(), teams.into()],
            ))
            .await?,
        );
    }
    let agents: Vec<Uuid> = pick(AssigneeKind::Agent)
        .iter()
        .filter_map(|r| Uuid::parse_str(r).ok())
        .collect();
    if !agents.is_empty() {
        read(
            AssigneeKind::Agent,
            db.query_all_raw(stmt(
                "SELECT id::text AS r, name AS n FROM agents WHERE org_id = $1 AND id = ANY($2)",
                vec![org_id.into(), agents.into()],
            ))
            .await?,
        );
    }
    let roles = pick(AssigneeKind::Role);
    if !roles.is_empty() {
        read(
            AssigneeKind::Role,
            db.query_all_raw(stmt(
                "SELECT key AS r, name AS n FROM iam_roles WHERE org_id = $1 AND key = ANY($2)",
                vec![org_id.into(), roles.into()],
            ))
            .await?,
        );
    }
    Ok(out)
}

/// The view of one assignee read from a row's `kind` and `ref` columns.
pub fn view(
    kind: Option<String>,
    reference: Option<String>,
    names: &HashMap<(AssigneeKind, String), String>,
) -> Option<AssigneeView> {
    let kind = AssigneeKind::parse(&kind?)?;
    let reference = reference?;
    let name = names
        .get(&(kind, reference.clone()))
        .cloned()
        .unwrap_or_else(|| reference.clone());
    Some(AssigneeView {
        kind,
        reference,
        name,
    })
}

/// Hands an open proposal to someone else, or moves its due date (`proposals:decide`).
/// A decided, superseded or expired proposal is refused (`proposal-decided`).
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    u: &RoutingUpdate,
) -> Result<()> {
    if let Some(a) = &u.assignee {
        if a.kind == AssigneeKind::Agent {
            return Err(invalid("assignee", FIELD_INVALID));
        }
        check_assignee(db, org_id, a, "assignee").await?;
    }
    let due = match u.due_at.as_deref() {
        None => None,
        Some(d) => Some(
            chrono::DateTime::parse_from_rfc3339(d)
                .map_err(|_| invalid("due_at", FIELD_INVALID))?
                .with_timezone(&chrono::Utc),
        ),
    };
    let done = db
        .execute_raw(stmt(
            "UPDATE proposals SET \
               assignee_kind = coalesce($3, assignee_kind), \
               assignee_ref = coalesce($4, assignee_ref), \
               due_at = coalesce($5, due_at), \
               escalated_at = CASE WHEN $5 IS NULL THEN escalated_at ELSE NULL END \
             WHERE id = $1 AND org_id = $2 AND status = 'proposed'",
            vec![
                id.into(),
                org_id.into(),
                u.assignee.as_ref().map(|a| a.kind.as_str()).into(),
                u.assignee
                    .as_ref()
                    .map(|a| a.reference.trim().to_string())
                    .into(),
                due.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 1 {
        // The new assignee is told, as when the proposal was filed.
        if u.assignee.is_some() {
            let row = db
                .query_one_raw(stmt(
                    "SELECT id, org_id, assignee_kind, assignee_ref, \
                       coalesce(title, type_key) AS title, due_at FROM proposals WHERE id = $1",
                    vec![id.into()],
                ))
                .await?;
            tell_rows(db, "proposal_request", &row.into_iter().collect::<Vec<_>>()).await;
        }
        return Ok(());
    }
    // Missing in this org, or no longer open.
    match exists(
        db,
        "SELECT 1 AS x FROM proposals WHERE id = $1 AND org_id = $2",
        vec![id.into(), org_id.into()],
    )
    .await?
    {
        true => Err(OntologyError::ProposalDecided),
        false => Err(OntologyError::NotFound),
    }
}

/// What one pass did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    pub reminded: u64,
    pub expired: u64,
    pub escalated: u64,
}

/// The members a notice to an assignee reaches: the member, a team's members, or
/// whoever holds the role (by membership, or assigned to them or to their team).
pub async fn users_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    kind: AssigneeKind,
    reference: &str,
) -> Result<Vec<i64>> {
    let r = reference.trim();
    let rows = match kind {
        AssigneeKind::User => return Ok(r.parse().map(|u| vec![u]).unwrap_or_default()),
        // An agent answers through its validation run, never through a member's bell.
        AssigneeKind::Agent => return Ok(Vec::new()),
        AssigneeKind::Team => {
            let Ok(team) = Uuid::parse_str(r) else {
                return Ok(Vec::new());
            };
            db.query_all_raw(stmt(
                "SELECT tm.user_id FROM iam_team_members tm JOIN iam_teams t ON t.id = tm.team_id \
                 WHERE t.org_id = $1 AND t.id = $2",
                vec![org_id.into(), team.into()],
            ))
            .await?
        }
        AssigneeKind::Role => {
            db.query_all_raw(stmt(
                "SELECT user_id FROM organization_members WHERE org_id = $1 AND role::text = $2 \
                 UNION SELECT a.user_id FROM iam_assignments a \
                   LEFT JOIN iam_roles r ON r.id = a.role_id \
                   WHERE a.org_id = $1 AND a.user_id IS NOT NULL \
                     AND coalesce(a.managed_role, r.key) = $2 \
                 UNION SELECT tm.user_id FROM iam_assignments a \
                   JOIN iam_team_members tm ON tm.team_id = a.team_id \
                   LEFT JOIN iam_roles r ON r.id = a.role_id \
                   WHERE a.org_id = $1 AND coalesce(a.managed_role, r.key) = $2",
                vec![org_id.into(), r.into()],
            ))
            .await?
        }
    };
    Ok(rows
        .iter()
        .filter_map(|row| row.try_get::<i64>("", "user_id").ok())
        .collect())
}

/// Puts a notice (`notice` = `proposal_request`, `proposal_reminder`…) in the bell of
/// each member the assignee reaches. Never fails the proposal: a failure is logged.
#[allow(clippy::too_many_arguments)]
pub async fn tell<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    proposal: Uuid,
    notice: &str,
    kind: AssigneeKind,
    reference: &str,
    title: &str,
    due_at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
) {
    let told = async {
        let users = users_of(db, org_id, kind, reference).await?;
        let mut args = serde_json::Map::new();
        args.insert("title".into(), title.into());
        if let Some(d) = due_at {
            args.insert("due_at".into(), d.to_rfc3339().into());
        }
        let subject = format!("proposal:{proposal}");
        let link = Some("/proposals");
        let told = crate::services::notices::notify(
            db,
            org_id,
            &users,
            notice,
            &args,
            link,
            Some(&subject),
        )
        .await?;
        let team = match kind {
            AssigneeKind::Team => Uuid::parse_str(reference).ok(),
            _ => None,
        };
        crate::services::notice_sends::enqueue(
            db,
            org_id,
            &told,
            team,
            notice,
            &args,
            link,
            Some(&subject),
        )
        .await
        .map_err(OntologyError::from)
    }
    .await;
    if let Err(e) = told {
        tracing::warn!(error = %e, notice, "proposal notice not written");
    }
}

/// Tells the assignee of each row a sweep returned.
async fn tell_rows<C: ConnectionTrait>(db: &C, notice: &str, rows: &[sea_orm::QueryResult]) {
    for row in rows {
        let (Ok(id), Ok(org_id), Ok(Some(kind)), Ok(Some(reference)), Ok(title)) = (
            row.try_get::<Uuid>("", "id"),
            row.try_get::<i64>("", "org_id"),
            row.try_get::<Option<String>>("", "assignee_kind"),
            row.try_get::<Option<String>>("", "assignee_ref"),
            row.try_get::<String>("", "title"),
        ) else {
            continue;
        };
        let Some(kind) = AssigneeKind::parse(&kind) else {
            continue;
        };
        let due = row
            .try_get::<Option<sea_orm::prelude::DateTimeWithTimeZone>>("", "due_at")
            .ok()
            .flatten();
        tell(db, org_id, id, notice, kind, &reference, &title, due).await;
    }
}

/// Reminds the assignees whose reminder time passed, expires the open proposals past
/// `expires_at` (their fingerprint is freed: the same value may be proposed again),
/// then hands those past `due_at` to `escalate_to`, once; each step tells the assignee.
/// Idempotent and safe on several servers: a row is claimed by the update that
/// returns it.
pub async fn sweep<C: ConnectionTrait>(db: &C) -> Result<Swept> {
    const RETURNING: &str =
        "RETURNING id, org_id, assignee_kind, assignee_ref, coalesce(title, type_key) AS title, \
         due_at";
    let reminded = db
        .query_all_raw(stmt(
            &format!(
                "UPDATE proposals SET reminded_at = now() \
                 WHERE status = 'proposed' AND remind_at <= now() AND reminded_at IS NULL {RETURNING}"
            ),
            vec![],
        ))
        .await?;
    tell_rows(db, "proposal_reminder", &reminded).await;
    let expired = db
        .query_all_raw(stmt(
            &format!(
                "UPDATE proposals SET status = 'expired', \
                   fingerprint = fingerprint || '|expired:' || id::text \
                 WHERE status = 'proposed' AND expires_at <= now() {RETURNING}"
            ),
            vec![],
        ))
        .await?;
    tell_rows(db, "proposal_expired", &expired).await;
    let escalated = db
        .query_all_raw(stmt(
            &format!(
                "UPDATE proposals SET assignee_kind = escalate_kind, assignee_ref = escalate_ref, \
                   escalated_at = now() \
                 WHERE status = 'proposed' AND due_at <= now() AND escalated_at IS NULL \
                   AND escalate_kind IS NOT NULL {RETURNING}"
            ),
            vec![],
        ))
        .await?;
    tell_rows(db, "proposal_escalated", &escalated).await;
    Ok(Swept {
        reminded: reminded.len() as u64,
        expired: expired.len() as u64,
        escalated: escalated.len() as u64,
    })
}

/// The sweep, once a minute.
pub fn spawn(ctx: &AppContext) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            if let Err(e) = sweep(&ctx.db).await {
                tracing::warn!(error = %e, "proposal routing sweep stopped");
            }
            if let Err(e) = crate::services::agent_gate::hand_waiting(&ctx).await {
                tracing::warn!(error = %e, "proposals not handed to their validators");
            }
        }
    });
}
