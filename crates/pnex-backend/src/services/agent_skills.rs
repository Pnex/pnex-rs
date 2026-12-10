//! Skills of hosted agents (agents.md D711, D396). A skill
//! is text of an org, versioned: every new text is a draft, and only a person holding
//! `agents:write` activates a version, after its diff. Nothing activates by itself, not even
//! a text an agent wrote: a skill is read by every run, a trapped one is a permanent
//! injection. A text shaped like a credential is refused, written or activated.
//!
//! Runs get the skills pinned by their agent version as one input, `skills`, a tar of
//! `<name>.md` read from here at the claim and at the transfer (D770): no copy in S3, no env
//! variable, nothing through the LLM gateway.

use pnex_core::agent_skills::{
    body_error, name_error, reason_error, AgentSkill, AgentSkillActivate, AgentSkillCreate,
    AgentSkillUpdate, AgentSkillVersion, SkillPin, SkillRule, DESCRIPTION_MAX, SKILLS_INPUT,
};
use pnex_core::environments::holds_a_secret;
use pnex_core::runners::SandboxArtifact;
use pnex_core::text_diff::{self, TextDiff};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug)]
pub enum SkillError {
    Invalid {
        field: String,
        token: String,
    },
    NotFound,
    VersionNotFound,
    NameTaken,
    VersionConflict {
        current: i32,
    },
    Secret,
    /// An AI text not yet approved (D1066).
    NeedsReview,
    /// A rejected version never activates (D1139).
    Rejected,
    /// The active version changed since the draft was proposed (D1138).
    Stale {
        active: Option<i32>,
    },
    /// A rule cites too few revisions or authors (D1140); `rule` counts from 1.
    EvidenceShort {
        rule: usize,
        revisions: usize,
        authors: usize,
        min_revisions: i32,
        min_authors: i32,
    },
    /// A decision of the proposal itself (decided, own, not found).
    Proposal(crate::services::ontology::OntologyError),
    Db(DbErr),
}

impl From<DbErr> for SkillError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

fn invalid(field: &str, token: &str) -> SkillError {
    SkillError::Invalid {
        field: field.into(),
        token: token.into(),
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn sha256(body: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(body.as_bytes())))
}

const ISO: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'";

fn select() -> String {
    format!(
        "SELECT id, name, description, version, latest_number, active_number, \
           to_char(created_at AT TIME ZONE 'UTC', {ISO}) AS created_at, \
           to_char(updated_at AT TIME ZONE 'UTC', {ISO}) AS updated_at \
         FROM agent_skills"
    )
}

fn view(r: &QueryResult) -> Result<AgentSkill, DbErr> {
    Ok(AgentSkill {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        name: r.try_get("", "name")?,
        description: r.try_get("", "description")?,
        version: r.try_get("", "version")?,
        latest_number: r.try_get("", "latest_number")?,
        active_number: r.try_get("", "active_number")?,
        created_at: r.try_get("", "created_at")?,
        updated_at: r.try_get("", "updated_at")?,
    })
}

fn version_select() -> String {
    format!(
        "SELECT number, body, sha256, {cols}, \
           to_char(created_at AT TIME ZONE 'UTC', {ISO}) AS created_at, \
           to_char(activated_at AT TIME ZONE 'UTC', {ISO}) AS activated_at, \
           to_char(rejected_at AT TIME ZONE 'UTC', {ISO}) AS rejected_at, rejected_reason \
         FROM agent_skill_versions",
        cols = crate::services::provenance::COLUMNS
    )
}

fn version_view(r: &QueryResult) -> Result<AgentSkillVersion, DbErr> {
    let activated_at: Option<String> = r.try_get("", "activated_at")?;
    Ok(AgentSkillVersion {
        number: r.try_get("", "number")?,
        body: r.try_get("", "body")?,
        sha256: r.try_get("", "sha256")?,
        activated: activated_at.is_some(),
        created_at: r.try_get("", "created_at")?,
        activated_at,
        rejected_at: r.try_get("", "rejected_at")?,
        rejected_reason: r.try_get("", "rejected_reason")?,
        provenance: crate::services::provenance::from_row(r)?,
    })
}

