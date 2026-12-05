//! The pipeline list (pipelines.md §6.3): the org's pipelines and those of
//! the packs it installed, with their state, their last runs and their
//! position, read in a few set queries rather than one read per pipeline.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use pnex_core::pipeline::doc::{Document, Step};
use pnex_core::pipelines::{
    BoardPosition, HostPause, PipelineBoardRow, PipelineOrigin, PipelineReason, PipelineRunEnd,
    PipelineState, PositionKind, StateCount,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde_json::Value;
use uuid::Uuid;

use super::observe::{end_of, iso, state_of, LOST_AFTER_SECS};
use crate::services::datasets::DatasetError;

/// Runs a row shows the end of.
pub const TICKS: i64 = 20;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// Which rows of the list to read.
pub struct BoardQuery<'a> {
    pub state: Option<PipelineState>,
    /// Part of a name, a ref or a Table written, case ignored.
    pub q: Option<&'a str>,
    pub origin: Option<PipelineOrigin>,
    /// Refs of the pipelines, org ids or `<pack>/<key>`, that carry the
    /// labels asked (D218): the others leave the list.
    pub only: Option<Vec<String>>,
    pub limit: i64,
    pub offset: i64,
}

/// One page: the rows matching everything, the count of each state among
/// the rows matching `q` and `origin`, and the host pauses now.
pub struct BoardPage {
    pub count: i64,
    pub rows: Vec<PipelineBoardRow>,
    pub counts: Vec<StateCount>,
    pub pauses: Vec<HostPause>,
}

struct Entry {
    key: String,
    name: String,
    origin: PipelineOrigin,
    pack: Option<String>,
    doc: Option<Document>,
    next_run_at: Option<DateTime<Utc>>,
    upstream: Option<String>,
}

#[derive(Default)]
struct Runs {
    /// Oldest first.
    ticks: Vec<PipelineRunEnd>,
    last: Option<(String, Option<PipelineReason>, DateTime<Utc>, i64)>,
}

