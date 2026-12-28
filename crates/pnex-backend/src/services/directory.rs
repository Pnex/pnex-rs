//! The directory of an org (iam.md §17, D1573–D1577): a machine principal with one SCIM
//! token per org. It adds people (a proposal, unless the org chose automatic), and removes
//! them at once. A person it adds joins as a viewer at a sign-in with that verified email:
//! a PNeX account whose address nobody verified never receives the membership.

use rand::RngExt;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::services::iam::audit;
use crate::services::ontology::{self, proposals, Actor, OntologyError};
use pnex_core::ontology::proposal::{
    DecisionKind, ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, ProposalView,
};

pub const TOKEN_PREFIX: &str = "pnex_scim_";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn hash(token: &str) -> String {
    Sha256::digest(token.trim().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The org whose directory holds this token.
pub async fn authenticate(db: &DatabaseConnection, token: &str) -> Result<Option<i64>, DbErr> {
    if !token.trim().starts_with(TOKEN_PREFIX) {
        return Ok(None);
    }
    let row = db
        .query_one_raw(stmt(
            "SELECT org_id FROM iam_directories WHERE token_hash = $1",
            vec![hash(token).into()],
        ))
        .await?;
    row.map(|r| r.try_get::<i64>("", "org_id")).transpose()
}

/// What the Access page shows of the directory.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct DirectoryState {
    /// A token is issued: the directory may call.
    pub enabled: bool,
    /// People it adds join without a decision (D1575).
    pub automatic: bool,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub token_at: Option<chrono::DateTime<chrono::Utc>>,
    /// People it sent, active or not.
    pub users: i64,
    /// Additions waiting in "To validate".
    pub proposed: i64,
}

pub async fn state(db: &DatabaseConnection, org_id: i64) -> Result<DirectoryState, DbErr> {
    let r = db
        .query_one_raw(stmt(
            "SELECT d.token_hash IS NOT NULL AS enabled, COALESCE(d.automatic, false) AS automatic, \
               d.token_at, \
               (SELECT count(*) FROM directory_users u WHERE u.org_id = $1) AS users, \
               (SELECT count(*) FROM directory_users u WHERE u.org_id = $1 \
                  AND u.status = 'proposed' AND u.active) AS proposed \
             FROM (SELECT $1::bigint AS org_id) o \
             LEFT JOIN iam_directories d ON d.org_id = o.org_id",
            vec![org_id.into()],
        ))
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("directory".into()))?;
    Ok(DirectoryState {
        enabled: r.try_get::<Option<bool>>("", "enabled")?.unwrap_or(false),
        automatic: r.try_get("", "automatic")?,
        token_at: r.try_get("", "token_at")?,
        users: r.try_get("", "users")?,
        proposed: r.try_get("", "proposed")?,
    })
}

/// Issues a new token, which replaces the previous one. Shown once.
pub async fn issue_token(db: &DatabaseConnection, org_id: i64, by: i64) -> Result<String, DbErr> {
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    let token = format!(
        "{TOKEN_PREFIX}{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    db.execute_raw(stmt(
        "INSERT INTO iam_directories (org_id, token_hash, token_at, updated_by) \
         VALUES ($1, $2, now(), $3) \
         ON CONFLICT (org_id) DO UPDATE SET token_hash = $2, token_at = now(), \
           updated_by = $3, updated_at = now()",
        vec![org_id.into(), hash(&token).into(), by.into()],
    ))
    .await?;
    Ok(token)
}

pub async fn revoke_token(db: &DatabaseConnection, org_id: i64, by: i64) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE iam_directories SET token_hash = NULL, token_at = NULL, updated_by = $2, \
           updated_at = now() WHERE org_id = $1",
        vec![org_id.into(), by.into()],
    ))
    .await?;
    Ok(())
}

pub async fn set_automatic(
    db: &DatabaseConnection,
    org_id: i64,
    by: i64,
    automatic: bool,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "INSERT INTO iam_directories (org_id, automatic, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (org_id) DO UPDATE SET automatic = $2, updated_by = $3, updated_at = now()",
        vec![org_id.into(), automatic.into(), by.into()],
    ))
    .await?;
    Ok(())
}