fn check_body(body: &str) -> Result<(), SkillError> {
    if let Some(token) = body_error(body) {
        return Err(invalid("body", token));
    }
    if holds_a_secret(body) {
        return Err(SkillError::Secret);
    }
    Ok(())
}

fn check_description(d: &str) -> Result<(), SkillError> {
    if d.chars().count() > DESCRIPTION_MAX {
        return Err(invalid("description", "max_length:1000"));
    }
    Ok(())
}

pub async fn get<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
) -> Result<AgentSkill, SkillError> {
    let row = db
        .query_one_raw(stmt(
            &format!("{} WHERE org_id = $1 AND id = $2", select()),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(SkillError::NotFound)?;
    Ok(view(&row)?)
}

pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    only: Option<Vec<Uuid>>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<AgentSkill>), DbErr> {
    let total: i64 = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM agent_skills WHERE org_id = $1 AND ($2::uuid[] IS NULL OR id = ANY($2))",
            vec![org_id.into(), only.clone().into()],
        ))
        .await?
        .map(|r| r.try_get("", "n"))
        .transpose()?
        .unwrap_or(0);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "{} WHERE org_id = $1 AND ($4::uuid[] IS NULL OR id = ANY($4)) ORDER BY name LIMIT $2 OFFSET $3",
                select()
            ),
            vec![org_id.into(), limit.into(), offset.into(), only.into()],
        ))
        .await?;
    Ok((total, rows.iter().map(view).collect::<Result<_, _>>()?))
}

/// A new skill whose text is its first draft.
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    body: &AgentSkillCreate,
) -> Result<AgentSkill, SkillError> {
    let name = body.name.trim();
    if let Some(token) = name_error(name) {
        return Err(invalid("name", token));
    }
    check_description(&body.description)?;
    check_body(&body.body)?;
    let id = Uuid::new_v4();
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO agent_skills (id, org_id, name, description, created_by) \
         VALUES ($1, $2, $3, $4, $5)",
        vec![
            id.into(),
            org_id.into(),
            name.into(),
            body.description.trim().into(),
            caller_id.into(),
        ],
    ))
    .await
    .map_err(|e| {
        if e.to_string().contains("duplicate key") {
            SkillError::NameTaken
        } else {
            e.into()
        }
    })?;
    txn.execute_raw(stmt(
        "INSERT INTO agent_skill_versions (skill_id, number, body, sha256, source_ref, \
           ai_generated, ai_model, approved_by, approved_at) \
         VALUES ($1, 1, $2, $3, $4, $5, $6, $7, $8)",
        [
            id.into(),
            body.body.clone().into(),
            sha256(&body.body).into(),
        ]
        .into_iter()
        .chain(crate::services::provenance::values(
            &pnex_core::provenance::Provenance::manual(caller_id),
        ))
        .collect(),
    ))
    .await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

/// A new description, or a new text as the next draft, on the version that was read.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    id: Uuid,
    body: &AgentSkillUpdate,
) -> Result<AgentSkill, SkillError> {
    let current = get(db, org_id, id).await?;
    if let Some(d) = &body.description {
        check_description(d)?;
    }
    if let Some(text) = &body.body {
        check_body(text)?;
    }
    let next = current.latest_number + i32::from(body.body.is_some());
    let txn = db.begin().await?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE agent_skills SET version = version + 1, latest_number = $3, \
               description = coalesce($4, description), updated_at = now() \
             WHERE org_id = $1 AND id = $2 AND version = $5",
            vec![
                org_id.into(),
                id.into(),
                next.into(),
                body.description.as_deref().map(str::trim).into(),
                body.expected_version.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(SkillError::VersionConflict {
            current: current.version,
        });
    }
    if let Some(text) = &body.body {
        txn.execute_raw(stmt(
            "INSERT INTO agent_skill_versions (skill_id, number, body, sha256, source_ref, \
               ai_generated, ai_model, approved_by, approved_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            [
                id.into(),
                next.into(),
                text.clone().into(),
                sha256(text).into(),
            ]
            .into_iter()
            .chain(crate::services::provenance::values(
                &pnex_core::provenance::Provenance::manual(caller_id),
            ))
            .collect(),
        ))
        .await?;
    }
    txn.commit().await?;
    get(db, org_id, id).await
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), SkillError> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM agent_skills WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(SkillError::NotFound);
    }
    Ok(())
}