pub async fn board(
    db: &DatabaseConnection,
    org: i64,
    q: &BoardQuery<'_>,
    now: DateTime<Utc>,
) -> Result<BoardPage, DatasetError> {
    let mut entries = Vec::new();
    // shortcut: every org document is parsed per read (as the pipeline list already does); keep its hosts, connectors and writes on the version if lists of thousands get slow.
    // With `only`, only those documents are read.
    let own_ids: Option<Vec<Uuid>> = q
        .only
        .as_ref()
        .map(|ids| ids.iter().filter_map(|i| i.parse().ok()).collect());
    for p in crate::services::pipelines::all(db, org, own_ids.as_deref()).await? {
        entries.push(Entry {
            key: p.id.clone(),
            name: p.name,
            origin: PipelineOrigin::Org,
            pack: None,
            doc: serde_saphyr::from_str(&p.document).ok(),
            next_run_at: p
                .next_run_at
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&Utc)),
            upstream: None,
        });
    }
    for sp in super::store::installed_all(db, org)
        .await?
        .into_iter()
        .filter(|sp| q.only.as_ref().is_none_or(|ids| ids.contains(&sp.id())))
    {
        let schedule = super::store::pack_schedule(db, org, sp, now).await?;
        entries.push(Entry {
            key: sp.id(),
            name: sp.name(),
            origin: PipelineOrigin::Pack,
            pack: Some(sp.pack.clone()),
            doc: Some(sp.doc.clone()),
            next_run_at: schedule.next_run_at,
            upstream: schedule.upstream,
        });
    }
    let keys: Vec<String> = entries.iter().map(|e| e.key.clone()).collect();

    let runs = runs_of(db, org, &keys, now).await?;
    let items = items_of(db, org, &keys).await?;
    let cursors = cursors_of(db, org, &keys).await?;
    let inboxes = inboxes_of(db, org, &entries, &cursors).await?;

    let hosts: BTreeSet<&str> = entries
        .iter()
        .filter_map(|e| e.doc.as_ref())
        .flat_map(|d| d.hosts.iter().map(String::as_str))
        .collect();
    let mut pauses = Vec::new();
    for host in hosts {
        if let Some((pushes, until)) = super::pace::pause_of(host).await {
            pauses.push(HostPause {
                host: host.to_string(),
                pushes: i64::from(pushes),
                until: iso(until),
            });
        }
    }

    let needle = q.q.map(str::to_lowercase).filter(|n| !n.is_empty());
    let mut rows = Vec::new();
    for e in entries {
        if q.origin.is_some_and(|o| o != e.origin) {
            continue;
        }
        if q.only.as_ref().is_some_and(|ids| !ids.contains(&e.key)) {
            continue;
        }
        let writes: Vec<String> = e
            .doc
            .as_ref()
            .map(|d| d.table_writes().iter().map(|s| s.to_string()).collect())
            .unwrap_or_default();
        if let Some(n) = &needle {
            let hit = e.name.to_lowercase().contains(n)
                || e.key.to_lowercase().contains(n)
                || writes.iter().any(|w| w.to_lowercase().contains(n));
            if !hit {
                continue;
            }
        }
        let r = runs.get(&e.key);
        // As `…/progress`: items count only while the document tracks its enumeration.
        let tracked = e.doc.as_ref().and_then(|d| match d.steps.first() {
            Some(Step::Enumerate(x)) if x.track => Some(x.progress_axis().is_some()),
            _ => None,
        });
        let it = items.get(&e.key).filter(|_| tracked.is_some());
        let mut position = it.map(|i| BoardPosition {
            kind: PositionKind::Items,
            done: Some(i.done),
            total: Some(i.total),
            complete_through: i.through.clone().filter(|_| tracked == Some(true)),
            value: None,
            unread: None,
        });
        let mut left = it.is_some_and(|i| i.left > 0);
        for c in e
            .doc
            .iter()
            .flat_map(|d| d.steps.iter())
            .filter_map(|s| match s {
                Step::Connector(c) => Some(c),
                _ => None,
            })
        {
            let kept = cursors.get(&(e.key.clone(), c.as_.clone()));
            match inboxes.get(&(e.key.clone(), c.as_.clone())) {
                Some(unread) => {
                    left |= *unread > 0;
                    position.get_or_insert(BoardPosition {
                        kind: PositionKind::Inbox,
                        done: None,
                        total: None,
                        complete_through: None,
                        value: None,
                        unread: Some(*unread),
                    });
                }
                None if c.cursor.is_some() => {
                    left |= kept.is_some_and(|(_, capped)| *capped);
                    position.get_or_insert(BoardPosition {
                        kind: PositionKind::Cursor,
                        done: None,
                        total: None,
                        complete_through: None,
                        value: kept.and_then(|(v, _)| v.clone()),
                        unread: None,
                    });
                }
                None => {}
            }
        }
        let pause = e
            .doc
            .as_ref()
            .and_then(|d| pauses.iter().find(|p| d.hosts.iter().any(|h| h == &p.host)));
        let (state, reason) = state_of(
            r.and_then(|r| r.last.as_ref())
                .map(|(s, why, ..)| (s.as_str(), why.clone())),
            pause,
            e.upstream.as_deref(),
            left,
            e.next_run_at,
            now,
        );
        rows.push(PipelineBoardRow {
            pipeline_ref: e.key,
            name: e.name,
            origin: e.origin,
            pack: e.pack,
            state,
            reason,
            ticks: r.map(|r| r.ticks.clone()).unwrap_or_default(),
            last_run_at: r
                .and_then(|r| r.last.as_ref())
                .map(|(_, _, at, _)| iso(*at)),
            last_rows: r.and_then(|r| r.last.as_ref()).map(|(.., rows)| *rows),
            position,
            next_run_at: e.next_run_at.map(iso),
            writes,
        });
    }
    let mut by_state: Vec<StateCount> = Vec::new();
    for row in &rows {
        match by_state.iter_mut().find(|c| c.state == row.state) {
            Some(c) => c.count += 1,
            None => by_state.push(StateCount {
                state: row.state,
                count: 1,
            }),
        }
    }
    rows.retain(|r| q.state.is_none_or(|s| s == r.state));
    rows.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.pipeline_ref.cmp(&b.pipeline_ref))
    });
    let count = rows.len() as i64;
    let rows = rows
        .into_iter()
        .skip(q.offset.max(0) as usize)
        .take(q.limit.max(0) as usize)
        .collect();
    Ok(BoardPage {
        count,
        rows,
        counts: by_state,
        pauses,
    })
}

/// The ends of the last runs of each pipeline, and its last run.
async fn runs_of(
    db: &DatabaseConnection,
    org: i64,
    keys: &[String],
    now: DateTime<Utc>,
) -> Result<HashMap<String, Runs>, sea_orm::DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT pipeline, state, started_at, heartbeat_at, code, args, rows FROM ( \
               SELECT pipeline, state, started_at, heartbeat_at, code, args, rows, row_number() \
                 OVER (PARTITION BY pipeline ORDER BY started_at DESC) AS rn \
               FROM pipeline_runs WHERE org_id = $1 AND pipeline = ANY($2)) r \
             WHERE rn <= $3 ORDER BY pipeline, started_at",
            vec![org.into(), keys.to_vec().into(), TICKS.into()],
        ))
        .await?;
    let mut out: HashMap<String, Runs> = HashMap::new();
    for r in rows {
        let mut state: String = r.try_get("", "state")?;
        let beat: DateTime<Utc> = r.try_get("", "heartbeat_at")?;
        if state == "running" && (now - beat).num_seconds() > LOST_AFTER_SECS {
            state = "lost".into();
        }
        let why = r
            .try_get::<Option<String>>("", "code")?
            .map(|code| PipelineReason {
                code,
                args: r
                    .try_get::<Option<Value>>("", "args")
                    .ok()
                    .flatten()
                    .unwrap_or(Value::Null),
            });
        let e = out.entry(r.try_get("", "pipeline")?).or_default();
        e.ticks.push(end_of(&state));
        // Rows come oldest first: the last one read is the last run.
        e.last = Some((
            state,
            why,
            r.try_get("", "started_at")?,
            r.try_get("", "rows")?,
        ));
    }
    Ok(out)
}

