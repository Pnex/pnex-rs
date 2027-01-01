//! The server side of the pipeline engine (pipelines.md D937–D946):
//! the pipelines shipped in the packs, the registry of their rows, the
//! network under the egress guard, the org's tables, and the scheduler.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use std::sync::Arc;

use chrono::{DateTime, NaiveDateTime, Utc};
use include_dir::{include_dir, Dir};
use loco_rs::app::AppContext;
use pnex_core::pipeline::doc::{duration_ms, Document};
use pnex_core::pipeline::track;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use serde_json::{json, Value};
use uuid::Uuid;

use super::blob::{Batches, Blob};
use super::raw;
use super::{fail, run, Callable, Failure, Inputs, Req, RunOutcome, Sink, Transport};
use crate::services::artifact_store::S3Store;
use crate::services::datasets::{self, DatasetError};

pub(crate) static PACKS_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/packs");

/// A pipeline a pack ships (D947): `packs/<pack>/pipelines/<key>.yaml`.
#[derive(Debug, Clone)]
pub struct Shipped {
    pub pack: String,
    pub doc: Document,
    /// The document as written in the pack.
    pub text: &'static str,
}

impl Shipped {
    /// Its name in the registry: `<pack>/<key>`.
    pub fn id(&self) -> String {
        format!("{}/{}", self.pack, self.doc.key)
    }

    /// The name shown: the document's, else its key.
    pub fn name(&self) -> String {
        if self.doc.name.is_empty() {
            self.doc.key.clone()
        } else {
            self.doc.name.clone()
        }
    }
}

/// The mapping a `write: objects` step of `pipeline` applies (D1050): an
/// entry of a type the org does not have is left out with its links, as a
/// pack enriches what another pack brought, when it is there. `None`:
/// nothing to write. The migration of imports seeds bases with it.
pub fn objects_mapping(
    pipeline: &str,
    target: &pnex_core::pipeline::doc::ObjectsTarget,
    schema: &crate::services::ontology::OrgSchema,
) -> Option<pnex_core::ontology::import::Mapping> {
    let objects: Vec<_> = target
        .objects
        .iter()
        .filter(|o| schema.object_type(&o.type_key).is_some())
        .collect();
    let links: Vec<_> = target
        .links
        .iter()
        .filter(|l| {
            schema.link_type(&l.link_type).is_some()
                && [&l.from, &l.to]
                    .iter()
                    .all(|a| objects.iter().any(|o| &o.alias == *a))
        })
        .collect();
    if objects.is_empty() && target.observations.is_none() {
        return None;
    }
    serde_json::from_value(json!({
        "key": pipeline.replace('/', "_"),
        "name": pipeline,
        "observations": target.observations,
        "json_column": target.json_column,
        "objects": objects,
        "links": links,
    }))
    .ok()
}

/// Every pipeline of the shipped packs, parsed once.
pub fn shipped() -> &'static [Shipped] {
    static ALL: LazyLock<Vec<Shipped>> = LazyLock::new(|| {
        let mut out = Vec::new();
        for pack in PACKS_DIR.dirs() {
            let key = pack.path().to_string_lossy().into_owned();
            let Some(dir) = PACKS_DIR.get_dir(format!("{key}/pipelines")) else {
                continue;
            };
            for f in dir.files() {
                let text = f.contents_utf8().expect("a shipped pipeline is UTF-8");
                let doc: Document = serde_saphyr::from_str(text)
                    .unwrap_or_else(|e| panic!("{}: {e}", f.path().display()));
                out.push(Shipped {
                    pack: key.clone(),
                    doc,
                    text,
                });
            }
        }
        out
    });
    &ALL
}

/// The profile networks the shipped packs declare (D951):
/// `packs/<pack>/networks/<key>.yaml`. Compiled in, never an org's own: an
/// org cannot loosen what counts as one person's profile (D779, D976).
pub fn networks() -> &'static [pnex_core::profile_network::ProfileNetwork] {
    use pnex_core::profile_network::{violations, ProfileNetwork};
    static ALL: LazyLock<Vec<ProfileNetwork>> = LazyLock::new(|| {
        let mut out = Vec::new();
        for pack in PACKS_DIR.dirs() {
            let key = pack.path().to_string_lossy().into_owned();
            let Some(dir) = PACKS_DIR.get_dir(format!("{key}/networks")) else {
                continue;
            };
            for f in dir.files() {
                let text = f.contents_utf8().expect("a shipped network is UTF-8");
                let net: ProfileNetwork = serde_saphyr::from_str(text)
                    .unwrap_or_else(|e| panic!("{}: {e}", f.path().display()));
                let bad = violations(&net);
                assert!(bad.is_empty(), "{}: {bad:?}", f.path().display());
                out.push(net);
            }
        }
        out
    });
    pnex_core::profile_network::register(&ALL);
    &ALL
}

/// The network and canonical address of one person's profile page (D333).
pub fn profile_of(raw: &str) -> Result<(String, String), pnex_core::browser_agent::ProfileRefusal> {
    pnex_core::profile_network::profile_in(networks(), raw)
}

/// Canonical address of a company's employee list (D779).
pub fn people_page_of(raw: &str) -> Result<String, pnex_core::browser_agent::ProfileRefusal> {
    pnex_core::profile_network::people_in(networks(), raw)
}

/// How the agent follows an account of `platform`, as its pack declares it.
pub fn follow_of(platform: &str) -> Option<&'static pnex_core::profile_network::Follow> {
    networks()
        .iter()
        .find(|n| n.key == platform)
        .and_then(|n| n.follow.as_ref())
}

/// A fixture of a pack, for its replay tests (D945).
pub fn fixture(pack: &str, name: &str) -> Option<&'static [u8]> {
    PACKS_DIR
        .get_file(format!("{pack}/fixtures/{name}"))
        .map(|f| f.contents())
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// The state of the rows of one pipeline in one org.
pub async fn known(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
) -> Result<(HashMap<String, track::Item>, HashMap<String, String>), sea_orm::DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT item, state, retry_after, failures, sha256 FROM pipeline_items \
             WHERE org_id = $1 AND pipeline = $2 AND item <> '' AND item <> '@enumerated' \
             AND state <> 'pending'",
            vec![org.into(), pipeline.into()],
        ))
        .await?;
    let (mut items, mut shas) = (HashMap::new(), HashMap::new());
    for r in rows {
        let key: String = r.try_get("", "item")?;
        if let Some(fetch) = key.strip_prefix("@sha:") {
            if let Ok(Some(sha)) = r.try_get::<Option<String>>("", "sha256") {
                shas.insert(fetch.to_string(), sha);
            }
            continue;
        }
        let state = match r.try_get::<String>("", "state")?.as_str() {
            "done" => track::State::Done,
            "empty" => track::State::Empty,
            "waiting" => track::State::Waiting,
            _ => track::State::Failed,
        };
        let retry: Option<DateTime<Utc>> = r.try_get("", "retry_after")?;
        items.insert(
            key.clone(),
            track::Item {
                key,
                state,
                retry_after_us: retry.map(|t| t.timestamp_micros()),
                failures: r.try_get::<i32>("", "failures")?.max(0) as u32,
            },
        );
    }
    Ok((items, shas))
}