/// Texts of a skill, newest first. `(total, page)`.
pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<AgentSkillVersion>), SkillError> {
    let skill = get(db, org_id, id).await?;
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "{} WHERE skill_id = $1 ORDER BY number DESC LIMIT $2 OFFSET $3",
                version_select()
            ),
            vec![id.into(), limit.into(), offset.into()],
        ))
        .await?;
    Ok((
        i64::from(skill.latest_number),
        rows.iter().map(version_view).collect::<Result<_, _>>()?,
    ))
}

pub async fn version(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    number: i32,
) -> Result<AgentSkillVersion, SkillError> {
    get(db, org_id, id).await?;
    let row = db
        .query_one_raw(stmt(
            &format!("{} WHERE skill_id = $1 AND number = $2", version_select()),
            vec![id.into(), number.into()],
        ))
        .await?
        .ok_or(SkillError::VersionNotFound)?;
    Ok(version_view(&row)?)
}

/// What changes from text `from` to text `to`, paragraph by paragraph.
pub async fn diff(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    from: i32,
    to: i32,
) -> Result<TextDiff, SkillError> {
    let old = version(db, org_id, id, from).await?;
    let new = version(db, org_id, id, to).await?;
    let mut d = text_diff::diff(&old.body, &new.body);
    d.from_version = i64::from(from);
    d.to_version = i64::from(to);
    Ok(d)
}

/// A person activates text `number` after reading it: from then on agents may pin it, and
/// it is the one the skill shows. The credential check runs again on the stored text.
pub async fn activate(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    id: Uuid,
    body: &AgentSkillActivate,
) -> Result<AgentSkill, SkillError> {
    let current = get(db, org_id, id).await?;
    let text = version(db, org_id, id, body.number).await?;
    if holds_a_secret(&text.body) {
        return Err(SkillError::Secret);
    }
    if text.provenance.needs_review() {
        return Err(SkillError::NeedsReview);
    }
    if text.rejected_at.is_some() {
        return Err(SkillError::Rejected);
    }
    let txn = db.begin().await?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE agent_skills SET version = version + 1, active_number = $3, updated_at = now() \
             WHERE org_id = $1 AND id = $2 AND version = $4",
            vec![
                org_id.into(),
                id.into(),
                body.number.into(),
                body.expected_version.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(SkillError::VersionConflict {
            current: current.version,
        });
    }
    txn.execute_raw(stmt(
        "UPDATE agent_skill_versions SET activated_at = coalesce(activated_at, now()), \
           activated_by = coalesce(activated_by, $3) WHERE skill_id = $1 AND number = $2",
        vec![id.into(), body.number.into(), caller_id.into()],
    ))
    .await?;
    settle_proposals(&txn, org_id, caller_id, id, body.number).await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

/// The open drafts proposed for a skill once a person activated `number` (D1138): the
/// proposal of that draft is accepted by this activation, the others start from a version
/// that is no longer active.
async fn settle_proposals<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    caller_id: i64,
    id: Uuid,
    number: i32,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE proposals SET status = CASE WHEN (vals->>'number')::int = $3 \
             THEN 'accepted' ELSE 'superseded' END, \
           applied = CASE WHEN (vals->>'number')::int = $3 THEN $2::text END, \
           decided_by = $4, decided_at = now() \
         WHERE org_id = $1 AND kind = 'skill_version' AND target_id = $2::text \
           AND status = 'proposed'",
        vec![org_id.into(), id.into(), number.into(), caller_id.into()],
    ))
    .await?;
    Ok(())
}