/// The tracked items of a pipeline over its active partitions.
struct Items {
    total: i64,
    /// Done or settled empty.
    done: i64,
    left: i64,
    /// As `…/progress`: set once every active partition has one.
    through: Option<String>,
}

async fn items_of(
    db: &DatabaseConnection,
    org: i64,
    keys: &[String],
) -> Result<HashMap<String, Items>, sea_orm::DbErr> {
    db.query_all_raw(stmt(
        "SELECT pipeline, \
           COALESCE(SUM(total) FILTER (WHERE retired_at IS NULL), 0)::bigint AS total, \
           COALESCE(SUM(done + empty) FILTER (WHERE retired_at IS NULL), 0)::bigint AS done, \
           COALESCE(SUM(pending + waiting + failed) FILTER (WHERE retired_at IS NULL), 0)::bigint AS left, \
           MIN(complete_through) FILTER (WHERE retired_at IS NULL) AS through, \
           bool_and(complete_through IS NOT NULL) FILTER (WHERE retired_at IS NULL) AS all_through \
         FROM pipeline_progress WHERE org_id = $1 AND pipeline = ANY($2) GROUP BY pipeline",
        vec![org.into(), keys.to_vec().into()],
    ))
    .await?
    .iter()
    .map(|r| {
        Ok((
            r.try_get("", "pipeline")?,
            Items {
                total: r.try_get("", "total")?,
                done: r.try_get("", "done")?,
                left: r.try_get("", "left")?,
                through: r
                    .try_get::<Option<String>>("", "through")?
                    .filter(|_| r.try_get::<Option<bool>>("", "all_through").ok().flatten() == Some(true)),
            },
        ))
    })
    .collect()
}

/// (value, capped) of each kept cursor, by (pipeline, step).
async fn cursors_of(
    db: &DatabaseConnection,
    org: i64,
    keys: &[String],
) -> Result<HashMap<(String, String), (Option<String>, bool)>, sea_orm::DbErr> {
    db.query_all_raw(stmt(
        "SELECT pipeline, step, value, capped FROM pipeline_cursors \
         WHERE org_id = $1 AND pipeline = ANY($2)",
        vec![org.into(), keys.to_vec().into()],
    ))
    .await?
    .iter()
    .map(|r| {
        Ok((
            (r.try_get("", "pipeline")?, r.try_get("", "step")?),
            (r.try_get("", "value")?, r.try_get("", "capped")?),
        ))
    })
    .collect()
}

/// Calls unread of each webhook inbox a pipeline reads, by (pipeline, step):
/// past the id its cursor keeps (D795).
async fn inboxes_of(
    db: &DatabaseConnection,
    org: i64,
    entries: &[Entry],
    cursors: &HashMap<(String, String), (Option<String>, bool)>,
) -> Result<HashMap<(String, String), i64>, sea_orm::DbErr> {
    let hooks: HashMap<String, Uuid> = db
        .query_all_raw(stmt(
            "SELECT id, name FROM connectors WHERE org_id = $1 AND kind = 'webhook'",
            vec![org.into()],
        ))
        .await?
        .iter()
        .map(|r| Ok((r.try_get("", "name")?, r.try_get("", "id")?)))
        .collect::<Result<_, sea_orm::DbErr>>()?;
    let (mut at, mut ids, mut lasts) = (Vec::new(), Vec::new(), Vec::new());
    for e in entries {
        for c in e
            .doc
            .iter()
            .flat_map(|d| d.steps.iter())
            .filter_map(|s| match s {
                Step::Connector(c) => Some(c),
                _ => None,
            })
        {
            let Some(id) = hooks.get(&c.name) else {
                continue;
            };
            let key = (e.key.clone(), c.as_.clone());
            let last: i64 = cursors
                .get(&key)
                .and_then(|(v, _)| v.as_deref())
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            at.push(key);
            ids.push(*id);
            lasts.push(last);
        }
    }
    if at.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = db
        .query_all_raw(stmt(
            "SELECT u.i, (SELECT count(*) FROM connector_inbox b \
               WHERE b.org_id = $1 AND b.connector_id = u.c AND b.id > u.l) AS unread \
             FROM unnest($2::uuid[], $3::bigint[]) WITH ORDINALITY AS u(c, l, i)",
            vec![org.into(), ids.into(), lasts.into()],
        ))
        .await?;
    let mut out = HashMap::new();
    for r in rows {
        let i: i64 = r.try_get("", "i")?;
        out.insert(
            at[(i - 1) as usize].clone(),
            r.try_get::<i64>("", "unread")?,
        );
    }
    Ok(out)
}
