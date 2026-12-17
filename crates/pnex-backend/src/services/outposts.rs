//! Outposts (it-operations.md D1018, D1019, D1029, D1325): the server names a read of the
//! client's policy, the outpost takes it once and gives back rows. A row stays here only
//! the time its environment sets; who asked what, when and for which case stays longer.

use std::time::Duration;

use chrono::{DateTime, Utc};
use loco_rs::app::AppContext;
use pnex_core::outposts::{
    OutpostAction, OutpostActionCreate, OutpostActionState, OutpostActionView, OutpostCertificate,
    OutpostClaim, OutpostCode, OutpostEnrol, OutpostOutcome, OutpostResult, OutpostView,
    ENROL_CODE_PREFIX,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::services::device_pki::{self, PkiError};
use crate::services::external_calls::{self, Leaving};
use crate::services::runners::{hash, new_token};
use crate::services::secrets::Keyring;

const CODE_TTL: &str = "1 hour";
/// An outpost polls every few seconds: a read nobody took by then is of no use.
const ACTION_TTL: &str = "5 minutes";
/// A read lasts a minute at most: past this, its result will not come.
const RESULT_GRACE: &str = "5 minutes";
/// As long as the line of the outside calls it completes.
const ACTIONS_KEPT: &str = "90 days";
/// The outpost renews every day: it outlives a month without its server.
const CERT_DAYS: i64 = 30;
const SWEEP_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub enum OutpostError {
    NotFound,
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
    Ok(OutpostView {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        environment: r.try_get("", "environment")?,
        keep_rows_hours: r.try_get("", "keep_rows_hours")?,
        online: r.try_get("", "online")?,
        policy_digest: r.try_get("", "policy_digest")?,
        outpost_version: r.try_get("", "outpost_version")?,
        reads: parsed("reads", r.try_get("", "reads")?)?,
        last_seen_at: iso(r, "last_seen_at")?,
        created_at: iso(r, "created_at")?.unwrap_or_default(),
    })
}

const COLUMNS: &str = "id, environment, keep_rows_hours, policy_digest, outpost_version, \
     reads, last_seen_at, created_at, \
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

pub async fn set_keep_rows(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    hours: i32,
) -> Result<OutpostView, OutpostError> {
    let row = db
        .query_one_raw(stmt(
            &format!(
                "UPDATE outposts SET keep_rows_hours = $3 \
                 WHERE org_id = $1 AND id = $2 AND revoked_at IS NULL RETURNING {COLUMNS}"
            ),
            vec![org_id.into(), id.into(), hours.into()],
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
    let version = i32::try_from(body.version).unwrap_or(i32::MAX);
    let id = Uuid::new_v4();
    let txn = db.begin().await?;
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
    .open_as(&txn, id)
    .await?;
    txn.execute_raw(stmt(
        &format!(
            "INSERT INTO outpost_actions \
               (id, org_id, outpost_id, name, version, params, requested_by, case_id, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + interval '{ACTION_TTL}')"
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
        ],
    ))
    .await?;
    txn.commit().await?;
    get_action(db, org_id, id).await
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
        state: parsed::<OutpostActionState>("state", state.into())?,
        code: r.try_get("", "code")?,
        row_count: r.try_get("", "row_count")?,
        truncated: r.try_get("", "truncated")?,
        rows,
        duration_ms: r.try_get("", "duration_ms")?,
        created_at: iso(r, "created_at")?.unwrap_or_default(),
        finished_at: iso(r, "finished_at")?,
    })
}

const ACTION_COLUMNS: &str = "a.id, a.outpost_id, o.environment, a.name, a.version, a.params, \
     a.requested_by, a.case_id, a.state, a.code, a.row_count, a.truncated, a.duration_ms, \
     a.created_at, a.finished_at";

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
pub async fn list_actions(
    db: &DatabaseConnection,
    org_id: i64,
    of: ReadsOf,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<OutpostActionView>), DbErr> {
    let (column, id) = match of {
        ReadsOf::Outpost(id) => ("outpost_id", id),
        ReadsOf::Case(id) => ("case_id", id),
    };
    let count = db
        .query_one_raw(stmt(
            &format!(
                "SELECT count(*) AS n FROM outpost_actions WHERE org_id = $1 AND {column} = $2"
            ),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {ACTION_COLUMNS} FROM outpost_actions a \
                 JOIN outposts o ON o.id = a.outpost_id \
                 WHERE a.org_id = $1 AND a.{column} = $2 \
                 ORDER BY a.created_at DESC, a.id LIMIT $3 OFFSET $4"
            ),
            vec![org_id.into(), id.into(), limit.into(), offset.into()],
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
    let Some(r) = db
        .query_one_raw(stmt(
            "UPDATE outpost_actions SET state = 'claimed' WHERE id = ( \
               SELECT id FROM outpost_actions \
               WHERE outpost_id = $1 AND state = 'queued' AND expires_at > now() \
               ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, name, version, params, requested_by, case_id, expires_at",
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
        proposal_id: None,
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
               truncated = $7, duration_ms = $8, finished_at = now() \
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
