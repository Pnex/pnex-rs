//! The catalogue of APIs (connector-catalog.md D1324): requests written from the OpenAPI
//! document of each service, shipped with the server. An org adds an API; its requests then
//! read as those of a pack, in the collection `api.<key>`.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use pnex_core::connectors::{PackConnector, RestAuth};
use pnex_core::named_query::{ApiService, ApiServiceAdd, NamedQuery, NamedRequestView};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr};

use super::{stmt, RequestError};
use crate::services::connectors::{self, ConnectorError};

static BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/api_packs.bin"));
static INDEX: &str = include_str!(concat!(env!("OUT_DIR"), "/api_packs.tsv"));

/// What the id of a collection of the catalogue starts with: no key of a pack has a dot.
pub const PREFIX: &str = "api.";

pub enum AddError {
    Request(RequestError),
    Connector(ConnectorError),
}

impl From<DbErr> for AddError {
    fn from(e: DbErr) -> Self {
        Self::Request(RequestError::Db(e))
    }
}

struct Entry {
    service: ApiService,
    at: std::ops::Range<usize>,
}

/// Whether a document gives a sample address, not the one of the service: each org then has
/// its own server.
fn sample_host(host: &str) -> bool {
    host.contains('{')
        || host == "localhost"
        || host.ends_with(".local")
        || host.starts_with("your")
        || host.split('.').any(|label| label == "example")
        || host.parse::<std::net::IpAddr>().is_ok()
}

static ENTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    let entry = |l: &str| {
        let f: Vec<&str> = l.split('\t').collect();
        let [key, name, host, auth, requests, start, end] = f[..] else {
            return None;
        };
        Some(Entry {
            service: ApiService {
                key: key.into(),
                name: name.into(),
                host: if sample_host(host) { "" } else { host }.into(),
                auth: serde_json::from_value::<RestAuth>(auth.into()).ok()?,
                requests: requests.parse().ok()?,
                added: false,
            },
            at: start.parse().ok()?..end.parse().ok()?,
        })
    };
    let mut all: Vec<Entry> = INDEX.lines().filter_map(entry).collect();
    all.sort_by_cached_key(|e| e.service.name.to_lowercase());
    all
});

/// The fields of a generated pack read here.
#[derive(serde::Deserialize)]
struct Pack {
    connectors: Vec<PackConnector>,
    queries: Vec<NamedQuery>,
}

fn read(e: &Entry) -> Result<Pack, String> {
    let mut yaml = String::new();
    flate2::read::GzDecoder::new(&BLOB[e.at.clone()])
        .read_to_string(&mut yaml)
        .map_err(|e| e.to_string())?;
    // The largest (Kubernetes, GitLab) pass the reader's default limits.
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! { max_events: 20_000_000, max_nodes: 20_000_000 },
    };
    serde_saphyr::from_str_with_options(&yaml, options).map_err(|e| e.to_string())
}

/// The pack of an API, read once. `None`: the catalogue no longer has it.
async fn pack(key: &str) -> Option<Arc<Pack>> {
    // shortcut: an API stays in memory once read, evict the oldest if orgs add hundreds.
    static READ: LazyLock<Mutex<HashMap<&'static str, Arc<Pack>>>> = LazyLock::new(Mutex::default);
    let held = || READ.lock().unwrap_or_else(PoisonError::into_inner);
    let e = ENTRIES.iter().find(|e| e.service.key == key)?;
    if let Some(p) = held().get(key) {
        return Some(p.clone());
    }
    let found = tokio::task::spawn_blocking(|| read(e)).await;
    match found.map_err(|e| e.to_string()).and_then(|p| p) {
        Ok(p) => {
            let p = Arc::new(p);
            held().insert(&e.service.key, p.clone());
            Some(p)
        }
        Err(error) => {
            tracing::error!(%error, key, "an API of the catalogue does not read");
            None
        }
    }
}

fn view(key: &str, q: &NamedQuery) -> NamedRequestView {
    let collection = format!("{PREFIX}{key}");
    NamedRequestView {
        id: format!("{collection}.{}", q.key),
        pack: Some(collection.clone()),
        version: None,
        updated_at: None,
        flows: 0,
        query: NamedQuery {
            collection,
            ..q.clone()
        },
    }
}

async fn keys_of_org(db: &DatabaseConnection, org_id: i64) -> Result<Vec<String>, DbErr> {
    db.query_all_raw(stmt(
        "SELECT key FROM api_services WHERE org_id = $1",
        vec![org_id.into()],
    ))
    .await?
    .iter()
    .map(|r| r.try_get("", "key"))
    .collect()
}

/// The whole catalogue, with what the org added.
pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<ApiService>, DbErr> {
    let mine = keys_of_org(db, org_id).await?;
    Ok(ENTRIES
        .iter()
        .map(|e| ApiService {
            added: mine.contains(&e.service.key),
            ..e.service.clone()
        })
        .collect())
}

/// The name of the API a collection comes from.
pub fn name_of(collection: &str) -> Option<&'static str> {
    let key = collection.strip_prefix(PREFIX)?;
    let e = ENTRIES.iter().find(|e| e.service.key == key)?;
    Some(&e.service.name)
}

