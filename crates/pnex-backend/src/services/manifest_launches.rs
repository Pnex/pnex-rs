//! `apply` launched by a machine (api.md D1355): one request per launch, decided as a
//! whole. The documents wait sealed by the vault and are erased with the decision.

use std::collections::BTreeSet;
use std::sync::Arc;

use loco_rs::app::AppContext;
use pnex_api_contract::iam::Access;
use pnex_api_contract::kinds::{Kind, KINDS};
use pnex_core::manifest::{
    LaunchState, ManifestAction, ManifestApproval, ManifestChange, ManifestLaunch,
};
use pnex_core::ontology::proposal::{
    AssigneeKind, ProposalInput, ProposalKind, ProposalStatus, ProposalView, REASON_MAX,
};
use pnex_manifests::{change_of, documents, Doc, Org, Shape};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement, TransactionTrait,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::compute_limits::Saturated;
use super::iam::{service, store, Grants};
use super::manifests::{org_name, with_org, Caller, Refused, TooLarge, READ, WRITE};
use super::ontology::{proposal_routing, proposals, Actor, OntologyError};
use super::secrets::{Keyring, Sealed};
use super::{agent_gate, db_lock, ontology};
use crate::auth::ManifestWriter;

pub const DOCUMENT_MAX: usize = 1024 * 1024;
const DOCS_MAX: usize = 200;
/// Differences of one launch, as JSON. Cutting them would hide a change from who decides.
const CHANGES_MAX: usize = 1024 * 1024;
/// Requests of one service account, or of one person through the assistant, waiting at once.
const OPEN_MAX: usize = 20;
/// What the assistant may write for a person: the objects of a process. Types, access,
/// secrets, connectors and physical objects stay written by a person (D1585, D1586).
pub const ASSISTANT_KINDS: &[&str] = &[
    "Chart",
    "Dashboard",
    "DetectionRule",
    "Flow",
    "Function",
    "NamedRequest",
    "Notebook",
    "NotifyTemplate",
    "ObjectSet",
    "Pipeline",
    "Process",
    "Rule",
];
/// Gaps the assistant names (a missing type or connector), and the length of each.
const MISSING_MAX: usize = 20;
const MISSING_CHARS: usize = 200;
/// Objects the request names; the others are counted.
const SHOWN_MAX: usize = 50;
const TTL_S: i64 = 7 * 24 * 3_600;
const ERROR_MAX: usize = 1_000;
/// Seconds a launch waits for another one of its org.
const CLAIM_WAIT_S: u32 = 15;

