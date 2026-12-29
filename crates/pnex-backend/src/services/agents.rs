//! Agents of an org (agents.md D757, D761). Creating one creates a service
//! account of the org and gives it a managed role through the IAM assignment, with its
//! check: never `admin` (D293), never above the caller. The record is versioned; a run
//! starts from it and may only tighten it (D380).

use pnex_core::agents::{
    name_error, run_of, spec_error, Agent, AgentCreate, AgentLevel, AgentReadiness, AgentRole,
    AgentRunStart, AgentSpec, AgentUpdate, AgentVersion, ReadinessCheck, ReadinessItem,
    DESCRIPTION_MAX,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
use crate::services::agent_artifacts::ArtifactSettings;
use crate::services::agent_chains::ChainPick;
use crate::services::agent_runs::{self, AgentRunError, RunOrigin};
use crate::services::iam::store::IamError;
use crate::services::iam::{service, store, Grants};

#[derive(Debug)]
pub enum AgentError {
    Invalid {
        field: String,
        token: String,
    },
    NotFound,
    NameTaken,
    VersionConflict {
        current: i32,
    },
    /// The tier of the org allows no more agents.
    Quota {
        max: i32,
    },
    /// The role would give what the caller does not hold.
    Escalation {
        permission: String,
    },
    ProviderNotFound,
    /// The record in force is an AI version not yet approved (D1066).
    NeedsReview,
    Run(AgentRunError),
    Db(DbErr),
}

impl From<DbErr> for AgentError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

impl From<IamError> for AgentError {
    fn from(e: IamError) -> Self {
        match e {
            IamError::Invalid { field, token } => Self::Invalid { field, token },
            IamError::ServiceAccountNameTaken => Self::NameTaken,
            IamError::Escalation { permission } => Self::Escalation { permission },
            IamError::Db(e) => Self::Db(e),
            other => Self::Db(DbErr::Custom(format!("{other:?}"))),
        }
    }
}

fn invalid(field: &str, token: &str) -> AgentError {
    AgentError::Invalid {
        field: field.into(),
        token: token.into(),
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const ISO: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'";

fn select() -> String {
    format!(
        "SELECT id, name, description, service_account_id, role, version, spec, \
           validator_tripped_reason, \
           to_char(created_at AT TIME ZONE 'UTC', {ISO}) AS created_at, \
           to_char(updated_at AT TIME ZONE 'UTC', {ISO}) AS updated_at \
         FROM agents"
    )
}

fn role_of(s: &str) -> AgentRole {
    if s == "member" {
        AgentRole::Member
    } else {
        AgentRole::Viewer
    }
}

fn role_str(r: AgentRole) -> &'static str {
    match r {
        AgentRole::Viewer => "viewer",
        AgentRole::Member => "member",
    }
}

fn view(r: &QueryResult) -> Result<Agent, DbErr> {
    let role: String = r.try_get("", "role")?;
    Ok(Agent {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        name: r.try_get("", "name")?,
        description: r.try_get("", "description")?,
        service_account_id: r.try_get::<Uuid>("", "service_account_id")?.to_string(),
        role: role_of(&role),
        version: r.try_get("", "version")?,
        spec: serde_json::from_value(r.try_get("", "spec")?)
            .map_err(|e| DbErr::Custom(e.to_string()))?,
        validator_tripped: r.try_get("", "validator_tripped_reason")?,
        created_at: r.try_get("", "created_at")?,
        updated_at: r.try_get("", "updated_at")?,
    })
}

async fn check_spec<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    self_id: Option<Uuid>,
    role: AgentRole,
    spec: &AgentSpec,
) -> Result<(), AgentError> {
    if let Some((field, token)) = spec_error(spec) {
        return Err(invalid(&format!("spec.{field}"), token));
    }
    if let Some(environment_id) = &spec.environment_id {
        let environment = Uuid::parse_str(environment_id)
            .map_err(|_| invalid("spec.environment_id", "invalid"))?;
        let found = db
            .query_one_raw(stmt(
                "SELECT 1 AS ok FROM environments WHERE org_id = $1 AND id = $2",
                vec![org_id.into(), environment.into()],
            ))
            .await?;
        if found.is_none() {
            return Err(invalid("spec.environment_id", "not_found"));
        }
    }
    // Only registry tools; a viewer agent gets no write tool, its proposals would all be
    // refused (D785).
    let known = crate::services::ai::tools::tool_infos();
    for tool in &spec.tools {
        match known.iter().find(|t| &t.name == tool) {
            None => return Err(invalid("spec.tools", "unknown_tool")),
            Some(t) if t.write && role == AgentRole::Viewer => {
                return Err(invalid("spec.tools", "write_needs_member"))
            }
            Some(_) => {}
        }
    }
    // D833, D838: a mode only on a write tool; some writes are only ever decided by a person.
    for (tool, mode) in &spec.gate {
        if !known.iter().any(|t| &t.name == tool && t.write) {
            return Err(invalid("spec.gate", "not_write_tool"));
        }
        if *mode != pnex_core::agents::GateMode::Human
            && crate::services::agent_gate::never_delegated(tool)
        {
            return Err(invalid("spec.gate", "not_delegable"));
        }
    }
    // D836, D837: the validator is another internal agent of the org.
    if let Some(v) = &spec.validator_id {
        let v = Uuid::parse_str(v).map_err(|_| invalid("spec.validator_id", "invalid"))?;
        if Some(v) == self_id {
            return Err(invalid("spec.validator_id", "validator_self"));
        }
        let validator = match get(db, org_id, v).await {
            Ok(a) => a,
            Err(AgentError::NotFound) => return Err(invalid("spec.validator_id", "not_found")),
            Err(e) => return Err(e),
        };
        if validator.spec.level != AgentLevel::Internal {
            return Err(invalid("spec.validator_id", "not_internal"));
        }
    }
    if let Some(p) = &spec.provider_id {
        let id = Uuid::parse_str(p).map_err(|_| invalid("spec.provider_id", "invalid"))?;
        let found = db
            .query_one_raw(stmt(
                "SELECT 1 AS ok FROM llm_providers WHERE org_id = $1 AND id = $2",
                vec![org_id.into(), id.into()],
            ))
            .await?;
        if found.is_none() {
            return Err(AgentError::ProviderNotFound);
        }
    }
    if let Some((field, token)) =
        crate::services::ai_instructions::check_pins(db, org_id, &spec.skills).await?
    {
        return Err(invalid(field, token));
    }
    if let Some((field, token)) =
        crate::services::ai_instructions::check_prompt_pins(db, org_id, &spec.prompts, false)
            .await?
    {
        return Err(invalid(field, &token));
    }
    Ok(())
}

/// The cap of agents of the tier of the org; `None`: no cap.
async fn cap_of<C: ConnectionTrait>(db: &C, org_id: i64) -> Result<Option<i32>, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT t.max_agents FROM organizations o \
             LEFT JOIN subscription_tiers t ON t.id = o.subscription_tier_id WHERE o.id = $1",
            vec![org_id.into()],
        ))
        .await?
        .and_then(|r| r.try_get::<Option<i32>>("", "max_agents").ok().flatten()))
}

