//! Charts as code (viz.md §3.7, D1179–D1185): the YAML documents an org saves,
//! version after version, and those of the packs it installed. The text is kept
//! as written; nothing here reads rows.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use pnex_core::chart::{
    param_violations, parse, Chart, ChartDoc, ChartQuery, ChartVersion, ChartViolation,
};
use pnex_core::named_query::{NamedQuery, QueryMode};
use pnex_core::provenance::Provenance;
use pnex_core::DashboardLayout;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::services::named_requests::{self, RequestError};
use crate::services::pipeline_engine::store::PACKS_DIR;

pub enum ChartError {
    Invalid(Vec<ChartViolation>),
    NotFound,
    KeyTaken,
    VersionConflict {
        expected: i32,
        current: i32,
    },
    /// The chart writes its own call on a connector: what a member may then run
    /// with its rights is decided by who may write such a query (D1167).
    ConnectorQuery,
    Db(DbErr),
}

impl From<DbErr> for ChartError {
    fn from(e: DbErr) -> Self {
        // Two creations of one key at the same time: the index decides.
        match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(m)) if m.contains("charts_key") => {
                Self::KeyTaken
            }
            _ => Self::Db(e),
        }
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The charts of the shipped packs (`packs/<pack>/charts/<key>.yaml`), parsed once.
fn shipped() -> &'static [Chart] {
    static ALL: LazyLock<Vec<Chart>> = LazyLock::new(|| {
        let mut out = Vec::new();
        for pack in PACKS_DIR.dirs() {
            let pack = pack.path().to_string_lossy().into_owned();
            let Some(dir) = PACKS_DIR.get_dir(format!("{pack}/charts")) else {
                continue;
            };
            for f in dir.files() {
                let text = f.contents_utf8().expect("a shipped chart is UTF-8");
                let doc = parse(text).unwrap_or_else(|v| panic!("{}: {v:?}", f.path().display()));
                out.push(Chart {
                    id: format!("{pack}.{}", doc.metadata.name),
                    key: format!("{pack}/{}", doc.metadata.name),
                    pack: Some(pack.clone()),
                    ..chart_of(doc, text)
                });
            }
        }
        out
    });
    &ALL
}

fn chart_of(doc: ChartDoc, text: &str) -> Chart {
    Chart {
        id: String::new(),
        key: doc.metadata.name,
        pack: None,
        name: doc.spec.name,
        names: doc.spec.names,
        description: doc.spec.description,
        current_version_number: None,
        document: text.to_string(),
        updated_at: None,
    }
}

const SELECT: &str = "SELECT c.id, c.key, c.name, c.current_version_number, v.doc, \
    to_char(c.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at \
    FROM charts c JOIN chart_versions v \
      ON v.chart_id = c.id AND v.version_number = c.current_version_number";

fn row_chart(r: &QueryResult) -> Result<Chart, DbErr> {
    let document: String = r.try_get("", "doc")?;
    // A rule added after the save may refuse the text: its row still shows.
    let doc = parse(&document).ok();
    let (names, description) = doc
        .map(|d| (d.spec.names, d.spec.description))
        .unwrap_or_default();
    Ok(Chart {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        key: r.try_get("", "key")?,
        pack: None,
        name: r.try_get("", "name")?,
        names,
        description,
        current_version_number: Some(r.try_get("", "current_version_number")?),
        document,
        updated_at: Some(r.try_get("", "updated_at")?),
    })
}

async fn of_packs(db: &DatabaseConnection, org_id: i64) -> Result<Vec<Chart>, DbErr> {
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
    Ok(shipped()
        .iter()
        .filter(|c| c.pack.as_ref().is_some_and(|p| installed.contains(p)))
        .cloned()
        .collect())
}

/// Every chart the org can show, by name.
pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<Chart>, ChartError> {
    let sql = format!("{SELECT} WHERE c.org_id = $1");
    let rows = db.query_all_raw(stmt(&sql, vec![org_id.into()])).await?;
    let mut out = rows.iter().map(row_chart).collect::<Result<Vec<_>, _>>()?;
    out.extend(of_packs(db, org_id).await?);
    out.sort_by_cached_key(|c| (c.name.to_lowercase(), c.id.clone()));
    Ok(out)
}

/// `id`: a UUID, the key a dashboard names, or `<pack>.<key>`.
pub async fn get(db: &DatabaseConnection, org_id: i64, id: &str) -> Result<Chart, ChartError> {
    if id.contains('.') {
        return of_packs(db, org_id)
            .await?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or(ChartError::NotFound);
    }
    let sql = format!("{SELECT} WHERE c.org_id = $1 AND (c.key = $2 OR c.id::text = $2)");
    let row = db
        .query_one_raw(stmt(&sql, vec![org_id.into(), id.into()]))
        .await?
        .ok_or(ChartError::NotFound)?;
    Ok(row_chart(&row)?)
}