#[derive(Debug)]
pub enum LaunchError {
    /// The documents cannot be applied, whoever decides: why, in English.
    Invalid(String),
    TooLarge,
    Busy(Saturated),
    /// [`OPEN_MAX`] requests wait already.
    Full,
    /// Someone is applying it right now.
    Applying,
    /// A kind the assistant may not write (business-automation.md D1585).
    KindRefused(String),
    /// The organisation moved since the differences were shown: they are fresh now.
    Changed,
    /// A right the decision needs.
    Denied(&'static str),
    /// The apply stopped on an object; the request stays open.
    Failed(String),
    Ontology(OntologyError),
    Internal(String),
}

impl From<OntologyError> for LaunchError {
    fn from(e: OntologyError) -> Self {
        Self::Ontology(e)
    }
}

impl From<DbErr> for LaunchError {
    fn from(e: DbErr) -> Self {
        Self::Ontology(e.into())
    }
}

type Result<T> = std::result::Result<T, LaunchError>;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// An error of the engine, without what a route answered beyond its code: it may quote a
/// value of the file, and this text is kept.
fn message(e: &anyhow::Error) -> String {
    let text = match e.downcast_ref::<Refused>() {
        Some(r) => {
            let code = r.body["error"].as_str().unwrap_or("refused");
            let place = e.to_string();
            match place.starts_with("HTTP ") {
                true => format!("HTTP {} {code}", r.status.as_u16()),
                false => format!("{place}: HTTP {} {code}", r.status.as_u16()),
            }
        }
        None => format!("{e:#}"),
    };
    text.chars().take(ERROR_MAX).collect()
}

fn engine(e: anyhow::Error) -> LaunchError {
    if let Some(s) = e.downcast_ref::<Saturated>() {
        return LaunchError::Busy(*s);
    }
    if e.is::<TooLarge>() {
        return LaunchError::TooLarge;
    }
    LaunchError::Invalid(message(&e))
}

// ─────────────────────────── who decides ───────────────────────────

pub async fn approval(
    db: &DatabaseConnection,
    org_id: i64,
    account: Uuid,
) -> Result<ManifestApproval> {
    let row = db
        .query_one_raw(stmt(
            "SELECT m.automatic, m.routing FROM iam_service_accounts s \
             LEFT JOIN manifest_approvals m ON m.service_account_id = s.id \
             WHERE s.org_id = $1 AND s.id = $2",
            vec![org_id.into(), account.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let Some(automatic) = row.try_get("", "automatic")? else {
        return Ok(ManifestApproval::default());
    };
    Ok(ManifestApproval {
        automatic,
        routing: parsed(row.try_get("", "routing")?)?,
    })
}

pub async fn set_approval(
    db: &DatabaseConnection,
    org_id: i64,
    account: Uuid,
    new: &ManifestApproval,
) -> Result<()> {
    proposal_routing::check(db, org_id, &new.routing, true).await?;
    let done = db
        .execute_raw(stmt(
            "INSERT INTO manifest_approvals (service_account_id, automatic, routing) \
             SELECT id, $3, $4 FROM iam_service_accounts WHERE org_id = $1 AND id = $2 \
             ON CONFLICT (service_account_id) DO UPDATE \
               SET automatic = $3, routing = $4, updated_at = now()",
            vec![
                org_id.into(),
                account.into(),
                new.automatic.into(),
                json!(new.routing).into(),
            ],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(OntologyError::NotFound.into()),
        _ => Ok(()),
    }
}

fn kind_of(name: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.kind == name)
}

fn permission(operation: &str) -> &'static str {
    match pnex_api_contract::iam::operation(operation) {
        Some(Access::Org(p)) => p,
        // Not an operation of an org: no role gives it.
        _ => "unregistered",
    }
}

/// Permissions that applying `changes` takes.
fn needed(changes: &[ManifestChange]) -> BTreeSet<&'static str> {
    changes
        .iter()
        .filter(|c| c.action != ManifestAction::None)
        .filter_map(|c| kind_of(&c.kind))
        // A creation may go on with an update.
        .flat_map(|k| [permission(k.create), permission(k.update)])
        .collect()
}

/// Whether the service account may write all of it alone: its roles allow it, and it is
/// neither access nor roles, which only a person decides.
fn account_may(grants: &Grants, changes: &[ManifestChange]) -> bool {
    needed(changes)
        .iter()
        .all(|p| !p.starts_with("iam:") && !p.starts_with("iam.") && grants.can(p))
}

// ─────────────────────────── filing ───────────────────────────

fn read(org: &mut Org, text: &str) -> anyhow::Result<Vec<(String, Doc)>> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<(String, Doc)> = Vec::new();
    for (i, doc) in documents(&org.contract, text)?.into_iter().enumerate() {
        let at = format!("document {}", i + 1);
        if i == DOCS_MAX {
            anyhow::bail!("more than {DOCS_MAX} documents in one launch");
        }
        if doc.metadata.org.is_some() && doc.metadata.org != org.name {
            anyhow::bail!(
                "{at}: `org` is not the organisation of this service account, `{}`",
                org.name.as_deref().unwrap_or_default()
            );
        }
        if !seen.insert((doc.kind.clone(), doc.metadata.name.clone())) {
            anyhow::bail!("{at}: {} {} is there twice", doc.kind, doc.metadata.name);
        }
        out.push((at, doc));
    }
    if out.is_empty() {
        anyhow::bail!("no document to apply");
    }
    Ok(out)
}

fn compare(org: &mut Org, docs: &[(String, Doc)]) -> anyhow::Result<Vec<ManifestChange>> {
    org.expect(docs.iter().map(|(_, d)| d));
    let mut out = Vec::new();
    let mut size = 0;
    for (at, doc) in docs {
        let change = match change_of(org, doc) {
            Ok(c) => c,
            Err(e)
                if e.downcast_ref::<Refused>()
                    .is_some_and(|r| r.status == axum::http::StatusCode::FORBIDDEN) =>
            {
                ManifestChange {
                    kind: Shape::new(&org.contract, &doc.kind)?.k.kind.to_string(),
                    name: doc.metadata.name.clone(),
                    action: ManifestAction::Unknown,
                    lines: Vec::new(),
                }
            }
            Err(e) => {
                return Err(e.context(format!("{at}: {} {}", doc.kind, doc.metadata.name)));
            }
        };
        size += change.lines.iter().map(|l| l.len() + 4).sum::<usize>();
        if size > CHANGES_MAX {
            return Err(TooLarge.into());
        }
        out.push(change);
    }
    Ok(out)
}

async fn open_text(
    ctx: &AppContext,
    org_id: i64,
    id: Uuid,
    r: &sea_orm::QueryResult,
) -> Result<String> {
    let sealed = Sealed {
        ciphertext: r.try_get("", "ciphertext")?,
        nonce: r.try_get("", "nonce")?,
        dek_id: r.try_get("", "dek_id")?,
    };
    keyring(ctx)?
        .open(&ctx.db, Some(org_id), id, &sealed)
        .await
        .map_err(|e| LaunchError::Internal(e.to_string()))
}

fn keyring(ctx: &AppContext) -> Result<Keyring> {
    Keyring::from_config(&ctx.config).map_err(|e| LaunchError::Internal(e.to_string()))
}

/// Fingerprint of the differences a person read.
fn digest(changes: &[ManifestChange]) -> String {
    crate::services::media::sha256_hex(json!(changes).to_string().as_bytes())
}

/// Files the documents of service account `sp`, and runs them at once when the org lets it.
pub async fn file(
    ctx: &AppContext,
    router: Arc<axum::Router>,
    sp: &service::ServicePrincipal,
    account: (i64, &str),
    grants: &Grants,
    document: String,
    reason: &str,
) -> Result<ManifestLaunch> {
    let db = &ctx.db;
    let org_id = sp.org_id;
    if document.len() > DOCUMENT_MAX {
        return Err(LaunchError::TooLarge);
    }
    let waiting = open_launches(db, org_id, sp.id).await?;
    {
        // The same files sent again while they wait: the request already there. One at a
        // time in memory, and only those of the same length (the cipher adds 16 bytes).
        let _slot = super::compute_limits::manifest()
            .acquire()
            .await
            .map_err(LaunchError::Busy)?;
        for (id, length) in &waiting {
            if *length != document.len() as i64 + 16 {
                continue;
            }
            let row = db
                .query_one_raw(stmt(
                    "SELECT ciphertext, nonce, dek_id FROM manifest_launches \
                     WHERE org_id = $1 AND proposal_id = $2 AND ciphertext IS NOT NULL",
                    vec![org_id.into(), (*id).into()],
                ))
                .await?;
            let Some(row) = row else { continue };
            if open_text(ctx, org_id, *id, &row).await? == document {
                return view(db, org_id, *id).await;
            }
        }
    }

    let caller = Caller::Account(ManifestWriter { key_id: sp.key_id });
    let text = document.clone();
    let name = org_name(db, org_id).await?;
    let changes = with_org(router.clone(), caller, READ, move |org| {
        org.name = name;
        let docs = read(org, &text)?;
        compare(org, &docs)
    })
    .await
    .map_err(engine)?;
    if changes.iter().all(|c| c.action == ManifestAction::None) {
        return Ok(ManifestLaunch {
            state: LaunchState::Unchanged,
            proposal_id: None,
            digest: digest(&changes),
            changes,
            result: Vec::new(),
            error: None,
        });
    }
    if waiting.len() >= OPEN_MAX {
        return Err(LaunchError::Full);
    }

    let ManifestApproval {
        automatic,
        mut routing,
    } = approval(db, org_id, sp.id).await?;
    let may = account_may(grants, &changes);
    let agent = |r: &pnex_core::ontology::proposal::Routing| {
        r.approval
            .first()
            .filter(|s| s.who.kind == AssigneeKind::Agent)
            .and_then(|s| Uuid::parse_str(&s.who.reference).ok())
    };
    // A person decides what the account may not write, and what a validator alone cannot
    // judge: a value it does not see, or a change of the agents it is one of.
    let blind = |c: &ManifestChange| {
        pnex_manifests::hides(c)
            || matches!(c.kind.as_str(), "Agent" | "AiProvider" | "Instruction")
    };
    let beyond = !may || changes.iter().any(blind);
    if beyond && routing.approval.len() == 1 && agent(&routing).is_some() {
        routing.approval.clear();
    }
    if automatic && may {
        routing.approval.clear();
    }
    let ttl = routing.due_in_s.unwrap_or(0).max(TTL_S);
    routing.expires_in_s = routing.expires_in_s.or(Some(ttl));
    let validator = agent(&routing);

    let (author, name) = account;
    let objects: Vec<String> = changes
        .iter()
        .filter(|c| c.action != ManifestAction::None)
        .map(|c| format!("{} {}", c.kind, c.name).chars().take(120).collect())
        .collect();
    let title = match objects.len() {
        1 => format!("{name} · {}", objects[0]),
        n => format!("{name} · {} +{}", objects[0], n - 1),
    };
    let count = objects.len();
    let values = json!({
        "objects": objects.into_iter().take(SHOWN_MAX).collect::<Vec<_>>(), "count": count,
    });
    let input = ProposalInput {
        kind: Some(ProposalKind::ManifestApply),
        type_key: "manifest".into(),
        title: Some(title),
        values: values.as_object().cloned().unwrap_or_default(),
        evidence: match reason {
            "" => Value::Null,
            r => json!({ "reason": r }),
        },
        origin: format!("service:{}", sp.id),
        routing,
        ..Default::default()
    };
    let txn = db.begin().await?;
    // The same files may be sent again tomorrow, even after a refusal.
    let scope = format!("|{}", Uuid::new_v4());
    let id = proposals::propose_by(&txn, org_id, &input, Some(author), &scope, &[])
        .await?
        .ok_or(OntologyError::NotFound)?;
    let sealed = keyring(ctx)?
        .seal(&txn, Some(org_id), id, &document)
        .await
        .map_err(|e| LaunchError::Internal(e.to_string()))?;
    txn.execute_raw(stmt(
        "INSERT INTO manifest_launches (proposal_id, org_id, service_account_id, key_id, \
           ciphertext, nonce, dek_id, changes) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        vec![
            id.into(),
            org_id.into(),
            sp.id.into(),
            sp.key_id.into(),
            sealed.ciphertext.into(),
            sealed.nonce.into(),
            sealed.dek_id.into(),
            json!(changes).into(),
        ],
    ))
    .await?;
    txn.commit().await?;