pub async fn get<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<Agent, AgentError> {
    let row = db
        .query_one_raw(stmt(
            &format!("{} WHERE org_id = $1 AND id = $2", select()),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(AgentError::NotFound)?;
    Ok(view(&row)?)
}

pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    only: Option<Vec<Uuid>>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<Agent>), DbErr> {
    let total: i64 = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM agents WHERE org_id = $1 AND ($2::uuid[] IS NULL OR id = ANY($2))",
            vec![org_id.into(), only.clone().into()],
        ))
        .await?
        .map(|r| r.try_get("", "n"))
        .transpose()?
        .unwrap_or(0);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "{} WHERE org_id = $1 AND ($4::uuid[] IS NULL OR id = ANY($4)) ORDER BY lower(name) LIMIT $2 OFFSET $3",
                select()
            ),
            vec![org_id.into(), limit.into(), offset.into(), only.into()],
        ))
        .await?;
    Ok((total, rows.iter().map(view).collect::<Result<_, _>>()?))
}

/// Creates the service account, gives it its role, then the record. Any refusal after the
/// account exists removes it again: no identity is left without its agent.
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    caller: &Grants,
    body: &AgentCreate,
) -> Result<Agent, AgentError> {
    if let Some(token) = name_error(&body.name) {
        return Err(invalid("name", token));
    }
    if body.description.chars().count() > DESCRIPTION_MAX {
        return Err(invalid("description", "max_length:1000"));
    }
    check_spec(db, org_id, None, body.role, &body.spec).await?;
    if let Some(max) = cap_of(db, org_id).await? {
        let n: i64 = db
            .query_one_raw(stmt(
                "SELECT count(*) AS n FROM agents WHERE org_id = $1",
                vec![org_id.into()],
            ))
            .await?
            .map(|r| r.try_get("", "n"))
            .transpose()?
            .unwrap_or(0);
        if n >= i64::from(max) {
            return Err(AgentError::Quota { max });
        }
    }
    let name = body.name.trim();
    let taken = db
        .query_one_raw(stmt(
            "SELECT 1 AS ok FROM agents WHERE org_id = $1 AND lower(name) = lower($2)",
            vec![org_id.into(), name.into()],
        ))
        .await?;
    if taken.is_some() {
        return Err(AgentError::NameTaken);
    }
    let account = service::create_account(
        db,
        org_id,
        caller_id,
        &format!("agent: {name}"),
        Some("Identity of an agent (D757)."),
    )
    .await?;
    let managed = match body.role {
        AgentRole::Viewer => OrgMemberRole::Viewer,
        AgentRole::Member => OrgMemberRole::Member,
    };
    let assigned = store::create_assignment(
        db,
        org_id,
        caller_id,
        caller,
        store::Holder::Service(account.user_id),
        store::Given::Managed(managed),
    )
    .await;
    let written = match assigned {
        Ok(_) => insert(db, org_id, caller_id, account.id, name, body).await,
        Err(e) => Err(e.into()),
    };
    match written {
        Ok(id) => get(db, org_id, id).await,
        Err(e) => {
            if let Err(undo) = service::delete_account(db, org_id, account.id).await {
                tracing::error!(error = ?undo, "service account of a refused agent left behind");
            }
            Err(e)
        }
    }
}

