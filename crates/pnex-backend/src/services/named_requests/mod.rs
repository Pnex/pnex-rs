//! Named requests on a connector or on the Tables of the org (pipelines.md D1160–D1170,
//! D1232–D1236, D1240): those an org saves, version after version, and those of the packs it installed.

pub mod catalogue;
pub mod collections;
pub mod flow;
pub mod run;
pub mod tables;

use pnex_core::connectors::ConnectorKind;
use pnex_core::named_query::{NamedQuery, NamedRequestVersion, NamedRequestView};
use pnex_core::provenance::Provenance;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use uuid::Uuid;

pub enum RequestError {
    /// `field token`, as [`NamedQuery::violations`] gives them.
    Invalid(Vec<String>),
    NotFound,
    NameTaken,
    VersionConflict {
        current: i32,
    },
    /// A deployed flow or a pipeline plays it.
    InUse {
        name: String,
    },
    Db(DbErr),
}

impl From<DbErr> for RequestError {
    fn from(e: DbErr) -> Self {
        // Two saves of one name at the same time: the index decides.
        match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(m))
                if m.contains("named_requests_name") =>
            {
                Self::NameTaken
            }
            _ => Self::Db(e),
        }
    }
}

pub(super) fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const SELECT: &str = "SELECT q.id, q.collection_id, q.folder, q.version, v.definition, \
    to_char(q.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at \
    FROM named_requests q \
    JOIN named_request_versions v ON v.request_id = q.id AND v.version = q.version";

fn definition(r: &QueryResult) -> Result<NamedQuery, DbErr> {
    let v: serde_json::Value = r.try_get("", "definition")?;
    serde_json::from_value(v).map_err(|e| DbErr::Custom(format!("named request: {e}")))
}

fn view(r: &QueryResult) -> Result<NamedRequestView, DbErr> {
    let mut query = definition(r)?;
    query.folder = r.try_get("", "folder")?;
    query.collection = r.try_get::<Uuid>("", "collection_id")?.to_string();
    Ok(NamedRequestView {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        pack: None,
        version: Some(r.try_get("", "version")?),
        updated_at: Some(r.try_get("", "updated_at")?),
        flows: 0,
        query,
    })
}

/// The queries of the packs the org installed.
pub(super) async fn of_packs(
    db: &DatabaseConnection,
    org_id: i64,
) -> Result<Vec<NamedRequestView>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT key FROM packs WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?;
    let installed: Vec<String> = rows
        .iter()
        .map(|r| r.try_get("", "key"))
        .collect::<Result<_, _>>()?;
    Ok(crate::services::ontology::packs::shipped()
        .into_iter()
        .filter(|p| installed.contains(&p.key))
        .flat_map(|p| {
            let pack = p.key;
            p.queries.into_iter().map(move |query| NamedRequestView {
                id: format!("{pack}.{}", query.key),
                pack: Some(pack.clone()),
                version: None,
                updated_at: None,
                flows: 0,
                query: NamedQuery {
                    collection: pack.clone(),
                    ..query
                },
            })
        })
        .collect())
}

/// Every query the org can run, by folder then name.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
) -> Result<Vec<NamedRequestView>, RequestError> {
    let sql = format!("{SELECT} WHERE q.org_id = $1");
    let rows = db.query_all_raw(stmt(&sql, vec![org_id.into()])).await?;
    let mut out = rows.iter().map(view).collect::<Result<Vec<_>, _>>()?;
    out.extend(of_packs(db, org_id).await?);
    out.extend(catalogue::requests(db, org_id).await?);
    let used = collections::flow_uses(db, org_id).await?;
    for q in &mut out {
        q.flows = used.iter().filter(|(_, r)| *r == q.id).count() as i64;
    }
    out.sort_by_cached_key(|q| {
        (
            q.query.folder.to_lowercase(),
            q.query.name.to_lowercase(),
            q.id.clone(),
        )
    });
    Ok(out)
}

pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    id: &str,
) -> Result<NamedRequestView, RequestError> {
    let Ok(uuid) = Uuid::parse_str(id) else {
        if let Some(q) = catalogue::request(db, org_id, id).await? {
            return Ok(q);
        }
        return of_packs(db, org_id)
            .await?
            .into_iter()
            .find(|q| q.id == id)
            .ok_or(RequestError::NotFound);
    };
    let sql = format!("{SELECT} WHERE q.org_id = $1 AND q.id = $2");
    let row = db
        .query_one_raw(stmt(&sql, vec![org_id.into(), uuid.into()]))
        .await?
        .ok_or(RequestError::NotFound)?;
    Ok(view(&row)?)
}

