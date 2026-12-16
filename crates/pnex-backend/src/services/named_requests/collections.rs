//! Collections of named requests (pipelines.md D1290–D1292): those of the org, which may be
//! empty, and one per installed pack that ships requests.

use pnex_core::named_query::{NamedRequestCollection, NamedRequestCollectionInput};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr};
use uuid::Uuid;

use super::{stmt, RequestError};

pub enum CollectionError {
    /// `field token`.
    Invalid(Vec<String>),
    NotFound,
    NameTaken,
    NotEmpty {
        requests: i64,
        connectors: i64,
    },
    Db(DbErr),
}

impl From<DbErr> for CollectionError {
    fn from(e: DbErr) -> Self {
        match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(m))
                if m.contains("named_request_collections_name") =>
            {
                Self::NameTaken
            }
            _ => Self::Db(e),
        }
    }
}

/// `(flow id, request id)` of every request the latest version of a flow plays.
pub async fn flow_uses(db: &DatabaseConnection, org_id: i64) -> Result<Vec<(i64, String)>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "WITH latest AS (SELECT DISTINCT ON (v.flow_id) v.flow_id, v.graph \
               FROM flow_versions v JOIN flows f ON f.id = v.flow_id \
               WHERE f.org_id = $1 ORDER BY v.flow_id, v.version_number DESC) \
             SELECT DISTINCT l.flow_id, n->'config'->'saved'->>'id' AS request \
             FROM latest l, jsonb_array_elements(l.graph->'nodes') n \
             WHERE n->'config'->'saved'->>'id' IS NOT NULL",
            vec![org_id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("", "flow_id")?, r.try_get("", "request")?)))
        .collect()
}

/// The id of a collection of the org, when `id` names one.
pub async fn of_org<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: &str,
) -> Result<Option<Uuid>, DbErr> {
    let Ok(id) = Uuid::parse_str(id) else {
        return Ok(None);
    };
    Ok(db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM named_request_collections WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .map(|_| id))
}