/// A person the directory sent.
#[derive(Debug, Clone)]
pub struct DirUser {
    pub id: Uuid,
    pub user_name: String,
    pub external_id: Option<String>,
    pub display_name: String,
    pub active: bool,
    pub status: String,
    pub user_id: Option<i64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

const COLUMNS: &str =
    "id, user_name, external_id, display_name, active, status, user_id, created_at, updated_at";

fn dir_user(r: &QueryResult) -> Result<DirUser, DbErr> {
    Ok(DirUser {
        id: r.try_get("", "id")?,
        user_name: r.try_get("", "user_name")?,
        external_id: r.try_get("", "external_id")?,
        display_name: r.try_get("", "display_name")?,
        active: r.try_get("", "active")?,
        status: r.try_get("", "status")?,
        user_id: r.try_get("", "user_id")?,
        created_at: r.try_get("", "created_at")?,
        updated_at: r.try_get("", "updated_at")?,
    })
}

#[derive(Debug)]
pub enum DirError {
    /// Another person of the directory has this user name.
    Taken,
    NotFound,
    /// A field the directory sent is refused: its name.
    Invalid(&'static str),
    /// The person is an owner of the org: an owner leaves by a person's gesture (D838).
    Owner,
    Db(DbErr),
}

impl From<DbErr> for DirError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

/// The filter a directory sends to find a person before it creates one.
pub enum Filter {
    UserName(String),
    ExternalId(String),
}

pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    filter: Option<&Filter>,
    start: u64,
    count: u64,
) -> Result<(i64, Vec<DirUser>), DbErr> {
    let (cond, mut values): (&str, Vec<sea_orm::Value>) = match filter {
        None => ("", vec![org_id.into()]),
        Some(Filter::UserName(v)) => (
            " AND user_name = $2",
            vec![org_id.into(), v.to_lowercase().into()],
        ),
        Some(Filter::ExternalId(v)) => (
            " AND external_id = $2",
            vec![org_id.into(), v.clone().into()],
        ),
    };
    let total: i64 = db
        .query_one_raw(stmt(
            &format!("SELECT count(*) AS n FROM directory_users WHERE org_id = $1{cond}"),
            values.clone(),
        ))
        .await?
        .map(|r| r.try_get("", "n"))
        .transpose()?
        .unwrap_or(0);
    let n = values.len();
    values.push((count as i64).into());
    values.push((start.saturating_sub(1) as i64).into());
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {COLUMNS} FROM directory_users WHERE org_id = $1{cond} \
                 ORDER BY created_at, id LIMIT ${} OFFSET ${}",
                n + 1,
                n + 2
            ),
            values,
        ))
        .await?;
    Ok((total, rows.iter().map(dir_user).collect::<Result<_, _>>()?))
}

pub async fn get(db: &impl ConnectionTrait, org_id: i64, id: Uuid) -> Result<DirUser, DirError> {
    db.query_one_raw(stmt(
        &format!("SELECT {COLUMNS} FROM directory_users WHERE org_id = $1 AND id = $2"),
        vec![org_id.into(), id.into()],
    ))
    .await?
    .as_ref()
    .map(dir_user)
    .transpose()?
    .ok_or(DirError::NotFound)
}

/// What the directory sends of a person.
#[derive(Debug, Default)]
pub struct UserInput {
    pub user_name: String,
    pub external_id: Option<String>,
    pub display_name: String,
    pub active: bool,
}

/// The user name is the email the person signs in with.
fn checked_name(name: &str) -> Result<String, DirError> {
    let name = name.trim().to_lowercase();
    let ok = name.len() <= 254
        && !name.chars().any(char::is_whitespace)
        && name
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
    ok.then_some(name).ok_or(DirError::Invalid("userName"))
}

fn checked_display(name: &str) -> Result<String, DirError> {
    let name = name.trim();
    (name.chars().count() <= 200)
        .then(|| name.to_string())
        .ok_or(DirError::Invalid("displayName"))
}

fn record(org_id: i64, operation: &str, u: &DirUser) {
    // The id only: an email in the trail could never be erased from it (D299).
    audit::submit_doc(
        org_id,
        audit::IAM_DECISIONS_STREAM,
        json!({
            "_timestamp": chrono::Utc::now().timestamp_micros(),
            "message": format!("{operation} directory user"),
            "operation": operation,
            "origin": "directory",
            "directory_user_id": u.id.to_string(),
            "user_id": u.user_id,
            "active": u.active,
            "status": u.status,
        }),
    );
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    input: UserInput,
) -> Result<DirUser, DirError> {
    let user_name = checked_name(&input.user_name)?;
    let display_name = checked_display(&input.display_name)?;
    let id = Uuid::new_v4();
    let inserted = db
        .execute_raw(stmt(
            "INSERT INTO directory_users (id, org_id, user_name, external_id, display_name, active) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (org_id, user_name) DO NOTHING",
            vec![
                id.into(),
                org_id.into(),
                user_name.into(),
                input.external_id.into(),
                display_name.into(),
                input.active.into(),
            ],
        ))
        .await?;
    if inserted.rows_affected() == 0 {
        return Err(DirError::Taken);
    }
    let u = get(db, org_id, id).await?;
    let u = if u.active {
        admit(db, org_id, u).await?
    } else {
        u
    };
    record(org_id, "scim_users_create", &u);
    Ok(u)
}