/// A person rejects a draft with a reason (D1139): it never activates, the agent that
/// learns reads the reason, and the open proposal of that draft is rejected with it.
pub async fn reject(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    id: Uuid,
    number: i32,
    reason: &str,
) -> Result<AgentSkillVersion, SkillError> {
    if let Some(token) = reason_error(reason) {
        return Err(invalid("reason", token));
    }
    let skill = get(db, org_id, id).await?;
    let text = version(db, org_id, id, number).await?;
    if skill.active_number == Some(number) || text.activated_at.is_some() {
        return Err(invalid("number", "activated"));
    }
    let reason = reason.trim();
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "UPDATE agent_skill_versions SET rejected_at = coalesce(rejected_at, now()), \
           rejected_by = coalesce(rejected_by, $3), rejected_reason = coalesce(rejected_reason, $4) \
         WHERE skill_id = $1 AND number = $2",
        vec![id.into(), number.into(), caller_id.into(), reason.into()],
    ))
    .await?;
    txn.execute_raw(stmt(
        "UPDATE proposals SET status = 'rejected', reason = $4, decided_by = $5, decided_at = now() \
         WHERE org_id = $1 AND kind = 'skill_version' AND target_id = $2::text \
           AND (vals->>'number')::int = $3 AND status = 'proposed'",
        vec![
            org_id.into(),
            id.into(),
            number.into(),
            reason.into(),
            caller_id.into(),
        ],
    ))
    .await?;
    txn.commit().await?;
    version(db, org_id, id, number).await
}

/// An agent proposes a new text of a skill (D1138): the text lands as a draft marked as
/// written by the agent, and a `skill_version` proposal asks a person to activate it. The
/// draft starts from the active version, whose number the proposal keeps.
pub async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &pnex_core::provenance::Provenance,
    origin: &str,
    id: Uuid,
    body: &str,
    rules: &[SkillRule],
) -> Result<Uuid, SkillError> {
    use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
    check_body(body)?;
    if rules.is_empty() {
        return Err(invalid("rules", "required"));
    }
    let skill = get(db, org_id, id).await?;
    let rules = evidence(db, org_id, id, rules).await?;
    let base = match skill.active_number {
        Some(n) => Some(version(db, org_id, id, n).await?),
        None => None,
    };
    let number = skill.latest_number + 1;
    let txn = db.begin().await?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE agent_skills SET version = version + 1, latest_number = $3, updated_at = now() \
             WHERE org_id = $1 AND id = $2 AND latest_number = $4",
            vec![
                org_id.into(),
                id.into(),
                number.into(),
                skill.latest_number.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(SkillError::VersionConflict {
            current: skill.version,
        });
    }
    txn.execute_raw(stmt(
        "INSERT INTO agent_skill_versions (skill_id, number, body, sha256, source_ref, \
           ai_generated, ai_model, approved_by, approved_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        [
            id.into(),
            number.into(),
            body.to_string().into(),
            sha256(body).into(),
        ]
        .into_iter()
        .chain(crate::services::provenance::values(prov))
        .collect(),
    ))
    .await?;
    let mut d = text_diff::diff(base.as_ref().map_or("", |b| b.body.as_str()), body);
    d.from_version = base.as_ref().map_or(0, |b| i64::from(b.number));
    d.to_version = i64::from(number);
    let mut values = serde_json::Map::new();
    values.insert("skill_id".into(), id.to_string().into());
    values.insert("skill_name".into(), skill.name.clone().into());
    values.insert("number".into(), number.into());
    values.insert("base_number".into(), skill.active_number.into());
    values.insert(
        "diff".into(),
        serde_json::to_value(&d).map_err(|e| DbErr::Custom(e.to_string()))?,
    );
    values.insert("rules".into(), serde_json::Value::Array(rules));
    values.insert("replay".into(), serde_json::Value::Null);
    let input = ProposalInput {
        kind: Some(ProposalKind::SkillVersion),
        type_key: "skill".into(),
        target_id: Some(id.to_string()),
        title: Some(format!("{} v{number}", skill.name)),
        values,
        origin: origin.to_string(),
        ..Default::default()
    };
    let filed = crate::services::ontology::proposals::propose(&txn, org_id, &input)
        .await
        .map_err(SkillError::Proposal)?
        .ok_or(SkillError::Proposal(
            crate::services::ontology::OntologyError::ProposalDecided,
        ))?;
    txn.commit().await?;
    Ok(filed)
}

