//! Stations (stations.md D1615-D1629): the rows, the relay token, and who may open the view.
//! The org always comes from the caller or from the token (R1).

use pnex_core::stations::{StationView, ONLINE_SECS, TOKEN_PREFIX};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
};
use uuid::Uuid;

use crate::services::runners::{hash, new_token};

/// A relay, known by its token.
#[derive(Debug, Clone, Copy)]
pub struct StationLink {
    pub id: Uuid,
    pub org_id: i64,
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const VIEW_COLUMNS: &str = "s.id, s.name, s.flavor, s.owner_id, \
     COALESCE(NULLIF(u.full_name, ''), u.email) AS owner_name, s.last_seen_at, s.created_at, \
     COALESCE(s.last_seen_at > now() - make_interval(secs => $ONLINE), false) AS online";

fn columns() -> String {
    VIEW_COLUMNS.replace("$ONLINE", &ONLINE_SECS.to_string())
}

fn view(r: &QueryResult, caller: i64) -> Result<StationView, DbErr> {
    let id: Uuid = r.try_get("", "id")?;
    let owner_id: i64 = r.try_get("", "owner_id")?;
    let seen: Option<chrono::DateTime<chrono::Utc>> = r.try_get("", "last_seen_at")?;
    let created: chrono::DateTime<chrono::Utc> = r.try_get("", "created_at")?;
    Ok(StationView {
        id: id.to_string(),
        name: r.try_get("", "name")?,
        flavor: r.try_get("", "flavor")?,
        owner_id,
        owner_name: r.try_get("", "owner_name")?,
        mine: owner_id == caller,
        online: r.try_get("", "online")?,
        last_seen_at: seen.map(|t| t.to_rfc3339()),
        created_at: created.to_rfc3339(),
    })
}

/// The station and its token, shown this once. The caller owns it.
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    owner_id: i64,
    name: &str,
    flavor: &str,
) -> Result<(StationView, String), DbErr> {
    let id = Uuid::new_v4();
    let token = new_token(TOKEN_PREFIX);
    db.execute_raw(stmt(
        "INSERT INTO stations (id, org_id, owner_id, name, flavor, token_hash) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        vec![
            id.into(),
            org_id.into(),
            owner_id.into(),
            name.into(),
            flavor.into(),
            hash(&token).into(),
        ],
    ))
    .await?;
    let station = get(db, org_id, owner_id, id)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("station".into()))?;
    Ok((station, token))
}

pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    caller: i64,
    limit: u64,
    offset: u64,
) -> Result<(i64, Vec<StationView>), DbErr> {
    let count: i64 = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM stations WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .map(|r| r.try_get("", "n"))
        .transpose()?
        .unwrap_or(0);
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT {} FROM stations s JOIN users u ON u.id = s.owner_id \
                 WHERE s.org_id = $1 ORDER BY s.created_at DESC, s.id LIMIT $2 OFFSET $3",
                columns()
            ),
            vec![org_id.into(), (limit as i64).into(), (offset as i64).into()],
        ))
        .await?;
    let rows = rows
        .iter()
        .map(|r| view(r, caller))
        .collect::<Result<_, _>>()?;
    Ok((count, rows))
}

pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    caller: i64,
    id: Uuid,
) -> Result<Option<StationView>, DbErr> {
    db.query_one_raw(stmt(
        &format!(
            "SELECT {} FROM stations s JOIN users u ON u.id = s.owner_id \
             WHERE s.org_id = $1 AND s.id = $2",
            columns()
        ),
        vec![org_id.into(), id.into()],
    ))
    .await?
    .map(|r| view(&r, caller))
    .transpose()
}

/// `false` when the org has no such station.
pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<bool, DbErr> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM stations WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    Ok(done.rows_affected() > 0)
}

/// The relay of a token, noted as seen. `None` for an unknown or deleted station.
pub async fn authenticate(
    db: &DatabaseConnection,
    token: &str,
) -> Result<Option<StationLink>, DbErr> {
    let Some(r) = db
        .query_one_raw(stmt(
            "UPDATE stations SET last_seen_at = now() WHERE token_hash = $1 RETURNING id, org_id",
            vec![hash(token).into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(StationLink {
        id: r.try_get("", "id")?,
        org_id: r.try_get("", "org_id")?,
    }))
}

/// Notes the relay as seen; `false` once the station was deleted.
pub async fn seen(db: &DatabaseConnection, id: Uuid) -> Result<bool, DbErr> {
    let done = db
        .execute_raw(stmt(
            "UPDATE stations SET last_seen_at = now() WHERE id = $1",
            vec![id.into()],
        ))
        .await?;
    Ok(done.rows_affected() > 0)
}

/// The view of a station opens for its owner only, in that org (D1617).
pub async fn is_owner(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    id: Uuid,
) -> Result<bool, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT 1 AS one FROM stations WHERE org_id = $1 AND id = $2 AND owner_id = $3",
            vec![org_id.into(), id.into(), user_id.into()],
        ))
        .await?
        .is_some())
}