/// What a `PATCH` or `PUT` of the directory changes.
#[derive(Debug, Default)]
pub struct UserChange {
    pub external_id: Option<Option<String>>,
    pub display_name: Option<String>,
    pub active: Option<bool>,
}

pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    change: UserChange,
) -> Result<(DirUser, Option<i64>), DirError> {
    let before = get(db, org_id, id).await?;
    let display_name = match &change.display_name {
        Some(d) => checked_display(d)?,
        None => before.display_name.clone(),
    };
    let external_id = change
        .external_id
        .clone()
        .unwrap_or(before.external_id.clone());
    let active = change.active.unwrap_or(before.active);
    // A removal tightens: it applies at once, before any other write (D1576).
    let removed = if before.active && !active {
        leaving(db, org_id, &before).await?
    } else {
        None
    };
    db.execute_raw(stmt(
        "UPDATE directory_users SET display_name = $3, external_id = $4, active = $5, \
           user_id = CASE WHEN $5 THEN user_id ELSE NULL END, updated_at = now() \
         WHERE org_id = $1 AND id = $2",
        vec![
            org_id.into(),
            id.into(),
            display_name.into(),
            external_id.into(),
            active.into(),
        ],
    ))
    .await?;
    let mut u = get(db, org_id, id).await?;
    if !before.active && active {
        u = admit(db, org_id, u).await?;
    }
    record(org_id, "scim_users_update", &u);
    Ok((u, removed))
}

/// Forgets a person of the directory; the membership to remove, if any.
pub async fn delete(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Option<i64>, DirError> {
    let u = get(db, org_id, id).await?;
    let removed = if u.active {
        leaving(db, org_id, &u).await?
    } else {
        None
    };
    db.execute_raw(stmt(
        "DELETE FROM directory_users WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    record(org_id, "scim_users_delete", &u);
    Ok(removed)
}

/// The member to remove when this person leaves; an owner is refused. An addition still
/// waiting is withdrawn.
async fn leaving(
    db: &DatabaseConnection,
    org_id: i64,
    u: &DirUser,
) -> Result<Option<i64>, DirError> {
    db.execute_raw(stmt(
        "UPDATE proposals SET status = 'superseded', decided_at = now() \
         WHERE org_id = $1 AND kind = 'member_add' AND target_id = $2 AND status = 'proposed'",
        vec![org_id.into(), u.id.to_string().into()],
    ))
    .await?;
    let Some(user) = u.user_id else {
        return Ok(None);
    };
    let role: Option<String> = db
        .query_one_raw(stmt(
            "SELECT role::text AS role FROM organization_members WHERE org_id = $1 AND user_id = $2",
            vec![org_id.into(), user.into()],
        ))
        .await?
        .map(|r| r.try_get("", "role"))
        .transpose()?;
    match role.as_deref() {
        None => Ok(None),
        Some("owner") => Err(DirError::Owner),
        Some(_) => Ok(Some(user)),
    }
}

/// An active person asks to join: at once when the org chose automatic, else a proposal.
async fn admit(db: &DatabaseConnection, org_id: i64, u: DirUser) -> Result<DirUser, DirError> {
    let automatic: bool = db
        .query_one_raw(stmt(
            "SELECT automatic FROM iam_directories WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .map(|r| r.try_get("", "automatic"))
        .transpose()?
        .unwrap_or(false);
    if automatic {
        set_status(db, org_id, u.id, "granted", None).await?;
        return get(db, org_id, u.id).await;
    }
    let mut values = serde_json::Map::new();
    values.insert("directory_user".into(), u.id.to_string().into());
    values.insert("user_name".into(), u.user_name.clone().into());
    values.insert("display_name".into(), u.display_name.clone().into());
    let input = ProposalInput {
        kind: Some(ProposalKind::MemberAdd),
        type_key: "member".into(),
        target_id: Some(u.id.to_string()),
        title: Some(if u.display_name.is_empty() {
            u.user_name.clone()
        } else {
            u.display_name.clone()
        }),
        values,
        // A new origin on each activation: the person is asked for again (fingerprint).
        origin: format!("directory:{}", u.updated_at.timestamp_micros()),
        ..Default::default()
    };
    let proposal = proposals::propose(db, org_id, &input)
        .await
        .map_err(|e| DirError::Db(DbErr::Custom(e.to_string())))?;
    set_status(db, org_id, u.id, "proposed", proposal).await?;
    get(db, org_id, u.id).await
}

async fn set_status(
    db: &impl ConnectionTrait,
    org_id: i64,
    id: Uuid,
    status: &str,
    proposal: Option<Uuid>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "UPDATE directory_users SET status = $3, proposal_id = COALESCE($4, proposal_id), \
           updated_at = now() WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into(), status.into(), proposal.into()],
    ))
    .await?;
    Ok(())
}

/// A person decides on an addition (D1575): accepted, the person joins at their next
/// verified sign-in; rejected, the directory keeps them and nothing else happens.
pub async fn decide(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    d: &ProposalDecision,
) -> ontology::Result<ProposalView> {
    let p = proposals::get(db, org_id, id).await?;
    if p.kind != ProposalKind::MemberAdd {
        return Err(OntologyError::NotFound);
    }
    if actor.user_id.is_none() {
        return Err(OntologyError::WriteForbidden);
    }
    let target = p
        .values
        .get("directory_user")
        .and_then(Value::as_str)
        .and_then(|t| Uuid::parse_str(t).ok())
        .ok_or(OntologyError::NotFound)?;
    match d.decision {
        DecisionKind::Reject => {
            let view = proposals::decide(db, org_id, actor, id, d).await?;
            if view.status == ProposalStatus::Rejected {
                set_status(db, org_id, target, "rejected", None).await?;
            }
            Ok(view)
        }
        DecisionKind::Accept => {
            match p.status {
                ProposalStatus::Accepted => return Ok(p),
                ProposalStatus::Proposed => {}
                _ => return Err(OntologyError::ProposalDecided),
            }
            let reason = d
                .reason
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(|r| {
                    r.chars()
                        .take(pnex_core::ontology::proposal::REASON_MAX)
                        .collect()
                });
            let view = proposals::mark_accepted(db, org_id, actor, id, &target.to_string(), reason)
                .await?;
            set_status(db, org_id, target, "granted", None).await?;
            if let Ok(u) = get(db, org_id, target).await {
                record(org_id, "scim_users_granted", &u);
            }
            Ok(view)
        }
    }
}

/// At a sign-in with a verified email: the orgs whose directory granted this address.
pub async fn join_granted(db: &DatabaseConnection, user_id: i64, email: &str) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "WITH w AS ( \
           UPDATE directory_users SET user_id = $1, updated_at = now() \
           WHERE user_name = lower($2) AND status = 'granted' AND active AND user_id IS NULL \
           RETURNING org_id) \
         INSERT INTO organization_members (org_id, user_id, role, created_at, updated_at) \
         SELECT org_id, $1, 'viewer', now(), now() FROM w \
         ON CONFLICT (org_id, user_id) DO NOTHING",
        vec![user_id.into(), email.into()],
    ))
    .await?;
    Ok(())
}

