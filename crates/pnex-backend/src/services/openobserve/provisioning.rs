//! Lazy provisioning of one OpenObserve org per PNEX org (D2):
//! org `pnex_org_{id}` + dedicated ingestion user, passcode kept in the database
//! (`openobserve_orgs`) for the ingestion path. Triggered on an
//! org's first data — never on the user HTTP path (an
//! O2 outage does not affect the API).

use loco_rs::prelude::*;
use sea_orm::{
    sea_query::OnConflict, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    QueryFilter, Set,
};

use crate::models::_entities::{openobserve_orgs, sea_orm_active_enums::OpenobserveOrgStatus};

use super::client::Client;
use crate::services::db_lock::{ns, TenantLock};

/// Longer than one creation, which is five calls to O2.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Credentials ready to ingest: O2 identifier (URL segment) + Basic
/// `email:passcode`.
#[derive(Debug, Clone)]
pub struct OrgCredentials {
    pub o2_org: String,
    pub email_passcode: String,
}

/// Deterministic identity of the org's ingestion user.
fn ingest_email(org_id: i64) -> String {
    format!("pnex-ingest+org{org_id}@pnex.local")
}

/// Strong password matching the O2 policy (8-128, lowercase,
/// uppercase, digit, special).
pub fn generate_password() -> String {
    use rand::RngExt;
    const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
    const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const DIGIT: &[u8] = b"23456789";
    const SPECIAL: &[u8] = b"!_-@#%+";
    const ALL: [&[u8]; 4] = [LOWER, UPPER, DIGIT, SPECIAL];
    fn pick(rng: &mut impl rand::RngExt, set: &[u8]) -> char {
        set[rng.random_range(0..set.len())] as char
    }
    let mut rng = rand::rng();
    let mut chars: Vec<char> = vec![
        pick(&mut rng, LOWER),
        pick(&mut rng, UPPER),
        pick(&mut rng, DIGIT),
        pick(&mut rng, SPECIAL),
    ];
    for _ in 4..24 {
        let set = ALL[rng.random_range(0..ALL.len())];
        chars.push(pick(&mut rng, set));
    }
    // Fisher-Yates shuffle (the first 4 would otherwise force their position).
    for i in (1..chars.len()).rev() {
        chars.swap(i, rng.random_range(0..=i));
    }
    chars.into_iter().collect()
}

async fn row_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<Option<openobserve_orgs::Model>> {
    openobserve_orgs::Entity::find()
        .filter(openobserve_orgs::Column::OrgId.eq(org_id))
        .one(db)
        .await
        .map_err(|_| Error::InternalServerError)
}

/// Upsert of the provisioning state (success, or failure with a message).
async fn record<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    o2_org: Option<String>,
    token: Option<String>,
    status: OpenobserveOrgStatus,
    last_error: Option<String>,
) -> Result<()> {
    let mut conflict = OnConflict::column(openobserve_orgs::Column::OrgId)
        .update_columns([
            openobserve_orgs::Column::Status,
            openobserve_orgs::Column::LastError,
        ])
        .to_owned();
    if let Some(o) = &o2_org {
        conflict.value(openobserve_orgs::Column::O2Org, o.clone());
    }
    if let Some(t) = &token {
        conflict.value(openobserve_orgs::Column::IngestionToken, t.clone());
    }
    openobserve_orgs::Entity::insert(openobserve_orgs::ActiveModel {
        org_id: Set(org_id),
        o2_org: Set(o2_org.unwrap_or_else(|| format!("pnex_org_{org_id}"))),
        ingestion_token: Set(token),
        status: Set(status),
        last_error: Set(last_error),
        ..Default::default()
    })
    .on_conflict(conflict)
    .exec(db)
    .await
    .map_err(|_| Error::InternalServerError)?;
    Ok(())
}

/// The org's credentials — from the database if already provisioned, otherwise
/// full provisioning (idempotent, including recovery after losing
/// the PG row: org found by name, user password reset
/// by root, passcode re-read).
pub async fn ensure_org_credentials(
    db: &DatabaseConnection,
    client: &Client,
    org_id: i64,
) -> Result<OrgCredentials, String> {
    let db_err = |e: DbErr| format!("db : {e}");
    if let Some(creds) = provisioned_credentials(db, org_id).await? {
        return Ok(creds);
    }
    // The first data of an org comes from several writers at once, and O2 takes two
    // orgs of one name: the loser would write where nobody reads.
    let lock = TenantLock::acquire(db, ns::O2_ORG, org_id, LOCK_WAIT)
        .await
        .map_err(db_err)?;
    if let Some(creds) = provisioned_credentials(lock.conn(), org_id).await? {
        return Ok(creds);
    }
    let result = provision(client, org_id).await;
    let (o2_org, token, status, error) = match &result {
        Ok(c) => (
            Some(c.o2_org.clone()),
            Some(c.email_passcode.clone()),
            OpenobserveOrgStatus::Provisioned,
            None,
        ),
        Err(msg) => (None, None, OpenobserveOrgStatus::Failed, Some(msg.clone())),
    };
    let saved = record(lock.conn(), org_id, o2_org, token, status, error).await;
    lock.release().await;
    if result.is_ok() {
        saved.map_err(|e| format!("db : {e}"))?;
    }
    result
}

/// The org's credentials **read-only** — `None` if the org is not
/// provisioned yet. Module doctrine: never provision on the
/// user HTTP path (dashboard); an org without data simply gets
/// `telemetry.available == false`.
pub async fn provisioned_credentials<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<Option<OrgCredentials>, String> {
    let row = row_of(db, org_id).await.map_err(|e| format!("db : {e}"))?;
    Ok(row
        .filter(|r| r.status == OpenobserveOrgStatus::Provisioned)
        .and_then(|r| {
            r.ingestion_token.map(|token| OrgCredentials {
                o2_org: r.o2_org,
                email_passcode: token,
            })
        }))
}

async fn provision(client: &Client, org_id: i64) -> Result<OrgCredentials, String> {
    let name = format!("pnex_org_{org_id}");
    // O2 does not deduplicate names: search before creating.
    let identifier = match client.find_org_by_name(&name).await? {
        Some(existing) => existing,
        None => client.create_org(&name).await?,
    };
    let email = ingest_email(org_id);
    let password = generate_password();
    match client.create_user(&identifier, &email, &password).await {
        Ok(true) => {}
        // Pre-existing user (PG row lost): root takes over.
        Ok(false) => {
            client
                .reset_user_password(&identifier, &email, &password)
                .await?
        }
        Err(e) => return Err(e),
    }
    let passcode = client.passcode(&identifier, &email, &password).await?;
    Ok(OrgCredentials {
        o2_org: identifier,
        email_passcode: format!("{email}:{passcode}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// O2 policy: 8-128 chars, lowercase + uppercase + digit + special.
    #[test]
    fn passwords_are_compliant() {
        for _ in 0..50 {
            let p = generate_password();
            assert!((8..=128).contains(&p.len()), "length {p}");
            assert!(p.chars().any(char::is_lowercase), "minuscule {p}");
            assert!(p.chars().any(char::is_uppercase), "uppercase {p}");
            assert!(p.chars().any(|c| c.is_ascii_digit()), "digit {p}");
            assert!(p.chars().any(|c| "!_-@#%+".contains(c)), "special {p}");
        }
    }
}
