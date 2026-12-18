//! AI instructions of an org (ai-instructions.md D1171): prompts and skills. An
//! instruction is text of an org, versioned: every new text is a draft, and only a person
//! holding `instructions:write` activates a version, after its diff. Nothing activates by itself, not even
//! a text an agent wrote: a skill is read by every run, a trapped one is a permanent
//! injection. A text shaped like a credential is refused, written or activated.
//!
//! Runs get the skills pinned by their agent version as one input, `skills`, a tar of
//! `<name>.md` read from here at the claim and at the transfer (D770): no copy in S3, no env
//! variable, nothing through the LLM gateway.

use std::collections::BTreeMap;

use pnex_core::ai_instructions::{
    body_error, name_error, reason_error, template_error, Instruction, InstructionActivate,
    InstructionAgentUse, InstructionCreate, InstructionFlowUse, InstructionKind, InstructionRule,
    InstructionUpdate, InstructionUses, InstructionVersion, PromptPin, SkillPin, DESCRIPTION_MAX,
};
use pnex_core::environments::holds_a_secret;
use pnex_core::named_query::NamedParam;
use pnex_core::runners::SandboxArtifact;
use pnex_core::text_diff::{self, TextDiff};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug)]
pub enum InstructionError {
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

impl From<DbErr> for InstructionError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

fn invalid(field: &str, token: &str) -> InstructionError {
    InstructionError::Invalid {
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
        "SELECT id, kind, name, description, version, latest_number, active_number, \
           to_char(created_at AT TIME ZONE 'UTC', {ISO}) AS created_at, \
           to_char(updated_at AT TIME ZONE 'UTC', {ISO}) AS updated_at \
         FROM ai_instructions"
    )
}

fn view(r: &QueryResult) -> Result<Instruction, DbErr> {
    Ok(Instruction {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        kind: InstructionKind::parse(&r.try_get::<String>("", "kind")?)
            .ok_or_else(|| DbErr::Custom("unknown instruction kind".into()))?,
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
        "SELECT number, body, sha256, params, {cols}, \
           to_char(created_at AT TIME ZONE 'UTC', {ISO}) AS created_at, \
           to_char(activated_at AT TIME ZONE 'UTC', {ISO}) AS activated_at, \
           to_char(rejected_at AT TIME ZONE 'UTC', {ISO}) AS rejected_at, rejected_reason \
         FROM ai_instruction_versions",
        cols = crate::services::provenance::COLUMNS
    )
}

fn version_view(r: &QueryResult) -> Result<InstructionVersion, DbErr> {
    let activated_at: Option<String> = r.try_get("", "activated_at")?;
    Ok(InstructionVersion {
        number: r.try_get("", "number")?,
        body: r.try_get("", "body")?,
        sha256: r.try_get("", "sha256")?,
        params: serde_json::from_value(r.try_get("", "params")?)
            .map_err(|e| DbErr::Custom(e.to_string()))?,
        activated: activated_at.is_some(),
        created_at: r.try_get("", "created_at")?,
        activated_at,
        rejected_at: r.try_get("", "rejected_at")?,
        rejected_reason: r.try_get("", "rejected_reason")?,
        provenance: crate::services::provenance::from_row(r)?,
    })
}

fn check_body(body: &str) -> Result<(), InstructionError> {
    if let Some(token) = body_error(body) {
        return Err(invalid("body", token));
    }
    if holds_a_secret(body) {
        return Err(InstructionError::Secret);
    }
    Ok(())
}

fn check_template(
    kind: InstructionKind,
    body: &str,
    params: &[NamedParam],
) -> Result<(), InstructionError> {
    match template_error(kind, body, params) {
        Some((field, token)) => Err(invalid(field, &token)),
        None => Ok(()),
    }
}

fn params_value(params: &[NamedParam]) -> Result<sea_orm::Value, DbErr> {
    serde_json::to_value(params)
        .map(Into::into)
        .map_err(|e| DbErr::Custom(e.to_string()))
}

fn check_description(d: &str) -> Result<(), InstructionError> {
    if d.chars().count() > DESCRIPTION_MAX {
        return Err(invalid("description", "max_length:1000"));
    }
    Ok(())
}

pub async fn get<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
) -> Result<Instruction, InstructionError> {
    let row = db
        .query_one_raw(stmt(
            &format!("{} WHERE org_id = $1 AND id = $2", select()),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(InstructionError::NotFound)?;
    Ok(view(&row)?)
}

pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    kind: Option<InstructionKind>,
    only: Option<Vec<Uuid>>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<Instruction>), DbErr> {
    let kind = kind.map(InstructionKind::as_str);
    let total: i64 = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM ai_instructions WHERE org_id = $1 \
               AND ($2::uuid[] IS NULL OR id = ANY($2)) AND ($3::text IS NULL OR kind = $3)",
            vec![org_id.into(), only.clone().into(), kind.into()],
        ))
        .await?
        .map(|r| r.try_get("", "n"))
        .transpose()?
        .unwrap_or(0);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "{} WHERE org_id = $1 AND ($4::uuid[] IS NULL OR id = ANY($4)) \
                   AND ($5::text IS NULL OR kind = $5) ORDER BY name LIMIT $2 OFFSET $3",
                select()
            ),
            vec![
                org_id.into(),
                limit.into(),
                offset.into(),
                only.into(),
                kind.into(),
            ],
        ))
        .await?;
    Ok((total, rows.iter().map(view).collect::<Result<_, _>>()?))
}