/// `min_revisions`, `min_authors` of a skill (D1140).
pub async fn thresholds(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<(i32, i32), SkillError> {
    let row = db
        .query_one_raw(stmt(
            "SELECT min_revisions, min_authors FROM agent_skills WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(SkillError::NotFound)?;
    Ok((
        row.try_get("", "min_revisions")?,
        row.try_get("", "min_authors")?,
    ))
}

/// Rejected versions of a skill with their reason, newest first (D1139): what the agent
/// that learns must not propose again.
pub async fn rejections(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Vec<(i32, String)>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT v.number, v.rejected_reason FROM agent_skill_versions v \
             JOIN agent_skills s ON s.id = v.skill_id \
             WHERE s.org_id = $1 AND s.id = $2 AND v.rejected_reason IS NOT NULL \
             ORDER BY v.number DESC LIMIT 20",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("", "number")?, r.try_get("", "rejected_reason")?)))
        .collect()
}

/// Revisions a rule may cite: past this, the draft is refused rather than scanned.
const RULE_REVISIONS_MAX: usize = 200;

/// Checks that each rule cites at least `min_revisions` revisions of the org from
/// `min_authors` distinct members (D1140), and returns the rules with their authors.
async fn evidence(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    rules: &[SkillRule],
) -> Result<Vec<serde_json::Value>, SkillError> {
    let (min_revisions, min_authors) = thresholds(db, org_id, id).await?;
    let mut out = Vec::new();
    for (i, rule) in rules.iter().enumerate() {
        let text = rule.text.trim();
        if text.is_empty() || text.chars().count() > 2000 {
            return Err(invalid(&format!("rules.{i}.text"), "invalid"));
        }
        if rule.revision_ids.len() > RULE_REVISIONS_MAX {
            return Err(invalid(&format!("rules.{i}.revision_ids"), "invalid"));
        }
        let f = crate::services::revisions::Filter {
            ids: rule.revision_ids.clone(),
            ..Default::default()
        };
        let (found, _) = if rule.revision_ids.is_empty() {
            (Vec::new(), 0)
        } else {
            crate::services::revisions::list(
                db,
                org_id,
                &crate::services::ontology::redact::Redaction::NONE,
                &f,
                RULE_REVISIONS_MAX as u64,
                0,
            )
            .await?
        };
        let authors: std::collections::BTreeSet<i64> =
            found.iter().filter_map(|r| r.author_id).collect();
        if found.len() < min_revisions as usize || authors.len() < min_authors as usize {
            return Err(SkillError::EvidenceShort {
                rule: i + 1,
                revisions: found.len(),
                authors: authors.len(),
                min_revisions,
                min_authors,
            });
        }
        out.push(serde_json::json!({
            "text": text,
            "revision_ids": found.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
            "authors": authors,
        }));
    }
    Ok(out)
}

/// Accepts or rejects a `skill_version` proposal (D1138). Accepting reviews the draft and
/// activates it; corrected `values.body` becomes a new text of the decider, activated in
/// its place (the correction is kept, it is itself a revision). Rejecting needs a reason.
pub async fn decide_proposal(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    pid: Uuid,
    d: &pnex_core::ontology::proposal::ProposalDecision,
) -> Result<pnex_core::ontology::proposal::ProposalView, SkillError> {
    use crate::services::ontology::{proposals, OntologyError};
    use pnex_core::ontology::proposal::{DecisionKind, ProposalKind, ProposalStatus};
    let p = proposals::get(db, org_id, pid)
        .await
        .map_err(SkillError::Proposal)?;
    if p.kind != ProposalKind::SkillVersion {
        return Err(SkillError::Proposal(OntologyError::NotFound));
    }
    let wanted = match d.decision {
        DecisionKind::Accept => ProposalStatus::Accepted,
        DecisionKind::Reject => ProposalStatus::Rejected,
    };
    if p.status == wanted {
        return Ok(p);
    }
    if p.status != ProposalStatus::Proposed {
        return Err(SkillError::Proposal(OntologyError::ProposalDecided));
    }
    let id = p
        .values
        .get("skill_id")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or(SkillError::NotFound)?;
    let number = p
        .values
        .get("number")
        .and_then(serde_json::Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .ok_or(SkillError::VersionNotFound)?;
    if d.decision == DecisionKind::Reject {
        reject(
            db,
            org_id,
            user_id,
            id,
            number,
            d.reason.as_deref().unwrap_or(""),
        )
        .await?;
        return proposals::get(db, org_id, pid)
            .await
            .map_err(SkillError::Proposal);
    }
    let skill = get(db, org_id, id).await?;
    let base = p
        .values
        .get("base_number")
        .and_then(serde_json::Value::as_i64)
        .and_then(|n| i32::try_from(n).ok());
    if skill.active_number != base {
        return Err(SkillError::Stale {
            active: skill.active_number,
        });
    }
    let corrected = d
        .values
        .as_ref()
        .and_then(|v| v.get("body"))
        .and_then(serde_json::Value::as_str);
    let activated = match corrected {
        Some(text) => {
            let s = update(
                db,
                org_id,
                user_id,
                id,
                &AgentSkillUpdate {
                    expected_version: skill.version,
                    description: None,
                    body: Some(text.to_string()),
                },
            )
            .await?;
            s.latest_number
        }
        None => {
            // The person who accepts the agent's text reviews it (D1066).
            db.execute_raw(stmt(
                "UPDATE agent_skill_versions SET approved_by = $3, approved_at = now() \
                 WHERE skill_id = $1 AND number = $2 AND approved_by IS NULL",
                vec![id.into(), number.into(), user_id.into()],
            ))
            .await?;
            number
        }
    };
    let current = get(db, org_id, id).await?;
    activate(
        db,
        org_id,
        user_id,
        id,
        &AgentSkillActivate {
            number: activated,
            expected_version: current.version,
        },
    )
    .await?;
    // `activate` accepted the proposal of `activated`; a correction accepts this one instead.
    let correction = d.values.clone().map(serde_json::Value::Object);
    db.execute_raw(stmt(
        "UPDATE proposals SET status = 'accepted', applied = $3, correction = $4, \
           reason = $5, decided_by = $6, decided_at = now() \
         WHERE org_id = $1 AND id = $2",
        vec![
            org_id.into(),
            pid.into(),
            id.to_string().into(),
            correction.into(),
            d.reason
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .into(),
            user_id.into(),
        ],
    ))
    .await?;
    proposals::get(db, org_id, pid)
        .await
        .map_err(SkillError::Proposal)
}

/// `(name, text)` of the active text of a skill of the org, for one assistant turn
/// (D1071); `Err(token)`: `not_found`, or `not_active` while every text is a draft.
pub async fn active_text<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
) -> Result<Result<(String, String), &'static str>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT s.name, v.body FROM agent_skills s \
             LEFT JOIN agent_skill_versions v ON v.skill_id = s.id AND v.number = s.active_number \
             WHERE s.org_id = $1 AND s.id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    let Some(row) = row else {
        return Ok(Err("not_found"));
    };
    match row.try_get::<Option<String>>("", "body")? {
        Some(body) => Ok(Ok((row.try_get("", "name")?, body))),
        None => Ok(Err("not_active")),
    }
}

/// The active text of a skill, found by its uuid or its name.
#[derive(Debug, Clone)]
pub struct ActiveSkill {
    pub id: Uuid,
    pub name: String,
    pub number: i32,
    pub body: String,
}

/// The active version of a skill of the org named by uuid or name (flow-engine.md
/// D1137); `Err(code)`: not found, or never activated.
pub async fn active_by_ref<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    reference: &str,
) -> Result<Result<ActiveSkill, &'static str>, DbErr> {
    let by_id = Uuid::parse_str(reference).ok();
    let row = db
        .query_one_raw(stmt(
            "SELECT s.id, s.name, s.active_number, v.body FROM agent_skills s \
             LEFT JOIN agent_skill_versions v ON v.skill_id = s.id AND v.number = s.active_number \
             WHERE s.org_id = $1 AND (s.id = $2::uuid OR ($2::uuid IS NULL AND s.name = $3))",
            vec![org_id.into(), by_id.into(), reference.into()],
        ))
        .await?;
    let Some(row) = row else {
        return Ok(Err(pnex_core::err_codes::AGENT_SKILL_NOT_FOUND));
    };
    match (
        row.try_get::<Option<i32>>("", "active_number")?,
        row.try_get::<Option<String>>("", "body")?,
    ) {
        (Some(number), Some(body)) => Ok(Ok(ActiveSkill {
            id: row.try_get("", "id")?,
            name: row.try_get("", "name")?,
            number,
            body,
        })),
        _ => Ok(Err(pnex_core::err_codes::AGENT_SKILL_NOT_ACTIVE)),
    }
}