/// Whether `collection` is an API the org added.
pub async fn has(db: &DatabaseConnection, org_id: i64, collection: &str) -> Result<bool, DbErr> {
    let Some(key) = collection.strip_prefix(PREFIX) else {
        return Ok(false);
    };
    Ok(keys_of_org(db, org_id).await?.iter().any(|k| k == key))
}

/// The requests of every API the org added.
pub(super) async fn requests(
    db: &DatabaseConnection,
    org_id: i64,
) -> Result<Vec<NamedRequestView>, DbErr> {
    let mut out = Vec::new();
    for key in keys_of_org(db, org_id).await? {
        if let Some(p) = pack(&key).await {
            out.extend(p.queries.iter().map(|q| view(&key, q)));
        }
    }
    Ok(out)
}

/// One request, `api.<key>.<request>`, when the org added its API.
pub(super) async fn request(
    db: &DatabaseConnection,
    org_id: i64,
    id: &str,
) -> Result<Option<NamedRequestView>, DbErr> {
    let Some((key, request)) = id.strip_prefix(PREFIX).and_then(|r| r.split_once('.')) else {
        return Ok(None);
    };
    if !has(db, org_id, &format!("{PREFIX}{key}")).await? {
        return Ok(None);
    }
    Ok(pack(key).await.and_then(|p| {
        let q = p.queries.iter().find(|q| q.key == request)?;
        Some(view(key, q))
    }))
}

/// Adds an API to the org, with its connector, without a secret. A connector of that name
/// is the org's and is left alone, as for a pack (D1232).
pub async fn add(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    key: &str,
    input: &ApiServiceAdd,
) -> Result<String, AddError> {
    let Some(p) = pack(key).await else {
        return Err(AddError::Request(RequestError::NotFound));
    };
    let collection = format!("{PREFIX}{key}");
    let said = |v: &Option<String>| {
        let v = v.as_deref().map(str::trim).filter(|v| !v.is_empty());
        v.map(str::to_string)
    };
    for c in &p.connectors {
        let mut c = c.clone();
        if let Some(u) = said(&input.username) {
            c.username = u;
        }
        match said(&input.host) {
            Some(h) => c.host = h,
            None if sample_host(&c.host) => c.host.clear(),
            None => {}
        }
        // A service that gives its own tokens, such as Keycloak.
        if let Some(r) = &mut c.rest {
            r.token_url = r.token_url.replace("{host}", &c.host);
        }
        connectors::create_shipped(db, org_id, user_id, &c, &collection)
            .await
            .map_err(AddError::Connector)?;
    }
    db.execute_raw(stmt(
        "INSERT INTO api_services (org_id, key, added_by) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
        vec![org_id.into(), key.into(), user_id.into()],
    ))
    .await?;
    Ok(collection)
}

/// Takes an API away from the org, unless a deployed flow or a pipeline plays it. Its
/// connector stays: it holds the org's secret.
pub async fn remove(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<(), RequestError> {
    if let Some(name) = super::user_of(db, org_id, &format!("{PREFIX}{key}.")).await? {
        return Err(RequestError::InUse { name });
    }
    let done = db
        .execute_raw(stmt(
            "DELETE FROM api_services WHERE org_id = $1 AND key = $2",
            vec![org_id.into(), key.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(RequestError::NotFound),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an org adds is valid, and the index tells the truth about it.
    #[test]
    fn the_index_says_what_the_packs_hold() {
        assert!(ENTRIES.len() > 2_000, "{}", ENTRIES.len());
        assert_eq!(ENTRIES.len(), INDEX.lines().count());
        let mut wrong = Vec::new();
        for e in ENTRIES.iter() {
            let key = &e.service.key;
            let p = match read(e) {
                Ok(p) => p,
                Err(e) => {
                    wrong.push(format!("{key}: {e}"));
                    continue;
                }
            };
            if p.queries.len() as i64 != e.service.requests || p.connectors.len() != 1 {
                wrong.push(format!("{key}: {} requests", p.queries.len()));
            }
            let mut c = p.connectors[0].clone();
            if e.service.host.is_empty() {
                c.host = "api.example.com".into();
            } else if c.host != e.service.host {
                wrong.push(format!("{key}: host {}", c.host));
            }
            // Asked for with these two.
            if matches!(
                e.service.auth,
                RestAuth::Basic | RestAuth::Oauth2ClientCredentials
            ) {
                c.username = "me".into();
            }
            if let Some(v) = pnex_core::connectors::ConnectorInput::from(c).violation() {
                wrong.push(format!("{key}: connector {v:?}"));
            }
            for q in &p.queries {
                let v = q.violations();
                if !v.is_empty() || q.key.contains('.') {
                    wrong.push(format!("{key}.{}: {v:?}", q.key));
                }
            }
        }
        let first = &wrong[..wrong.len().min(60)];
        assert!(wrong.is_empty(), "{}: {first:#?}", wrong.len());
    }
}