/// Every collection of the org, its own first, by name.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
) -> Result<Vec<NamedRequestCollection>, RequestError> {
    let requests = super::list(db, org_id).await?;
    let connectors = db
        .query_all_raw(stmt(
            "SELECT name, collection FROM connectors WHERE org_id = $1 ORDER BY name",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .map(|r| Ok((r.try_get("", "name")?, r.try_get("", "collection")?)))
        .collect::<Result<Vec<(String, String)>, DbErr>>()?;
    let uses = flow_uses(db, org_id).await?;
    let fill = |mut c: NamedRequestCollection| {
        let mine: Vec<&str> = requests
            .iter()
            .filter(|r| r.query.collection == c.id)
            .map(|r| r.id.as_str())
            .collect();
        c.requests = mine.len() as i64;
        let mut flows: Vec<i64> = uses
            .iter()
            .filter(|(_, r)| mine.contains(&r.as_str()))
            .map(|(f, _)| *f)
            .collect();
        flows.sort_unstable();
        flows.dedup();
        c.flows = flows.len() as i64;
        // Attached to it, or named by one of its requests.
        c.connectors = connectors
            .iter()
            .filter(|(name, of)| {
                *of == c.id
                    || requests
                        .iter()
                        .any(|r| r.query.collection == c.id && r.query.connector == *name)
            })
            .map(|(name, _)| name.clone())
            .collect();
        c
    };
    let own = db
        .query_all_raw(stmt(
            "SELECT id, name, description FROM named_request_collections \
             WHERE org_id = $1 ORDER BY lower(name)",
            vec![org_id.into()],
        ))
        .await?;
    let mut out = own
        .iter()
        .map(|r| {
            Ok(fill(NamedRequestCollection {
                id: r.try_get::<Uuid>("", "id")?.to_string(),
                pack: None,
                name: r.try_get("", "name")?,
                names: Default::default(),
                description: r.try_get("", "description")?,
                requests: 0,
                connectors: Vec::new(),
                flows: 0,
            }))
        })
        .collect::<Result<Vec<_>, DbErr>>()?;
    let installed = db
        .query_all_raw(stmt(
            "SELECT key FROM packs WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .map(|r| r.try_get("", "key"))
        .collect::<Result<Vec<String>, DbErr>>()?;
    let mut packs: Vec<_> = crate::services::ontology::packs::shipped()
        .into_iter()
        .filter(|p| !p.queries.is_empty() && installed.contains(&p.key))
        .map(|p| {
            fill(NamedRequestCollection {
                id: p.key.clone(),
                pack: Some(p.key),
                name: p.name,
                names: p.names,
                description: String::new(),
                requests: 0,
                connectors: Vec::new(),
                flows: 0,
            })
        })
        .collect();
    packs.extend(
        super::catalogue::list(db, org_id)
            .await?
            .into_iter()
            .filter(|s| s.added)
            .map(|s| {
                let id = format!("{}{}", super::catalogue::PREFIX, s.key);
                fill(NamedRequestCollection {
                    pack: Some(id.clone()),
                    id,
                    name: s.name,
                    names: Default::default(),
                    description: String::new(),
                    requests: 0,
                    connectors: Vec::new(),
                    flows: 0,
                })
            }),
    );
    packs.sort_by_cached_key(|c| c.name.to_lowercase());
    out.extend(packs);
    Ok(out)
}

fn violations(input: &NamedRequestCollectionInput) -> Vec<String> {
    let mut out = Vec::new();
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
        out.push("name invalid".into());
    }
    if input.description.chars().count() > 2000 {
        out.push("description max_length:2000".into());
    }
    out
}

async fn one(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<NamedRequestCollection, CollectionError> {
    list(db, org_id)
        .await
        .map_err(|e| match e {
            RequestError::Db(e) => CollectionError::Db(e),
            _ => CollectionError::NotFound,
        })?
        .into_iter()
        .find(|c| c.id == id.to_string())
        .ok_or(CollectionError::NotFound)
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    input: &NamedRequestCollectionInput,
) -> Result<NamedRequestCollection, CollectionError> {
    let wrong = violations(input);
    if !wrong.is_empty() {
        return Err(CollectionError::Invalid(wrong));
    }
    let id = Uuid::new_v4();
    db.execute_raw(stmt(
        "INSERT INTO named_request_collections (id, org_id, name, description, created_by) \
         VALUES ($1, $2, $3, $4, $5)",
        vec![
            id.into(),
            org_id.into(),
            input.name.trim().into(),
            input.description.trim().into(),
            user_id.into(),
        ],
    ))
    .await?;
    one(db, org_id, id).await
}

/// Renames it: its requests keep their versions, so no flow changes.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    input: &NamedRequestCollectionInput,
) -> Result<NamedRequestCollection, CollectionError> {
    let wrong = violations(input);
    if !wrong.is_empty() {
        return Err(CollectionError::Invalid(wrong));
    }
    let done = db
        .execute_raw(stmt(
            "UPDATE named_request_collections SET name = $3, description = $4 \
             WHERE org_id = $1 AND id = $2",
            vec![
                org_id.into(),
                id.into(),
                input.name.trim().into(),
                input.description.trim().into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        return Err(CollectionError::NotFound);
    }
    one(db, org_id, id).await
}

/// Deletes an empty collection: a request is deleted on its own, never with a folder.
pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), CollectionError> {
    let held = db
        .query_one_raw(stmt(
            "SELECT (SELECT count(*) FROM named_requests WHERE org_id = $1 AND collection_id = $2) AS requests, \
               (SELECT count(*) FROM connectors WHERE org_id = $1 AND collection = $2::text) AS connectors",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(CollectionError::NotFound)?;
    let (requests, connectors): (i64, i64) = (
        held.try_get("", "requests")?,
        held.try_get("", "connectors")?,
    );
    if requests + connectors > 0 {
        return Err(CollectionError::NotEmpty {
            requests,
            connectors,
        });
    }
    let done = db
        .execute_raw(stmt(
            "DELETE FROM named_request_collections WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(CollectionError::NotFound),
        _ => Ok(()),
    }
}

/// The collection of the org named like a pack, made when missing: where a copy of the
/// pack's requests goes (D1169, D1290).
pub async fn named_like_pack(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    pack: &str,
) -> Result<String, RequestError> {
    let name = match super::catalogue::name_of(pack) {
        Some(name) => name.to_string(),
        None => crate::services::ontology::packs::shipped()
            .into_iter()
            .find(|p| p.key == pack)
            .map_or_else(|| pack.to_string(), |p| p.name),
    };
    named(db, org_id, user_id, &name).await
}

/// The collection of the org of that name, made when missing.
pub async fn named(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    name: &str,
) -> Result<String, RequestError> {
    let row = db
        .query_one_raw(stmt(
            "WITH made AS (INSERT INTO named_request_collections (id, org_id, name, created_by) \
               VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING RETURNING id) \
             SELECT id FROM made UNION ALL \
             SELECT id FROM named_request_collections WHERE org_id = $2 AND lower(name) = lower($3) \
             LIMIT 1",
            vec![
                Uuid::new_v4().into(),
                org_id.into(),
                name.trim().into(),
                user_id.into(),
            ],
        ))
        .await?
        .ok_or(RequestError::NotFound)?;
    Ok(row.try_get::<Uuid>("", "id")?.to_string())
}