    if automatic && may {
        let applied =
            accept_as_account(ctx, router, org_id, id, author, Some("automatic".into())).await;
        // Taken by a person meanwhile, or behind another launch: it stays open.
        if let Err(e) = applied.map(drop) {
            if !matches!(e, LaunchError::Applying) {
                settle_failed(db, org_id, id, e).await?;
            }
        }
    } else if let Some(validator) = validator {
        let text = serde_json::to_string_pretty(&json!({
            "requested_by": format!("service account {name}"), "action": "apply these manifests",
            "changes": changes, "reason": reason,
        }))
        .unwrap_or_default();
        // Past this size the validator would read the beginning only.
        match text.len() as u64 > super::internal_agents::INPUT_MAX_BYTES {
            true => agent_gate::to_human(db, org_id, id).await?,
            false => agent_gate::hand_over(ctx, org_id, id, validator, None, text).await?,
        }
    }
    view(db, org_id, id).await
}

/// Files the manifests the assistant wrote for `user` (business-automation.md D1583). The
/// differences are read with the rights of this person, and a person always decides, with
/// their own rights (D1584): no automatic apply, no validator agent.
#[allow(clippy::too_many_arguments)]
pub async fn file_for_person(
    ctx: &AppContext,
    router: Arc<axum::Router>,
    headers: axum::http::HeaderMap,
    org_id: i64,
    user_id: i64,
    document: String,
    reason: &str,
    missing: &[String],
) -> Result<ManifestLaunch> {
    let db = &ctx.db;
    if document.len() > DOCUMENT_MAX {
        return Err(LaunchError::TooLarge);
    }
    let text = document.clone();
    let name = org_name(db, org_id).await?;
    let read_kinds = with_org(router, Caller::Request(headers), READ, move |org| {
        org.name = name;
        let docs = read(org, &text)?;
        for (_, d) in &docs {
            let kind = Shape::new(&org.contract, &d.kind)?.k.kind;
            if !ASSISTANT_KINDS.contains(&kind) {
                return Ok(Err(kind.to_string()));
            }
        }
        compare(org, &docs).map(Ok)
    })
    .await
    .map_err(engine)?;
    let changes = read_kinds.map_err(LaunchError::KindRefused)?;
    if changes.iter().all(|c| c.action == ManifestAction::None) {
        return Ok(ManifestLaunch {
            state: LaunchState::Unchanged,
            proposal_id: None,
            digest: digest(&changes),
            changes,
            result: Vec::new(),
            error: None,
        });
    }
    let waiting = db
        .query_one_raw(stmt(
            "SELECT count(*)::bigint AS n FROM manifest_launches \
             WHERE org_id = $1 AND requested_by = $2 AND ciphertext IS NOT NULL",
            vec![org_id.into(), user_id.into()],
        ))
        .await?
        .map(|r| r.try_get::<i64>("", "n"))
        .transpose()?
        .unwrap_or(0);
    if waiting as usize >= OPEN_MAX {
        return Err(LaunchError::Full);
    }
    let objects: Vec<String> = changes
        .iter()
        .filter(|c| c.action != ManifestAction::None)
        .map(|c| format!("{} {}", c.kind, c.name).chars().take(120).collect())
        .collect();
    let title = match objects.len() {
        1 => objects[0].clone(),
        n => format!("{} +{}", objects[0], n - 1),
    };
    let missing: Vec<String> = missing
        .iter()
        .map(|m| m.trim().chars().take(MISSING_CHARS).collect::<String>())
        .filter(|m| !m.is_empty())
        .take(MISSING_MAX)
        .collect();
    let count = objects.len();
    let values = json!({
        "objects": objects.into_iter().take(SHOWN_MAX).collect::<Vec<_>>(), "count": count,
    });
    let reason: String = reason.trim().chars().take(REASON_MAX).collect();
    let mut evidence = serde_json::Map::new();
    if !reason.is_empty() {
        evidence.insert("reason".into(), json!(reason));
    }
    if !missing.is_empty() {
        evidence.insert("missing".into(), json!(missing));
    }
    let routing = pnex_core::ontology::proposal::Routing {
        expires_in_s: Some(TTL_S),
        ..Default::default()
    };
    let input = ProposalInput {
        kind: Some(ProposalKind::ManifestApply),
        type_key: "manifest".into(),
        title: Some(title),
        values: values.as_object().cloned().unwrap_or_default(),
        evidence: match evidence.is_empty() {
            true => Value::Null,
            false => Value::Object(evidence),
        },
        origin: format!("assistant:{user_id}"),
        routing,
        ..Default::default()
    };
    let txn = db.begin().await?;
    let scope = format!("|{}", Uuid::new_v4());
    let id = proposals::propose_by(&txn, org_id, &input, Some(user_id), &scope, &[])
        .await?
        .ok_or(OntologyError::NotFound)?;
    let sealed = keyring(ctx)?
        .seal(&txn, Some(org_id), id, &document)
        .await
        .map_err(|e| LaunchError::Internal(e.to_string()))?;
    txn.execute_raw(stmt(
        "INSERT INTO manifest_launches (proposal_id, org_id, requested_by, \
           ciphertext, nonce, dek_id, changes) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        vec![
            id.into(),
            org_id.into(),
            user_id.into(),
            sealed.ciphertext.into(),
            sealed.nonce.into(),
            sealed.dek_id.into(),
            json!(changes).into(),
        ],
    ))
    .await?;
    txn.commit().await?;
    view(db, org_id, id).await
}