/// `(field, token)` when a pin names no skill of the org, or a text never activated.
pub async fn check_pins<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    pins: &[SkillPin],
) -> Result<Option<(&'static str, &'static str)>, DbErr> {
    for pin in pins {
        let Ok(skill) = Uuid::parse_str(&pin.skill_id) else {
            return Ok(Some(("spec.skills", "invalid")));
        };
        let row = db
            .query_one_raw(stmt(
                "SELECT v.activated_at IS NOT NULL AS activated FROM agent_skills s \
                 LEFT JOIN agent_skill_versions v ON v.skill_id = s.id AND v.number = $3 \
                 WHERE s.org_id = $1 AND s.id = $2",
                vec![org_id.into(), skill.into(), pin.version.into()],
            ))
            .await?;
        match row.map(|r| r.try_get::<Option<bool>>("", "activated")) {
            None => return Ok(Some(("spec.skills", "not_found"))),
            Some(Ok(Some(true))) => {}
            Some(Ok(_)) => return Ok(Some(("spec.skills", "not_active"))),
            Some(Err(e)) => return Err(e),
        }
    }
    Ok(None)
}

/// The skills of a run, `(name, text)`, from the version of the agent it was started from:
/// pinned texts that were activated, drafts never. `run` is the run or its job.
pub async fn texts_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    run: Uuid,
) -> Result<Vec<(String, String)>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT s.name, v.body FROM agent_runs a \
             JOIN agent_versions av ON av.agent_id = a.agent_id AND av.number = a.agent_version \
             CROSS JOIN LATERAL jsonb_array_elements(coalesce(av.spec->'skills', '[]'::jsonb)) p \
             JOIN agent_skills s ON s.org_id = a.org_id AND s.id::text = p->>'skill_id' \
             JOIN agent_skill_versions v ON v.skill_id = s.id \
               AND v.number = (p->>'version')::int AND v.activated_at IS NOT NULL \
             WHERE a.org_id = $1 AND $2 IN (a.id, a.job_id) ORDER BY s.name",
            vec![org_id.into(), run.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("", "name")?, r.try_get("", "body")?)))
        .collect()
}