#[allow(clippy::too_many_arguments)]
async fn save(
    db: &impl ConnectionTrait,
    org: i64,
    pipeline: &str,
    item: &str,
    state: &str,
    failure: Option<&Failure>,
    retry_after_us: Option<i64>,
    failures: u32,
    rows: u64,
    sha: Option<&str>,
    place: Option<&(String, Option<String>)>,
) -> Result<(), sea_orm::DbErr> {
    db.execute_raw(stmt(
        "INSERT INTO pipeline_items \
           (org_id, pipeline, item, state, code, args, retry_after, failures, rows, sha256, \
            partition, period, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, to_timestamp($7::float8 / 1e6), $8, $9, $10, $11, $12, now()) \
         ON CONFLICT (org_id, pipeline, item) DO UPDATE SET state = EXCLUDED.state, \
           code = EXCLUDED.code, args = EXCLUDED.args, retry_after = EXCLUDED.retry_after, \
           failures = EXCLUDED.failures, rows = EXCLUDED.rows, sha256 = EXCLUDED.sha256, \
           partition = COALESCE(EXCLUDED.partition, pipeline_items.partition), \
           period = COALESCE(EXCLUDED.period, pipeline_items.period), \
           updated_at = now()",
        vec![
            org.into(),
            pipeline.into(),
            item.into(),
            state.into(),
            failure.map(|f| f.code.to_string()).into(),
            failure.map(|f| f.args.clone()).into(),
            retry_after_us.map(|us| us as f64).into(),
            (failures as i32).into(),
            (rows as i64).into(),
            sha.map(str::to_string).into(),
            place.map(|(p, _)| p.clone()).into(),
            place.and_then(|(_, at)| at.clone()).into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Keeps what a run did: each row taken, the bytes read, and the progress
/// of a tracked enumeration (D1078).
pub async fn record(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    out: &RunOutcome,
) -> Result<(), sea_orm::DbErr> {
    let state = |s: track::State| match s {
        track::State::Done => "done",
        track::State::Empty => "empty",
        track::State::Failed => "failed",
        track::State::Waiting => "waiting",
    };
    for (item, failure, rows) in &out.items {
        let key = item.key.as_str();
        save(
            db,
            org,
            pipeline,
            key,
            state(item.state),
            failure.as_ref(),
            item.retry_after_us,
            item.failures,
            *rows,
            None,
            out.places.get(key),
        )
        .await?;
    }
    // The bytes of a source are kept only once the run that read them wrote.
    if out.failure.is_none() {
        for (fetch, sha) in &out.fresh_shas {
            let key = format!("@sha:{fetch}");
            save(
                db,
                org,
                pipeline,
                &key,
                "done",
                None,
                None,
                0,
                0,
                Some(sha),
                None,
            )
            .await?;
        }
    }
    if let Some(parts) = &out.progress {
        super::observe::keep_progress(db, org, pipeline, parts).await?;
    }
    if let Some(rows) = &out.enumerated {
        keep_enumerated(db, org, pipeline, rows).await?;
    }
    Ok(())
}

/// Keeps each enumerated row never asked as a `pending` item, so coverage
/// tells it from a period the source does not have (D1081). Written only
/// when the enumerated set changed; asked items never change here.
async fn keep_enumerated(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    rows: &[(String, String, Option<String>)],
) -> Result<(), sea_orm::DbErr> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for (key, partition, period) in rows {
        h.update(format!(
            "{key}\x1f{partition}\x1f{}\x1e",
            period.as_deref().unwrap_or("")
        ));
    }
    let sha = hex::encode(h.finalize());
    let kept = db
        .query_one_raw(stmt(
            "SELECT sha256 FROM pipeline_items \
             WHERE org_id = $1 AND pipeline = $2 AND item = '@enumerated'",
            vec![org.into(), pipeline.into()],
        ))
        .await?
        .and_then(|r| r.try_get::<Option<String>>("", "sha256").ok().flatten());
    if kept.as_deref() == Some(sha.as_str()) {
        return Ok(());
    }
    let keys: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let partitions: Vec<String> = rows.iter().map(|r| r.1.clone()).collect();
    let periods: Vec<String> = rows
        .iter()
        .map(|r| r.2.clone().unwrap_or_default())
        .collect();
    db.execute_raw(stmt(
        "INSERT INTO pipeline_items (org_id, pipeline, item, state, partition, period) \
         SELECT $1, $2, k, 'pending', p, nullif(t, '') FROM unnest($3::text[], $4::text[], $5::text[]) AS u(k, p, t) \
         ON CONFLICT (org_id, pipeline, item) DO NOTHING",
        vec![org.into(), pipeline.into(), keys.clone().into(), partitions.into(), periods.into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "DELETE FROM pipeline_items WHERE org_id = $1 AND pipeline = $2 \
         AND state = 'pending' AND item <> ALL($3)",
        vec![org.into(), pipeline.into(), keys.into()],
    ))
    .await?;
    save(
        db,
        org,
        pipeline,
        "@enumerated",
        "done",
        None,
        None,
        0,
        0,
        Some(&sha),
        None,
    )
    .await
}

/// The functions of a shipped pack a `call` runs, by name: what its pipelines'
/// `call` steps run.
pub fn pack_functions(pack: &str) -> HashMap<String, Callable> {
    crate::services::ontology::packs::shipped()
        .into_iter()
        .find(|p| p.key == pack)
        .map(|p| {
            p.pipeline_functions
                .into_iter()
                .filter(|f| f.language != pnex_core::FunctionLanguage::Js)
                .map(|f| (f.name, (f.language, f.code)))
                .collect()
        })
        .unwrap_or_default()
}

/// The extractors a document's `model` steps name: `<name>` in its own
/// pack, `<pack>/<name>` in another shipped pack (D841).
pub fn model_extractors(
    own: &str,
    doc: &Document,
) -> HashMap<String, pnex_core::extractor::Extractor> {
    let packs = crate::services::ontology::packs::shipped();
    doc.steps
        .iter()
        .filter_map(|s| match s {
            pnex_core::pipeline::Step::Model(m) => Some(&m.extractor),
            _ => None,
        })
        .filter_map(|name| {
            let (pack, key) = name.split_once('/').unwrap_or((own, name.as_str()));
            let ex = packs
                .iter()
                .find(|p| p.key == pack)?
                .extractors
                .iter()
                .find(|e| e.key == key)?
                .clone();
            Some((name.clone(), ex))
        })
        .collect()
}

/// The code of the functions a document's calls name: `<name>` in its own
/// pack, `<pack>/<name>` in another shipped pack (one its pack builds on).
pub fn call_functions(own: &str, doc: &Document) -> HashMap<String, Callable> {
    let mut out = HashMap::new();
    for s in &doc.steps {
        if let pnex_core::pipeline::Step::Call(c) = s {
            let (pack, name) = c
                .function
                .split_once('/')
                .unwrap_or((own, c.function.as_str()));
            if let Some(f) = pack_functions(pack).remove(name) {
                out.insert(c.function.clone(), f);
            }
        }
    }
    out
}

/// The functions an org's own pipeline calls: `<pack>/<name>` from a
/// shipped pack, a bare `<name>` from the org's Starlark and Luau functions, at
/// their current version (D934).
pub async fn own_functions(
    db: &DatabaseConnection,
    org: i64,
    doc: &Document,
) -> Result<HashMap<String, Callable>, sea_orm::DbErr> {
    let mut out = call_functions("", doc);
    for s in &doc.steps {
        let pnex_core::pipeline::Step::Call(c) = s else {
            continue;
        };
        if c.function.contains('/') || out.contains_key(&c.function) {
            continue;
        }
        let row = db
            .query_one_raw(stmt(
                "SELECT f.language, v.code FROM functions f \
                 JOIN function_versions v ON v.id = f.current_version_id \
                 WHERE f.org_id = $1 AND f.name = $2 AND f.language IN ('starlark', 'luau')",
                vec![org.into(), c.function.clone().into()],
            ))
            .await?;
        if let Some(r) = row {
            let language: String = r.try_get("", "language")?;
            if let Some(language) = crate::services::functions::parse_language(&language) {
                out.insert(c.function.clone(), (language, r.try_get("", "code")?));
            }
        }
    }
    Ok(out)
}

/// The settings and objects a document reads, as the org has them.
pub async fn inputs(
    db: &DatabaseConnection,
    org: i64,
    doc: &Document,
    now: NaiveDateTime,
    shas: HashMap<String, String>,
) -> Result<Inputs, sea_orm::DbErr> {
    let (settings, objects) = super::wanted(doc);
    let mut out = Inputs {
        now,
        shas,
        ..Default::default()
    };
    for key in settings {
        let v = crate::services::ontology::packs::setting_value(db, org, &key).await?;
        let text = match v {
            Some(Value::String(s)) => s,
            Some(Value::Null) | None => continue,
            Some(v) => v.to_string(),
        };
        out.settings.insert(key, text);
    }
    // Only shipped documents run here: their keys go to their own hosts (D942).
    let names: std::collections::BTreeSet<&str> = doc
        .steps
        .iter()
        .filter_map(|s| match s {
            pnex_core::pipeline::Step::Fetch(f) => Some(f),
            _ => None,
        })
        .flat_map(|f| {
            let grant = f
                .secret
                .iter()
                .flat_map(|s| s.token.iter())
                .flat_map(|t| [t.user.as_str(), t.password.as_str()]);
            let names = f.secret.iter().map(|s| s.name.as_str());
            names.chain(grant).chain(f.proxy.as_deref())
        })
        .filter(|n| !n.is_empty())
        .collect();
    for name in names {
        use crate::services::secrets::store as vault;
        // A key the org has not set: the fetch that needs it says so.
        let Ok(Some(row)) = vault::find_by_name(db, Some(org), name).await else {
            continue;
        };
        // Set but unreadable: kept empty, so that the fetch refuses instead of
        // calling without it (a proxy skipped would be a direct call).
        let value = match crate::services::markets::keyring() {
            Some(ring) => vault::reveal(db, ring, Some(org), row.id).await.ok(),
            None => None,
        };
        out.secrets.insert(
            name.to_string(),
            value.map(|v| v.trim().to_string()).unwrap_or_default(),
        );
    }
    for o in objects {
        let codes: Vec<String> = o
            .codes
            .as_ref()
            .and_then(|c| out.settings.get(&c.setting))
            .map(|raw| pnex_core::ontology::import::PerObjectSetting::codes(raw))
            .unwrap_or_default();
        // Linked: an open link of one of the types, either way; with codes,
        // the other end holds one. Without links, the object itself does.
        let mut sql = String::from(
            "SELECT DISTINCT ON (properties ->> $3) properties ->> $3 AS v, title, properties AS p \
             FROM objects \
             WHERE org_id = $1 AND type_key = $2 AND valid_to IS NULL AND properties ? $3 \
               AND (cardinality($5::text[]) = 0 OR cardinality($4::text[]) > 0 \
                 OR upper(properties ->> $6) = ANY($5)) \
               AND (cardinality($4::text[]) = 0 OR EXISTS (SELECT 1 FROM resource_edges e \
                 WHERE e.org_id = $1 AND e.relation = ANY($4) \
                   AND (e.source_object_id = objects.id OR e.target_object_id = objects.id) \
                   AND e.valid_from <= now() AND (e.valid_to IS NULL OR e.valid_to > now()) \
                   AND (cardinality($5::text[]) = 0 OR EXISTS (SELECT 1 FROM objects o \
                     WHERE o.org_id = $1 AND o.valid_to IS NULL \
                       AND o.id = CASE WHEN e.source_object_id = objects.id \
                         THEN e.target_object_id ELSE e.source_object_id END \
                       AND upper(o.properties ->> $6) = ANY($5)))))",
        );
        let mut values: Vec<sea_orm::Value> = vec![
            org.into(),
            o.type_key.clone().into(),
            o.property.clone().into(),
            o.linked.clone().into(),
            codes.into(),
            o.codes.as_ref().map(|c| c.property.clone()).into(),
        ];
        for (p, allowed) in &o.only {
            let n = values.len();
            sql.push_str(&format!(" AND properties ->> ${} = ANY(${})", n + 1, n + 2));
            values.push(p.clone().into());
            values.push(allowed.clone().into());
        }
        sql.push_str(" ORDER BY properties ->> $3");
        let rows = db.query_all_raw(stmt(&sql, values)).await?;
        let mut found = Vec::new();
        let mut extra = HashMap::new();
        for r in &rows {
            let Ok(v) = r.try_get::<String>("", "v") else {
                continue;
            };
            let mut cols = serde_json::Map::new();
            if let (Some(col), Ok(t)) = (&o.title, r.try_get::<String>("", "title")) {
                cols.insert(col.clone(), Value::String(t));
            }
            let props: Value = r.try_get("", "p").unwrap_or(Value::Null);
            for c in &o.columns {
                // Text, as the other axes give it.
                let cell = match props.get(c) {
                    Some(Value::String(s)) => Some(s.clone()),
                    Some(Value::Null) | None => None,
                    Some(other) => Some(other.to_string()),
                };
                if let Some(cell) = cell {
                    cols.insert(c.clone(), Value::String(cell));
                }
            }
            extra.insert(v.clone(), cols);
            found.push(v);
        }
        if o.title.is_some() || !o.columns.is_empty() {
            out.extra.insert(o.key(), extra);
        }
        out.objects.insert(o.key(), found);
    }
    Ok(out)
}

/// Where the large files of a run go (D1297).
fn zone(
    db: &DatabaseConnection,
    store: &S3Store,
    org: i64,
    pipeline: &str,
    budget: &Arc<raw::Budget>,
    run: Option<Uuid>,
) -> raw::Zone {
    raw::Zone {
        db: db.clone(),
        store: store.clone(),
        org,
        pipeline: pipeline.to_string(),
        part_bytes: raw::PART_BYTES,
        budget: budget.clone(),
        run,
    }
}

/// Writes into the org's tables, each `append` one transaction.
pub struct DatasetSink<'a> {
    pub db: &'a DatabaseConnection,
    pub store: &'a S3Store,
    pub org: i64,
    /// The application, for the targets that write media; an import's run
    /// has none.
    pub ctx: Option<&'a AppContext>,
    /// `<pack>/<key>` of the pipeline run, or the id of an org's own.
    pub pipeline: &'a str,
    /// An org's own pipeline and the version run (D934).
    pub own: Option<(Uuid, i32)>,
    /// The member who asked the run: a navigation plays in their browser
    /// agent (D782).
    pub user: Option<i64>,
    /// Rows the run asks again of the pipeline (`write: ask`), started once
    /// the run ended.
    pub asked: Vec<serde_json::Map<String, Value>>,
    /// Where each `connector` step's cursor moves once the run succeeds.
    pub cursors: Vec<(String, super::connector::Next)>,
    /// The repositories the git step left out: nothing moved in them (D1379).
    pub unmoved: Vec<String>,
    /// The Table whose turn this run holds, between its read and its write.
    pub turn: Option<(String, crate::services::db_lock::TenantLock)>,
    /// What the last `write: objects` or `detections` wrote, for the step's journal.
    pub counts: Option<Value>,
    /// The run's journal line: the items it reserves (D1086).
    pub run: Option<Uuid>,
    /// The installed pack's version a pack pipeline writes with (D1085).
    pub pack_version: Option<&'a str>,
    /// The bytes the run may still collect.
    pub budget: Arc<raw::Budget>,
}

/// Starts the rows a run asked again, apart, once the run that asked them
/// ended: a new run of the pipeline needs room among its runs (D1086).
fn ask_later(
    ctx: Option<&AppContext>,
    org: i64,
    user: Option<i64>,
    pipeline: &str,
    asked: Vec<serde_json::Map<String, Value>>,
) {
    let Some(ctx) = ctx.filter(|_| !asked.is_empty()).cloned() else {
        return;
    };
    let pipeline = pipeline.to_string();
    tokio::spawn(async move {
        if let Err(e) = run_asked(&ctx, org, user, &pipeline, asked).await {
            tracing::warn!(org, pipeline = %pipeline, code = e.code(), "rows asked again not run");
        }
    });
}

pub(crate) async fn table_of(
    db: &DatabaseConnection,
    org: i64,
    name: &str,
) -> Result<Uuid, DatasetError> {
    let find = || async {
        db.query_one_raw(stmt(
            "SELECT id FROM datasets WHERE org_id = $1 AND name = $2",
            vec![org.into(), name.into()],
        ))
        .await?
        .map(|r| r.try_get::<Uuid>("", "id"))
        .transpose()
    };
    if let Some(id) = find().await? {
        return Ok(id);
    }
    match datasets::create(db, org, name).await {
        Ok(d) => d.id.parse().map_err(|_| DatasetError::NotFound),
        // Created meanwhile by another pod.
        Err(DatasetError::NameTaken) => find().await?.ok_or(DatasetError::NotFound),
        Err(e) => Err(e),
    }
}

/// Seconds a write waits for its Table's turn.
const TABLE_TURN_SECS: u64 = 600;

/// One open transaction per Table: concurrent runs and items take turns (D1086).
pub(crate) async fn table_turn(
    db: &DatabaseConnection,
    id: Uuid,
) -> Result<crate::services::db_lock::TenantLock, sea_orm::DbErr> {
    let key = i64::from_be_bytes(id.as_bytes()[..8].try_into().unwrap_or_default());
    crate::services::db_lock::TenantLock::acquire(
        db,
        crate::services::db_lock::ns::TABLE_WRITE,
        key,
        Duration::from_secs(TABLE_TURN_SECS),
    )
    .await
}

async fn keep_days(db: &DatabaseConnection, id: Uuid, days: u16) -> Result<(), sea_orm::DbErr> {
    db.execute_raw(stmt(
        "UPDATE datasets SET retain_days = $2 WHERE id = $1",
        vec![id.into(), i32::from(days).into()],
    ))
    .await
    .map(drop)
}

/// The pipeline's sort key is a default (D1125): the Table page's choice stays.
async fn sort_by_default(
    db: &DatabaseConnection,
    id: Uuid,
    columns: &[String],
) -> Result<(), sea_orm::DbErr> {
    db.execute_raw(stmt(
        "UPDATE datasets SET compact_sort = $2 WHERE id = $1 AND compact_sort IS NULL \
         AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements_text($2) c \
           WHERE NOT schema @> jsonb_build_array(jsonb_build_object('name', c)))",
        vec![id.into(), serde_json::json!(columns).into()],
    ))
    .await
    .map(drop)
}

/// What a write says of its Table, for a writer outside a run.
pub(crate) async fn table_options(
    db: &DatabaseConnection,
    id: Uuid,
    target: &pnex_core::pipeline::doc::TableTarget,
) -> Result<(), sea_orm::DbErr> {
    if let Some(days) = target.retain_days {
        keep_days(db, id, days).await?;
    }
    if !target.compact_sort.is_empty() {
        sort_by_default(db, id, &target.compact_sort).await?;
    }
    Ok(())
}

impl DatasetSink<'_> {
    /// Writes the batches to the Table `id`, its turn taken.
    async fn write_table(
        &self,
        id: Uuid,
        target: &pnex_core::pipeline::doc::TableTarget,
        files: Vec<Arc<Batches>>,
        read: &[String],
        items: &[String],
    ) -> Result<Option<pnex_core::datasets::DatasetTransaction>, DatasetError> {
        let replace = target.replace;
        // An import's table feeds a sync written with its author's rights:
        // an org's own pipeline never writes it.
        if self.own.is_some() {
            let owned = self
                .db
                .query_one_raw(stmt(
                    "SELECT 1 AS x FROM datasets WHERE id = $1 AND import_id IS NOT NULL",
                    vec![id.into()],
                ))
                .await?;
            if owned.is_some() {
                return Err(DatasetError::Reserved);
            }
        }
        if let Some(days) = target.retain_days {
            keep_days(self.db, id, days).await?;
        }
        let kind = if replace {
            pnex_core::datasets::DatasetTransactionKind::Snapshot
        } else {
            pnex_core::datasets::DatasetTransactionKind::Append
        };
        let read = datasets::Read {
            tables: read,
            pipeline: self.own,
            key: self.own.is_none().then_some(self.pipeline),
            pack_version: self.pack_version,
            run: self.run,
            items,
            by: None,
            step: None,
            found_step: None,
            landing: None,
        };
        // What the worker wrote stays with it; what this process holds is small.
        let written = if files.iter().any(|f| f.key().is_some()) {
            let schema = files[0].schema.clone();
            if files.iter().any(|f| f.schema.fields() != schema.fields()) {
                let names = schema.fields().iter().map(|f| f.name().clone());
                return Err(DatasetError::SchemaMismatch {
                    columns: names.collect(),
                });
            }
            let sql = super::sql::WorkerSql::new(self.db, self.store, self.org, &self.budget);
            let convert = |prefix: String, settings: Value| async move {
                sql.table_files(files, &prefix, &settings)
                    .await
                    .map_err(|f| DatasetError::Storage(format!("{} {}", f.code, f.args)))
            };
            datasets::write_files(
                self.db, self.store, self.org, id, kind, &schema, read, convert,
            )
            .await
        } else {
            let (tx, rx) = tokio::sync::mpsc::channel(2);
            let reader = tokio::task::spawn_blocking(move || -> Result<(), Failure> {
                for f in files {
                    for b in f.read()? {
                        if tx.blocking_send(Some(b?)).is_err() {
                            return Ok(());
                        }
                    }
                }
                let _ = tx.blocking_send(None);
                Ok(())
            });
            let written =
                datasets::write_stream(self.db, self.store, self.org, id, kind, rx, read).await;
            if let Ok(Err(f)) = reader.await {
                tracing::warn!(code = f.code, "pipeline batches not read back");
            }
            written
        };
        if written.is_ok() && !target.compact_sort.is_empty() {
            sort_by_default(self.db, id, &target.compact_sort).await?;
        }
        written
    }

    /// The rows a write gave, or its failure.
    fn table_written(
        &self,
        table: &str,
        out: Result<Option<pnex_core::datasets::DatasetTransaction>, DatasetError>,
    ) -> Result<u64, Failure> {
        match out {
            Ok(t) => Ok(t.map_or(0, |t| t.rows.max(0) as u64)),
            Err(DatasetError::QuotaExceeded) => Err(fail("quota", json!({ "table": table }))),
            Err(DatasetError::Reserved) => Err(fail("table_reserved", json!({ "table": table }))),
            Err(DatasetError::SchemaMismatch { columns }) => Err(fail(
                "schema",
                json!({ "table": table, "columns": columns }),
            )),
            // A type no Table column holds.
            Err(DatasetError::Invalid { field, .. }) => Err(fail(
                "schema",
                json!({ "table": table, "columns": [field] }),
            )),
            Err(e) => {
                tracing::warn!(
                    org = self.org,
                    table,
                    code = e.code(),
                    "pipeline table not written: {e:?}"
                );
                Err(fail("storage", json!({ "table": table })))
            }
        }
    }
}

impl Sink for DatasetSink<'_> {
    fn take_counts(&mut self) -> Option<Value> {
        self.counts.take()
    }

    async fn reserve(&mut self, keys: Vec<String>) -> Result<Vec<String>, Failure> {
        let Some(run) = self.run else {
            return Ok(keys);
        };
        super::concurrency::reserve(self.db, self.org, self.pipeline, run, &keys)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "pipeline items not reserved");
                fail("storage", json!({ "what": "reservations" }))
            })
    }

    fn fork(&self) -> Option<Self> {
        Some(DatasetSink {
            asked: Vec::new(),
            cursors: Vec::new(),
            unmoved: Vec::new(),
            turn: None,
            counts: None,
            budget: self.budget.clone(),
            ..*self
        })
    }

    fn join(&mut self, fork: Self) {
        self.asked.extend(fork.asked);
        self.cursors.extend(fork.cursors);
    }

    fn unmoved(&self) -> &[String] {
        &self.unmoved
    }

    async fn take_turn(&mut self, table: &str) -> Result<bool, Failure> {
        // One a failed write left.
        self.turn = None;
        let turn = async {
            let id = table_of(self.db, self.org, table).await?;
            Ok::<_, DatasetError>(table_turn(self.db, id).await?)
        };
        match turn.await {
            Ok(turn) => {
                self.turn = Some((table.to_string(), turn));
                Ok(self.shape(table).await?.is_some())
            }
            Err(e) => self.table_written(table, Err(e)).map(|_| false),
        }
    }

    async fn end_turn(&mut self) {
        if let Some((_, turn)) = self.turn.take() {
            turn.release().await;
        }
    }

    async fn has_table(&mut self, table: &str) -> Result<bool, Failure> {
        self.db
            .query_one_raw(stmt(
                "SELECT 1 AS one FROM datasets WHERE org_id = $1 AND name = $2",
                vec![self.org.into(), table.into()],
            ))
            .await
            .map(|r| r.is_some())
            .map_err(|_| fail("storage", json!({ "table": table })))
    }

    async fn shape(&mut self, table: &str) -> Result<Option<(i64, Vec<String>)>, Failure> {
        let row = self
            .db
            .query_one_raw(stmt(
                "SELECT rows, schema FROM datasets \
                 WHERE org_id = $1 AND name = $2 AND metadata IS NOT NULL",
                vec![self.org.into(), table.into()],
            ))
            .await
            .map_err(|_| fail("storage", json!({ "table": table })))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let shape = (|| {
            let schema: Value = row.try_get("", "schema")?;
            let names = schema
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f["name"].as_str().map(str::to_string))
                .collect();
            Ok::<_, sea_orm::DbErr>((row.try_get::<i64>("", "rows")?, names))
        })();
        shape
            .map(Some)
            .map_err(|_| fail("storage", json!({ "table": table })))
    }

    async fn append(
        &mut self,
        target: &pnex_core::pipeline::doc::TableTarget,
        files: Vec<Arc<Batches>>,
        read: &std::collections::BTreeSet<String>,
        items: &[String],
    ) -> Result<u64, Failure> {
        let table = target.name.as_str();
        let read: Vec<String> = read.iter().cloned().collect();
        let out = async {
            let id = table_of(self.db, self.org, table).await?;
            let turn = match self.turn.take() {
                Some((t, turn)) if t == table => turn,
                _ => table_turn(self.db, id).await?,
            };
            let written = self.write_table(id, target, files, &read, items).await;
            turn.release().await;
            written
        }
        .await;
        self.table_written(table, out)
    }

    async fn landed(&mut self, table: &str, item: &str) -> Result<bool, Failure> {
        self.db
            .query_one_raw(stmt(
                "SELECT 1 AS one FROM dataset_transactions t JOIN datasets d ON d.id = t.dataset_id \
                 WHERE d.org_id = $1 AND d.name = $2 AND t.state = 'committed' \
                   AND t.items @> ARRAY[$3::text] AND t.pipeline_ref = $4 \
                   AND t.run_id IS DISTINCT FROM $5 \
                   AND t.committed_at > COALESCE((SELECT updated_at FROM pipeline_items \
                     WHERE org_id = $1 AND pipeline = $6 AND item = $3), '-infinity') LIMIT 1",
                vec![
                    self.org.into(),
                    table.into(),
                    item.into(),
                    self.own
                        .map_or_else(|| self.pipeline.to_string(), |(id, _)| id.to_string())
                        .into(),
                    self.run.into(),
                    self.pipeline.into(),
                ],
            ))
            .await
            .map(|r| r.is_some())
            .map_err(|_| fail("storage", json!({ "table": table })))
    }

    async fn ranges(
        &mut self,
        target: &pnex_core::pipeline::doc::RangesTarget,
        rows: Vec<serde_json::Map<String, Value>>,
    ) -> Result<u64, Failure> {
        use crate::services::time_ranges::{self, import};
        let failed = || fail("storage", json!({ "what": "time_ranges" }));
        let scope = time_ranges::resolve_scope(self.db, self.org, "org", "")
            .await
            .map_err(|_| failed())?;
        let rows = rows
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let text = |k: &str| {
                    r.get(k)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .filter(|v| !v.trim().is_empty())
                };
                import::Row {
                    line: i as u32 + 1,
                    input: pnex_core::time_range::TimeRangeInput {
                        external_id: text("external_id"),
                        label: text("label"),
                        planned_start: text("planned_start"),
                        planned_end: text("planned_end"),
                        category: text("category"),
                        source_url: text("source_url"),
                        attrs: text("description").map(|d| json!({ "description": d })),
                        ..Default::default()
                    },
                }
            })
            .collect::<Vec<_>>();
        let named: Vec<String> = rows
            .iter()
            .filter_map(|r| r.input.external_id.clone())
            .collect();
        let out = import::run(self.db, self.org, &scope, rows)
            .await
            .map_err(|_| failed())?;
        if out.rejected > 0 {
            tracing::info!(org = self.org, rejected = out.rejected, errors = ?out.errors, "pipeline time ranges refused");
        } else if let Some(prefix) = &target.withdraw {
            let gone = import::withdraw(self.db, self.org, &scope, prefix, named)
                .await
                .map_err(|_| failed())?;
            if gone > 0 {
                tracing::info!(org = self.org, %prefix, gone, "time ranges their source withdrew");
            }
        }
        Ok(u64::from(out.created + out.updated))
    }

    async fn detections(
        &mut self,
        rows: Vec<serde_json::Map<String, Value>>,
    ) -> Result<u64, Failure> {
        use crate::services::{detection_rules::DetectionError, detection_sources};
        use pnex_core::err_codes;
        let w = detection_sources::write(self.db, self.org, self.pipeline, &rows)
            .await
            .map_err(|e| match e {
                DetectionError::TooMany => fail(err_codes::DETECTION_RULE_LIMIT, Value::Null),
                DetectionError::Busy => fail(err_codes::DETECTION_RULES_BUSY, Value::Null),
                e => {
                    if let DetectionError::Db(e) = e {
                        tracing::warn!(org = self.org, error = %e, "detection rules not written");
                    }
                    fail("storage", json!({ "what": "detections" }))
                }
            })?;
        self.counts = Some(json!({ "counts": w.counts, "warnings": w.warnings }));
        Ok((w.counts.created + w.counts.updated + w.counts.closed) as u64)
    }

    async fn media(
        &mut self,
        target: &pnex_core::pipeline::doc::MediaTarget,
        rows: Vec<serde_json::Map<String, Value>>,
    ) -> Result<u64, Failure> {
        use crate::services::crawl::{self, documents};
        let Some(ctx) = self.ctx else {
            return Err(fail("step_unsupported", json!({ "step": "write.media" })));
        };
        let mut kept = 0;
        for r in rows {
            let text = |k: &str| {
                r.get(k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            };
            let (Some(body), Some(url), Some(kind), Some(by), Some(key)) = (
                text("text"),
                text("source_url"),
                text("type_key"),
                text("key_property"),
                text("key"),
            ) else {
                continue;
            };
            let Some((object, _)) = object_by(self.db, self.org, &kind, &by, &key).await? else {
                continue;
            };
            // A file name: an address in it keeps its words, not its slashes.
            let name: String = text("name")
                .unwrap_or_else(|| "document.txt".into())
                .chars()
                .map(|c| {
                    if matches!(c, '/' | '\\' | ':' | '?' | '*' | '"' | '<' | '>' | '|') {
                        '_'
                    } else {
                        c
                    }
                })
                .collect();
            // The upload allowlist reads the extension: the body is plain text.
            let name = match name.ends_with(".txt") {
                true => name,
                false => format!("{name}.txt"),
            };
            let body = body.into_bytes();
            let sha = crawl::sha256_hex(&body);
            let stored = async {
                let asset = documents::store(
                    ctx,
                    self.org,
                    &target.source,
                    &url,
                    &name,
                    "text/plain",
                    &sha,
                    body,
                )
                .await
                .map_err(|e| format!("store: {e}"))?;
                documents::link(ctx, self.org, &target.link_type, object, asset, &url, &sha)
                    .await
                    .map_err(|e| format!("link: {e}"))?;
                kept_for(self.db, self.org, asset, object, target)
                    .await
                    .map_err(|e| format!("kept: {e}"))
            }
            .await;
            match stored {
                Ok(()) => kept += 1,
                Err(e) => {
                    tracing::warn!(org = self.org, url = %url, error = %e, "pipeline document not kept");
                    return Err(fail("storage", json!({ "what": "media" })));
                }
            }
        }
        Ok(kept)
    }

    async fn proposals(
        &mut self,
        target: &pnex_core::pipeline::doc::ProposalsTarget,
        rows: Vec<serde_json::Map<String, Value>>,
    ) -> Result<u64, Failure> {
        use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
        let failed = || fail("storage", json!({ "what": "proposals" }));
        let mut made = 0;
        for r in rows {
            let text = |k: &str| {
                r.get(k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            };
            // A JSON object written as text by a function or a query.
            let json_of = |k: &str| match r.get(k) {
                Some(Value::String(t)) => serde_json::from_str(t).unwrap_or(Value::Null),
                Some(v) => v.clone(),
                None => Value::Null,
            };
            // A new object (D843): its link, when the row names one, to the
            // object found by `to_*`, both made on acceptance.
            if text("kind").as_deref() == Some("object_create") {
                let Some(type_key) = text("type_key") else {
                    continue;
                };
                let mut input = ProposalInput {
                    kind: Some(ProposalKind::ObjectCreate),
                    type_key,
                    title: text("title"),
                    values: json_of("values").as_object().cloned().unwrap_or_default(),
                    evidence: json_of("evidence"),
                    origin: target.origin.clone(),
                    confidence: text("confidence")
                        .and_then(|c| c.parse().ok())
                        .or(target.confidence),
                    ..Default::default()
                };
                if let Some(link) = text("link_type") {
                    let (Some(to_type), Some(to_by), Some(to_key)) =
                        (text("to_type"), text("to_property"), text("to_key"))
                    else {
                        continue;
                    };
                    let Some((to, _)) =
                        object_by(self.db, self.org, &to_type, &to_by, &to_key).await?
                    else {
                        continue;
                    };
                    input.link_type = Some(link);
                    input.link_target_id = Some(to.to_string());
                }
                match crate::services::ontology::proposals::propose(self.db, self.org, &input).await
                {
                    Ok(_) => made += 1,
                    Err(crate::services::ontology::OntologyError::Db(_)) => return Err(failed()),
                    Err(e) => {
                        tracing::info!(org = self.org, error = %e, "pipeline proposal refused")
                    }
                }
                continue;
            }
            let (Some(kind), Some(by), Some(key)) =
                (text("type_key"), text("key_property"), text("key"))
            else {
                continue;
            };
            // The object is gone or was never known: nothing to propose.
            let Some((id, version)) = object_by(self.db, self.org, &kind, &by, &key).await? else {
                continue;
            };
            let values = json_of("values").as_object().cloned().unwrap_or_default();
            let mut input = ProposalInput {
                kind: Some(ProposalKind::ObjectUpdate),
                type_key: kind,
                target_id: Some(id.to_string()),
                source_id: None,
                link_target_id: None,
                link_type: None,
                title: text("title"),
                values,
                base_version: Some(version),
                evidence: json_of("evidence"),
                origin: target.origin.clone(),
                // A row's own `confidence` (a score) wins over the target's.
                confidence: text("confidence")
                    .and_then(|c| c.parse().ok())
                    .or(target.confidence),
                routing: Default::default(),
            };
            if let Some(link) = text("link_type") {
                let (Some(to_type), Some(to_by), Some(to_key)) =
                    (text("to_type"), text("to_property"), text("to_key"))
                else {
                    continue;
                };
                let Some((to, _)) = object_by(self.db, self.org, &to_type, &to_by, &to_key).await?
                else {
                    continue;
                };
                input.kind = Some(ProposalKind::LinkCreate);
                input.type_key = link;
                input.target_id = None;
                input.source_id = Some(id.to_string());
                input.link_target_id = Some(to.to_string());
                input.base_version = None;
            }
            match crate::services::ontology::proposals::propose(self.db, self.org, &input).await {
                Ok(_) => made += 1,
                Err(crate::services::ontology::OntologyError::Db(_)) => return Err(failed()),
                Err(e) => tracing::info!(org = self.org, error = %e, "pipeline proposal refused"),
            }
        }
        Ok(made)
    }

    async fn objects(
        &mut self,
        step: &str,
        target: &pnex_core::pipeline::doc::ObjectsTarget,
        rows: Vec<serde_json::Map<String, Value>>,
    ) -> Result<u64, Failure> {
        let schema = crate::services::ontology::schema(self.db, self.org)
            .await
            .map_err(|_| fail("storage", json!({ "what": "objects" })))?;
        let Some(mapping) = objects_mapping(self.pipeline, target, &schema) else {
            return Ok(0);
        };
        // An org's pipeline writes on the rights of its version's author (D303);
        // a version its pack wrote, on a pack's (D1050). The Tables it reads
        // cap them at the role of who last loaded each (SEC-93).
        let mut document = String::new();
        let author = match self.own {
            Some((id, version)) => {
                let row = self
                    .db
                    .query_one_raw(stmt(
                        "SELECT v.source_ref, v.document, p.pack FROM pipeline_versions v \
                         JOIN pipelines p ON p.id = v.pipeline_id \
                         WHERE v.pipeline_id = $1 AND v.version = $2",
                        vec![id.into(), version.into()],
                    ))
                    .await
                    .map_err(|_| fail("storage", json!({ "what": "objects" })))?;
                // Only a person's source names an author: any other has no rights of its own.
                let author = row
                    .as_ref()
                    .and_then(|r| r.try_get::<String>("", "source_ref").ok())
                    .and_then(|s| pnex_core::provenance::user_of(&s));
                let packed = row
                    .as_ref()
                    .and_then(|r| r.try_get::<Option<String>>("", "pack").ok().flatten())
                    .is_some();
                if let Some(d) = row.as_ref().and_then(|r| r.try_get("", "document").ok()) {
                    document = d;
                }
                match (author, packed) {
                    (Some(a), _) => Some(a),
                    (None, true) => None,
                    (None, false) => {
                        return Err(fail(
                            pnex_core::err_codes::ONTOLOGY_WRITE_FORBIDDEN,
                            Value::Null,
                        ))
                    }
                }
            }
            None => None,
        };
        // D999: the member's own connections also go to the orgs they share them with.
        let shared = match (&target.share, self.user) {
            (Some(network), Some(user)) => Some((network, user, rows.clone())),
            _ => None,
        };
        let rows: Vec<Value> = rows.into_iter().map(Value::Object).collect();
        let source_ref = format!("pipeline:{}", self.pipeline);
        let doc = serde_saphyr::from_str::<Document>(&document).ok();
        let reads = doc.as_ref().map(Document::table_reads).unwrap_or_default();
        let writer = crate::services::ontology::imports::RowsWriter {
            org_id: self.org,
            pipeline: self.pipeline,
            step,
            source_ref: &source_ref,
            author,
            reads: &reads,
            snapshot: target.snapshot,
            dry: false,
        };
        let n = crate::services::ontology::imports::write_rows(self.db, &writer, &mapping, &rows)
            .await
            .map(|w| {
                self.counts = Some(json!({ "counts": w.counts, "warnings": w.warnings }));
                w.total() as u64
            })
            .map_err(|e| {
                tracing::info!(org = self.org, pipeline = self.pipeline, error = %e, "pipeline objects not written");
                match e {
                    crate::services::ontology::OntologyError::Import { code, args } => {
                        fail(code, args.unwrap_or(Value::Null))
                    }
                    _ => fail("objects_refused", Value::Null),
                }
            })?;
        if let Some((network, user, rows)) = shared {
            crate::services::connection_shares::fan_out(
                self.db, self.org, user, network, target, &rows,
            )
            .await;
        }
        Ok(n)
    }

    async fn model(
        &mut self,
        step: &pnex_core::pipeline::doc::Model,
        ex: &pnex_core::extractor::Extractor,
        rows: Vec<serde_json::Map<String, Value>>,
    ) -> Result<Vec<super::Row>, Failure> {
        use crate::services::ai::provider::{AiChatRequest, Msg};
        use pnex_core::extractor::{answer_json, parts};
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        // D845: nothing without the org's own provider (D119).
        let unconfigured = || fail("model_unconfigured", Value::Null);
        let ctx = self.ctx.ok_or_else(unconfigured)?;
        let cfg = crate::services::ai::config::resolve(
            &ctx.db,
            &ctx.config,
            self.org,
            pnex_core::LlmUsage::Extraction,
        )
        .await
        .ok_or_else(unconfigured)?;
        let system = ex.system();
        let mut out = Vec::new();
        let (mut tokens, mut rejected) = (0u64, 0usize);
        for row in rows {
            let text = row
                .get(&step.text)
                .and_then(Value::as_str)
                .unwrap_or_default();
            if text.trim().is_empty() {
                continue;
            }
            // Counted per document: the others wait for the next UTC day.
            let what = format!("pipeline-model:{}", ex.key);
            if crate::services::flow_ai::count_daily(
                ctx,
                &what,
                self.org,
                u64::from(step.daily_max),
            )
            .await
            .is_err()
            {
                return Err(fail(
                    "throttled",
                    json!({ "what": "model_daily_max", "max": step.daily_max }),
                ));
            }
            let (chunks, skipped) = parts(text);
            let mut checked = pnex_core::extractor::Checked::default();
            for chunk in chunks {
                let msgs = [Msg::User {
                    text: crate::services::ai::untrusted_data(chunk),
                }];
                let req = AiChatRequest {
                    system: system.clone(),
                    messages: &msgs,
                    tools: &[],
                    max_tokens: 4000,
                };
                let turn = cfg
                    .provider
                    .chat(crate::services::ai::agent::shared_http(), &cfg, &req)
                    .await
                    .map_err(|e| {
                        tracing::warn!(org = self.org, pipeline = self.pipeline, error = %e, "model step call failed");
                        fail("unreachable", json!({ "what": "ai_provider" }))
                    })?;
                tokens += turn.usage.input_tokens + turn.usage.output_tokens;
                crate::services::ai::usage::record(
                    ctx,
                    self.org,
                    &cfg,
                    crate::services::ai::usage::Source::Pipeline {
                        pipeline_id: self.pipeline.to_string(),
                    },
                    turn.usage.input_tokens,
                    turn.usage.output_tokens,
                );
                let answer = turn
                    .text
                    .as_deref()
                    .and_then(answer_json)
                    .unwrap_or(Value::Null);
                // A quote is checked against the part it was read in.
                let c = ex.check(chunk, &answer);
                checked.rejected.extend(c.rejected);
                checked.items.extend(c.items);
            }
            checked.items.truncate(ex.max_items);
            rejected += checked.rejected.len();
            out.extend(super::item_rows(&row, &step.text, &checked, skipped));
        }
        tracing::info!(org = self.org, pipeline = self.pipeline, extractor = %ex.key, items = out.len(), rejected, tokens, "model step");
        Ok(out)
    }

    async fn ask(&mut self, rows: Vec<serde_json::Map<String, Value>>) -> Result<u64, Failure> {
        let n = rows.len() as u64;
        self.asked.extend(rows);
        Ok(n)
    }

    async fn connector(
        &mut self,
        c: &pnex_core::pipeline::doc::Connector,
        doc: &pnex_core::pipeline::doc::Document,
    ) -> Result<Vec<super::Row>, Failure> {
        use super::connector;
        let mut kept = connector::kept(self.db, self.org, self.pipeline, &c.as_).await;
        let by = doc.by_repository();
        if by {
            // A Table gone since then has no row to keep: all is read again.
            for step in &doc.steps {
                let pnex_core::pipeline::doc::Step::Write(w) = step else {
                    continue;
                };
                if let Some(t) = &w.table {
                    if self.shape(&t.name).await?.is_none() {
                        kept = Default::default();
                    }
                }
            }
        }
        let seed = serde_json::to_string(&doc.steps).unwrap_or_default();
        let (files, next) = connector::read(
            &zone(
                self.db,
                self.store,
                self.org,
                self.pipeline,
                &self.budget,
                self.run,
            ),
            c,
            kept,
            !doc.replaces(),
            by,
            &seed,
        )
        .await?;
        if let Some(q) = c.git.as_ref().filter(|_| by && !files.is_empty()) {
            let names = q.repositories.iter();
            self.unmoved = names
                .map(|p| pnex_core::connectors::git::repo_name(p).to_string())
                .filter(|n| !files.iter().any(|(repo, _)| repo.as_ref() == Some(n)))
                .collect();
        }
        if let Some(next) = next {
            self.cursors.push((c.as_.clone(), next));
        }
        let row = |(repo, file): (Option<String>, super::blob::Blob)| {
            let mut cols = serde_json::Map::new();
            cols.insert("name".into(), Value::String(c.name.clone()));
            if let Some(repo) = repo {
                cols.insert("repo".into(), Value::String(repo));
            }
            super::Row {
                cols,
                file: Some(std::sync::Arc::new(file)),
            }
        };
        Ok(files.into_iter().map(row).collect())
    }

    async fn browse(
        &mut self,
        b: &pnex_core::pipeline::doc::Browse,
        hosts: &[String],
        row: &super::Row,
        item: &str,
    ) -> Result<Option<Vec<super::Row>>, Failure> {
        use crate::services::site_recipes::purpose;
        // shortcut: an import's run has no application, so it cannot browse;
        // pass the context to imports when a pack's import needs a navigation.
        let Some(ctx) = self.ctx else {
            return Err(fail("step_unsupported", json!({ "step": "browse" })));
        };
        let params: std::collections::BTreeMap<String, String> = row
            .cols
            .keys()
            .map(|k| (k.clone(), row.text(k).unwrap_or_default()))
            .collect();
        let recipe = pnex_core::site_recipe::Recipe {
            name: format!("{} · {}", self.pipeline, b.as_),
            site: b.site.clone(),
            allow_hosts: hosts
                .iter()
                .filter(|h| {
                    pnex_core::site_recipe::site_host(h)
                        != pnex_core::site_recipe::site_host(&b.site)
                })
                .cloned()
                .collect(),
            params: params.keys().cloned().collect(),
            browser: b.browser.clone(),
            captures: b.captures.clone(),
            session: b.session.clone(),
            steps: b.steps.clone(),
        };
        // JSON is YAML: the run keeps the text of what it played.
        let yaml = serde_json::to_string(&recipe).map_err(|_| fail("internal", Value::Null))?;
        let why = purpose::Purpose::Pipeline {
            pipeline: self.pipeline.to_string(),
            item: item.to_string(),
            user: self.user,
        };
        match purpose::start(ctx, self.org, self.user, &yaml, params, &why).await {
            Ok(_) => Ok(None),
            Err(crate::services::site_recipes::StartError::NoAgent) => {
                Err(fail("no_agent", Value::Null))
            }
            Err(crate::services::site_recipes::StartError::DailyCap { max }) => {
                Err(fail("daily_cap", json!({ "max": max })))
            }
            Err(e) => {
                tracing::info!(org = self.org, pipeline = self.pipeline, error = ?e, "navigation not started");
                Err(fail("browse_refused", Value::Null))
            }
        }
    }
}

/// The live object of a type whose property holds `value`: its id and version.
/// What a media target asks once a document is kept: its purge date, and
/// its id stamped in place on the object (a stamp, not an edit).
async fn kept_for(
    db: &DatabaseConnection,
    org: i64,
    asset: Uuid,
    object: Uuid,
    target: &pnex_core::pipeline::doc::MediaTarget,
) -> Result<(), sea_orm::DbErr> {
    if let Some(days) = target.keep_days {
        db.execute_raw(stmt(
            "UPDATE media_assets SET metadata = coalesce(metadata, '{}'::jsonb) \
               || jsonb_build_object('purge_after', (now() + make_interval(days => $3::int))::date::text) \
             WHERE id = $1 AND org_id = $2",
            vec![asset.into(), org.into(), (days as i32).into()],
        ))
        .await?;
    }
    if let Some(property) = &target.stamp {
        let txn = db.begin().await?;
        let stamped = txn
            .query_one_raw(stmt(
                "UPDATE objects SET properties = properties || jsonb_build_object($3::text, $4::text) \
                 WHERE org_id = $1 AND id = $2 AND valid_to IS NULL RETURNING type_key",
                vec![
                    org.into(),
                    object.into(),
                    property.clone().into(),
                    asset.to_string().into(),
                ],
            ))
            .await?;
        // Journaled like any change, so the flows following the property hear it (D999).
        if let Some(type_key) = stamped.and_then(|r| r.try_get::<String>("", "type_key").ok()) {
            let change = crate::services::ontology::changes::Change {
                org_id: org,
                action: "object.stamp".into(),
                object_id: object.to_string(),
                type_key,
                source_ref: "pipeline".into(),
                before: json!({ "properties": {} }).into(),
                after: json!({ "properties": serde_json::Map::from_iter([(property.clone(), json!(asset.to_string()))]) }).into(),
            };
            crate::services::ontology::changes::write(&txn, vec![change]).await?;
        }
        txn.commit().await?;
    }
    Ok(())
}

/// A live object of `kind` whose property `by` (or its `id`) is `value`.
async fn object_by(
    db: &DatabaseConnection,
    org: i64,
    kind: &str,
    by: &str,
    value: &str,
) -> Result<Option<(Uuid, i32)>, Failure> {
    let failed = || fail("storage", json!({ "what": "proposals" }));
    let sql = match by {
        "id" => {
            "SELECT id, version FROM objects WHERE org_id = $1 AND type_key = $2 \
                   AND valid_to IS NULL AND $3 = 'id' AND id::text = $4 LIMIT 1"
        }
        _ => {
            "SELECT id, version FROM objects WHERE org_id = $1 AND type_key = $2 \
                AND valid_to IS NULL AND properties ->> $3 = $4 ORDER BY id LIMIT 1"
        }
    };
    let Some(row) = db
        .query_one_raw(stmt(
            sql,
            vec![org.into(), kind.into(), by.into(), value.into()],
        ))
        .await
        .map_err(|_| failed())?
    else {
        return Ok(None);
    };
    let id = row.try_get::<Uuid>("", "id").map_err(|_| failed())?;
    let version = row.try_get::<i32>("", "version").map_err(|_| failed())?;
    Ok(Some((id, version)))
}

/// The network: egress guard (R8), redirects on the same host only (D942),
/// one call per `every` per host for every pod (D938, D1080).
pub struct HttpTransport;

fn builder() -> reqwest::ClientBuilder {
    pnex_core::egress::guarded(reqwest::Client::builder())
        .redirect(reqwest::redirect::Policy::custom(|a| {
            let same = a.previous().first().map(|u| u.host_str()) == Some(a.url().host_str());
            if same && a.previous().len() < 5 {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(120))
        .user_agent(concat!("PNEX-Pipeline/", env!("CARGO_PKG_VERSION")))
}

/// The client of a request: the shared one, or one per proxy of an org.
fn client(r: &Req) -> Result<reqwest::Client, Failure> {
    static HTTP: LazyLock<reqwest::Client> =
        LazyLock::new(|| builder().build().expect("reqwest client"));
    static PROXIED: LazyLock<Mutex<HashMap<String, reqwest::Client>>> =
        LazyLock::new(Default::default);
    let Some(proxy) = &r.proxy else {
        return Ok(HTTP.clone());
    };
    let mut cache = PROXIED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = cache.get(proxy.as_str()) {
        return Ok(c.clone());
    }
    // The proxy's address may carry its credentials: never in an error.
    let invalid = || fail("proxy_invalid", Value::Null);
    let c = reqwest::Proxy::all(proxy.clone())
        .ok()
        .and_then(|p| builder().proxy(p).build().ok())
        .ok_or_else(invalid)?;
    cache.insert(proxy.to_string(), c.clone());
    Ok(c)
}

// Hosts the tests point at their mock server (never set outside tests).
static TEST_ROUTES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

/// Sends the requests of `host` to `base` (`http://127.0.0.1:port`): the
/// integration tests' mock of a source a shipped pipeline names.
pub fn route_for_tests(host: &str, base: &str) {
    let mut routes = TEST_ROUTES.lock().unwrap_or_else(|e| e.into_inner());
    routes.insert(
        host.to_ascii_lowercase(),
        base.trim_end_matches('/').to_string(),
    );
}

fn routed(url: &reqwest::Url) -> reqwest::Url {
    let routes = TEST_ROUTES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(base) = url.host_str().and_then(|h| routes.get(h)) else {
        return url.clone();
    };
    let rest = &url.as_str()[url.origin().ascii_serialization().len()..];
    reqwest::Url::parse(&format!("{base}{rest}")).unwrap_or_else(|_| url.clone())
}

/// The host of a paced request: `None` without a cadence, or for a test's
/// mock, which has no rate to keep.
fn paced_host(url: &reqwest::Url, every_ms: u64) -> Option<String> {
    let host = url.host_str()?;
    let mocked = TEST_ROUTES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(host);
    (every_ms > 0 && !mocked).then(|| host.to_string())
}

/// Refuses a paced host still paused, without a request.
async fn cooled(url: &reqwest::Url, every_ms: u64) -> Result<(), Failure> {
    match paced_host(url, every_ms) {
        Some(host) => super::pace::cooled(&host).await,
        None => Ok(()),
    }
}

/// A push back lengthens the host's pause; an answer ends it.
async fn settle<T>(url: &reqwest::Url, every_ms: u64, out: &Result<T, Failure>) {
    if let Some(host) = paced_host(url, every_ms) {
        super::pace::settle(&host, out).await;
    }
}

async fn wait_turn(url: &reqwest::Url, every_ms: u64) {
    if let Some(host) = paced_host(url, every_ms) {
        super::pace::wait_turn(&host, every_ms).await;
    }
}

/// The headers and the secret parameter of a request; an invalid header
/// value fails the request instead of going out raw.
fn dressed(mut b: reqwest::RequestBuilder, r: &Req) -> reqwest::RequestBuilder {
    for (k, v) in &r.headers {
        b = b.header(k.as_str(), v.as_str());
    }
    if let Some((k, v)) = &r.secret_query {
        b = b.query(&[(k, v)]);
    }
    b
}

/// The request to another host a source sends to: one the document declares
/// (D942), over HTTPS, without the headers nor the secret of the first.
fn hop(client: &reqwest::Client, r: &Req, next: reqwest::Url) -> Option<reqwest::RequestBuilder> {
    let host = next.host_str()?;
    let declared = r.hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
    let allowed =
        next.scheme() == "https" && declared && pnex_core::egress::check_url(&next).is_none();
    allowed.then(|| client.get(routed(&next)))
}

impl Transport for HttpTransport {
    async fn get(&self, url: &reqwest::Url, r: &Req) -> Result<Option<Blob>, Failure> {
        cooled(url, r.every_ms).await?;
        wait_turn(url, r.every_ms).await;
        let client = client(r)?;
        // A range the document asks itself cannot be moved to go on after a cut.
        let ranged = r
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("range"));
        let out = raw::collect(
            r.raw.as_ref(),
            url,
            r.max_bytes,
            !ranged,
            || dressed(client.get(routed(url)), r),
            |next| hop(&client, r, next),
        )
        .await;
        settle(url, r.every_ms, &out).await;
        out
    }

    async fn post_form(
        &self,
        url: &reqwest::Url,
        referer: Option<&reqwest::Url>,
        fields: &[(String, String)],
        r: &Req,
    ) -> Result<Option<Blob>, Failure> {
        cooled(url, r.every_ms).await?;
        wait_turn(url, r.every_ms).await;
        let client = client(r)?;
        let out = raw::collect(
            r.raw.as_ref(),
            url,
            r.max_bytes,
            false,
            || {
                let mut req = client.post(routed(url)).form(fields);
                // The page a form came from, as a browser sends it; never another host's.
                if let Some(p) = referer.filter(|p| p.host_str() == url.host_str()) {
                    req = req.header(reqwest::header::REFERER, p.as_str());
                }
                dressed(req, r)
            },
            |_| None,
        )
        .await;
        settle(url, r.every_ms, &out).await;
        out
    }

    async fn post_json(
        &self,
        url: &reqwest::Url,
        json_body: &Value,
        r: &Req,
    ) -> Result<Option<Blob>, Failure> {
        wait_turn(url, r.every_ms).await;
        let client = client(r)?;
        raw::collect(
            r.raw.as_ref(),
            url,
            r.max_bytes,
            false,
            || dressed(client.post(routed(url)).json(json_body), r),
            |_| None,
        )
        .await
    }
}

/// The steps of a run in its history (the `ingest_steps` journal, read by
/// `ingest::run_steps`): one line per step, its rows and the bytes it read,
/// its error with its code and arguments. `node`: whose run it is,
/// `pipeline:<id>`.
pub async fn journal(
    db: &impl ConnectionTrait,
    org: i64,
    node: &str,
    run_id: Uuid,
    steps: &[super::StepRecord],
) -> Result<(), sea_orm::DbErr> {
    for s in steps {
        let mut manifest = json!({ "rows": s.rows });
        if let Some(u) = &s.url {
            manifest["url"] = json!(u);
        }
        if let Some(f) = &s.failure {
            manifest["args"] = f.args.clone();
        }
        if let Some(c) = &s.counts {
            manifest["written"] = c.clone();
        }
        db.execute_raw(stmt(
            "INSERT INTO ingest_steps (id, org_id, flow_id, flow_version, node_id, run_id, step, \
               port, code, manifest, bytes) VALUES ($1, $2, 0, 0, $3, $4, $5, $6, $7, $8, $9)",
            vec![
                Uuid::new_v4().into(),
                org.into(),
                node.into(),
                run_id.into(),
                s.step.into(),
                // Ports of the step journal: 0 done, 1 error.
                i16::from(s.failure.is_some()).into(),
                s.failure.as_ref().map(|f| f.code.to_string()).into(),
                pnex_core::ingest::bounded_manifest(manifest).into(),
                (s.bytes as i64).into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

/// How long a run asked now waits for room among the org's runs (D1086).
const ASKED_WAIT: Duration = Duration::from_secs(30);

/// The code of a run refused for want of room: nothing ran, nothing kept.
pub const BUSY: &str = "concurrency_full";

fn busy() -> RunOutcome {
    RunOutcome {
        failure: Some(super::fail(BUSY, serde_json::Value::Null)),
        ..Default::default()
    }
}

/// Opens a run's journal line once the pipeline and the org have room for
/// it, waiting up to `wait`; what the run may use (D1086).
async fn admitted(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    version: &str,
    doc: &Document,
    wait: Duration,
    job: Option<Uuid>,
) -> Result<
    Option<(
        super::observe::RunLine,
        pnex_core::pipeline::doc::Concurrency,
    )>,
    sea_orm::DbErr,
> {
    let (allowed, cap) = super::concurrency::effective(db, org, pipeline, doc).await?;
    let room = super::observe::Admission {
        runs: allowed.runs,
        org_runs: cap.runs,
    };
    let until = std::time::Instant::now() + wait;
    loop {
        if let Some(line) = super::observe::open(db, org, pipeline, version, room, job).await? {
            return Ok(Some((line, allowed)));
        }
        if std::time::Instant::now() >= until {
            return Ok(None);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Runs one pipeline for one org now, and keeps what it did.
pub async fn run_for_org(
    db: &DatabaseConnection,
    store: &S3Store,
    org: i64,
    sp: &Shipped,
    transport: &impl Transport,
    now: DateTime<Utc>,
    journal: Option<&mut Vec<super::StepRecord>>,
) -> Result<RunOutcome, sea_orm::DbErr> {
    run_with(
        None, db, store, org, sp, transport, now, journal, ASKED_WAIT,
    )
    .await
}

/// [`run_for_org`] with the application: every write target works.
pub async fn run_in(
    ctx: &AppContext,
    org: i64,
    sp: &Shipped,
    transport: &impl Transport,
    now: DateTime<Utc>,
) -> Result<RunOutcome, DatasetError> {
    let store = datasets::store_of(&ctx.config)?;
    Ok(run_with(
        Some(ctx),
        &ctx.db,
        &store,
        org,
        sp,
        transport,
        now,
        None,
        ASKED_WAIT,
    )
    .await?)
}

#[allow(clippy::too_many_arguments)]
async fn run_with(
    ctx: Option<&AppContext>,
    db: &DatabaseConnection,
    store: &S3Store,
    org: i64,
    sp: &Shipped,
    transport: &impl Transport,
    now: DateTime<Utc>,
    journal: Option<&mut Vec<super::StepRecord>>,
    wait: Duration,
) -> Result<RunOutcome, sea_orm::DbErr> {
    run_core(
        ctx,
        db,
        store,
        org,
        sp,
        transport,
        now,
        journal,
        Vec::new(),
        None,
        wait,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_given(
    ctx: Option<&AppContext>,
    db: &DatabaseConnection,
    store: &S3Store,
    org: i64,
    sp: &Shipped,
    transport: &impl Transport,
    now: DateTime<Utc>,
    asked: Vec<serde_json::Map<String, Value>>,
    user: Option<i64>,
) -> Result<RunOutcome, sea_orm::DbErr> {
    run_core(
        ctx, db, store, org, sp, transport, now, None, asked, user, ASKED_WAIT,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_core(
    ctx: Option<&AppContext>,
    db: &DatabaseConnection,
    store: &S3Store,
    org: i64,
    sp: &Shipped,
    transport: &impl Transport,
    now: DateTime<Utc>,
    journal: Option<&mut Vec<super::StepRecord>>,
    asked: Vec<serde_json::Map<String, Value>>,
    user: Option<i64>,
    wait: Duration,
) -> Result<RunOutcome, sea_orm::DbErr> {
    let id = sp.id();
    let version = pack_version(db, org, &sp.pack).await?;
    let Some((line, allowed)) = admitted(db, org, &id, &version, &sp.doc, wait, None).await? else {
        return Ok(busy());
    };
    let (items, shas) = known(db, org, &id).await?;
    let mut inputs = inputs(db, org, &sp.doc, now.naive_utc(), shas).await?;
    inputs.functions = call_functions(&sp.pack, &sp.doc);
    let budget = raw::Budget::new(datasets::run_bytes(db, org).await?);
    inputs.raw = Some(zone(db, store, org, &id, &budget, Some(line.id)));
    line.live.lock().unwrap_or_else(|p| p.into_inner()).budget = Some(budget.clone());
    inputs.extractors = model_extractors(&sp.pack, &sp.doc);
    inputs.asked = asked;
    let mut sink = DatasetSink {
        db,
        store,
        org,
        ctx,
        pipeline: &id,
        own: None,
        user,
        asked: Vec::new(),
        cursors: Vec::new(),
        unmoved: Vec::new(),
        turn: None,
        counts: None,
        run: Some(line.id),
        pack_version: Some(&version),
        budget: budget.clone(),
    };
    let mut sql = super::sql::WorkerSql::new(db, store, org, &budget);
    sql.run = Some(line.id);
    inputs.live = Some(line.live.clone());
    inputs.items_at_once = allowed.items as usize;
    let mut own_steps = Vec::new();
    let steps = match journal {
        Some(j) => j,
        None => &mut own_steps,
    };
    let out = run(
        &sp.doc,
        &inputs,
        transport,
        &mut sink,
        &sql,
        &items,
        None,
        None,
        Some(&mut *steps),
    )
    .await;
    let again = std::mem::take(&mut sink.asked);
    let touched = super::observe::touched(&out);
    let before = super::observe::complete_partitions(db, org, &id, &touched).await?;
    record(db, org, &id, &out).await?;
    let run = line.id;
    let reason = super::observe::close(db, line, &out, steps).await?;
    super::concurrency::release(db, run).await?;
    self::journal(db, org, &format!("pipeline:{id}"), run, steps).await?;
    super::observe::announce(db, org, &id, &sp.doc, run, reason, &out, &before).await?;
    ask_later(ctx, org, user, &id, again);
    for (item, failure, _) in &out.items {
        if let Some(f) = failure.as_ref().filter(|f| f.code != super::WAITING) {
            tracing::info!(org, pipeline = %id, item = %item.key, code = f.code, args = %f.args, "pipeline row failed");
        }
    }
    if let Some(f) = &out.failure {
        tracing::warn!(org, pipeline = %id, code = f.code, args = %f.args, "pipeline run failed");
    }
    Ok(out)
}

/// Runs `version` of an org's own pipeline (D934) now; what it did is kept
/// like a pack pipeline's, under the pipeline's id. Its `call` steps reach
/// the functions of the shipped packs only (`<pack>/<name>`).
pub async fn run_own(
    ctx: &AppContext,
    org: i64,
    id: Uuid,
    version: i32,
    doc: &Document,
    user: Option<i64>,
    asked: Vec<serde_json::Map<String, Value>>,
    transport: &impl Transport,
    journal: Option<&mut Vec<super::StepRecord>>,
    job: Option<Uuid>,
) -> Result<RunOutcome, DatasetError> {
    let store = datasets::store_of(&ctx.config)?;
    let key = id.to_string();
    let Some((line, allowed)) = admitted(
        &ctx.db,
        org,
        &key,
        &version.to_string(),
        doc,
        Duration::ZERO,
        job,
    )
    .await?
    else {
        return Ok(busy());
    };
    let (items, shas) = known(&ctx.db, org, &key).await?;
    let mut inputs = inputs(&ctx.db, org, doc, Utc::now().naive_utc(), shas).await?;
    let budget = raw::Budget::new(datasets::run_bytes(&ctx.db, org).await?);
    inputs.raw = Some(zone(&ctx.db, &store, org, &key, &budget, Some(line.id)));
    line.live.lock().unwrap_or_else(|p| p.into_inner()).budget = Some(budget.clone());
    inputs.functions = own_functions(&ctx.db, org, doc).await?;
    inputs.extractors = model_extractors("", doc);
    inputs.asked = asked;
    let mut sink = DatasetSink {
        db: &ctx.db,
        store: &store,
        org,
        ctx: Some(ctx),
        pipeline: &key,
        own: Some((id, version)),
        user,
        asked: Vec::new(),
        cursors: Vec::new(),
        unmoved: Vec::new(),
        turn: None,
        counts: None,
        run: Some(line.id),
        pack_version: None,
        budget: budget.clone(),
    };
    let mut sql = super::sql::WorkerSql::new(&ctx.db, &store, org, &budget);
    sql.run = Some(line.id);
    inputs.live = Some(line.live.clone());
    inputs.items_at_once = allowed.items as usize;
    let mut own_steps = Vec::new();
    let steps = match journal {
        Some(j) => j,
        None => &mut own_steps,
    };
    let out = run(
        doc,
        &inputs,
        transport,
        &mut sink,
        &sql,
        &items,
        None,
        None,
        Some(&mut *steps),
    )
    .await;
    if out.failure.is_none() {
        super::connector::keep(&ctx.db, org, &key, &sink.cursors).await?;
    }
    let touched = super::observe::touched(&out);
    let before = super::observe::complete_partitions(&ctx.db, org, &key, &touched).await?;
    record(&ctx.db, org, &key, &out).await?;
    let run = line.id;
    let reason = super::observe::close(&ctx.db, line, &out, steps).await?;
    super::concurrency::release(&ctx.db, run).await?;
    super::observe::announce(&ctx.db, org, &key, doc, run, reason, &out, &before).await?;
    // A scheduled pipeline catching up is due at the scheduler's next tick,
    // which then puts it back on its schedule (D1084).
    if out.failure.is_none() && chains(&ctx.db, org, &key, doc).await? {
        ctx.db
            .execute_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DbBackend::Postgres,
                "UPDATE pipelines SET next_run_at = now() \
                 WHERE id = $1 AND org_id = $2 AND next_run_at IS NOT NULL",
                vec![id.into(), org.into()],
            ))
            .await?;
    }
    Ok(out)
}

/// Reads an org's document on one row, without writes nor run history
/// (D944): the caller gives a document cut after the probed step, writes
/// and navigations left out. Its step journal and the last working table.
pub async fn probe_own(
    ctx: &AppContext,
    org: i64,
    doc: &Document,
    user: Option<i64>,
    asked: Vec<serde_json::Map<String, Value>>,
    transport: &impl Transport,
) -> Result<(Vec<super::StepRecord>, Option<super::Table>), DatasetError> {
    let store = datasets::store_of(&ctx.config)?;
    let mut inputs = inputs(&ctx.db, org, doc, Utc::now().naive_utc(), HashMap::new()).await?;
    let budget = raw::Budget::new(datasets::run_bytes(&ctx.db, org).await?);
    inputs.raw = Some(zone(&ctx.db, &store, org, "probe", &budget, None));
    inputs.functions = own_functions(&ctx.db, org, doc).await?;
    inputs.extractors = model_extractors("", doc);
    inputs.asked = asked;
    let mut sink = DatasetSink {
        db: &ctx.db,
        store: &store,
        org,
        ctx: Some(ctx),
        pipeline: "probe",
        own: None,
        user,
        asked: Vec::new(),
        cursors: Vec::new(),
        unmoved: Vec::new(),
        turn: None,
        counts: None,
        run: None,
        pack_version: None,
        budget: budget.clone(),
    };
    let sql = super::sql::WorkerSql::new(&ctx.db, &store, org, &budget);
    let (mut keep, mut journal) = (HashMap::new(), Vec::new());
    let out = run(
        doc,
        &inputs,
        transport,
        &mut sink,
        &sql,
        &HashMap::new(),
        Some(1),
        Some(&mut keep),
        Some(&mut journal),
    )
    .await;
    // A failure outside the steps (the enumeration) has no journal line.
    if let Some(f) = out
        .failure
        .filter(|_| journal.iter().all(|r| r.failure.is_none()))
    {
        journal.push(super::StepRecord {
            step: "enumerate",
            rows: 0,
            bytes: 0,
            url: None,
            failure: Some(f),
            counts: None,
            ms: 0,
        });
    }
    let last = doc
        .steps
        .last()
        .and_then(|s| s.output())
        .and_then(|o| keep.remove(o))
        .and_then(|mut v| v.pop());
    Ok((journal, last))
}

/// Runs a pipeline of a pack for the rows a route asks (its `asked` axis,
/// D996), now, once the org has room for it (D1086); what it did is kept
/// like any run's. A row whose navigation still runs is left as it is.
pub async fn run_asked(
    ctx: &AppContext,
    org: i64,
    user: Option<i64>,
    pipeline: &str,
    asked: Vec<serde_json::Map<String, Value>>,
) -> Result<RunOutcome, DatasetError> {
    let sp = shipped()
        .iter()
        .find(|s| s.id() == pipeline)
        .ok_or(DatasetError::NotFound)?;
    let store = datasets::store_of(&ctx.config)?;
    let out = run_given(
        Some(ctx),
        &ctx.db,
        &store,
        org,
        sp,
        &HttpTransport,
        Utc::now(),
        asked,
        user,
    )
    .await?;
    // No room among the org's runs within the wait: as the old lock refused.
    if out.failure.as_ref().is_some_and(|f| f.code == BUSY) {
        return Err(DatasetError::TransactionOpen);
    }
    Ok(out)
}

/// Resumes the row `item` of a pipeline once its navigation ended (D995):
/// `extracts` = (name, text) of the navigation, `None` when it failed. A row
/// no longer waiting (resumed already, taken again) is left as it is.
/// Whether the extracts may stay with the navigation (`keep`).
pub async fn resume_row(
    ctx: &AppContext,
    org: i64,
    pipeline: &str,
    item: &str,
    user: Option<i64>,
    extracts: Option<Vec<(String, String)>>,
) -> Result<bool, DatasetError> {
    // A pack's pipeline by `<pack>/<key>`, an org's own by its id (D934).
    let (pack, doc, own) = match shipped().iter().find(|s| s.id() == pipeline) {
        Some(sp) => (sp.pack.as_str(), std::borrow::Cow::Borrowed(&sp.doc), None),
        None => {
            let Ok(id) = Uuid::parse_str(pipeline) else {
                return Ok(true);
            };
            match crate::services::pipelines::resumable(&ctx.db, org, id, user).await? {
                None => return Ok(true),
                Some(Ok((doc, version))) => ("", std::borrow::Cow::Owned(doc), Some((id, version))),
                Some(Err((code, args))) => {
                    save(
                        &ctx.db,
                        org,
                        pipeline,
                        item,
                        "failed",
                        Some(&fail(code, args)),
                        None,
                        1,
                        0,
                        None,
                        None,
                    )
                    .await?;
                    return Ok(true);
                }
            }
        }
    };
    let keep = match doc.steps.get(1) {
        Some(pnex_core::pipeline::doc::Step::Browse(b)) => b.keep,
        _ => true,
    };
    // The row waits: no run takes it, its resume reads it alone.
    let out = resume_locked(ctx, org, pipeline, pack, &doc, own, item, user, extracts).await;
    ask_later(Some(ctx), org, user, pipeline, out?);
    Ok(keep)
}

#[allow(clippy::too_many_arguments)]
async fn resume_locked(
    ctx: &AppContext,
    org: i64,
    id: &str,
    pack: &str,
    doc: &Document,
    own: Option<(Uuid, i32)>,
    item: &str,
    user: Option<i64>,
    extracts: Option<Vec<(String, String)>>,
) -> Result<Vec<serde_json::Map<String, Value>>, DatasetError> {
    let waiting = ctx
        .db
        .query_one_raw(stmt(
            "SELECT args FROM pipeline_items \
             WHERE org_id = $1 AND pipeline = $2 AND item = $3 AND state = 'waiting'",
            vec![org.into(), id.into(), item.into()],
        ))
        .await?;
    let Some(args) = waiting.and_then(|r| r.try_get::<Value>("", "args").ok()) else {
        return Ok(Vec::new());
    };
    let row = match args.get("row") {
        Some(Value::Object(m)) => m.clone(),
        _ => serde_json::Map::new(),
    };
    let (items, shas) = known(&ctx.db, org, id).await?;
    let mut inputs = inputs(&ctx.db, org, doc, Utc::now().naive_utc(), shas).await?;
    inputs.functions = match pack {
        "" => own_functions(&ctx.db, org, doc).await?,
        _ => call_functions(pack, doc),
    };
    inputs.extractors = model_extractors(pack, doc);
    let store = datasets::store_of(&ctx.config)?;
    let budget = raw::Budget::new(datasets::run_bytes(&ctx.db, org).await?);
    inputs.raw = Some(zone(&ctx.db, &store, org, id, &budget, None));
    let version = match pack {
        "" => None,
        _ => Some(pack_version(&ctx.db, org, pack).await?),
    };
    let mut sink = DatasetSink {
        db: &ctx.db,
        store: &store,
        org,
        ctx: Some(ctx),
        pipeline: id,
        own,
        user,
        asked: Vec::new(),
        cursors: Vec::new(),
        unmoved: Vec::new(),
        turn: None,
        counts: None,
        run: None,
        pack_version: version.as_deref(),
        budget: budget.clone(),
    };
    let sql = super::sql::WorkerSql::new(&ctx.db, &store, org, &budget);
    let extracts = extracts.map(super::extract_rows);
    let (it, failure, rows) = super::resume(
        doc,
        &inputs,
        &HttpTransport,
        &mut sink,
        &sql,
        items.get(item),
        item,
        row,
        extracts,
    )
    .await;
    if let Some(f) = &failure {
        tracing::info!(org, pipeline = %id, item, code = f.code, args = %f.args, "pipeline row failed");
    }
    let state = match it.state {
        track::State::Done => "done",
        track::State::Empty => "empty",
        track::State::Failed => "failed",
        track::State::Waiting => "waiting",
    };
    save(
        &ctx.db,
        org,
        id,
        item,
        state,
        failure.as_ref(),
        it.retry_after_us,
        it.failures,
        rows,
        None,
        None,
    )
    .await?;
    Ok(sink.asked)
}

/// The version of a pack the org installed (`''` when it is not).
pub async fn pack_version(
    db: &impl ConnectionTrait,
    org: i64,
    pack: &str,
) -> Result<String, sea_orm::DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT version FROM packs WHERE org_id = $1 AND key = $2",
            vec![org.into(), pack.into()],
        ))
        .await?
        .and_then(|r| r.try_get::<String>("", "version").ok())
        .unwrap_or_default())
}

/// Pipelines of its pack that `sp` runs after (D946): those its `after`
/// names, and those writing a table it reads.
pub fn upstream(sp: &Shipped) -> Vec<&'static Shipped> {
    let reads = sp.doc.table_reads();
    shipped()
        .iter()
        .filter(|o| o.pack == sp.pack && o.doc.key != sp.doc.key)
        .filter(|o| {
            sp.doc.after.contains(&o.doc.key)
                || o.doc.table_writes().iter().any(|w| reads.contains(w))
        })
        .collect()
}

/// Whether the scheduler runs `sp` for the org now: its schedule is due,
/// or it backfills (`chain`, D1084), and the org holds the quota of a large
/// one. A backfill upstream never holds a pipeline back: only its schedule.
async fn due(
    db: &DatabaseConnection,
    org: i64,
    sp: &Shipped,
    now: DateTime<Utc>,
    chain: bool,
) -> Result<bool, DatasetError> {
    let Some(every) = sp.doc.schedule.as_deref().and_then(duration_ms) else {
        return Ok(false);
    };
    if sp.doc.large && datasets::quota_override(db, org).await?.is_none() {
        return Ok(false);
    }
    let Some((at, state)) = super::observe::last_run(db, org, &sp.id()).await? else {
        return Ok(true);
    };
    if state == "running" && (now - at).num_seconds() <= super::observe::LOST_AFTER_SECS {
        return Ok(false);
    }
    if (now - at).num_milliseconds() >= every as i64 {
        return Ok(true);
    }
    // A failed run waits for its schedule (D1084).
    if !chain || matches!(state.as_str(), "failed" | "lost") {
        return Ok(false);
    }
    Ok(chains(db, org, &sp.id(), &sp.doc).await?)
}

/// Whether a pipeline catching up runs again without waiting for its
/// schedule: its source holds something never read and no host it reads
/// pauses (D1084). Both kinds of pipelines.
async fn chains(
    db: &DatabaseConnection,
    org: i64,
    pipeline: &str,
    doc: &Document,
) -> Result<bool, sea_orm::DbErr> {
    if !super::observe::catching_up(db, org, pipeline, doc).await? {
        return Ok(false);
    }
    for host in &doc.hosts {
        if super::pace::pause_of(host).await.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One pass of the scheduler (D946): every scheduled pipeline of every pack
/// an org installed, when its last run is older than its schedule. It waits
/// while a pipeline upstream is due itself or failed its last run: that one
/// runs first, and a failure never feeds the steps after it.
///
/// The runs go on in `runs` once the pass is over: a long one does not hold the next pass,
/// which starts what became due since.
pub async fn sweep(
    ctx: &AppContext,
    runs: &mut Runs,
    now: DateTime<Utc>,
) -> Result<(), DatasetError> {
    let store = datasets::store_of(&ctx.config)?;
    while let Some(done) = runs.tasks.try_join_next_with_id() {
        let id = match done {
            Ok((id, ())) => id,
            Err(e) => {
                tracing::error!(error = %e, "pipeline scheduled run");
                e.id()
            }
        };
        runs.going.remove(&id);
    }
    for sp in shipped() {
        if sp.doc.schedule.is_none() {
            continue;
        }
        let orgs: Vec<i64> = ctx
            .db
            .query_all_raw(stmt(
                "SELECT org_id FROM packs WHERE key = $1 ORDER BY org_id",
                vec![sp.pack.clone().into()],
            ))
            .await?
            .iter()
            .filter_map(|r| r.try_get("", "org_id").ok())
            .collect();
        'org: for org in orgs {
            if runs
                .going
                .values()
                .any(|(o, id)| *o == org && *id == sp.id())
            {
                continue;
            }
            if !due(&ctx.db, org, sp, now, true).await? {
                continue;
            }
            // A run asked by a member (no schedule) that failed blocks nothing.
            for up in upstream(sp)
                .into_iter()
                .filter(|u| u.doc.schedule.is_some())
            {
                let failed = super::observe::last_run(&ctx.db, org, &up.id())
                    .await?
                    .is_some_and(|(_, state)| {
                        matches!(state.as_str(), "failed" | "throttled" | "lost")
                    });
                if failed || due(&ctx.db, org, up, now, false).await? {
                    continue 'org;
                }
            }
            let (ctx, store, turns) = (ctx.clone(), store.clone(), runs.turns.clone());
            let task = runs.tasks.spawn(async move {
                // Each org's cap and each pipeline's admit the run too (D1086).
                let _turn = turns.acquire_owned().await;
                scheduled(&ctx, &store, org, sp, now).await;
            });
            runs.going.insert(task.id(), (org, sp.id()));
        }
    }
    Ok(())
}

async fn scheduled(ctx: &AppContext, store: &S3Store, org: i64, sp: &Shipped, now: DateTime<Utc>) {
    // The run waited for its turn: another server may have done it since.
    match due(&ctx.db, org, sp, now, true).await {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            tracing::warn!(org, pipeline = %sp.id(), code = e.code(), "pipeline due check");
            return;
        }
    }
    let out = run_with(
        Some(ctx),
        &ctx.db,
        store,
        org,
        sp,
        &HttpTransport,
        now,
        None,
        Duration::ZERO,
    )
    .await;
    if let Err(e) = out {
        tracing::warn!(org, pipeline = %sp.id(), error = %e, "pipeline scheduled run");
    }
}

/// The scheduled runs under way on this server.
pub struct Runs {
    pub tasks: tokio::task::JoinSet<()>,
    going: std::collections::HashMap<tokio::task::Id, (i64, String)>,
    turns: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Default for Runs {
    fn default() -> Self {
        Self {
            tasks: Default::default(),
            going: Default::default(),
            turns: std::sync::Arc::new(tokio::sync::Semaphore::new(SWEEP_RUNS)),
        }
    }
}

/// Scheduled runs at once on this server, every org together.
const SWEEP_RUNS: usize = 16;

/// The scheduler, once a minute.
pub fn spawn(ctx: &AppContext) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut runs = Runs::default();
        for pass in (0..60u32).cycle() {
            tick.tick().await;
            if let Err(e) = sweep(&ctx, &mut runs, Utc::now()).await {
                tracing::warn!(code = e.code(), "pipeline scheduler pass stopped");
            }
            // The run journals keep their retention, checked once an hour.
            if pass == 0 {
                if let Err(e) = super::observe::purge(&ctx.db).await {
                    tracing::warn!(error = %e, "pipeline run journal purge");
                }
                if let Err(e) = crate::services::flow_runs::purge(&ctx.db).await {
                    tracing::warn!(error = %e, "exposed flow run purge");
                }
            }
        }
    });
}

/// A pipeline of a pack the org installed, by `<pack>/<key>` (D1076).
pub async fn installed(
    db: &DatabaseConnection,
    org: i64,
    pack: &str,
    key: &str,
) -> Result<Option<&'static Shipped>, sea_orm::DbErr> {
    let Some(sp) = shipped()
        .iter()
        .find(|s| s.pack == pack && s.doc.key == key)
    else {
        return Ok(None);
    };
    let has = db
        .query_one_raw(stmt(
            "SELECT 1 AS one FROM packs WHERE org_id = $1 AND key = $2",
            vec![org.into(), pack.into()],
        ))
        .await?
        .is_some();
    Ok(has.then_some(sp))
}

/// The progress of a pack pipeline for the org (D1076): its next run and
/// the pipeline upstream that holds it back follow the scheduler's rules.
pub async fn progress_of(
    db: &DatabaseConnection,
    org: i64,
    sp: &Shipped,
    full: bool,
    now: DateTime<Utc>,
) -> Result<pnex_core::pipelines::PipelineProgress, DatasetError> {
    let schedule = pack_schedule(db, org, sp, now).await?;
    Ok(super::observe::read(db, org, &sp.id(), &sp.doc, schedule, full, now).await?)
}

/// The next run of a pack pipeline for the org and the pipeline upstream
/// that holds it back, by the scheduler's rules.
pub async fn pack_schedule(
    db: &DatabaseConnection,
    org: i64,
    sp: &Shipped,
    now: DateTime<Utc>,
) -> Result<super::observe::Schedule, DatasetError> {
    let next_run_at = match sp.doc.schedule.as_deref().and_then(duration_ms) {
        None => None,
        Some(_) if due(db, org, sp, now, true).await? => Some(now),
        Some(every) => super::observe::last_run(db, org, &sp.id())
            .await?
            .map(|(at, _)| at + chrono::Duration::milliseconds(every as i64)),
    };
    let mut held_by = None;
    for up in upstream(sp)
        .into_iter()
        .filter(|u| u.doc.schedule.is_some())
    {
        let failed = super::observe::last_run(db, org, &up.id())
            .await?
            .is_some_and(|(_, state)| matches!(state.as_str(), "failed" | "throttled" | "lost"));
        if failed || due(db, org, up, now, false).await? {
            held_by = Some(up.id());
            break;
        }
    }
    Ok(super::observe::Schedule {
        next_run_at,
        every_ms: sp.doc.schedule.as_deref().and_then(duration_ms),
        upstream: held_by,
    })
}

/// The pipelines of the packs the org installed.
pub async fn installed_all(
    db: &DatabaseConnection,
    org: i64,
) -> Result<Vec<&'static Shipped>, sea_orm::DbErr> {
    let packs: Vec<String> = db
        .query_all_raw(stmt(
            "SELECT key FROM packs WHERE org_id = $1",
            vec![org.into()],
        ))
        .await?
        .iter()
        .map(|r| r.try_get::<String>("", "key"))
        .collect::<Result<_, _>>()?;
    Ok(shipped()
        .iter()
        .filter(|s| packs.contains(&s.pack))
        .collect())
}