/// A new skill whose text is its first draft.
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    body: &InstructionCreate,
) -> Result<Instruction, InstructionError> {
    let prov = pnex_core::provenance::Provenance::manual(caller_id);
    create_by(db, org_id, Some(caller_id), &prov, body).await
}

async fn create_by(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: Option<i64>,
    prov: &pnex_core::provenance::Provenance,
    body: &InstructionCreate,
) -> Result<Instruction, InstructionError> {
    let name = body.name.trim();
    if let Some(token) = name_error(name) {
        return Err(invalid("name", token));
    }
    check_description(&body.description)?;
    check_body(&body.body)?;
    check_template(body.kind, &body.body, &body.params)?;
    let id = Uuid::new_v4();
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO ai_instructions (id, org_id, kind, name, description, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        vec![
            id.into(),
            org_id.into(),
            body.kind.as_str().into(),
            name.into(),
            body.description.trim().into(),
            caller_id.into(),
        ],
    ))
    .await
    .map_err(|e| {
        if e.to_string().contains("duplicate key") {
            InstructionError::NameTaken
        } else {
            e.into()
        }
    })?;
    txn.execute_raw(stmt(
        "INSERT INTO ai_instruction_versions (instruction_id, number, body, sha256, params, \
           source_ref, ai_generated, ai_model, approved_by, approved_at) \
         VALUES ($1, 1, $2, $3, $4, $5, $6, $7, $8, $9)",
        [
            id.into(),
            body.body.clone().into(),
            sha256(&body.body).into(),
            params_value(&body.params)?,
        ]
        .into_iter()
        .chain(crate::services::provenance::values(prov))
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
    body: &InstructionUpdate,
) -> Result<Instruction, InstructionError> {
    let current = get(db, org_id, id).await?;
    if let Some(d) = &body.description {
        check_description(d)?;
    }
    // A new text or new parameters make the next draft; what is not given comes from the
    // newest version.
    let draft = match (&body.body, &body.params) {
        (None, None) => None,
        (text, params) => {
            let latest = version(db, org_id, id, current.latest_number).await?;
            let text = text.clone().unwrap_or(latest.body);
            let params = params.clone().unwrap_or(latest.params);
            check_body(&text)?;
            check_template(current.kind, &text, &params)?;
            Some((text, params))
        }
    };
    let next = current.latest_number + i32::from(draft.is_some());
    let txn = db.begin().await?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE ai_instructions SET version = version + 1, latest_number = $3, \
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
        return Err(InstructionError::VersionConflict {
            current: current.version,
        });
    }
    if let Some((text, params)) = &draft {
        txn.execute_raw(stmt(
            "INSERT INTO ai_instruction_versions (instruction_id, number, body, sha256, params, \
               source_ref, ai_generated, ai_model, approved_by, approved_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            [
                id.into(),
                next.into(),
                text.clone().into(),
                sha256(text).into(),
                params_value(params)?,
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

pub async fn delete(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<(), InstructionError> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM ai_instructions WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(InstructionError::NotFound);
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
) -> Result<(i64, Vec<InstructionVersion>), InstructionError> {
    let skill = get(db, org_id, id).await?;
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "{} WHERE instruction_id = $1 ORDER BY number DESC LIMIT $2 OFFSET $3",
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
) -> Result<InstructionVersion, InstructionError> {
    get(db, org_id, id).await?;
    let row = db
        .query_one_raw(stmt(
            &format!(
                "{} WHERE instruction_id = $1 AND number = $2",
                version_select()
            ),
            vec![id.into(), number.into()],
        ))
        .await?
        .ok_or(InstructionError::VersionNotFound)?;
    Ok(version_view(&row)?)
}

/// What changes from text `from` to text `to`, paragraph by paragraph.
pub async fn diff(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    from: i32,
    to: i32,
) -> Result<TextDiff, InstructionError> {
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
    body: &InstructionActivate,
) -> Result<Instruction, InstructionError> {
    let current = get(db, org_id, id).await?;
    let text = version(db, org_id, id, body.number).await?;
    if holds_a_secret(&text.body) {
        return Err(InstructionError::Secret);
    }
    if text.provenance.needs_review() {
        return Err(InstructionError::NeedsReview);
    }
    if text.rejected_at.is_some() {
        return Err(InstructionError::Rejected);
    }
    let txn = db.begin().await?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE ai_instructions SET version = version + 1, active_number = $3, updated_at = now() \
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
        return Err(InstructionError::VersionConflict {
            current: current.version,
        });
    }
    txn.execute_raw(stmt(
        "UPDATE ai_instruction_versions SET activated_at = coalesce(activated_at, now()), \
           activated_by = coalesce(activated_by, $3) WHERE instruction_id = $1 AND number = $2",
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
         WHERE org_id = $1 AND kind = 'instruction_version' AND target_id = $2::text \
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
) -> Result<InstructionVersion, InstructionError> {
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
        "UPDATE ai_instruction_versions SET rejected_at = coalesce(rejected_at, now()), \
           rejected_by = coalesce(rejected_by, $3), rejected_reason = coalesce(rejected_reason, $4) \
         WHERE instruction_id = $1 AND number = $2",
        vec![id.into(), number.into(), caller_id.into(), reason.into()],
    ))
    .await?;
    txn.execute_raw(stmt(
        "UPDATE proposals SET status = 'rejected', reason = $4, decided_by = $5, decided_at = now() \
         WHERE org_id = $1 AND kind = 'instruction_version' AND target_id = $2::text \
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
/// written by the agent, and a `instruction_version` proposal asks a person to activate it. The
/// draft starts from the active version, whose number the proposal keeps.
pub async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &pnex_core::provenance::Provenance,
    origin: &str,
    id: Uuid,
    body: &str,
    rules: &[InstructionRule],
) -> Result<Uuid, InstructionError> {
    check_body(body)?;
    if rules.is_empty() {
        return Err(invalid("rules", "required"));
    }
    let skill = get(db, org_id, id).await?;
    // The agent that learns never changes the parameters of a prompt (D1175): the draft
    // keeps those of the newest version, and its text must still use them all.
    let params = version(db, org_id, id, skill.latest_number).await?.params;
    check_template(skill.kind, body, &params)?;
    let rules = evidence(db, org_id, id, rules).await?;
    file_draft(db, org_id, prov, origin, &skill, body, &params, rules)
        .await?
        .ok_or(InstructionError::Proposal(
            crate::services::ontology::OntologyError::ProposalDecided,
        ))
}

/// Writes `body` and `params` as the next draft of `skill` and files the proposal that asks
/// a person to activate it; `None` when the same proposal was already decided.
#[allow(clippy::too_many_arguments)]
async fn file_draft(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &pnex_core::provenance::Provenance,
    origin: &str,
    skill: &Instruction,
    body: &str,
    params: &[NamedParam],
    rules: Vec<serde_json::Value>,
) -> Result<Option<Uuid>, InstructionError> {
    use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
    let id = Uuid::parse_str(&skill.id).map_err(|e| DbErr::Custom(e.to_string()))?;
    let base = match skill.active_number {
        Some(n) => Some(version(db, org_id, id, n).await?),
        None => None,
    };
    let number = skill.latest_number + 1;
    let txn = db.begin().await?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE ai_instructions SET version = version + 1, latest_number = $3, updated_at = now() \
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
        return Err(InstructionError::VersionConflict {
            current: skill.version,
        });
    }
    txn.execute_raw(stmt(
        "INSERT INTO ai_instruction_versions (instruction_id, number, body, sha256, params, \
           source_ref, ai_generated, ai_model, approved_by, approved_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        [
            id.into(),
            number.into(),
            body.to_string().into(),
            sha256(body).into(),
            params_value(params)?,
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
    values.insert("instruction_id".into(), id.to_string().into());
    values.insert("instruction_name".into(), skill.name.clone().into());
    values.insert("number".into(), number.into());
    values.insert("base_number".into(), skill.active_number.into());
    values.insert(
        "diff".into(),
        serde_json::to_value(&d).map_err(|e| DbErr::Custom(e.to_string()))?,
    );
    values.insert("rules".into(), serde_json::Value::Array(rules));
    values.insert("replay".into(), serde_json::Value::Null);
    let input = ProposalInput {
        kind: Some(ProposalKind::InstructionVersion),
        type_key: "skill".into(),
        target_id: Some(id.to_string()),
        title: Some(format!("{} v{number}", skill.name)),
        values,
        origin: origin.to_string(),
        ..Default::default()
    };
    let filed = crate::services::ontology::proposals::propose(&txn, org_id, &input)
        .await
        .map_err(InstructionError::Proposal)?;
    // Not filed: the draft goes with the transaction.
    if filed.is_some() {
        txn.commit().await?;
    }
    Ok(filed)
}

/// Kind and owner pack of each instruction of the org, by name: the pack that wrote its
/// first version, `None` when the org did (D1176).
pub async fn owners<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<BTreeMap<String, (String, Option<String>)>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT s.name, s.kind, substring(v.source_ref from '^pack:([^@]+)@') AS pack \
             FROM ai_instructions s \
             JOIN ai_instruction_versions v ON v.instruction_id = s.id AND v.number = 1 \
             WHERE s.org_id = $1",
            vec![org_id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let of = (r.try_get("", "kind")?, r.try_get("", "pack")?);
            Ok((r.try_get("", "name")?, of))
        })
        .collect()
}

/// Installs an instruction a pack ships (D1176): a draft when the org has none of that
/// name, a proposal when the text or the parameters changed since the pack last wrote
/// them. `source` is `pack:<key>@<version>`.
pub async fn install_shipped(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    source: &str,
    item: &pnex_core::ontology::api::PackInstruction,
) -> Result<(), InstructionError> {
    let prov = pnex_core::provenance::Provenance::source(source.to_string());
    let found = db
        .query_one_raw(stmt(
            &format!("{} WHERE org_id = $1 AND name = $2", select()),
            vec![org_id.into(), item.name.clone().into()],
        ))
        .await?;
    let Some(row) = found else {
        let body = InstructionCreate {
            kind: item.kind,
            name: item.name.clone(),
            description: item.description.clone(),
            body: item.body.clone(),
            params: item.params.clone(),
        };
        create_by(db, org_id, user_id, &prov, &body).await?;
        return Ok(());
    };
    let current = view(&row)?;
    let last = db
        .query_one_raw(stmt(
            &format!(
                "{} WHERE instruction_id = $1::uuid AND source_ref LIKE 'pack:%' \
                 ORDER BY number DESC LIMIT 1",
                version_select()
            ),
            vec![current.id.clone().into()],
        ))
        .await?
        .map(|r| version_view(&r))
        .transpose()?;
    if last.is_some_and(|v| v.body == item.body && v.params == item.params) {
        return Ok(());
    }
    check_body(&item.body)?;
    check_template(item.kind, &item.body, &item.params)?;
    file_draft(
        db,
        org_id,
        &prov,
        source,
        &current,
        &item.body,
        &item.params,
        Vec::new(),
    )
    .await?;
    Ok(())
}

/// `min_revisions`, `min_authors` of a skill (D1140).
pub async fn thresholds(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<(i32, i32), InstructionError> {
    let row = db
        .query_one_raw(stmt(
            "SELECT min_revisions, min_authors FROM ai_instructions WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(InstructionError::NotFound)?;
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
            "SELECT v.number, v.rejected_reason FROM ai_instruction_versions v \
             JOIN ai_instructions s ON s.id = v.instruction_id \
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
    rules: &[InstructionRule],
) -> Result<Vec<serde_json::Value>, InstructionError> {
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
            return Err(InstructionError::EvidenceShort {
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

/// Accepts or rejects a `instruction_version` proposal (D1138). Accepting reviews the draft and
/// activates it; corrected `values.body` becomes a new text of the decider, activated in
/// its place (the correction is kept, it is itself a revision). Rejecting needs a reason.
pub async fn decide_proposal(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    pid: Uuid,
    d: &pnex_core::ontology::proposal::ProposalDecision,
) -> Result<pnex_core::ontology::proposal::ProposalView, InstructionError> {
    use crate::services::ontology::{proposals, OntologyError};
    use pnex_core::ontology::proposal::{DecisionKind, ProposalKind, ProposalStatus};
    let p = proposals::get(db, org_id, pid)
        .await
        .map_err(InstructionError::Proposal)?;
    if p.kind != ProposalKind::InstructionVersion {
        return Err(InstructionError::Proposal(OntologyError::NotFound));
    }
    let wanted = match d.decision {
        DecisionKind::Accept => ProposalStatus::Accepted,
        DecisionKind::Reject => ProposalStatus::Rejected,
    };
    if p.status == wanted {
        return Ok(p);
    }
    if p.status != ProposalStatus::Proposed {
        return Err(InstructionError::Proposal(OntologyError::ProposalDecided));
    }
    let id = p
        .values
        .get("instruction_id")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or(InstructionError::NotFound)?;
    let number = p
        .values
        .get("number")
        .and_then(serde_json::Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .ok_or(InstructionError::VersionNotFound)?;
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
            .map_err(InstructionError::Proposal);
    }
    let skill = get(db, org_id, id).await?;
    let base = p
        .values
        .get("base_number")
        .and_then(serde_json::Value::as_i64)
        .and_then(|n| i32::try_from(n).ok());
    if skill.active_number != base {
        return Err(InstructionError::Stale {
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
                &InstructionUpdate {
                    expected_version: skill.version,
                    description: None,
                    body: Some(text.to_string()),
                    params: None,
                },
            )
            .await?;
            s.latest_number
        }
        None => {
            // The person who accepts the agent's text reviews it (D1066).
            db.execute_raw(stmt(
                "UPDATE ai_instruction_versions SET approved_by = $3, approved_at = now() \
                 WHERE instruction_id = $1 AND number = $2 AND approved_by IS NULL",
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
        &InstructionActivate {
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
        .map_err(InstructionError::Proposal)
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
            "SELECT s.name, v.body FROM ai_instructions s \
             LEFT JOIN ai_instruction_versions v ON v.instruction_id = s.id AND v.number = s.active_number \
             WHERE s.org_id = $1 AND s.id = $2 AND s.kind = 'skill'",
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

/// The active text of an instruction, found by its uuid or its name.
#[derive(Debug, Clone)]
pub struct ActiveInstruction {
    pub id: Uuid,
    pub name: String,
    pub number: i32,
    pub body: String,
    /// Parameters of a prompt text; empty for a skill.
    pub params: Vec<NamedParam>,
}

/// The active version of an instruction of `kind` named by uuid or name (flow-engine.md
/// D1137, ai-instructions.md D1174); `Err(code)`: not found, or never activated.
pub async fn active_by_ref<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    kind: InstructionKind,
    reference: &str,
) -> Result<Result<ActiveInstruction, &'static str>, DbErr> {
    let by_id = Uuid::parse_str(reference).ok();
    let row = db
        .query_one_raw(stmt(
            "SELECT s.id, s.name, s.active_number, v.body, v.params FROM ai_instructions s \
             LEFT JOIN ai_instruction_versions v ON v.instruction_id = s.id AND v.number = s.active_number \
             WHERE s.org_id = $1 AND s.kind = $4 \
               AND (s.id = $2::uuid OR ($2::uuid IS NULL AND s.name = $3))",
            vec![
                org_id.into(),
                by_id.into(),
                reference.into(),
                kind.as_str().into(),
            ],
        ))
        .await?;
    let Some(row) = row else {
        return Ok(Err(pnex_core::err_codes::INSTRUCTION_NOT_FOUND));
    };
    match (
        row.try_get::<Option<i32>>("", "active_number")?,
        row.try_get::<Option<String>>("", "body")?,
    ) {
        (Some(number), Some(body)) => Ok(Ok(ActiveInstruction {
            id: row.try_get("", "id")?,
            name: row.try_get("", "name")?,
            number,
            body,
            params: row
                .try_get::<Option<serde_json::Value>>("", "params")?
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| DbErr::Custom(e.to_string()))?
                .unwrap_or_default(),
        })),
        _ => Ok(Err(pnex_core::err_codes::INSTRUCTION_NOT_ACTIVE)),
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
                "SELECT v.activated_at IS NOT NULL AS activated FROM ai_instructions s \
                 LEFT JOIN ai_instruction_versions v ON v.instruction_id = s.id AND v.number = $3 \
                 WHERE s.org_id = $1 AND s.id = $2 AND s.kind = 'skill'",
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

/// `(field, token)` when a prompt pin names no prompt of the org, a text never activated,
/// or values its text cannot render with (ai-instructions.md D1174). Only a run needs every
/// value (`complete`): a record may leave one open, given at each launch.
pub async fn check_prompt_pins<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    pins: &[PromptPin],
    complete: bool,
) -> Result<Option<(&'static str, String)>, DbErr> {
    const FIELD: &str = "spec.prompts";
    for pin in pins {
        let Ok(id) = Uuid::parse_str(&pin.prompt_id) else {
            return Ok(Some((FIELD, "invalid".into())));
        };
        let row = db
            .query_one_raw(stmt(
                "SELECT v.activated_at IS NOT NULL AS activated, v.body, v.params \
                 FROM ai_instructions s \
                 LEFT JOIN ai_instruction_versions v ON v.instruction_id = s.id AND v.number = $3 \
                 WHERE s.org_id = $1 AND s.id = $2 AND s.kind = 'prompt'",
                vec![org_id.into(), id.into(), pin.version.into()],
            ))
            .await?;
        let Some(row) = row else {
            return Ok(Some((FIELD, "not_found".into())));
        };
        if row.try_get::<Option<bool>>("", "activated")? != Some(true) {
            return Ok(Some((FIELD, "not_active".into())));
        }
        let params = params_of_row(&row);
        // A parameter left open is checked as if it were optional.
        let declared: Vec<NamedParam> = params
            .into_iter()
            .map(|p| NamedParam {
                optional: p.optional || !(complete || pin.params.contains_key(&p.name)),
                ..p
            })
            .collect();
        let body: String = row.try_get("", "body").unwrap_or_default();
        if let Err(e) = pnex_core::ai_instructions::render(&body, &declared, &pin.params) {
            let token = match e.code {
                pnex_core::err_codes::INSTRUCTION_PARAM_MISSING => "required",
                _ => "invalid",
            };
            return Ok(Some((FIELD, format!("{token}:{}", e.name))));
        }
    }
    Ok(None)
}

/// The text of a prompt version row (`body`, `params`) with the given values.
fn rendered(
    row: &sea_orm::QueryResult,
    given: &serde_json::Map<String, serde_json::Value>,
) -> Result<String, pnex_core::ai_instructions::RenderError> {
    let body: String = row.try_get("", "body").unwrap_or_default();
    pnex_core::ai_instructions::render(&body, &params_of_row(row), given)
}

/// The parameters a prompt version row (`params`) declares.
fn params_of_row(row: &sea_orm::QueryResult) -> Vec<NamedParam> {
    row.try_get::<serde_json::Value>("", "params")
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// The flows and agents that cite an instruction (D1178). A flow names it by its name or
/// its id, in the newest or the deployed version; an agent pins its id.
pub async fn uses(
    db: &DatabaseConnection,
    org_id: i64,
    of: &Instruction,
) -> Result<InstructionUses, DbErr> {
    let (node_key, list, pin_key) = match of.kind {
        InstructionKind::Skill => ("skill", "skills", "skill_id"),
        InstructionKind::Prompt => ("prompt_ref", "prompts", "prompt_id"),
    };
    let flows = db
        .query_all_raw(stmt(
            "SELECT DISTINCT f.id, f.name FROM flows f \
             JOIN flow_versions v ON v.flow_id = f.id AND (v.id = f.deployed_version_id \
               OR v.version_number = (SELECT max(x.version_number) FROM flow_versions x \
                                      WHERE x.flow_id = f.id)) \
             CROSS JOIN LATERAL jsonb_array_elements(coalesce(v.graph->'nodes', '[]'::jsonb)) n \
             WHERE f.org_id = $1 AND n->>'kind' IN ('llm_text', 'vision_caption') \
               AND btrim(n->'config'->>$2) IN ($3, $4) ORDER BY f.name",
            vec![
                org_id.into(),
                node_key.into(),
                of.name.clone().into(),
                of.id.clone().into(),
            ],
        ))
        .await?;
    let agents = db
        .query_all_raw(stmt(
            "SELECT a.id, a.name, (p->>'version')::int AS number FROM agents a \
             JOIN agent_versions av ON av.agent_id = a.id \
               AND av.number = (SELECT max(x.number) FROM agent_versions x WHERE x.agent_id = a.id) \
             CROSS JOIN LATERAL jsonb_array_elements(coalesce(av.spec->$2, '[]'::jsonb)) p \
             WHERE a.org_id = $1 AND p->>$3 = $4 ORDER BY a.name",
            vec![
                org_id.into(),
                list.into(),
                pin_key.into(),
                of.id.clone().into(),
            ],
        ))
        .await?;
    Ok(InstructionUses {
        flows: flows
            .iter()
            .map(|r| {
                Ok(InstructionFlowUse {
                    id: r.try_get("", "id")?,
                    name: r.try_get("", "name")?,
                })
            })
            .collect::<Result<_, DbErr>>()?,
        agents: agents
            .iter()
            .map(|r| {
                Ok(InstructionAgentUse {
                    id: r.try_get::<Uuid>("", "id")?.to_string(),
                    name: r.try_get("", "name")?,
                    number: r.try_get("", "number")?,
                })
            })
            .collect::<Result<_, DbErr>>()?,
    })
}

/// The skills or the prompts of a run, `(name, text)`, from the version of the agent it was
/// started from: pinned texts that were activated, drafts never; a prompt rendered with the
/// values of its pin and those of the launch. `run` is the run or its job.
pub async fn texts_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    run: Uuid,
    kind: InstructionKind,
) -> Result<Vec<(String, String)>, DbErr> {
    let (list, id) = match kind {
        InstructionKind::Skill => ("skills", "skill_id"),
        InstructionKind::Prompt => ("prompts", "prompt_id"),
    };
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT s.name, v.body, v.params, coalesce(p->'params', '{{}}'::jsonb) \
                   || coalesce((SELECT l->'params' FROM jsonb_array_elements(a.prompts) l \
                                WHERE l->>'prompt_id' = p->>'{id}'), '{{}}'::jsonb) AS given \
                 FROM agent_runs a \
                 JOIN agent_versions av ON av.agent_id = a.agent_id AND av.number = a.agent_version \
                 CROSS JOIN LATERAL jsonb_array_elements(coalesce(av.spec->'{list}', '[]'::jsonb)) p \
                 JOIN ai_instructions s ON s.org_id = a.org_id AND s.id::text = p->>'{id}' \
                   AND s.kind = $3 \
                 JOIN ai_instruction_versions v ON v.instruction_id = s.id \
                   AND v.number = (p->>'version')::int AND v.activated_at IS NOT NULL \
                 WHERE a.org_id = $1 AND $2 IN (a.id, a.job_id) ORDER BY s.name"
            ),
            vec![org_id.into(), run.into(), kind.as_str().into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let name: String = r.try_get("", "name")?;
            let text = match kind {
                InstructionKind::Skill => r.try_get("", "body")?,
                InstructionKind::Prompt => {
                    let given = match r.try_get::<serde_json::Value>("", "given")? {
                        serde_json::Value::Object(m) => m,
                        _ => serde_json::Map::new(),
                    };
                    // The pin and the launch were checked at start: a failure here is a bug.
                    let text = rendered(r, &given).map_err(|e| {
                        DbErr::Custom(format!("prompt {name}: {} {}", e.code, e.name))
                    })?;
                    format!("{}\n\n{text}", pnex_core::ai_instructions::PARAM_RULE)
                }
            };
            Ok((name, text))
        })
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

/// The input name of the pinned instructions of `kind`.
pub fn input_name(kind: InstructionKind) -> &'static str {
    match kind {
        InstructionKind::Skill => pnex_core::ai_instructions::SKILLS_INPUT,
        InstructionKind::Prompt => pnex_core::ai_instructions::PROMPTS_INPUT,
    }
}

/// The `skills` or `prompts` input of a run, `None` when its agent pins none.
pub async fn bundle_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    run: Uuid,
    kind: InstructionKind,
) -> Result<Option<Vec<u8>>, DbErr> {
    let mut texts = texts_of(db, org_id, run, kind).await?;
    if kind == InstructionKind::Skill && asks_code(db, org_id, run).await? {
        // Ours wins over a skill of the org with the same name.
        texts.retain(|(name, _)| name != CODE_SKILL);
        texts.push((
            CODE_SKILL.into(),
            include_str!("agent_query_code.md").into(),
        ));
    }
    if texts.is_empty() {
        return Ok(None);
    }
    tar_of(&texts)
        .map(Some)
        .map_err(|e| DbErr::Custom(e.to_string()))
}

/// The skill that explains [`asks_code`] to the agent.
const CODE_SKILL: &str = "pnex-code-map";

/// The agent of the run may ask the code map from its sandbox (code-map.md D1373).
async fn asks_code<C: ConnectionTrait>(db: &C, org_id: i64, run: Uuid) -> Result<bool, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT 1 AS ok FROM agent_runs a JOIN agent_versions av \
               ON av.agent_id = a.agent_id AND av.number = a.agent_version \
             WHERE a.org_id = $1 AND $2 IN (a.id, a.job_id) \
               AND av.spec->'tools' @> '[\"query_code\"]'::jsonb",
            vec![org_id.into(), run.into()],
        ))
        .await?
        .is_some())
}

/// The entry of the `skills` or `prompts` input the transfer containers get with the claim.
pub fn sandbox_entry(kind: InstructionKind, bundle: &[u8]) -> SandboxArtifact {
    SandboxArtifact {
        name: input_name(kind).into(),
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
