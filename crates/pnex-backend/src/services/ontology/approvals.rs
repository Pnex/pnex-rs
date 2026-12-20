//! Approval steps of a proposal (proposals.md D1064): N distinct approvals per step, steps
//! in order. Each approval is a dated row; the last one lets the decision run. The
//! validation gate of internal agents (D563) is a first step whose approver is an agent.

use pnex_core::ontology::proposal::{current_step, ApprovalStep, Assignee, AssigneeKind};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement, TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

use super::{proposal_routing, OntologyError, Result};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// What an approval did.
#[derive(Debug, PartialEq, Eq)]
pub enum Approved {
    /// More approvals are needed; the proposal stays open.
    Pending,
    /// The decision may run now. `step` is the approval still to record once it ran
    /// (none without steps, or when it is recorded already).
    Final { step: Option<u32> },
}

/// A proposal's steps and the steps of the approvals given, locked for update.
struct State {
    steps: Vec<ApprovalStep>,
    given: Vec<(u32, Option<i64>, Option<Uuid>)>,
    author: Option<i64>,
    open: bool,
}

async fn state<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<State> {
    let row = db
        .query_one_raw(stmt(
            "SELECT approval, author_id, status FROM proposals \
             WHERE id = $1 AND org_id = $2 FOR UPDATE",
            vec![id.into(), org_id.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let steps: Vec<ApprovalStep> = row
        .try_get::<Option<Value>>("", "approval")
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let given = db
        .query_all_raw(stmt(
            "SELECT step, user_id, agent_id FROM proposal_approvals WHERE proposal_id = $1",
            vec![id.into()],
        ))
        .await?
        .iter()
        .filter_map(|r: &QueryResult| {
            Some((
                r.try_get::<i32>("", "step").ok()?.max(0) as u32,
                r.try_get::<Option<i64>>("", "user_id").ok()?,
                r.try_get::<Option<Uuid>>("", "agent_id").ok()?,
            ))
        })
        .collect();
    Ok(State {
        steps,
        given,
        author: row.try_get::<Option<i64>>("", "author_id").ok().flatten(),
        open: row.try_get::<String>("", "status").ok().as_deref() == Some("proposed"),
    })
}

impl State {
    fn current(&self) -> Option<usize> {
        let steps: Vec<u32> = self.given.iter().map(|g| g.0).collect();
        current_step(&self.steps, &steps)
    }

    /// Does one more approval on `step` finish the last step?
    fn last_one(&self, step: usize) -> bool {
        let on_step = self.given.iter().filter(|g| g.0 as usize == step).count() as u32;
        step + 1 == self.steps.len() && on_step + 1 >= self.steps[step].count
    }
}

async fn insert<C: ConnectionTrait>(
    db: &C,
    id: Uuid,
    step: u32,
    user: Option<i64>,
    agent: Option<Uuid>,
    reason: Option<String>,
) -> Result<()> {
    db.execute_raw(stmt(
        "INSERT INTO proposal_approvals (proposal_id, step, user_id, agent_id, reason) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
        vec![
            id.into(),
            (step as i32).into(),
            user.into(),
            agent.into(),
            reason.into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Hands the proposal to the approvers of the step that now waits, with a notice.
pub(super) async fn hand_to<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
    who: &Assignee,
) -> Result<()> {
    db.execute_raw(stmt(
        "UPDATE proposals SET assignee_kind = $3, assignee_ref = $4 WHERE id = $1 AND org_id = $2",
        vec![
            id.into(),
            org_id.into(),
            who.kind.as_str().into(),
            who.reference.clone().into(),
        ],
    ))
    .await?;
    let row = db
        .query_one_raw(stmt(
            "SELECT coalesce(title, type_key) AS title, due_at FROM proposals WHERE id = $1",
            vec![id.into()],
        ))
        .await?;
    let title: String = row
        .as_ref()
        .and_then(|r| r.try_get("", "title").ok())
        .unwrap_or_default();
    let due = row.and_then(|r| r.try_get("", "due_at").ok().flatten());
    proposal_routing::tell(
        db,
        org_id,
        id,
        "proposal_request",
        who.kind,
        &who.reference,
        &title,
        due,
    )
    .await;
    Ok(())
}

/// Is `user` an approver of `who`? A managed role is a minimum: an admin approves a
/// `role member` step. A custom role, a team or a member is exact.
async fn approver<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    who: &Assignee,
    user: i64,
) -> Result<bool> {
    let roles = crate::services::iam::managed_roles();
    let keys: Vec<&str> = match roles.iter().position(|r| r.key == who.reference) {
        Some(min) if who.kind == AssigneeKind::Role => {
            roles[min..].iter().map(|r| r.key.as_str()).collect()
        }
        _ if who.kind == AssigneeKind::Agent => return Ok(false),
        _ => vec![who.reference.as_str()],
    };
    for key in keys {
        if proposal_routing::users_of(db, org_id, who.kind, key)
            .await?
            .contains(&user)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The step that waits and the member who may approve it now; `None` without steps, once
/// every step is done, or decided: the decision rules as before.
async fn due<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    s: &State,
    user: Option<i64>,
) -> Result<Option<(usize, i64)>> {
    let Some(current) = s.current().filter(|_| s.open) else {
        return Ok(None);
    };
    let Some(user) = user else {
        return Err(OntologyError::ProposalNotApprover);
    };
    if s.author == Some(user) {
        return Err(OntologyError::ProposalOwn);
    }
    let who = &s.steps[current].who;
    if s.given.iter().any(|g| g.1 == Some(user)) || !approver(db, org_id, who, user).await? {
        return Err(OntologyError::ProposalNotApprover);
    }
    Ok(Some((current, user)))
}

/// Before the write of an acceptance, in its transaction: every approval was given, and the
/// one `user` gives by accepting is recorded. The steps may have changed since [`approve`].
pub(super) async fn complete<C: ConnectionTrait>(
    txn: &C,
    org_id: i64,
    user: Option<i64>,
    id: Uuid,
    reason: Option<String>,
) -> Result<()> {
    let s = state(txn, org_id, id).await?;
    match due(txn, org_id, &s, user).await? {
        Some((step, _)) if !s.last_one(step) => Err(OntologyError::ProposalNotApprover),
        Some((step, user)) => insert(txn, id, step as u32, Some(user), None, reason).await,
        None => Ok(()),
    }
}

/// A member approves proposal `id` (`proposals:decide` already checked). Refused when the
/// member filed it (`proposal-own`), approved it already, or is not an approver of the
/// current step (`proposal-not-approver`).
pub async fn approve(
    db: &DatabaseConnection,
    org_id: i64,
    user: Option<i64>,
    id: Uuid,
    reason: Option<String>,
) -> Result<Approved> {
    let txn = db.begin().await?;
    let s = state(&txn, org_id, id).await?;
    let Some((current, user)) = due(&txn, org_id, &s, user).await? else {
        return Ok(Approved::Final { step: None });
    };
    if s.last_one(current) {
        return Ok(Approved::Final {
            step: Some(current as u32),
        });
    }
    insert(&txn, id, current as u32, Some(user), None, reason).await?;
    let after = State {
        given: [s.given.clone(), vec![(current as u32, Some(user), None)]].concat(),
        ..s
    };
    if let Some(next) = after.current().filter(|n| *n != current) {
        hand_to(&txn, org_id, id, &after.steps[next].who).await?;
    }
    txn.commit().await?;
    Ok(Approved::Pending)
}

/// Forgets the approvals of people: what they approved has changed. The first step of a
/// person gets the proposal back.
/// The step of a validator is kept: a person always comes after it. In the transaction
/// that writes the change, and before it.
pub async fn restart<C: ConnectionTrait>(txn: &C, org_id: i64, id: Uuid) -> Result<()> {
    // Locks the proposal first, as [`approve`] does.
    state(txn, org_id, id).await?;
    txn.execute_raw(stmt(
        "DELETE FROM proposal_approvals WHERE proposal_id = $1 AND user_id IS NOT NULL",
        vec![id.into()],
    ))
    .await?;
    let s = state(txn, org_id, id).await?;
    if let Some(next) = s.current().filter(|_| s.open) {
        hand_to(txn, org_id, id, &s.steps[next].who).await?;
    }
    Ok(())
}

/// Records the approval that let the decision run (after [`approve`] said `Final`), unless
/// [`complete`] did: a member approves once.
pub async fn record_final(
    db: &DatabaseConnection,
    id: Uuid,
    step: Option<u32>,
    user: Option<i64>,
    reason: Option<String>,
) {
    let Some(step) = step else { return };
    if let Err(e) = insert(db, id, step, user, None, reason).await {
        tracing::warn!(proposal = %id, error = %e, "last approval not recorded");
    }
}

/// A rejection with steps comes from an approver of one of them (one rejection is enough).
pub async fn may_reject(
    db: &DatabaseConnection,
    org_id: i64,
    user: Option<i64>,
    id: Uuid,
) -> Result<()> {
    let s = state(db, org_id, id).await?;
    if s.steps.is_empty() || !s.open {
        return Ok(());
    }
    let Some(user) = user else {
        return Err(OntologyError::ProposalNotApprover);
    };
    for step in &s.steps {
        if approver(db, org_id, &step.who, user).await? {
            return Ok(());
        }
    }
    Err(OntologyError::ProposalNotApprover)
}

/// The validator agent approved (D563): its row is recorded, then the next step waits
/// (`Pending`) or the call may run (`Final`).
pub async fn agent_approved(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    agent: Uuid,
    reason: Option<String>,
) -> Result<Approved> {
    let txn = db.begin().await?;
    let s = state(&txn, org_id, id).await?;
    let Some(current) = s.current().filter(|_| s.open) else {
        return Err(OntologyError::ProposalDecided);
    };
    let who = &s.steps[current].who;
    if who.kind != AssigneeKind::Agent || who.reference != agent.to_string() {
        return Err(OntologyError::ProposalNotApprover);
    }
    insert(&txn, id, current as u32, None, Some(agent), reason).await?;
    let out = match s.steps.get(current + 1) {
        Some(next) => {
            hand_to(&txn, org_id, id, &next.who).await?;
            Approved::Pending
        }
        None => Approved::Final { step: None },
    };
    txn.commit().await?;
    Ok(out)
}

/// The validator agent cannot decide (tripped, in the asking chain, no run, no answer):
/// a member decides instead. Its step becomes `role member`, or, once the agent approved,
/// a `role member` step follows.
pub async fn agent_unavailable(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<()> {
    let txn = db.begin().await?;
    let s = state(&txn, org_id, id).await?;
    let member = ApprovalStep {
        who: Assignee {
            kind: AssigneeKind::Role,
            reference: "member".into(),
        },
        count: 1,
    };
    let agent = |i: usize| {
        s.steps
            .get(i)
            .is_some_and(|st| st.who.kind == AssigneeKind::Agent)
    };
    let mut steps = s.steps.clone();
    match s.current() {
        Some(c) if s.open && agent(c) => steps[c] = member.clone(),
        // The agent approved, yet the call could not run with its rights.
        None if s.open && s.steps.len() == 1 && agent(0) => steps.push(member.clone()),
        _ => return Ok(()),
    }
    txn.execute_raw(stmt(
        "UPDATE proposals SET approval = $3 WHERE id = $1 AND org_id = $2",
        vec![
            id.into(),
            org_id.into(),
            serde_json::to_value(&steps).unwrap_or_default().into(),
        ],
    ))
    .await?;
    hand_to(&txn, org_id, id, &member.who).await?;
    txn.commit().await?;
    Ok(())
}