/// The text a run plays: a version of an org's query, or the pack's.
pub async fn at_version(
    db: &DatabaseConnection,
    org_id: i64,
    id: &str,
    version: Option<i32>,
) -> Result<NamedQuery, RequestError> {
    let latest = get(db, org_id, id).await?;
    match version {
        Some(v) if latest.version != Some(v) => {
            // A pack's query has one version, its pack's.
            let uuid = Uuid::parse_str(id).map_err(|_| RequestError::NotFound)?;
            let row = db
                .query_one_raw(stmt(
                    "SELECT definition FROM named_request_versions WHERE request_id = $1 AND version = $2",
                    vec![uuid.into(), v.into()],
                ))
                .await?
                .ok_or(RequestError::NotFound)?;
            // The place of a request is not versioned.
            Ok(NamedQuery {
                collection: latest.query.collection,
                folder: latest.query.folder,
                ..definition(&row)?
            })
        }
        _ => Ok(latest.query),
    }
}

/// What an org may save: a valid query, on its Tables or on a connector it has, of the
/// right kind.
async fn checked(
    db: &DatabaseConnection,
    org_id: i64,
    query: &NamedQuery,
) -> Result<(), RequestError> {
    let mut wrong = query.saved_violations();
    if !query.key.is_empty() {
        wrong.push("key not_allowed".into());
    }
    // An empty one is only left on a request refused for another reason.
    let collection = query.collection.trim();
    if !collection.is_empty() && collections::of_org(db, org_id, collection).await?.is_none() {
        wrong.push("collection invalid".into());
    }
    if !query.on_tables() && !connector_fits(db, org_id, query).await? {
        wrong.push("connector invalid".into());
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(RequestError::Invalid(wrong))
    }
}

/// Whether the org has the connector a request names, of a kind it runs on.
pub(crate) async fn connector_fits(
    db: &DatabaseConnection,
    org_id: i64,
    query: &NamedQuery,
) -> Result<bool, DbErr> {
    let kind = db
        .query_one_raw(stmt(
            "SELECT kind FROM connectors WHERE org_id = $1 AND name = $2",
            vec![org_id.into(), query.connector.clone().into()],
        ))
        .await?
        .map(|r| r.try_get::<String>("", "kind"))
        .transpose()?
        .and_then(|k| ConnectorKind::parse(&k));
    Ok(kind.is_some_and(|k| run::fits(query.kind, k)))
}

/// The folder and the name live on the query, the rest in its version.
fn stored(query: &NamedQuery) -> serde_json::Value {
    serde_json::json!(NamedQuery {
        folder: String::new(),
        collection: String::new(),
        name: query.name.trim().to_string(),
        ..query.clone()
    })
}

async fn taken<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    name: &str,
    but: Option<Uuid>,
) -> Result<bool, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM named_requests \
             WHERE org_id = $1 AND lower(name) = lower($2) AND id IS DISTINCT FROM $3",
            vec![org_id.into(), name.trim().into(), but.into()],
        ))
        .await?
        .is_some())
}