async fn insert(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    account: Uuid,
    name: &str,
    body: &AgentCreate,
) -> Result<Uuid, AgentError> {
    let id = Uuid::new_v4();
    let spec = serde_json::to_value(&body.spec).map_err(|e| DbErr::Custom(e.to_string()))?;
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO agents (id, org_id, service_account_id, name, description, role, version, spec, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, 1, $7, $8)",
        vec![
            id.into(),
            org_id.into(),
            account.into(),
            name.into(),
            body.description.trim().into(),
            role_str(body.role).into(),
            spec.clone().into(),
            caller_id.into(),
        ],
    ))
    .await
    .map_err(|e| {
        if e.to_string().contains("duplicate key") {
            AgentError::NameTaken
        } else {
            e.into()
        }
    })?;
    txn.execute_raw(stmt(
        "INSERT INTO agent_versions (agent_id, number, spec, source_ref, ai_generated, ai_model, \
           approved_by, approved_at) VALUES ($1, 1, $2, $3, $4, $5, $6, $7)",
        [id.into(), spec.into()]
            .into_iter()
            .chain(crate::services::provenance::values(
                &pnex_core::provenance::Provenance::manual(caller_id),
            ))
            .collect(),
    ))
    .await?;
    txn.commit().await?;
    Ok(id)
}