/// An automatic launch that did not go through is refused with its reason: the machine
/// that sent it reads it in the answer.
async fn settle_failed(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    e: LaunchError,
) -> Result<()> {
    let why = match e {
        LaunchError::Failed(why) | LaunchError::Invalid(why) => why,
        LaunchError::Denied(p) => format!("the service account has no `{p}`"),
        LaunchError::Changed => "the organisation changed meanwhile: launch again".into(),
        LaunchError::TooLarge => "too much to read or too long to apply".into(),
        LaunchError::Busy(s) => s.to_string(),
        e => {
            tracing::error!(proposal = %id, error = ?e, "automatic manifest launch failed");
            "internal error".into()
        }
    };
    db.execute_raw(stmt(
        "UPDATE manifest_launches SET error = $3 WHERE org_id = $1 AND proposal_id = $2",
        vec![org_id.into(), id.into(), why.clone().into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "UPDATE proposals SET status = 'rejected', decided_at = now(), reason = $3 \
         WHERE org_id = $1 AND id = $2 AND status = 'proposed'",
        vec![
            org_id.into(),
            id.into(),
            format!("automatic: {why}")
                .chars()
                .take(REASON_MAX)
                .collect::<String>()
                .into(),
        ],
    ))
    .await?;
    Ok(())
}

// ─────────────────────────── deciding ───────────────────────────

/// Who applies an accepted launch.
pub struct Decider {
    pub caller: Caller,
    pub grants: Grants,
    /// Recorded as who decided.
    pub user_id: i64,
    /// Digest of the differences this person read; none when a machine applies.
    pub seen: Option<String>,
}

/// Accepts with the rights of the service account: an automatic launch, or the word of a
/// validator (`user_id`).
pub async fn accept_as_account(
    ctx: &AppContext,
    router: Arc<axum::Router>,
    org_id: i64,
    id: Uuid,
    user_id: i64,
    reason: Option<String>,
) -> Result<ProposalView> {
    let db = &ctx.db;
    let r = db
        .query_one_raw(stmt(
            "SELECT l.key_id, l.changes, s.user_id FROM manifest_launches l \
             JOIN iam_service_accounts s \
               ON s.id = l.service_account_id AND s.org_id = l.org_id \
             WHERE l.org_id = $1 AND l.proposal_id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let grants = store::grants(db, org_id, r.try_get("", "user_id")?, None).await?;
    // The roles may have changed since the launch.
    let changes: Vec<ManifestChange> = parsed(r.try_get("", "changes")?)?;
    if !account_may(&grants, &changes) {
        return Err(LaunchError::Denied("manifests:apply"));
    }
    let key_id = r.try_get("", "key_id")?;
    let decider = Decider {
        caller: Caller::Account(ManifestWriter { key_id }),
        grants,
        user_id,
        seen: None,
    };
    accept(ctx, router, org_id, id, decider, reason).await
}

fn parsed<T: serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| LaunchError::Internal(e.to_string()))
}

/// Applies a launch with the rights of `who`, once, and marks its request accepted. It
/// goes on when the client hangs up.
pub async fn accept(
    ctx: &AppContext,
    router: Arc<axum::Router>,
    org_id: i64,
    id: Uuid,
    who: Decider,
    reason: Option<String>,
) -> Result<ProposalView> {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let out = run(&ctx, router, org_id, id, who, reason).await;
        if matches!(
            out,
            Ok(_) | Err(LaunchError::Applying | LaunchError::Denied(_))
        ) {
            return out;
        }
        let release = ctx
            .db
            .execute_raw(stmt(
                "UPDATE manifest_launches SET applying_until = NULL \
                 WHERE org_id = $1 AND proposal_id = $2",
                vec![org_id.into(), id.into()],
            ))
            .await;
        if let Err(e) = release {
            tracing::warn!(proposal = %id, error = %e, "manifest launch not released");
        }
        out
    })
    .await
    .map_err(|e| LaunchError::Internal(e.to_string()))?
}