async fn add_version<C: ConnectionTrait>(
    db: &C,
    id: Uuid,
    version: i32,
    user_id: i64,
    query: &NamedQuery,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "INSERT INTO named_request_versions (request_id, version, definition, source_ref) \
         VALUES ($1, $2, $3, $4)",
        vec![
            id.into(),
            version.into(),
            stored(query).into(),
            Provenance::manual(user_id).source_ref.into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Without a collection, a request goes to the one named like its connector, or `Tables`,
/// made when missing (D1290): the rule the migration applied to the requests before it.
async fn placed(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    query: &NamedQuery,
) -> Result<NamedQuery, RequestError> {
    // A request refused makes no collection.
    let refused = !query.saved_violations().is_empty()
        || !query.on_tables() && !connector_fits(db, org_id, query).await?;
    if !query.collection.trim().is_empty() || refused {
        return Ok(query.clone());
    }
    let name = match query.connector.trim() {
        "" => "Tables",
        c => c,
    };
    Ok(NamedQuery {
        collection: collections::named(db, org_id, user_id, name).await?,
        ..query.clone()
    })
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    query: &NamedQuery,
) -> Result<NamedRequestView, RequestError> {
    let query = &placed(db, org_id, user_id, query).await?;
    checked(db, org_id, query).await?;
    let id = Uuid::new_v4();
    let txn = db.begin().await?;
    if taken(&txn, org_id, &query.name, None).await? {
        return Err(RequestError::NameTaken);
    }
    txn.execute_raw(stmt(
        "INSERT INTO named_requests (id, org_id, name, folder, created_by, collection_id) \
         VALUES ($1, $2, $3, $4, $5, $6::uuid)",
        vec![
            id.into(),
            org_id.into(),
            query.name.trim().into(),
            query.folder.clone().into(),
            user_id.into(),
            query.collection.clone().into(),
        ],
    ))
    .await?;
    add_version(&txn, id, 1, user_id, query).await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

/// Saves the next version, on the one that was read.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    id: Uuid,
    expected: i32,
    query: &NamedQuery,
) -> Result<NamedRequestView, RequestError> {
    // Without a collection, it stays where it is.
    let query = &match query.collection.trim() {
        "" => NamedQuery {
            collection: get(db, org_id, &id.to_string()).await?.query.collection,
            ..query.clone()
        },
        _ => query.clone(),
    };
    checked(db, org_id, query).await?;
    let txn = db.begin().await?;
    let current: i32 = txn
        .query_one_raw(stmt(
            "SELECT version FROM named_requests WHERE org_id = $1 AND id = $2 FOR UPDATE",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(RequestError::NotFound)?
        .try_get("", "version")?;
    if current != expected {
        return Err(RequestError::VersionConflict { current });
    }
    if taken(&txn, org_id, &query.name, Some(id)).await? {
        return Err(RequestError::NameTaken);
    }
    add_version(&txn, id, current + 1, user_id, query).await?;
    txn.execute_raw(stmt(
        "UPDATE named_requests SET version = $2, name = $3, folder = $4, \
           collection_id = $5::uuid, updated_at = now() WHERE id = $1",
        vec![
            id.into(),
            (current + 1).into(),
            query.name.trim().into(),
            query.folder.clone().into(),
            query.collection.clone().into(),
        ],
    ))
    .await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

/// Moves the query: no new version, so no flow changes (D1233).
pub async fn set_folder(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    folder: &str,
) -> Result<NamedRequestView, RequestError> {
    if !pnex_core::named_query::folder_ok(folder) {
        return Err(RequestError::Invalid(vec!["folder invalid".into()]));
    }
    db.execute_raw(stmt(
        "UPDATE named_requests SET folder = $3 WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into(), folder.into()],
    ))
    .await?;
    get(db, org_id, &id.to_string()).await
}

/// The deployed flow or the pipeline that plays a request whose id starts with `id`: it
/// would fail at its next message or run without it.
async fn user_of(db: &DatabaseConnection, org_id: i64, id: &str) -> Result<Option<String>, DbErr> {
    db.query_one_raw(stmt(
            "SELECT f.name FROM flows f JOIN flow_versions v ON v.id = f.deployed_version_id \
             WHERE f.org_id = $1 AND EXISTS (SELECT 1 FROM jsonb_array_elements(v.graph->'nodes') n \
               WHERE starts_with(n->'config'->'saved'->>'id', $2)) \
             UNION ALL SELECT name FROM pipelines WHERE org_id = $1 AND strpos(document, $2) > 0 \
             ORDER BY name LIMIT 1",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .map(|r| r.try_get("", "name"))
        .transpose()
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), RequestError> {
    if let Some(name) = user_of(db, org_id, &id.to_string()).await? {
        return Err(RequestError::InUse { name });
    }
    let done = db
        .execute_raw(stmt(
            "DELETE FROM named_requests WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(RequestError::NotFound),
        _ => Ok(()),
    }
}

pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<NamedRequestVersion>), RequestError> {
    let latest = get(db, org_id, &id.to_string()).await?;
    let rows = db
        .query_all_raw(stmt(
            "SELECT version, definition, source_ref, ai_generated, ai_model, approved_by, approved_at, \
               to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at \
             FROM named_request_versions WHERE request_id = $1 ORDER BY version DESC LIMIT $2 OFFSET $3",
            vec![id.into(), limit.into(), offset.into()],
        ))
        .await?;
    let rows = rows
        .iter()
        .map(|r| {
            Ok(NamedRequestVersion {
                version: r.try_get("", "version")?,
                created_at: r.try_get("", "created_at")?,
                provenance: crate::services::provenance::from_row(r)?,
                definition: definition(r)?,
            })
        })
        .collect::<Result<_, DbErr>>()?;
    // Versions are never deleted alone: the latest number is their count.
    Ok((latest.version.unwrap_or(0).into(), rows))
}

/// A pack's query as the org's own, to change it (D1169).
pub async fn copy(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    id: &str,
    name: Option<&str>,
    collection: Option<&str>,
) -> Result<NamedRequestView, RequestError> {
    let source = get(db, org_id, id).await?;
    if source.pack.is_none() {
        return Err(RequestError::NotFound);
    }
    let pack = source.pack.clone().unwrap_or_default();
    let collection = match collection {
        Some(c) => c.to_string(),
        None => collections::named_like_pack(db, org_id, user_id, &pack).await?,
    };
    let query = NamedQuery {
        key: String::new(),
        name: name.unwrap_or(&source.query.name).to_string(),
        names: Default::default(),
        collection,
        ..source.query
    };
    create(db, org_id, user_id, &query).await
}
