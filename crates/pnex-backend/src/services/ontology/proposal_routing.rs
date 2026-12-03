//! Who decides a proposal and by when (proposals.md D1063): the assignee a producer
//! names, the due date and its escalation, the expiry, and a hand-over by a person.

use std::collections::HashMap;
use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::proposal::{Assignee, AssigneeKind, AssigneeView, RoutingUpdate};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

use super::{invalid, OntologyError, Result};
use crate::services::iam::managed_roles;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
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
    pub expired: u64,
    pub escalated: u64,
}

/// Expires the open proposals past `expires_at` (their fingerprint is freed: the same
/// value may be proposed again), then hands those past `due_at` to `escalate_to`,
/// once. Idempotent: several servers may run it at once.
pub async fn sweep<C: ConnectionTrait>(db: &C) -> Result<Swept> {
    let expired = db
        .execute_raw(stmt(
            "UPDATE proposals SET status = 'expired', \
               fingerprint = fingerprint || '|expired:' || id::text \
             WHERE status = 'proposed' AND expires_at <= now()",
            vec![],
        ))
        .await?
        .rows_affected();
    let escalated = db
        .execute_raw(stmt(
            "UPDATE proposals SET assignee_kind = escalate_kind, assignee_ref = escalate_ref, \
               escalated_at = now() \
             WHERE status = 'proposed' AND due_at <= now() AND escalated_at IS NULL \
               AND escalate_kind IS NOT NULL",
            vec![],
        ))
        .await?
        .rows_affected();
    Ok(Swept { expired, escalated })
}

/// The sweep, once a minute.
pub fn spawn(ctx: &AppContext) {
    let db = ctx.db.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            if let Err(e) = sweep(&db).await {
                tracing::warn!(error = %e, "proposal routing sweep stopped");
            }
        }
    });
}