/// A new version of the record, on the one that was read.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    caller_id: i64,
    id: Uuid,
    body: &AgentUpdate,
) -> Result<Agent, AgentError> {
    let current = get(db, org_id, id).await?;
    if let Some(d) = &body.description {
        if d.chars().count() > DESCRIPTION_MAX {
            return Err(invalid("description", "max_length:1000"));
        }
    }
    check_spec(db, org_id, Some(id), current.role, &body.spec).await?;
    let spec = serde_json::to_value(&body.spec).map_err(|e| DbErr::Custom(e.to_string()))?;
    let txn = db.begin().await?;
    let next = body.expected_version + 1;
    let done = txn
        .execute_raw(stmt(
            "UPDATE agents SET version = $3, spec = $4, description = coalesce($5, description), \
               updated_at = now() WHERE org_id = $1 AND id = $2 AND version = $6",
            vec![
                org_id.into(),
                id.into(),
                next.into(),
                spec.clone().into(),
                body.description.as_deref().map(str::trim).into(),
                body.expected_version.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(AgentError::VersionConflict {
            current: current.version,
        });
    }
    txn.execute_raw(stmt(
        "INSERT INTO agent_versions (agent_id, number, spec, source_ref, ai_generated, ai_model, \
           approved_by, approved_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        [id.into(), next.into(), spec.into()]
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

pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Vec<AgentVersion>, AgentError> {
    get(db, org_id, id).await?;
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT number, spec, {cols}, \
                   to_char(created_at AT TIME ZONE 'UTC', {ISO}) AS created_at \
                 FROM agent_versions WHERE agent_id = $1 ORDER BY number DESC",
                cols = crate::services::provenance::COLUMNS
            ),
            vec![id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            Ok(AgentVersion {
                number: r.try_get("", "number")?,
                spec: serde_json::from_value(r.try_get("", "spec")?)
                    .map_err(|e| DbErr::Custom(e.to_string()))?,
                created_at: r.try_get("", "created_at")?,
                provenance: crate::services::provenance::from_row(r)?,
            })
        })
        .collect::<Result<_, DbErr>>()
        .map_err(Into::into)
}

/// Removes the agent and its identity: its keys and roles go with the service account, its
/// runs keep their trace without it.
pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), AgentError> {
    let agent = get(db, org_id, id).await?;
    let account =
        Uuid::parse_str(&agent.service_account_id).map_err(|e| DbErr::Custom(e.to_string()))?;
    service::delete_account(db, org_id, account).await?;
    Ok(())
}

/// A run of the agent: its record, tightened by the start, as its identity.
pub async fn start_run(
    db: &DatabaseConnection,
    artifacts: ArtifactSettings,
    org_id: i64,
    caller_id: i64,
    id: Uuid,
    start: &AgentRunStart,
    flow_run: Option<(Uuid, i64)>,
    scope: (Vec<String>, Vec<String>),
) -> Result<pnex_core::agent_runs::AgentRun, AgentError> {
    let agent = get(db, org_id, id).await?;
    start_agent(
        db, artifacts, org_id, caller_id, agent, start, flow_run, scope,
    )
    .await
}

fn item(check: ReadinessCheck, ok: bool, args: &[(&str, String)]) -> ReadinessItem {
    ReadinessItem {
        check,
        ok,
        args: args
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    }
}

/// What a run of agent `id` needs (agents.md D1119), in the order to fix it. The checks
/// are those `start_run` and the runner apply; a hosted agent without an environment
/// stops there, since the other hosted checks read it.
pub async fn readiness(
    db: &DatabaseConnection,
    config: &loco_rs::config::Config,
    org_id: i64,
    id: Uuid,
) -> Result<AgentReadiness, AgentError> {
    use crate::services::environments::{self, EnvironmentError};
    let agent = get(db, org_id, id).await?;
    let review =
        crate::services::provenance::needs_review(db, "agent", &agent.id, i64::from(agent.version))
            .await?;
    let skills =
        crate::services::ai_instructions::check_pins(db, org_id, &agent.spec.skills).await?;
    let prompts =
        crate::services::ai_instructions::check_prompt_pins(db, org_id, &agent.spec.prompts, false)
            .await?;
    let mut items = vec![
        item(ReadinessCheck::Review, !review, &[]),
        item(
            ReadinessCheck::Skills,
            skills.is_none() && prompts.is_none(),
            &[],
        ),
    ];
    if agent.spec.level == AgentLevel::Internal {
        let llm = match &agent.spec.provider_id {
            Some(p) => match Uuid::parse_str(p) {
                Ok(p) => crate::services::ai::config::resolve_provider(db, config, org_id, p)
                    .await
                    .is_some(),
                Err(_) => false,
            },
            None => {
                crate::services::ai::config::resolve(db, config, org_id, pnex_core::LlmUsage::Agent)
                    .await
                    .is_some()
            }
        };
        items.push(item(ReadinessCheck::Llm, llm, &[]));
        return Ok(AgentReadiness { items });
    }
    let env = match agent.spec.environment_id.as_deref().map(Uuid::parse_str) {
        Some(Ok(env)) => match environments::get(db, org_id, env).await {
            Ok(e) => Some(e),
            Err(EnvironmentError::Db(e)) => return Err(e.into()),
            Err(_) => None,
        },
        _ => None,
    };
    let Some(env) = env else {
        items.push(item(ReadinessCheck::Environment, false, &[]));
        return Ok(AgentReadiness { items });
    };
    let named = [
        ("environment_id", env.id.clone()),
        ("environment", env.name.clone()),
    ];
    items.push(item(ReadinessCheck::Environment, true, &named));
    let active = env.active_build_id.as_deref().map(Uuid::parse_str);
    match active {
        Some(Ok(build)) => {
            items.push(item(ReadinessCheck::ActiveBuild, true, &named));
            let refused = environments::refused_by_scan(db, org_id, build).await?;
            let args: Vec<(&str, String)> = refused
                .map(|n| vec![("breaches", n.to_string())])
                .unwrap_or_default();
            items.push(item(ReadinessCheck::Scan, refused.is_none(), &args));
        }
        _ => {
            // The latest build that succeeded, offered for activation.
            let ready = db
                .query_one_raw(stmt(
                    "SELECT b.id, b.number FROM environment_builds b \
                     JOIN runner_jobs j ON j.id = b.job_id \
                     WHERE b.environment_id = $1 AND j.state = 'succeeded' \
                       AND b.digest IS NOT NULL \
                     ORDER BY b.created_at DESC LIMIT 1",
                    vec![Uuid::parse_str(&env.id)
                        .map_err(|e| DbErr::Custom(e.to_string()))?
                        .into()],
                ))
                .await?;
            let mut args = named.to_vec();
            args.push(("environment_version", env.version.to_string()));
            if let Some(r) = ready {
                args.push(("ready_build_id", r.try_get::<Uuid>("", "id")?.to_string()));
                args.push((
                    "ready_build_number",
                    r.try_get::<i32>("", "number")?.to_string(),
                ));
            }
            items.push(item(ReadinessCheck::ActiveBuild, false, &args));
        }
    }
    let capability = env
        .isolation
        .capability(!agent.spec.services.is_empty())
        .to_string();
    let online = db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM runners WHERE org_id = $1 \
               AND last_seen_at > now() - interval '2 minutes' \
               AND capabilities @> $2::jsonb LIMIT 1",
            vec![
                org_id.into(),
                serde_json::json!([capability.clone()]).into(),
            ],
        ))
        .await?
        .is_some();
    items.push(item(
        ReadinessCheck::Runner,
        online,
        &[("capability", capability)],
    ));
    Ok(AgentReadiness { items })
}