/// The charts the widgets of a layout name, by that name. One that is gone, or that a
/// later rule refuses, is left out.
pub async fn of_layout(
    db: &DatabaseConnection,
    org_id: i64,
    layout: &DashboardLayout,
) -> Result<BTreeMap<String, ChartDoc>, DbErr> {
    let mut out = BTreeMap::new();
    for w in &layout.widgets {
        let Some(key) = w.options.chart.as_deref().filter(|k| !k.is_empty()) else {
            continue;
        };
        // `<pack>/<key>` is the id `<pack>.<key>`.
        match get(db, org_id, &key.replacen('/', ".", 1)).await {
            Ok(c) => {
                if let Ok(doc) = parse(&c.document) {
                    out.insert(key.to_string(), doc);
                }
            }
            Err(ChartError::Db(e)) => return Err(e),
            Err(_) => {}
        }
    }
    Ok(out)
}

/// The query a chart names; it may have changed since the chart was saved.
async fn named(db: &DatabaseConnection, org_id: i64, name: &str) -> Result<NamedQuery, ChartError> {
    let wrong =
        |token: &str| ChartError::Invalid(vec![ChartViolation::new("spec.data.query", token)]);
    // `<pack>/<key>` is the id `<pack>.<key>` of the registry.
    let id = name.replacen('/', ".", 1);
    match named_requests::get(db, org_id, &id).await {
        Ok(q) if q.query.mode == QueryMode::Read => Ok(q.query),
        Ok(_) => Err(wrong("read_only")),
        Err(RequestError::NotFound) => Err(wrong("unknown")),
        Err(RequestError::Db(e)) => Err(e.into()),
        Err(_) => Err(wrong("invalid")),
    }
}

/// The query of a chart and the values of its parameters, under these filters.
pub async fn query(
    db: &DatabaseConnection,
    org_id: i64,
    id: &str,
    filters: &Map<String, Value>,
) -> Result<(NamedQuery, Map<String, Value>), ChartError> {
    let doc = parse(&get(db, org_id, id).await?.document).map_err(ChartError::Invalid)?;
    let data = doc.spec.data;
    let params = data.params_with(filters);
    let query = match data.query {
        Some(ChartQuery::Named(name)) => named(db, org_id, &name).await?,
        Some(ChartQuery::Inline(q)) => *q,
        // A live source is read like the one of any widget (D1182).
        None => {
            return Err(ChartError::Invalid(vec![ChartViolation::new(
                "spec.data.query",
                "required",
            )]))
        }
    };
    Ok((query, params))
}

/// What an org may save: a valid document, on a query the org has.
/// `may_write_calls`: the caller holds `named-requests:write`.
async fn checked(
    db: &DatabaseConnection,
    org_id: i64,
    text: &str,
    may_write_calls: bool,
) -> Result<ChartDoc, ChartError> {
    let doc = parse(text).map_err(ChartError::Invalid)?;
    let one =
        |path: &str, token: &str| Err(ChartError::Invalid(vec![ChartViolation::new(path, token)]));
    match &doc.spec.data.query {
        Some(ChartQuery::Named(name)) => {
            let query = named(db, org_id, name).await?;
            let wrong = param_violations(&query, &doc.spec.data.params);
            if !wrong.is_empty() {
                return Err(ChartError::Invalid(wrong));
            }
        }
        Some(ChartQuery::Inline(q)) if !q.on_tables() => {
            if !may_write_calls {
                return Err(ChartError::ConnectorQuery);
            }
            if !named_requests::connector_fits(db, org_id, q).await? {
                return one("spec.data.query.connector", "invalid");
            }
        }
        _ => {}
    }
    Ok(doc)
}

async fn add_version<C: ConnectionTrait>(
    db: &C,
    id: Uuid,
    number: i32,
    text: &str,
    prov: &Provenance,
) -> Result<(), DbErr> {
    let mut values = vec![id.into(), number.into(), text.into()];
    values.extend(crate::services::provenance::values(prov));
    let sql = format!(
        "INSERT INTO chart_versions (chart_id, version_number, doc, {}) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        crate::services::provenance::COLUMNS
    );
    db.execute_raw(stmt(&sql, values)).await?;
    Ok(())
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &Provenance,
    text: &str,
    may_write_calls: bool,
) -> Result<Chart, ChartError> {
    let doc = checked(db, org_id, text, may_write_calls).await?;
    let id = Uuid::new_v4();
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO charts (id, org_id, key, name) VALUES ($1, $2, $3, $4)",
        vec![
            id.into(),
            org_id.into(),
            doc.metadata.name.into(),
            doc.spec.name.trim().into(),
        ],
    ))
    .await?;
    add_version(&txn, id, 1, text, prov).await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