async fn run(
    ctx: &AppContext,
    router: Arc<axum::Router>,
    org_id: i64,
    id: Uuid,
    who: Decider,
    reason: Option<String>,
) -> Result<ProposalView> {
    let db = &ctx.db;
    let p = proposals::get(db, org_id, id).await?;
    match (p.kind, p.status) {
        (ProposalKind::ManifestApply, ProposalStatus::Accepted) => return Ok(p),
        (ProposalKind::ManifestApply, ProposalStatus::Proposed) => {}
        (ProposalKind::ManifestApply, _) => return Err(OntologyError::ProposalDecided.into()),
        _ => return Err(OntologyError::NotFound.into()),
    }
    let row = db
        .query_one_raw(stmt(
            "SELECT changes FROM manifest_launches WHERE org_id = $1 AND proposal_id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let shown: Vec<ManifestChange> = parsed(row.try_get("", "changes")?)?;
    // Before the first write: half a launch helps nobody.
    if let Some(p) = needed(&shown).into_iter().find(|p| !who.grants.can(p)) {
        return Err(LaunchError::Denied(p));
    }
    // Claimed for longer than an apply lasts; the request does not expire under it.
    let claimed = claim(db, org_id, id).await?;
    if who.seen.as_ref().is_some_and(|s| *s != digest(&shown)) {
        return Err(LaunchError::Changed);
    }
    let text = open_text(ctx, org_id, id, &claimed).await?;

    enum Done {
        Changed(Vec<ManifestChange>),
        Tried(Vec<String>, Option<String>),
    }
    let before = shown.clone();
    let name = org_name(db, org_id).await?;
    let done = with_org(router, who.caller, WRITE, move |org| {
        org.name = name;
        let docs = read(org, &text)?;
        let now = compare(org, &docs)?;
        if now != before {
            return Ok(Done::Changed(now));
        }
        let mut lines = Vec::new();
        let tried = pnex_manifests::apply(org, &docs, &mut |l| lines.push(l));
        Ok(Done::Tried(lines, tried.err().map(|e| message(&e))))
    })
    .await
    .map_err(engine)?;
    let (lines, error) = match done {
        Done::Changed(now) => {
            // Who approved before approved something else.
            let txn = db.begin().await?;
            super::ontology::approvals::restart(&txn, org_id, id).await?;
            txn.execute_raw(stmt(
                "UPDATE manifest_launches SET changes = $3 WHERE org_id = $1 AND proposal_id = $2",
                vec![org_id.into(), id.into(), json!(now).into()],
            ))
            .await?;
            txn.commit().await?;
            return Err(LaunchError::Changed);
        }
        Done::Tried(lines, error) => (lines, error),
    };
    db.execute_raw(stmt(
        "UPDATE manifest_launches SET result = $3, error = $4 \
         WHERE org_id = $1 AND proposal_id = $2",
        vec![
            org_id.into(),
            id.into(),
            json!(lines).into(),
            error.clone().into(),
        ],
    ))
    .await?;
    if let Some(error) = error {
        return Err(LaunchError::Failed(error));
    }
    let actor = Actor {
        user_id: Some(who.user_id),
        role: crate::models::_entities::sea_orm_active_enums::OrgMemberRole::Viewer,
        source_ref: format!("manual:{}", who.user_id),
        ai: Default::default(),
        transitions: ontology::TransitionRights::Grants(who.grants),
        source_dates: false,
        performer: None,
    };
    let reason = reason.map(|r| r.chars().take(REASON_MAX).collect());
    Ok(proposals::mark_accepted(db, org_id, &actor, id, &id.to_string(), reason).await?)
}

/// Takes the launch, with its sealed documents. One launch of an org at a time: a large
/// one must not hold every slot of the pod, and two would compare with each other's half.
async fn claim(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<sea_orm::QueryResult> {
    const OTHER: &str = "SELECT 1 FROM manifest_launches o WHERE o.org_id = $1 \
         AND o.proposal_id <> $2 AND o.applying_until > now() AND o.ciphertext IS NOT NULL";
    for _ in 0..CLAIM_WAIT_S {
        // Two claims of one org at the same instant would not see each other.
        let txn = db.begin().await?;
        db_lock::xact_lock(&txn, db_lock::ns::MANIFEST_LAUNCH, org_id).await?;
        let claimed = txn
            .query_one_raw(stmt(
                &format!(
                    "WITH open AS (UPDATE proposals \
                         SET expires_at = greatest(expires_at, now() + interval '3 minutes') \
                         WHERE id = $2 AND org_id = $1 AND status = 'proposed' \
                           AND (expires_at IS NULL OR expires_at > now()) RETURNING id) \
                     UPDATE manifest_launches l SET applying_until = now() + interval '3 minutes' \
                     FROM open WHERE l.proposal_id = open.id AND l.ciphertext IS NOT NULL \
                       AND (l.applying_until IS NULL OR l.applying_until < now()) \
                       AND NOT EXISTS ({OTHER}) \
                     RETURNING l.ciphertext, l.nonce, l.dek_id"
                ),
                vec![org_id.into(), id.into()],
            ))
            .await?;
        txn.commit().await?;
        if let Some(row) = claimed {
            return Ok(row);
        }
        let other = db
            .query_one_raw(stmt(OTHER, vec![org_id.into(), id.into()]))
            .await?;
        if other.is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    Err(LaunchError::Applying)
}

/// Keeps a launch from being applied while it is refused; the refusal erases it.
pub async fn hold(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<()> {
    let held = db
        .execute_raw(stmt(
            "UPDATE manifest_launches SET applying_until = now() + interval '10 seconds' \
             WHERE org_id = $1 AND proposal_id = $2 AND ciphertext IS NOT NULL \
               AND (applying_until IS NULL OR applying_until < now())",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    // Already decided: the decision itself says so.
    match held.rows_affected() == 0 && view(db, org_id, id).await?.state == LaunchState::Waiting {
        true => Err(LaunchError::Applying),
        false => Ok(()),
    }
}

/// Refuses a decision on other differences than those shown now.
pub async fn check_seen(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    seen: Option<&str>,
) -> Result<()> {
    let now = view(db, org_id, id).await?;
    match now.state != LaunchState::Waiting || seen == Some(now.digest.as_str()) {
        true => Ok(()),
        false => Err(LaunchError::Changed),
    }
}

/// Launches of one account still waiting, with the length of their sealed documents.
async fn open_launches(
    db: &DatabaseConnection,
    org_id: i64,
    account: Uuid,
) -> Result<Vec<(Uuid, i64)>> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT proposal_id, octet_length(ciphertext)::bigint AS length \
             FROM manifest_launches \
             WHERE org_id = $1 AND service_account_id = $2 AND ciphertext IS NOT NULL",
            vec![org_id.into(), account.into()],
        ))
        .await?;
    let mut out = Vec::new();
    for r in rows {
        out.push((r.try_get("", "proposal_id")?, r.try_get("", "length")?));
    }
    Ok(out)
}

// ─────────────────────────── reading ───────────────────────────

pub async fn view(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<ManifestLaunch> {
    let r = db
        .query_one_raw(stmt(
            "SELECT p.status, p.decided_by, l.changes, l.result, l.error FROM manifest_launches l \
             JOIN proposals p ON p.id = l.proposal_id \
             WHERE l.org_id = $1 AND l.proposal_id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let status: String = r.try_get("", "status")?;
    let error: Option<String> = r.try_get("", "error")?;
    let by: Option<i64> = r.try_get("", "decided_by")?;
    let changes: Vec<ManifestChange> = parsed(r.try_get("", "changes")?)?;
    Ok(ManifestLaunch {
        state: match (status.as_str(), &error) {
            // An earlier try that stopped does not make a refusal a failure.
            ("rejected", Some(_)) if by.is_some() => LaunchState::Refused,
            ("proposed", _) => LaunchState::Waiting,
            ("accepted", _) => LaunchState::Applied,
            ("expired", _) => LaunchState::Expired,
            (_, Some(_)) => LaunchState::Failed,
            _ => LaunchState::Refused,
        },
        proposal_id: Some(id.to_string()),
        digest: digest(&changes),
        changes,
        result: parsed(r.try_get("", "result")?)?,
        error,
    })
}

/// Leaves out the lines of the kinds the reader may not read.
pub fn masked(mut launch: ManifestLaunch, can: impl Fn(&str) -> bool) -> ManifestLaunch {
    for c in &mut launch.changes {
        if !kind_of(&c.kind).is_some_and(|k| can(permission(k.list))) && !c.lines.is_empty() {
            c.lines.clear();
            // Nobody accepts what they were not shown.
            launch.digest.clear();
        }
    }
    launch
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(kind: &str, action: ManifestAction) -> ManifestChange {
        ManifestChange {
            kind: kind.into(),
            name: "x".into(),
            action,
            lines: vec!["spec.a: 1 -> 2".into()],
        }
    }

    /// Every kind is written with a permission of an org role, else nobody could.
    #[test]
    fn every_kind_has_its_permissions() {
        for k in KINDS {
            for op in [k.create, k.update, k.list] {
                assert_ne!(permission(op), "unregistered", "{}: {op}", k.kind);
            }
        }
    }

    #[test]
    fn access_and_roles_wait_for_a_person_whatever_the_account_holds() {
        use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
        let owner = Grants::managed(&OrgMemberRole::Owner);
        let viewer = Grants::managed(&OrgMemberRole::Viewer);
        let flow = change("Flow", ManifestAction::Create);
        assert!(account_may(&owner, std::slice::from_ref(&flow)));
        assert!(!account_may(&viewer, std::slice::from_ref(&flow)));
        for kind in ["Role", "Team", "ServiceAccount"] {
            assert!(!account_may(
                &owner,
                &[flow.clone(), change(kind, ManifestAction::Unknown)]
            ));
            // Already as written: nothing to decide about it.
            assert!(account_may(&owner, &[change(kind, ManifestAction::None)]));
        }
    }

    #[test]
    fn a_kept_error_never_quotes_the_answer_of_a_route() {
        use anyhow::Context;
        let refused = || Refused {
            status: axum::http::StatusCode::BAD_REQUEST,
            body: json!({ "error": "field-invalid", "description": "invalid: \"hunter2\"" }),
        };
        let bare: anyhow::Error = refused().into();
        assert_eq!(message(&bare), "HTTP 400 field-invalid");
        let e = Err::<(), _>(refused()).context("document 1: Secret x");
        assert_eq!(
            message(&e.unwrap_err()),
            "document 1: Secret x: HTTP 400 field-invalid"
        );
    }
}