/// A validation run of agent `id` (agents.md D836): the request is its one input,
/// which its record need not declare.
pub async fn start_validation(
    db: &DatabaseConnection,
    artifacts: ArtifactSettings,
    org_id: i64,
    caller_id: i64,
    id: Uuid,
    request: pnex_core::agent_runs::ArtifactInput,
) -> Result<pnex_core::agent_runs::AgentRun, AgentError> {
    let mut agent = get(db, org_id, id).await?;
    if !agent.spec.inputs.contains(&request.name) {
        agent.spec.inputs.push(request.name.clone());
    }
    let start = AgentRunStart {
        inputs: vec![request],
        ..Default::default()
    };
    start_agent(
        db,
        artifacts,
        org_id,
        caller_id,
        agent,
        &start,
        None,
        Default::default(),
    )
    .await
}

async fn start_agent(
    db: &DatabaseConnection,
    artifacts: ArtifactSettings,
    org_id: i64,
    caller_id: i64,
    agent: Agent,
    start: &AgentRunStart,
    flow_run: Option<(Uuid, i64)>,
    (types, actions): (Vec<String>, Vec<String>),
) -> Result<pnex_core::agent_runs::AgentRun, AgentError> {
    let id = Uuid::parse_str(&agent.id).map_err(|e| DbErr::Custom(e.to_string()))?;
    if crate::services::provenance::needs_review(db, "agent", &agent.id, i64::from(agent.version))
        .await?
    {
        return Err(AgentError::NeedsReview);
    }
    // A skill or a prompt removed since the record was saved: said now, not missing from
    // the sandbox.
    if let Some((field, token)) =
        crate::services::ai_instructions::check_pins(db, org_id, &agent.spec.skills).await?
    {
        return Err(invalid(field, token));
    }
    let pins = pnex_core::ai_instructions::pins_at_launch(&agent.spec.prompts, &start.prompts)
        .map_err(|(f, t)| invalid(f, &t))?;
    if let Some((field, token)) =
        crate::services::ai_instructions::check_prompt_pins(db, org_id, &pins, true).await?
    {
        return Err(invalid(field, &token));
    }
    let body = run_of(&agent.spec, start).map_err(|(f, t)| invalid(f, t))?;
    let chain = chain_of(start)?;
    let provider = match &agent.spec.provider_id {
        Some(p) => Some(Uuid::parse_str(p).map_err(|_| AgentError::ProviderNotFound)?),
        None => None,
    };
    let origin = RunOrigin {
        agent_id: id,
        agent_version: agent.version,
        provider_id: provider,
        prompts: start.prompts.clone(),
        flow_run,
        types,
        actions,
    };
    match agent.spec.level {
        AgentLevel::Hosted => {
            agent_runs::create_as(
                db,
                artifacts,
                org_id,
                caller_id,
                &body,
                Some(origin),
                chain.as_ref(),
            )
            .await
        }
        AgentLevel::Internal => {
            agent_runs::create_internal(
                db,
                artifacts,
                org_id,
                caller_id,
                &body,
                origin,
                chain.as_ref(),
            )
            .await
        }
    }
    .map_err(AgentError::Run)
}

/// The chain a start names or opens (D716, D718); none for a bare start.
fn chain_of(start: &AgentRunStart) -> Result<Option<ChainPick>, AgentError> {
    if let Some(id) = &start.chain_id {
        let id = Uuid::parse_str(id).map_err(|_| invalid("chain_id", "invalid"))?;
        return Ok(Some(ChainPick::Join(id)));
    }
    if start.subject.is_none() && start.chain_limits.is_none() && start.ticket.is_none() {
        return Ok(None);
    }
    if let Some((field, token)) = start.ticket.as_ref().and_then(|t| t.error()) {
        return Err(invalid(field, token));
    }
    if let Some(s) = &start.subject {
        if !pnex_core::agent_chains::subject_is_valid(s) {
            return Err(invalid("subject", "invalid"));
        }
    }
    let limits = start.chain_limits.unwrap_or_default();
    if let Some((field, token)) = limits.error() {
        return Err(invalid(field, token));
    }
    Ok(Some(ChainPick::Open {
        subject: start.subject.clone(),
        limits,
        ticket: start.ticket.clone(),
    }))
}