/// The SCIM form of a person (RFC 7643 §4.1).
pub fn resource(u: &DirUser) -> Value {
    let mut r = json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
        "id": u.id.to_string(),
        "userName": u.user_name,
        "displayName": u.display_name,
        "active": u.active,
        "emails": [{"value": u.user_name, "primary": true}],
        "meta": {
            "resourceType": "User",
            "created": u.created_at.to_rfc3339(),
            "lastModified": u.updated_at.to_rfc3339(),
            "location": format!("/scim/v2/Users/{}", u.id),
        },
    });
    if let Some(e) = &u.external_id {
        r["externalId"] = e.clone().into();
    }
    r
}

/// A boolean as directories send it: `false`, or the string `"False"`.
fn flag(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => s.parse::<bool>().ok().or(match s.as_str() {
            "True" => Some(true),
            "False" => Some(false),
            _ => None,
        }),
        _ => None,
    }
}

fn text(v: &Value, field: &'static str) -> Result<String, DirError> {
    v.as_str()
        .map(str::to_string)
        .ok_or(DirError::Invalid(field))
}

/// The person of a `POST` or `PUT` body.
pub fn parse_user(body: &Value) -> Result<UserInput, DirError> {
    let primary = body["emails"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|e| e["primary"] == true)
                .or_else(|| a.first())
        })
        .and_then(|e| e["value"].as_str());
    let name = body["userName"].as_str().unwrap_or_default();
    // The user name of some directories is a login: the primary email is then the address.
    let user_name = if name.contains('@') {
        Some(name)
    } else {
        primary
    }
    .ok_or(DirError::Invalid("userName"))?;
    let display_name = body["displayName"]
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            let n = &body["name"];
            n["formatted"].as_str().map(str::to_string).or_else(|| {
                let parts: Vec<&str> = [&n["givenName"], &n["familyName"]]
                    .iter()
                    .filter_map(|p| p.as_str())
                    .collect();
                (!parts.is_empty()).then(|| parts.join(" "))
            })
        })
        .unwrap_or_default();
    let active = match body.get("active") {
        None | Some(Value::Null) => true,
        Some(v) => flag(v).ok_or(DirError::Invalid("active"))?,
    };
    Ok(UserInput {
        user_name: user_name.to_string(),
        external_id: body["externalId"].as_str().map(str::to_string),
        display_name,
        active,
    })
}

