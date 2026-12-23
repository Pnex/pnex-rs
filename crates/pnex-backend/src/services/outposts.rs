//! Outposts (it-operations.md D1018, D1019, D1029, D1325): the server names a read of the
//! client's policy, the outpost takes it once and gives back rows. A row stays here only
//! the time its environment sets; who asked what, when and for which case stays longer.

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use loco_rs::app::AppContext;
use pnex_core::err_codes;
use pnex_core::named_query::{PARAMS_MAX, TEXT_MAX};
use pnex_core::ontology::proposal::{
    AssigneeKind, ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, ProposalView,
    REASON_MAX,
};
use pnex_core::outposts::{
    approval_of, journal_stream_is_valid, name_is_valid, OutpostAction, OutpostActionCreate,
    OutpostActionState, OutpostActionView, OutpostApproval, OutpostCertificate, OutpostClaim,
    OutpostCode, OutpostEnrol, OutpostOutcome, OutpostRead, OutpostResult, OutpostSubscriptionView,
    OutpostUpdate, OutpostView, ENROL_CODE_PREFIX, EVERY_READ, NAME_MAX, READS_MAX,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, DbErr, QueryResult,
    Statement, TransactionTrait,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::services::agent_gate;
use crate::services::device_pki::{self, PkiError};
use crate::services::external_calls::{self, Leaving};
use crate::services::ontology::redact::Redaction;
use crate::services::ontology::{self, cases, proposal_routing, proposals, Actor, OntologyError};
use crate::services::runners::{hash, new_token};
use crate::services::secrets::Keyring;

const CODE_TTL: &str = "1 hour";
/// An outpost polls every few seconds: a read nobody took by then is of no use.
const ACTION_TTL: &str = "5 minutes";
/// A request nobody decided in a day is asked again, with fresh eyes.
const PROPOSAL_TTL_S: i64 = 24 * 3600;
/// A read lasts a minute at most: past this, its result will not come.
const RESULT_GRACE: &str = "5 minutes";
/// As long as the line of the outside calls it completes.
const ACTIONS_KEPT: &str = "90 days";
/// The outpost renews every day: it outlives a month without its server.
const CERT_DAYS: i64 = 30;
const SWEEP_EVERY: Duration = Duration::from_secs(60);
/// D1325: the two journals are compared each hour, an hour behind for the collector.
const JOURNAL_EVERY: Duration = Duration::from_secs(3600);
const JOURNAL_LAG: &str = "1 hour";
/// A line comes before its action ends, by the timeout of the action at most.
const JOURNAL_BEFORE_H: i64 = 6;
const JOURNAL_LINES_MAX: i64 = 10_000;

#[derive(Debug)]
pub enum OutpostError {
    NotFound,
    /// A rule of the org wants an approval first (D1345).
    ApprovalRequired,
    /// An outpost already holds this environment.
    EnvironmentTaken,
    CodeInvalid,
    CsrInvalid,
    /// The certificate was cut while its call was under way.
    Cut,
    Pki(PkiError),
    Db(DbErr),
}

impl From<DbErr> for OutpostError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

/// An outpost known by its client certificate: org and environment come from here (R1).
#[derive(Debug, Clone)]
pub struct OutpostPrincipal {
    pub id: Uuid,
    pub org_id: i64,
    pub environment: String,
    fingerprint: String,
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn iso(r: &QueryResult, column: &str) -> Result<Option<String>, DbErr> {
    let at: Option<DateTime<Utc>> = r.try_get("", column)?;
    Ok(at.map(|t| t.to_rfc3339()))
}

fn parsed<T: DeserializeOwned>(column: &str, v: Value) -> Result<T, DbErr> {
    serde_json::from_value(v).map_err(|e| DbErr::Custom(format!("{column}: {e}")))
}

fn view(r: &QueryResult) -> Result<OutpostView, DbErr> {
    let approvals = parsed("approvals", r.try_get("", "approvals")?)?;
    let mut reads: Vec<OutpostRead> = parsed("reads", r.try_get("", "reads")?)?;
    for read in &mut reads {
        read.approval |= approval_of(&approvals, &read.name).is_some_and(|a| a.required);
    }
    let subscriptions: Vec<OutpostSubscriptionView> =
        parsed("subscriptions", r.try_get("", "subscriptions")?)?;
    Ok(OutpostView {
        tables: subscriptions
            .iter()
            .map(|s| {
                (
                    s.subscription.name.clone(),
                    s.dataset_id.clone().unwrap_or_default(),
                )
            })
            .collect(),
        detections: parsed("detections", r.try_get("", "detections")?)?,
        approvals,
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        environment: r.try_get("", "environment")?,
        keep_rows_hours: r.try_get("", "keep_rows_hours")?,
        llm_rows: r.try_get("", "llm_rows")?,
        journal_stream: r.try_get("", "journal_stream")?,
        online: r.try_get("", "online")?,
        policy_digest: r.try_get("", "policy_digest")?,
        outpost_version: r.try_get("", "outpost_version")?,
        reads,
        subscriptions,
        last_seen_at: iso(r, "last_seen_at")?,
        created_at: iso(r, "created_at")?.unwrap_or_default(),
    })
}

const COLUMNS: &str =
    "id, environment, keep_rows_hours, llm_rows, approvals, journal_stream, policy_digest, \
     outpost_version, \
     reads, last_seen_at, created_at, \
     coalesce((SELECT jsonb_agg(s.spec || jsonb_strip_nulls(jsonb_build_object( \
         'dataset_id', s.dataset_id, 'dataset_name', d.name, 'kept_until', s.kept_until, \
         'error', s.error, 'unseen_fields', s.unseen)) ORDER BY s.name) \
       FROM series_subscriptions s LEFT JOIN datasets d ON d.id = s.dataset_id \
       WHERE s.outpost_id = outposts.id AND s.announced), '[]'::jsonb) AS subscriptions, \
     coalesce((SELECT jsonb_object_agg(s.name, s.detection || jsonb_build_object( \
         'table', coalesce(d.name, s.detection->>'table'))) \
       FROM series_subscriptions s LEFT JOIN datasets d ON d.id = s.findings_dataset_id \
       WHERE s.outpost_id = outposts.id AND s.announced AND s.detection IS NOT NULL), \
       '{}'::jsonb) AS detections, \
     COALESCE(last_seen_at > now() - interval '2 minutes', false) AS online";

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    created_by: i64,
    environment: &str,
    keep_rows_hours: i32,
    server: OutpostServer,
) -> Result<OutpostCode, OutpostError> {
    let row = db
        .query_one_raw(stmt(
            "INSERT INTO outposts (org_id, environment, keep_rows_hours, created_by) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (org_id, environment) WHERE revoked_at IS NULL DO NOTHING RETURNING id",
            vec![
                org_id.into(),
                environment.into(),
                keep_rows_hours.into(),
                created_by.into(),
            ],
        ))
        .await?
        .ok_or(OutpostError::EnvironmentTaken)?;
    new_code(db, org_id, row.try_get("", "id")?, server).await
}

/// Where an installation calls, and the authority it must trust there.
pub struct OutpostServer {
    pub url: String,
    pub ca_pem: Option<String>,
}

/// A fresh enrolment code; the one before stops working.
pub async fn new_code(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    server: OutpostServer,
) -> Result<OutpostCode, OutpostError> {
    let code = new_token(ENROL_CODE_PREFIX);
    let row = db
        .query_one_raw(stmt(
            &format!(
                "UPDATE outposts SET code_hash = $3, code_expires_at = now() + interval '{CODE_TTL}' \
                 WHERE org_id = $1 AND id = $2 AND revoked_at IS NULL RETURNING code_expires_at"
            ),
            vec![org_id.into(), id.into(), hash(&code).into()],
        ))
        .await?
        .ok_or(OutpostError::NotFound)?;
    Ok(OutpostCode {
        outpost_id: id.to_string(),
        code,
        expires_at: iso(&row, "code_expires_at")?.unwrap_or_default(),
        server_url: server.url,
        server_ca_pem: server.ca_pem,
    })
}

pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<OutpostView>), DbErr> {
    let count = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM outposts WHERE org_id = $1 AND revoked_at IS NULL",
            vec![org_id.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {COLUMNS} FROM outposts WHERE org_id = $1 AND revoked_at IS NULL \
                 ORDER BY environment LIMIT $2 OFFSET $3"
            ),
            vec![org_id.into(), limit.into(), offset.into()],
        ))
        .await?;
    Ok((count, rows.iter().map(view).collect::<Result<_, _>>()?))
}

pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<OutpostView, OutpostError> {
    let row = db
        .query_one_raw(stmt(
            &format!(
                "SELECT {COLUMNS} FROM outposts \
                 WHERE org_id = $1 AND id = $2 AND revoked_at IS NULL"
            ),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(OutpostError::NotFound)?;
    Ok(view(&row)?)
}

/// Refuses a rule for a name no read can have, and a route to someone out of the org.
pub async fn check_approvals(
    db: &DatabaseConnection,
    org_id: i64,
    rules: &BTreeMap<String, OutpostApproval>,
) -> ontology::Result<()> {
    if rules.len() > READS_MAX || !rules.keys().all(|k| k == EVERY_READ || name_is_valid(k)) {
        return Err(ontology::invalid("approvals", err_codes::FIELD_INVALID));
    }
    for rule in rules.values() {
        proposal_routing::check(db, org_id, &rule.routing, true).await?;
    }
    Ok(())
}

pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    change: &OutpostUpdate,
) -> Result<OutpostView, OutpostError> {
    let row = db
        .query_one_raw(stmt(
            &format!(
                "UPDATE outposts SET keep_rows_hours = COALESCE($3, keep_rows_hours), \
                   llm_rows = COALESCE($4, llm_rows), \
                   approvals = COALESCE($5, approvals), \
                   journal_stream = CASE WHEN $6::text IS NULL THEN journal_stream \
                     ELSE NULLIF($6, '') END, \
                   journal_checked_until = CASE WHEN $6::text IS NULL THEN journal_checked_until \
                     ELSE now() END \
                 WHERE org_id = $1 AND id = $2 AND revoked_at IS NULL RETURNING {COLUMNS}"
            ),
            vec![
                org_id.into(),
                id.into(),
                change.keep_rows_hours.into(),
                change.llm_rows.into(),
                change.approvals.as_ref().map(|a| json!(a)).into(),
                change.journal_stream.clone().into(),
            ],
        ))
        .await?
        .ok_or(OutpostError::NotFound)?;
    Ok(view(&row)?)
}

/// Cuts an outpost: its certificates and its code stop working at once. What it did stays
/// in the journal.
pub async fn revoke(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), OutpostError> {
    let done = db
        .execute_raw(stmt(
            "UPDATE outposts SET revoked_at = now(), code_hash = NULL \
             WHERE org_id = $1 AND id = $2 AND revoked_at IS NULL",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(OutpostError::NotFound);
    }
    Ok(())
}

/// Signed, worth nothing until it is recorded.
struct Signed {
    certificate: OutpostCertificate,
    fingerprint: String,
    expires: DateTime<Utc>,
}

/// Reads the CA on a connection of its own: never call it inside a transaction, where a few
/// requests at once would each hold one connection and wait for a second.
async fn sign(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    id: Uuid,
    csr: rcgen::CertificateSigningRequestParams,
) -> Result<Signed, OutpostError> {
    let not_after = time::OffsetDateTime::now_utc() + time::Duration::days(CERT_DAYS);
    let (cert_pem, fingerprint) =
        device_pki::sign_outpost_cert(db, ring, org_id, id, csr, not_after)
            .await
            .map_err(OutpostError::Pki)?;
    let expires = DateTime::from_timestamp(not_after.unix_timestamp(), 0).unwrap_or_default();
    Ok(Signed {
        certificate: OutpostCertificate {
            cert_pem,
            expires_at: expires.to_rfc3339(),
        },
        fingerprint,
        expires,
    })
}

async fn record<C: ConnectionTrait>(
    txn: &C,
    id: Uuid,
    signed: Signed,
) -> Result<OutpostCertificate, DbErr> {
    txn.execute_raw(stmt(
        "INSERT INTO outpost_certificates (fingerprint_sha256, outpost_id, not_after) \
         VALUES ($1, $2, $3)",
        vec![signed.fingerprint.into(), id.into(), signed.expires.into()],
    ))
    .await?;
    Ok(signed.certificate)
}

/// Consumes the code and signs the key the outpost made. An installation made again cuts
/// the one before.
pub async fn enrol(
    db: &DatabaseConnection,
    ring: &Keyring,
    body: &OutpostEnrol,
) -> Result<OutpostCertificate, OutpostError> {
    let csr = device_pki::read_csr(&body.csr_pem).ok_or(OutpostError::CsrInvalid)?;
    const GOOD: &str = "code_hash = $1 AND environment = $2 \
         AND code_expires_at > now() AND revoked_at IS NULL";
    let code = || vec![hash(&body.code).into(), body.environment.as_str().into()];
    let row = db
        .query_one_raw(stmt(
            &format!("SELECT id, org_id FROM outposts WHERE {GOOD}"),
            code(),
        ))
        .await?
        .ok_or(OutpostError::CodeInvalid)?;
    let (id, org_id): (Uuid, i64) = (row.try_get("", "id")?, row.try_get("", "org_id")?);
    let signed = sign(db, ring, org_id, id, csr).await?;
    let txn = db.begin().await?;
    // The code is spent here, once: of two calls with it, the second finds nothing.
    txn.query_one_raw(stmt(
        &format!("UPDATE outposts SET code_hash = NULL WHERE {GOOD} RETURNING id"),
        code(),
    ))
    .await?
    .ok_or(OutpostError::CodeInvalid)?;
    txn.execute_raw(stmt(
        "UPDATE outpost_certificates SET revoked_at = now() \
         WHERE outpost_id = $1 AND revoked_at IS NULL",
        vec![id.into()],
    ))
    .await?;
    let certificate = record(&txn, id, signed).await?;
    txn.commit().await?;
    tracing::info!(org_id, outpost = %id, "outpost enrolled");
    Ok(certificate)
}

/// A fresh certificate for an outpost that still holds a good one. The old one works until
/// the new one is seen, so a lost answer cuts nothing.
pub async fn renew(
    db: &DatabaseConnection,
    ring: &Keyring,
    who: &OutpostPrincipal,
    csr_pem: &str,
) -> Result<OutpostCertificate, OutpostError> {
    let csr = device_pki::read_csr(csr_pem).ok_or(OutpostError::CsrInvalid)?;
    let signed = sign(db, ring, who.org_id, who.id, csr).await?;
    let txn = db.begin().await?;
    // A new enrolment writes this row first: one of the two waits for the other, so a
    // certificate it cuts can no longer give birth to a newer one.
    txn.execute_raw(stmt(
        "SELECT 1 FROM outposts WHERE id = $1 FOR UPDATE",
        vec![who.id.into()],
    ))
    .await?;
    txn.query_one_raw(stmt(
        "SELECT 1 FROM outpost_certificates c JOIN outposts o ON o.id = c.outpost_id \
         WHERE c.fingerprint_sha256 = $1 AND c.revoked_at IS NULL AND o.revoked_at IS NULL",
        vec![who.fingerprint.as_str().into()],
    ))
    .await?
    .ok_or(OutpostError::Cut)?;
    let certificate = record(&txn, who.id, signed).await?;
    txn.commit().await?;
    Ok(certificate)
}

/// The outpost behind a client certificate, seen now. `None`: unknown, revoked, expired, or
/// not signed by the CA of its org.
pub async fn authenticate(
    db: &DatabaseConnection,
    cert_pem: &str,
) -> Result<Option<OutpostPrincipal>, DbErr> {
    use rustls_pki_types::{pem::PemObject, CertificateDer};
    let Ok(der) = CertificateDer::from_pem_slice(cert_pem.as_bytes()) else {
        return Ok(None);
    };
    let fingerprint = device_pki::fingerprint(&der);
    let Some(r) = db
        .query_one_raw(stmt(
            "SELECT o.id, o.org_id, o.environment FROM outpost_certificates c \
             JOIN outposts o ON o.id = c.outpost_id \
             WHERE c.fingerprint_sha256 = $1 AND c.revoked_at IS NULL AND c.not_after > now() \
               AND o.revoked_at IS NULL",
            vec![fingerprint.as_str().into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    let who = OutpostPrincipal {
        id: r.try_get("", "id")?,
        org_id: r.try_get("", "org_id")?,
        environment: r.try_get("", "environment")?,
        fingerprint: fingerprint.clone(),
    };
    let Some(ca) = device_pki::org_ca_cert(db, who.org_id).await? else {
        return Ok(None);
    };
    if !device_pki::chains_to(&der, &ca) {
        return Ok(None);
    }
    db.execute_raw(stmt(
        "UPDATE outpost_certificates SET revoked_at = now() \
         WHERE outpost_id = $1 AND revoked_at IS NULL AND created_at < \
           (SELECT created_at FROM outpost_certificates WHERE fingerprint_sha256 = $2)",
        vec![who.id.into(), fingerprint.into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "UPDATE outposts SET last_seen_at = now() WHERE id = $1",
        vec![who.id.into()],
    ))
    .await?;
    Ok(Some(who))
}

/// Queues a read and opens its line in the journal of outside calls, both or neither
/// (D1325). The caller has checked the case.
pub async fn ask(
    db: &DatabaseConnection,
    org_id: i64,
    outpost_id: Uuid,
    requested_by: &str,
    case_id: Uuid,
    body: &OutpostActionCreate,
) -> Result<OutpostActionView, OutpostError> {
    let outpost = get(db, org_id, outpost_id).await?;
    if approval_of(&outpost.approvals, &body.name).is_some_and(|a| a.required) {
        return Err(OutpostError::ApprovalRequired);
    }
    let txn = db.begin().await?;
    let id = queue(&txn, org_id, outpost_id, requested_by, case_id, None, body).await?;
    txn.commit().await?;
    get_action(db, org_id, id).await
}

/// Opens the line of the outside calls and queues the read, in the caller's transaction.
async fn queue(
    txn: &DatabaseTransaction,
    org_id: i64,
    outpost_id: Uuid,
    requested_by: &str,
    case_id: Uuid,
    proposal_id: Option<Uuid>,
    body: &OutpostActionCreate,
) -> Result<Uuid, OutpostError> {
    let version = i32::try_from(body.version).unwrap_or(i32::MAX);
    let id = Uuid::new_v4();
    let row = txn
        .query_one_raw(stmt(
            "SELECT environment FROM outposts \
             WHERE org_id = $1 AND id = $2 AND revoked_at IS NULL",
            vec![org_id.into(), outpost_id.into()],
        ))
        .await?
        .ok_or(OutpostError::NotFound)?;
    let environment: String = row.try_get("", "environment")?;
    Leaving {
        org_id,
        source: requested_by,
        system: &environment,
        request: &body.name,
        request_id: "",
        collection: "",
        version: Some(version),
        writes: false,
        method: "outpost",
    }
    .open_as(txn, id)
    .await?;
    txn.execute_raw(stmt(
        &format!(
            "INSERT INTO outpost_actions \
               (id, org_id, outpost_id, name, version, params, requested_by, case_id, proposal_id, \
                expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now() + interval '{ACTION_TTL}')"
        ),
        vec![
            id.into(),
            org_id.into(),
            outpost_id.into(),
            body.name.as_str().into(),
            version.into(),
            json!(body.params).into(),
            requested_by.into(),
            case_id.into(),
            proposal_id.into(),
        ],
    ))
    .await?;
    Ok(id)
}

/// Files the request in the proposals inbox (D1336): someone else accepts it.
fn param_is_valid(name: &str, v: &Value) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && !name.contains('\0')
        && match v {
            Value::String(s) => s.chars().count() <= TEXT_MAX && !s.contains('\0'),
            Value::Number(_) | Value::Bool(_) => true,
            _ => false,
        }
}

/// The case of a well formed read, or the field that is not. Its name and its values are
/// checked again by the outpost, against its policy.
pub async fn check_read(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    body: &OutpostActionCreate,
) -> Result<Result<Uuid, &'static str>, DbErr> {
    if !name_is_valid(&body.name) {
        return Ok(Err("name"));
    }
    if body.version == 0 || i32::try_from(body.version).is_err() {
        return Ok(Err("version"));
    }
    if body.params.len() > PARAMS_MAX || !body.params.iter().all(|(k, v)| param_is_valid(k, v)) {
        return Ok(Err("params"));
    }
    let Ok(case_id) = Uuid::parse_str(&body.case_id) else {
        return Ok(Err("case_id"));
    };
    // A case the asker may not see is no case: its id never comes back.
    let known = cases::exists(db, org_id, case_id).await?
        && !case_hidden(db, org_id, user, case_id).await?;
    Ok(known.then_some(case_id).ok_or("case_id"))
}

pub fn reason_is_valid(reason: &str) -> bool {
    !reason.is_empty() && reason.chars().count() <= REASON_MAX && !reason.contains('\0')
}

/// `scope` tells two requests apart: a fresh one for each time a person or an agent asks.
/// A scope already used files nothing (`NotFound`).
#[allow(clippy::too_many_arguments)]
pub async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    outpost: &OutpostView,
    author: i64,
    origin: &str,
    read: &OutpostActionCreate,
    reason: &str,
    scope: &str,
) -> ontology::Result<ProposalView> {
    let values = json!({
        "environment": outpost.environment, "outpost_id": outpost.id,
        "version": read.version, "params": read.params,
    });
    let mut routing = approval_of(&outpost.approvals, &read.name)
        .map(|a| a.routing.clone())
        .unwrap_or_default();
    let default_expiry = routing.due_in_s.unwrap_or(0).max(PROPOSAL_TTL_S);
    routing.expires_in_s = routing.expires_in_s.or(Some(default_expiry));
    proposal_routing::forget_gone(db, org_id, &mut routing).await?;
    let input = ProposalInput {
        kind: Some(ProposalKind::OutpostRead),
        type_key: read.name.clone(),
        target_id: Some(read.case_id.clone()),
        title: Some(format!("{} · {}", read.name, outpost.environment)),
        values: values.as_object().cloned().unwrap_or_default(),
        evidence: json!({ "reason": reason }),
        origin: origin.into(),
        routing,
        ..Default::default()
    };
    let id = proposals::propose_by(db, org_id, &input, Some(author), scope, &[])
        .await?
        .ok_or(OntologyError::NotFound)?;
    proposals::get(db, org_id, id).await
}

/// Hands a filed read to the validator agent of its rule, when its first step is one
/// (D563). The validator reads the request as data. Without the app, a person decides.
pub async fn hand_to_validator(
    db: &DatabaseConnection,
    app: Option<&AppContext>,
    org_id: i64,
    outpost: &OutpostView,
    p: &ProposalView,
) -> Result<(), DbErr> {
    let first = approval_of(&outpost.approvals, &p.type_key)
        .and_then(|a| a.routing.approval.first())
        .filter(|s| s.who.kind == AssigneeKind::Agent);
    let Some(step) = first else { return Ok(()) };
    let id = Uuid::parse_str(&p.id).map_err(|e| DbErr::Custom(e.to_string()))?;
    let (Some(app), Ok(validator)) = (app, Uuid::parse_str(&step.who.reference)) else {
        return agent_gate::to_human(db, org_id, id).await;
    };
    let asker = p
        .origin
        .strip_prefix("agent:")
        .and_then(|a| Uuid::parse_str(a).ok());
    if let Some(asker) = asker {
        if agent_gate::in_chain_of(db, org_id, asker, validator).await? {
            return agent_gate::to_human(db, org_id, id).await;
        }
    }
    let text = serde_json::to_string_pretty(&json!({
        "requested_by": p.origin, "read": p.type_key, "outpost_environment": outpost.environment,
        "values": p.values, "case_id": p.refs.first().map(|r| &r.id), "reason": p.evidence.get("reason"),
    }))
    .unwrap_or_default();
    agent_gate::hand_over(app, org_id, id, validator, asker, text).await
}

/// Accepts a proposed read: queued as it was asked, once, in the name of who asked.
pub async fn accept(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    d: &ProposalDecision,
) -> ontology::Result<ProposalView> {
    let txn = db.begin().await?;
    let author: Option<i64> = txn
        .query_one_raw(stmt(
            "SELECT author_id FROM proposals WHERE id = $1 AND org_id = $2 FOR UPDATE",
            vec![id.into(), org_id.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?
        .try_get("", "author_id")?;
    let p = proposals::get(&txn, org_id, id).await?;
    match (p.kind, p.status) {
        (ProposalKind::OutpostRead, ProposalStatus::Accepted) => return Ok(p),
        (ProposalKind::OutpostRead, ProposalStatus::Proposed) => {}
        (ProposalKind::OutpostRead, _) => return Err(OntologyError::ProposalDecided),
        _ => return Err(OntologyError::NotFound),
    }
    // An author since erased cannot be told from the decider.
    let author = author.ok_or(OntologyError::NotFound)?;
    if actor.user_id.is_none() || actor.user_id == Some(author) {
        return Err(OntologyError::ProposalOwn);
    }
    let uuid = |v: Option<&str>| {
        v.and_then(|v| Uuid::parse_str(v).ok())
            .ok_or(OntologyError::NotFound)
    };
    let text = |k: &str| p.values.get(k).and_then(Value::as_str);
    let case_id = uuid(p.refs.first().map(|r| r.id.as_str()))?;
    let read = OutpostActionCreate {
        name: p.type_key.clone(),
        version: p
            .values
            .get("version")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(OntologyError::NotFound)?,
        params: p
            .values
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        case_id: case_id.to_string(),
    };
    // A flow keeps its name in the journals; anyone else is named by their account.
    let who = if p.origin.starts_with("flow:") {
        p.origin.clone()
    } else {
        format!("user:{author}")
    };
    let outpost = uuid(text("outpost_id"))?;
    let action = queue(&txn, org_id, outpost, &who, case_id, Some(id), &read)
        .await
        .map_err(|e| match e {
            OutpostError::Db(e) => OntologyError::from(e),
            _ => OntologyError::NotFound,
        })?;
    let reason = d.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let view = proposals::mark_accepted(
        &txn,
        org_id,
        actor,
        id,
        &action.to_string(),
        reason.map(|r| r.chars().take(REASON_MAX).collect()),
    )
    .await?;
    txn.commit().await?;
    Ok(view)
}

fn action_view(r: &QueryResult, rows: Option<Vec<Value>>) -> Result<OutpostActionView, DbErr> {
    let state: String = r.try_get("", "state")?;
    Ok(OutpostActionView {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        outpost_id: r.try_get::<Uuid>("", "outpost_id")?.to_string(),
        environment: r.try_get("", "environment")?,
        name: r.try_get("", "name")?,
        version: r.try_get("", "version")?,
        params: parsed("params", r.try_get("", "params")?)?,
        requested_by: r.try_get("", "requested_by")?,
        case_id: r.try_get::<Uuid>("", "case_id")?.to_string(),
        proposal_id: r
            .try_get::<Option<Uuid>>("", "proposal_id")?
            .map(|p| p.to_string()),
        state: parsed::<OutpostActionState>("state", state.into())?,
        code: r.try_get("", "code")?,
        row_count: r.try_get("", "row_count")?,
        truncated: r.try_get("", "truncated")?,
        rows,
        things: parsed("things", r.try_get("", "things")?)?,
        duration_ms: r.try_get("", "duration_ms")?,
        created_at: iso(r, "created_at")?.unwrap_or_default(),
        finished_at: iso(r, "finished_at")?,
    })
}

const ACTION_COLUMNS: &str = "a.id, a.outpost_id, o.environment, a.name, a.version, a.params, \
     a.requested_by, a.case_id, a.state, a.code, a.row_count, a.truncated, a.duration_ms, \
     a.created_at, a.finished_at, a.proposal_id, a.things";

pub async fn get_action(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<OutpostActionView, OutpostError> {
    // The time to keep holds here too: the sweeper may be late.
    let r = db
        .query_one_raw(stmt(
            &format!(
                "SELECT {ACTION_COLUMNS}, CASE WHEN a.finished_at \
                   > now() - make_interval(hours => o.keep_rows_hours) THEN a.rows END AS rows \
                 FROM outpost_actions a JOIN outposts o ON o.id = a.outpost_id \
                 WHERE a.org_id = $1 AND a.id = $2"
            ),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(OutpostError::NotFound)?;
    let rows: Option<Value> = r.try_get("", "rows")?;
    let rows = rows.map(|v| parsed("rows", v)).transpose()?;
    Ok(action_view(&r, rows)?)
}

/// Whose reads to list.
#[derive(Debug, Clone, Copy)]
pub enum ReadsOf {
    Outpost(Uuid),
    Case(Uuid),
}

/// The reads of one outpost or of one case, the latest first, without their rows.
/// What `user` may not see of the cases (markings D801, rows D1442).
pub async fn unseen(db: &DatabaseConnection, org_id: i64, user: i64) -> Result<Redaction, DbErr> {
    Redaction::NONE.with_markings(db, org_id, user).await
}

/// The case is marked or out of the rows of `user`: for them it does not exist.
pub async fn case_hidden(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    case_id: Uuid,
) -> Result<bool, DbErr> {
    let id = case_id.to_string();
    let seen = unseen(db, org_id, user).await?;
    let seen = seen.for_response(db, org_id, &json!([id])).await?;
    Ok(seen.hides_object(&id))
}

/// The reads of an outpost or a case, without those of a case the reader does not see.
pub async fn list_actions(
    db: &DatabaseConnection,
    org_id: i64,
    of: ReadsOf,
    seen: &Redaction,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<OutpostActionView>), DbErr> {
    let (column, id) = match of {
        ReadsOf::Outpost(id) => ("outpost_id", id),
        ReadsOf::Case(id) => ("case_id", id),
    };
    let mut values: Vec<sea_orm::Value> = vec![org_id.into(), id.into()];
    let readable = seen.readable("c", |v| {
        values.push(v);
        format!("${}", values.len())
    });
    let within = if readable.is_empty() {
        String::new()
    } else {
        format!(
            " AND EXISTS (SELECT 1 FROM objects c WHERE c.id = a.case_id AND c.org_id = $1{readable})"
        )
    };
    let count = db
        .query_one_raw(stmt(
            &format!(
                "SELECT count(*) AS n FROM outpost_actions a \
                 WHERE a.org_id = $1 AND a.{column} = $2{within}"
            ),
            values.clone(),
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let (l, o) = (values.len() + 1, values.len() + 2);
    values.extend([limit.into(), offset.into()]);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {ACTION_COLUMNS} FROM outpost_actions a \
                 JOIN outposts o ON o.id = a.outpost_id \
                 WHERE a.org_id = $1 AND a.{column} = $2{within} \
                 ORDER BY a.created_at DESC, a.id LIMIT ${l} OFFSET ${o}"
            ),
            values,
        ))
        .await?;
    let views = rows.iter().map(|r| action_view(r, None));
    Ok((count, views.collect::<Result<_, _>>()?))
}

/// The oldest read waiting for this outpost, given once: an answer lost on the way ends
/// as `lost`, never as a second read.
pub async fn claim(
    db: &DatabaseConnection,
    who: &OutpostPrincipal,
    said: &OutpostClaim,
) -> Result<Option<OutpostAction>, DbErr> {
    let short = |s: &str| s.chars().take(64).collect::<String>();
    db.execute_raw(stmt(
        "UPDATE outposts SET policy_digest = $2, outpost_version = $3 WHERE id = $1 \
           AND (policy_digest, outpost_version) IS DISTINCT FROM ($2, $3)",
        vec![
            who.id.into(),
            short(&said.policy_digest).into(),
            short(&said.outpost_version).into(),
        ],
    ))
    .await?;
    if let Some(reads) = &said.reads {
        db.execute_raw(stmt(
            "UPDATE outposts SET reads = $2 WHERE id = $1",
            vec![who.id.into(), json!(reads).into()],
        ))
        .await?;
    }
    if let Some(subscriptions) = &said.subscriptions {
        crate::services::outpost_series::announce(db, who.id, subscriptions).await?;
    }
    let Some(r) = db
        .query_one_raw(stmt(
            "UPDATE outpost_actions SET state = 'claimed' WHERE id = ( \
               SELECT id FROM outpost_actions \
               WHERE outpost_id = $1 AND state = 'queued' AND expires_at > now() \
               ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, name, version, params, requested_by, case_id, proposal_id, expires_at",
            vec![who.id.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(OutpostAction {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        environment: who.environment.clone(),
        name: r.try_get("", "name")?,
        version: u32::try_from(r.try_get::<i32>("", "version")?).unwrap_or_default(),
        params: parsed("params", r.try_get("", "params")?)?,
        requested_by: r.try_get("", "requested_by")?,
        on_behalf_of: None,
        case_id: r.try_get::<Uuid>("", "case_id")?.to_string(),
        proposal_id: r
            .try_get::<Option<Uuid>>("", "proposal_id")?
            .map(|p| p.to_string()),
        expires_at: iso(&r, "expires_at")?.unwrap_or_default(),
    }))
}

/// Keeps how a read ended. Repeating the call changes nothing.
pub async fn finish(
    db: &DatabaseConnection,
    who: &OutpostPrincipal,
    id: Uuid,
    result: &OutpostResult,
) -> Result<(), OutpostError> {
    let good = result.outcome == OutpostOutcome::Succeeded;
    let (state, code) = match result.outcome {
        OutpostOutcome::Succeeded => ("succeeded", None),
        OutpostOutcome::Refused => ("refused", Some(result.code.as_deref().unwrap_or("refused"))),
        OutpostOutcome::Failed => ("failed", Some(result.code.as_deref().unwrap_or("failed"))),
    };
    let rows = good.then(|| json!(result.rows));
    let count = good.then(|| i32::try_from(result.rows.len()).unwrap_or(i32::MAX));
    let duration = i64::try_from(result.duration_ms).unwrap_or(i64::MAX);
    let txn = db.begin().await?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE outpost_actions SET state = $3, code = $4, rows = $5, row_count = $6, \
               truncated = $7, duration_ms = $8, things = $9, finished_at = now() \
             WHERE id = $1 AND outpost_id = $2 AND state = 'claimed'",
            vec![
                id.into(),
                who.id.into(),
                state.into(),
                code.into(),
                rows.into(),
                count.into(),
                (good && result.truncated).into(),
                duration.into(),
                json!(result.things).into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return txn
            .query_one_raw(stmt(
                "SELECT 1 AS x FROM outpost_actions WHERE id = $1 AND outpost_id = $2 \
                   AND state <> 'queued'",
                vec![id.into(), who.id.into()],
            ))
            .await?
            .map(|_| ())
            .ok_or(OutpostError::NotFound);
    }
    external_calls::settle(&txn, id, code, count.map(i64::from), Some(duration)).await?;
    txn.commit().await?;
    Ok(())
}

/// The actions an outpost's journal says it was asked for, with the time of the line
/// (D1325). A collector sends a line as it is, as a text field, or with the record split
/// into `record_<field>` fields: the three forms are read.
pub fn journal_actions(hits: &[Value], environment: &str) -> Vec<(Uuid, DateTime<Utc>)> {
    let record = |hit: &Value| -> Option<Map<String, Value>> {
        if let Some(r) = hit.get("record").and_then(Value::as_object) {
            return Some(r.clone());
        }
        let flat: Map<String, Value> = hit
            .as_object()?
            .iter()
            .filter_map(|(k, v)| Some((k.strip_prefix("record_")?.to_string(), v.clone())))
            .collect();
        if !flat.is_empty() {
            return Some(flat);
        }
        hit.as_object()?
            .values()
            .filter_map(Value::as_str)
            .find_map(|text| {
                let line: Value = serde_json::from_str(text.trim()).ok()?;
                line.get("record")?.as_object().cloned()
            })
    };
    hits.iter()
        .filter_map(record)
        .filter(|r| {
            r.get("environment").and_then(Value::as_str) == Some(environment)
                && matches!(
                    r.get("event").and_then(Value::as_str),
                    Some("action_requested" | "action_refused")
                )
        })
        .filter_map(|r| {
            let id = Uuid::parse_str(r.get("action")?.as_str()?).ok()?;
            let at = DateTime::parse_from_rfc3339(r.get("at")?.as_str()?).ok()?;
            Some((id, at.with_timezone(&Utc)))
        })
        .collect()
}

/// What one side holds and the other lacks: actions PneX saw end without a journal line,
/// and journal lines in the window for actions PneX does not know.
pub fn journal_gaps(
    ended: &[Uuid],
    known: &std::collections::HashSet<Uuid>,
    journal: &[(Uuid, DateTime<Utc>)],
    window: (DateTime<Utc>, DateTime<Utc>),
) -> (Vec<Uuid>, Vec<Uuid>) {
    let logged: std::collections::HashSet<Uuid> = journal.iter().map(|(id, _)| *id).collect();
    let missing = ended
        .iter()
        .filter(|id| !logged.contains(id))
        .copied()
        .collect();
    let mut unknown: Vec<Uuid> = journal
        .iter()
        .filter(|(id, at)| *at > window.0 && *at <= window.1 && !known.contains(id))
        .map(|(id, _)| *id)
        .collect();
    unknown.sort();
    unknown.dedup();
    (missing, unknown)
}

/// Compares each outpost's journal with PneX's, an hour behind for the collector, and tells
/// the admins of its org when an action shows on one side only (D1325).
pub async fn compare_journals(app: &AppContext) -> Result<(), DbErr> {
    let db = &app.db;
    let Some(client) = crate::services::openobserve::OpenobserveSettings::from_config(&app.config)
        .map(|s| crate::services::openobserve::client::Client::new(&s))
    else {
        return Ok(());
    };
    let due = db
        .query_all_raw(stmt(
            &format!(
                "SELECT id, org_id, environment, journal_stream, journal_checked_until AS since, \
                   now() - interval '{JOURNAL_LAG}' AS until FROM outposts \
                 WHERE journal_stream IS NOT NULL AND revoked_at IS NULL \
                   AND journal_checked_until <= now() - interval '{JOURNAL_LAG}'"
            ),
            vec![],
        ))
        .await?;
    for row in due {
        let id: Uuid = row.try_get("", "id")?;
        let org_id: i64 = row.try_get("", "org_id")?;
        let environment: String = row.try_get("", "environment")?;
        let stream: String = row.try_get("", "journal_stream")?;
        let since: DateTime<Utc> = row.try_get("", "since")?;
        let until: DateTime<Utc> = row.try_get("", "until")?;
        if !journal_stream_is_valid(&stream) {
            continue;
        }
        let Some(creds) = crate::services::openobserve::provisioned_credentials(db, org_id)
            .await
            .map_err(DbErr::Custom)?
        else {
            continue;
        };
        // An action may end a while after its line: the journal is read from earlier on.
        let found = client
            .search_logs(
                &creds.o2_org,
                &format!("SELECT * FROM \"{stream}\" ORDER BY _timestamp ASC"),
                (since - chrono::Duration::hours(JOURNAL_BEFORE_H)).timestamp_micros(),
                Utc::now().timestamp_micros(),
                0,
                JOURNAL_LINES_MAX,
                &creds.email_passcode,
            )
            .await;
        let hits = match found {
            Ok(found) => found.hits,
            Err(e) if e.contains("not found") => Vec::new(),
            Err(e) => {
                tracing::warn!(outpost = %id, "journal not read: {e}");
                continue;
            }
        };
        // shortcut: past JOURNAL_LINES_MAX lines in the window, the rest is not read and
        // its actions count as missing; page through the search if an outpost gets there.
        let journal = journal_actions(&hits, &environment);
        let ids = |rows: Vec<QueryResult>| {
            rows.iter()
                .map(|r| r.try_get::<Uuid>("", "id"))
                .collect::<Result<Vec<_>, _>>()
        };
        let ended = ids(db
            .query_all_raw(stmt(
                "SELECT id FROM outpost_actions WHERE outpost_id = $1 \
                   AND state IN ('succeeded', 'refused', 'failed', 'lost') \
                   AND finished_at > $2 AND finished_at <= $3",
                vec![id.into(), since.into(), until.into()],
            ))
            .await?)?;
        let logged: Vec<Uuid> = journal.iter().map(|(a, _)| *a).collect();
        let known = ids(db
            .query_all_raw(stmt(
                "SELECT id FROM outpost_actions WHERE outpost_id = $1 AND id = ANY($2)",
                vec![id.into(), logged.into()],
            ))
            .await?)?
        .into_iter()
        .collect();
        let (missing, unknown) = journal_gaps(&ended, &known, &journal, (since, until));
        if !missing.is_empty() || !unknown.is_empty() {
            tracing::warn!(outpost = %id, missing = missing.len(), unknown = unknown.len(),
                "an action shows in one journal only");
            let admins: Vec<i64> = db
                .query_all_raw(stmt(
                    "SELECT user_id FROM organization_members \
                     WHERE org_id = $1 AND role IN ('owner', 'admin')",
                    vec![org_id.into()],
                ))
                .await?
                .iter()
                .filter_map(|r| r.try_get("", "user_id").ok())
                .collect();
            let args = json!({
                "title": environment, "missing": missing.len(), "unknown": unknown.len(),
                "missing_ids": missing.iter().take(20).map(Uuid::to_string).collect::<Vec<_>>(),
                "unknown_ids": unknown.iter().take(20).map(Uuid::to_string).collect::<Vec<_>>(),
            });
            crate::services::notices::notify(
                db,
                org_id,
                &admins,
                "outpost_journal_gap",
                args.as_object().unwrap_or(&Map::new()),
                Some(&format!("/outposts/{id}")),
                Some(&environment),
            )
            .await?;
        }
        db.execute_raw(stmt(
            "UPDATE outposts SET journal_checked_until = $2 WHERE id = $1",
            vec![id.into(), until.into()],
        ))
        .await?;
    }
    Ok(())
}

/// Ends the reads nobody took or answered, erases the rows past their time, drops the old
/// lines and the dead certificates.
pub async fn sweep(db: &DatabaseConnection) -> Result<(), DbErr> {
    let done = format!(
        "WITH done AS (UPDATE outpost_actions SET finished_at = now(), \
             state = CASE state WHEN 'queued' THEN 'expired' ELSE 'lost' END \
           WHERE (state = 'queued' AND expires_at <= now()) \
              OR (state = 'claimed' AND expires_at <= now() - interval '{RESULT_GRACE}') \
           RETURNING id, state) \
         UPDATE external_calls c SET error = done.state FROM done WHERE c.id = done.id"
    );
    let old =
        format!("DELETE FROM outpost_actions WHERE created_at < now() - interval '{ACTIONS_KEPT}'");
    for sql in [
        done.as_str(),
        "UPDATE outpost_actions a SET rows = NULL FROM outposts o \
         WHERE o.id = a.outpost_id AND a.rows IS NOT NULL \
           AND a.finished_at <= now() - make_interval(hours => o.keep_rows_hours)",
        old.as_str(),
        "DELETE FROM outpost_certificates WHERE not_after < now()",
    ] {
        db.execute_raw(stmt(sql, vec![])).await?;
    }
    Ok(())
}

pub fn spawn_sweeper(ctx: &AppContext) {
    let app = ctx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(JOURNAL_EVERY).await;
            if crate::services::singleton::my_turn(&app.db, "outpost-journals", JOURNAL_EVERY).await
            {
                if let Err(e) = compare_journals(&app).await {
                    tracing::warn!("outpost journal comparison failed: {e}");
                }
            }
        }
    });
    let db = ctx.db.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SWEEP_EVERY).await;
            if crate::services::singleton::my_turn(&db, "outpost-sweeper", SWEEP_EVERY).await {
                if let Err(e) = sweep(&db).await {
                    tracing::warn!("outpost sweeper failed: {e}");
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_line_is_read_in_the_three_forms_of_a_collector() {
        let a = Uuid::new_v4();
        let record = json!({ "event": "action_requested", "action": a, "environment": "prod",
            "at": "2026-12-18T01:00:00Z", "seq": 3 });
        let line = json!({ "hash": "h", "record": record }).to_string();
        let flat: Map<String, Value> = record
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (format!("record_{k}"), v.clone()))
            .collect();
        let other = json!({ "record": { "event": "action_requested", "action": Uuid::new_v4(),
            "environment": "test", "at": "2026-12-18T01:00:00Z" } });
        let started = json!({ "record": { "event": "started", "environment": "prod",
            "at": "2026-12-18T01:00:00Z" } });
        let hits = [
            json!({ "hash": "h", "record": record }),
            Value::Object(flat),
            json!({ "log": line, "kubernetes_pod_name": "outpost-0" }),
            other,
            started,
        ];
        let found = journal_actions(&hits, "prod");
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found.iter().all(|(id, _)| *id == a));
    }

    #[test]
    fn an_action_on_one_side_only_is_a_gap() {
        let at = |h| {
            DateTime::parse_from_rfc3339(&format!("2026-12-18T{h:02}:00:00Z"))
                .unwrap()
                .to_utc()
        };
        let (both, silent, forged, old) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let journal = [(both, at(2)), (forged, at(3)), (old, at(0))];
        let known = [both].into_iter().collect();
        let (missing, unknown) = journal_gaps(&[both, silent], &known, &journal, (at(1), at(4)));
        assert_eq!(missing, [silent], "ended in PneX, absent from the journal");
        assert_eq!(
            unknown,
            [forged],
            "a line outside the window waits for its own check"
        );
    }
}