/// A tar of `<name>.md`, read-only, with fixed owners and times: the same skills always
/// give the same bytes, so the checksum of the claim holds at the transfer.
fn tar_of(texts: &[(String, String)]) -> std::io::Result<Vec<u8>> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, body) in texts {
        let mut header = tar::Header::new_ustar();
        header.set_path(format!("{name}.md"))?;
        header.set_size(body.len() as u64);
        header.set_mode(0o444);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        header.set_cksum();
        tar.append(&header, body.as_bytes())?;
    }
    tar.into_inner()
}

/// The `skills` input of a run, `None` when its agent pins none.
pub async fn bundle_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    run: Uuid,
) -> Result<Option<Vec<u8>>, DbErr> {
    let texts = texts_of(db, org_id, run).await?;
    if texts.is_empty() {
        return Ok(None);
    }
    tar_of(&texts)
        .map(Some)
        .map_err(|e| DbErr::Custom(e.to_string()))
}

/// The entry of the `skills` input the transfer containers get with the claim.
pub fn sandbox_entry(bundle: &[u8]) -> SandboxArtifact {
    SandboxArtifact {
        name: SKILLS_INPUT.into(),
        sha256: Some(format!("sha256:{}", hex::encode(Sha256::digest(bundle)))),
        form: Some(pnex_core::agent_runs::ArtifactForm::Tar),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundle_is_the_same_bytes_every_time() {
        let texts = vec![("review".to_string(), "Read the diff.".to_string())];
        let a = tar_of(&texts).unwrap();
        assert_eq!(a, tar_of(&texts).unwrap());
        let mut archive = tar::Archive::new(a.as_slice());
        let entry = archive.entries().unwrap().next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap().to_str(), Some("review.md"));
        assert_eq!(entry.header().mode().unwrap(), 0o444);
    }
}