/// The changes of a `PATCH` body (RFC 7644 §3.5.2): `replace` or `add` of `active`,
/// `displayName` or `externalId`, with a path or as one object.
pub fn parse_patch(body: &Value) -> Result<UserChange, DirError> {
    let ops = body["Operations"]
        .as_array()
        .ok_or(DirError::Invalid("Operations"))?;
    let mut change = UserChange::default();
    let mut set = |path: &str, v: &Value| -> Result<(), DirError> {
        match path {
            "active" => change.active = Some(flag(v).ok_or(DirError::Invalid("active"))?),
            "displayName" => change.display_name = Some(text(v, "displayName")?),
            "externalId" => change.external_id = Some(v.as_str().map(str::to_string)),
            // Other attributes are not kept: they change nothing in PNeX.
            _ => {}
        }
        Ok(())
    };
    for op in ops {
        let kind = op["op"].as_str().unwrap_or_default().to_ascii_lowercase();
        if kind != "replace" && kind != "add" {
            return Err(DirError::Invalid("op"));
        }
        match op["path"].as_str() {
            Some(path) => set(path, &op["value"])?,
            None => {
                let value = op["value"].as_object().ok_or(DirError::Invalid("value"))?;
                for (k, v) in value {
                    set(k, v)?;
                }
            }
        }
    }
    Ok(change)
}

/// The filters a directory sends (RFC 7644 §3.4.2.2): `userName eq "…"` or `externalId eq "…"`.
pub fn parse_filter(filter: &str) -> Result<Filter, DirError> {
    let mut parts = filter.trim().splitn(3, ' ');
    let (Some(attr), Some(op), Some(value)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(DirError::Invalid("filter"));
    };
    let value = value
        .trim()
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or(DirError::Invalid("filter"))?
        .to_string();
    if !op.eq_ignore_ascii_case("eq") {
        return Err(DirError::Invalid("filter"));
    }
    match attr {
        a if a.eq_ignore_ascii_case("userName") => Ok(Filter::UserName(value)),
        a if a.eq_ignore_ascii_case("externalId") => Ok(Filter::ExternalId(value)),
        _ => Err(DirError::Invalid("filter")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_body_reads_as_a_person() {
        let u = parse_user(&json!({
            "userName": "jdoe", "externalId": "e1", "active": "False",
            "emails": [{"value": "x@example.com"}, {"value": "J.Doe@Example.com", "primary": true}],
            "name": {"givenName": "Jane", "familyName": "Doe"}
        }))
        .unwrap();
        assert_eq!(u.user_name, "J.Doe@Example.com");
        assert_eq!(u.display_name, "Jane Doe");
        assert!(!u.active);
        assert_eq!(checked_name(&u.user_name).unwrap(), "j.doe@example.com");
        assert!(matches!(
            checked_name("not an email"),
            Err(DirError::Invalid("userName"))
        ));
        assert!(parse_user(&json!({"userName": "login"})).is_err());
    }

    #[test]
    fn a_patch_reads_with_a_path_or_as_one_object() {
        let c = parse_patch(&json!({"Operations": [
            {"op": "Replace", "path": "active", "value": false},
            {"op": "replace", "value": {"displayName": "Jane", "title": "ignored"}}
        ]}))
        .unwrap();
        assert_eq!(c.active, Some(false));
        assert_eq!(c.display_name.as_deref(), Some("Jane"));
        assert!(parse_patch(&json!({"Operations": [{"op": "remove", "path": "active"}]})).is_err());
    }

    #[test]
    fn only_equality_on_a_name_filters() {
        assert!(matches!(
            parse_filter("userName eq \"a@example.com\""),
            Ok(Filter::UserName(v)) if v == "a@example.com"
        ));
        assert!(
            matches!(parse_filter("externalId eq \"x y\""), Ok(Filter::ExternalId(v)) if v == "x y")
        );
        assert!(parse_filter("userName sw \"a\"").is_err());
        assert!(parse_filter("emails eq \"a\"").is_err());
        assert!(parse_filter("userName eq a").is_err());
    }
}