/// Saves the next version, on the one that was read. The key stays: dashboards
/// name the chart by it (D1184).
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &Provenance,
    id: Uuid,
    expected: i32,
    text: &str,
    may_write_calls: bool,
) -> Result<Chart, ChartError> {
    let doc = checked(db, org_id, text, may_write_calls).await?;
    let txn = db.begin().await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT key, current_version_number FROM charts \
             WHERE org_id = $1 AND id = $2 FOR UPDATE",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(ChartError::NotFound)?;
    let current: i32 = row.try_get("", "current_version_number")?;
    if current != expected {
        return Err(ChartError::VersionConflict { expected, current });
    }
    if row.try_get::<String>("", "key")? != doc.metadata.name {
        let v = ChartViolation::new("metadata.name", "immutable");
        return Err(ChartError::Invalid(vec![v]));
    }
    add_version(&txn, id, current + 1, text, prov).await?;
    txn.execute_raw(stmt(
        "UPDATE charts SET name = $2, current_version_number = $3, updated_at = now() \
         WHERE id = $1",
        vec![id.into(), doc.spec.name.trim().into(), (current + 1).into()],
    ))
    .await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), ChartError> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM charts WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(ChartError::NotFound),
        _ => Ok(()),
    }
}

fn version_select() -> String {
    format!(
        "SELECT version_number, doc, {}, \
         to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at \
         FROM chart_versions WHERE chart_id = $1",
        crate::services::provenance::COLUMNS
    )
}

fn version_of(r: &QueryResult) -> Result<ChartVersion, DbErr> {
    Ok(ChartVersion {
        version_number: r.try_get("", "version_number")?,
        document: r.try_get("", "doc")?,
        provenance: crate::services::provenance::from_row(r)?,
        created_at: r.try_get("", "created_at")?,
    })
}

/// The versions of a chart, the latest first, and their count.
pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<ChartVersion>), ChartError> {
    let latest = get(db, org_id, &id.to_string()).await?;
    let sql = format!(
        "{} ORDER BY version_number DESC LIMIT $2 OFFSET $3",
        version_select()
    );
    let rows = db
        .query_all_raw(stmt(&sql, vec![id.into(), limit.into(), offset.into()]))
        .await?;
    let rows = rows.iter().map(version_of).collect::<Result<_, _>>()?;
    // Versions are never deleted alone: the latest number is their count.
    Ok((latest.current_version_number.unwrap_or(0).into(), rows))
}

pub async fn version(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    number: i32,
) -> Result<ChartVersion, ChartError> {
    get(db, org_id, &id.to_string()).await?;
    let sql = format!("{} AND version_number = $2", version_select());
    let row = db
        .query_one_raw(stmt(&sql, vec![id.into(), number.into()]))
        .await?
        .ok_or(ChartError::NotFound)?;
    Ok(version_of(&row)?)
}

#[cfg(test)]
mod tests {
    /// A shipped chart is checked when it loads; the query it names is in a pack.
    #[test]
    fn shipped_charts_are_valid_and_their_queries_exist() {
        use super::*;
        assert!(!shipped().is_empty());
        let packs = crate::services::ontology::packs::shipped();
        for c in shipped() {
            let doc = parse(&c.document).unwrap();
            let Some(ChartQuery::Named(name)) = &doc.spec.data.query else {
                continue;
            };
            let query = name.split_once('/').and_then(|(pack, key)| {
                let pack = packs.iter().find(|p| p.key == pack)?;
                pack.queries.iter().find(|q| q.key == key)
            });
            let query = query.unwrap_or_else(|| panic!("{}: no query {name}", c.id));
            assert_eq!(
                param_violations(query, &doc.spec.data.params),
                vec![],
                "{}",
                c.id
            );
        }
    }

    /// An install checks a screen before its pack counts as installed: this is the check
    /// that a shipped screen names charts its pack has.
    #[test]
    fn shipped_screens_name_shipped_charts() {
        let mut named = 0;
        for pack in crate::services::ontology::packs::shipped() {
            let widgets = pack.apps.iter().flat_map(|a| &a.screens);
            for w in widgets.flat_map(|s| &s.layout.widgets) {
                let Some(key) = &w.options.chart else {
                    continue;
                };
                assert!(super::shipped().iter().any(|c| &c.key == key), "{key}");
                named += 1;
            }
        }
        assert!(named > 0);
    }
}
