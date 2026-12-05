//! Lineage of a data object (pipelines.md §3.16, D1089): its neighbors one
//! level each way, read from the edges kept at save for org pipelines, the
//! shipped documents of installed packs, the graphs of deployed flows and
//! the lineage of transactions (D574, D1085). Never the graph of the org.

use std::collections::{BTreeMap, HashMap, HashSet};

use pnex_core::pipeline::doc::{DocEdges, Document};
use pnex_core::pipelines::{
    LineageDirection as Dir, LineageEdge as Edge, LineageGroup, LineageKind as Kind, LineageNode,
    ObjectLineage,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, Statement};
use uuid::Uuid;

use super::pipeline_engine::store::{self, Shipped};

/// Neighbors a group shows before `…/neighbors`.
pub const GROUP_FIRST: usize = 20;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// Keeps the edges of an org pipeline's current version: called in the
/// transaction that writes its document.
pub async fn index(db: &impl ConnectionTrait, id: Uuid) -> Result<(), DbErr> {
    let Some(r) = db
        .query_one_raw(stmt(
            "SELECT document, version FROM pipelines WHERE id = $1",
            vec![id.into()],
        ))
        .await?
    else {
        return Ok(());
    };
    let document: String = r.try_get("", "document")?;
    let version: i32 = r.try_get("", "version")?;
    // A document that no longer parses has no edges: it cannot run either.
    let e = serde_saphyr::from_str::<Document>(&document)
        .map(|d| d.edges())
        .unwrap_or_default();
    db.execute_raw(stmt(
        "UPDATE pipelines SET lineage_version = $2, lineage_table_reads = $3, \
           lineage_table_writes = $4, lineage_hosts = $5, lineage_connectors = $6, \
           lineage_type_reads = $7, lineage_type_writes = $8 WHERE id = $1",
        vec![
            id.into(),
            version.into(),
            e.table_reads.into(),
            e.table_writes.into(),
            e.hosts.into(),
            e.connectors.into(),
            e.type_reads.into(),
            e.type_writes.into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Indexes every org pipeline whose kept edges are not those of its
/// version: at boot, for pipelines written before the index or by a path
/// that missed it.
pub async fn sweep(db: &DatabaseConnection) -> Result<usize, DbErr> {
    let ids: Vec<Uuid> = db
        .query_all_raw(stmt(
            "SELECT id FROM pipelines WHERE lineage_version IS DISTINCT FROM version",
            vec![],
        ))
        .await?
        .iter()
        .map(|r| r.try_get("", "id"))
        .collect::<Result<_, _>>()?;
    for id in &ids {
        index(db, *id).await?;
    }
    Ok(ids.len())
}

/// What the caller may read, sort by sort (R2, D1089).
pub struct Rights {
    pub pipelines: bool,
    pub tables: bool,
    pub types: bool,
    pub flows: bool,
    pub connectors: bool,
    /// Tables under a marking the caller is not cleared for.
    pub hidden_tables: HashSet<String>,
}

impl Rights {
    fn reads(&self, kind: Kind, node: &str) -> bool {
        match kind {
            Kind::Pipeline => self.pipelines,
            Kind::Table => self.tables && !self.hidden_tables.contains(id_of(node)),
            Kind::Type => self.types,
            Kind::Flow => self.flows,
            Kind::Source if node.starts_with("source:connector:") => self.connectors,
            // A host is read in a pipeline's document.
            Kind::Source => self.pipelines,
        }
    }
}

/// The id part of a node: after `<kind>:`, or after `source:<sort>:`.
fn id_of(node: &str) -> &str {
    let rest = node.split_once(':').map_or("", |(_, r)| r);
    match node.starts_with("source:") {
        true => rest.split_once(':').map_or("", |(_, r)| r),
        false => rest,
    }
}

/// The sort of a node id, when it is well formed.
pub fn kind_of(node: &str) -> Option<Kind> {
    let (head, rest) = node.split_once(':')?;
    if rest.is_empty() {
        return None;
    }
    match head {
        "pipeline" => Some(Kind::Pipeline),
        "table" => rest.parse::<Uuid>().ok().map(|_| Kind::Table),
        "type" => Some(Kind::Type),
        "flow" => rest.parse::<i64>().ok().map(|_| Kind::Flow),
        "source" => match rest.split_once(':') {
            Some(("host", h)) if !h.is_empty() => Some(Kind::Source),
            Some(("connector", c)) if c.parse::<Uuid>().is_ok() => Some(Kind::Source),
            _ => None,
        },
        _ => None,
    }
}

/// A neighbor before it is named: where it is and how it links.
type Found = BTreeMap<(Dir, Kind), BTreeMap<String, Edge>>;

fn add(found: &mut Found, dir: Dir, kind: Kind, node: String, edge: Edge) {
    let slot = found.entry((dir, kind)).or_default();
    // A data edge wins over a trigger between the same two objects.
    let e = slot.entry(node).or_insert(edge);
    if edge == Edge::Data {
        *e = Edge::Data;
    }
}

/// A trigger or ask node of a deployed flow: its flow, its sort, its config.
struct FlowNode {
    flow: i64,
    kind: String,
    config: serde_json::Value,
}

async fn flow_nodes(
    db: &DatabaseConnection,
    org: i64,
    flow: Option<i64>,
) -> Result<Vec<FlowNode>, DbErr> {
    db.query_all_raw(stmt(
        "SELECT f.id, n->>'kind' AS kind, coalesce(n->'config', '{}'::jsonb) AS config \
         FROM flows f JOIN flow_versions v ON v.id = f.deployed_version_id, \
           jsonb_array_elements(coalesce(v.graph->'nodes', '[]'::jsonb)) n \
         WHERE f.org_id = $1 AND ($2::bigint IS NULL OR f.id = $2) \
           AND n->>'kind' IN ('dataset_trigger', 'ontology_trigger', 'pipeline_trigger', 'pipeline_ask')",
        vec![org.into(), flow.into()],
    ))
    .await?
    .iter()
    .map(|r| {
        Ok(FlowNode {
            flow: r.try_get("", "id")?,
            kind: r.try_get("", "kind")?,
            config: r.try_get("", "config")?,
        })
    })
    .collect()
}

fn config_str<'a>(c: &'a serde_json::Value, field: &str) -> &'a str {
    c.get(field).and_then(|v| v.as_str()).unwrap_or_default()
}

/// Org pipelines whose kept `column` holds `value`, as nodes.
async fn org_pipelines_with(
    db: &DatabaseConnection,
    org: i64,
    column: &str,
    value: &str,
) -> Result<Vec<String>, DbErr> {
    let sql = format!("SELECT id FROM pipelines WHERE org_id = $1 AND $2 = ANY({column})");
    db.query_all_raw(stmt(&sql, vec![org.into(), value.into()]))
        .await?
        .iter()
        .map(|r| Ok(format!("pipeline:{}", r.try_get::<Uuid>("", "id")?)))
        .collect()
}

/// Installed pack pipelines whose edges match.
fn pack_pipelines_with<'a>(
    packs: &'a [&'static Shipped],
    hit: impl Fn(&DocEdges) -> bool + 'a,
) -> impl Iterator<Item = String> + 'a {
    packs
        .iter()
        .filter(move |sp| hit(&sp.doc.edges()))
        .map(|sp| format!("pipeline:{}", sp.id()))
}

/// Tables of the org by name, as nodes; a name with no Table yet is left out.
async fn tables_named(
    db: &DatabaseConnection,
    org: i64,
    names: &[String],
) -> Result<Vec<String>, DbErr> {
    db.query_all_raw(stmt(
        "SELECT id FROM datasets WHERE org_id = $1 AND name = ANY($2)",
        vec![org.into(), names.to_vec().into()],
    ))
    .await?
    .iter()
    .map(|r| Ok(format!("table:{}", r.try_get::<Uuid>("", "id")?)))
    .collect()
}

/// The edges of a pipeline: an org pipeline's kept ones, a pack one's shipped ones.
async fn pipeline_edges(
    db: &DatabaseConnection,
    org: i64,
    pipeline_ref: &str,
) -> Result<Option<DocEdges>, DbErr> {
    if let Some((pack, key)) = pipeline_ref.split_once('/') {
        return Ok(store::installed(db, org, pack, key)
            .await?
            .map(|sp| sp.doc.edges()));
    }
    let Ok(id) = pipeline_ref.parse::<Uuid>() else {
        return Ok(None);
    };
    let Some(r) = db
        .query_one_raw(stmt(
            "SELECT lineage_table_reads, lineage_table_writes, lineage_hosts, lineage_connectors, \
               lineage_type_reads, lineage_type_writes FROM pipelines WHERE org_id = $1 AND id = $2",
            vec![org.into(), id.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    let col = |c: &str| r.try_get::<Vec<String>>("", c);
    Ok(Some(DocEdges {
        table_reads: col("lineage_table_reads")?,
        table_writes: col("lineage_table_writes")?,
        hosts: col("lineage_hosts")?,
        connectors: col("lineage_connectors")?,
        type_reads: col("lineage_type_reads")?,
        type_writes: col("lineage_type_writes")?,
    }))
}

/// Every neighbor of `node`, before rights: `None` when the object does not
/// exist in the org.
async fn neighbors(db: &DatabaseConnection, org: i64, node: &str) -> Result<Option<Found>, DbErr> {
    let Some(kind) = kind_of(node) else {
        return Ok(None);
    };
    let id = id_of(node);
    let packs = store::installed_all(db, org).await?;
    let mut f = Found::new();
    match kind {
        Kind::Pipeline => {
            let Some(e) = pipeline_edges(db, org, id).await? else {
                return Ok(None);
            };
            for h in &e.hosts {
                add(
                    &mut f,
                    Dir::Upstream,
                    Kind::Source,
                    format!("source:host:{h}"),
                    Edge::Data,
                );
            }
            for r in db
                .query_all_raw(stmt(
                    "SELECT id FROM connectors WHERE org_id = $1 AND name = ANY($2)",
                    vec![org.into(), e.connectors.clone().into()],
                ))
                .await?
            {
                let c: Uuid = r.try_get("", "id")?;
                add(
                    &mut f,
                    Dir::Upstream,
                    Kind::Source,
                    format!("source:connector:{c}"),
                    Edge::Data,
                );
            }
            for t in tables_named(db, org, &e.table_reads).await? {
                add(&mut f, Dir::Upstream, Kind::Table, t, Edge::Data);
            }
            for t in tables_named(db, org, &e.table_writes).await? {
                add(&mut f, Dir::Downstream, Kind::Table, t, Edge::Data);
            }
            for t in &e.type_reads {
                add(
                    &mut f,
                    Dir::Upstream,
                    Kind::Type,
                    format!("type:{t}"),
                    Edge::Data,
                );
            }
            for t in &e.type_writes {
                add(
                    &mut f,
                    Dir::Downstream,
                    Kind::Type,
                    format!("type:{t}"),
                    Edge::Data,
                );
            }
            for n in flow_nodes(db, org, None).await? {
                if config_str(&n.config, "pipeline") != id {
                    continue;
                }
                let dir = match n.kind.as_str() {
                    "pipeline_trigger" => Dir::Downstream,
                    "pipeline_ask" => Dir::Upstream,
                    _ => continue,
                };
                add(
                    &mut f,
                    dir,
                    Kind::Flow,
                    format!("flow:{}", n.flow),
                    Edge::Trigger,
                );
            }
        }
        Kind::Table => {
            let Some(r) = db
                .query_one_raw(stmt(
                    "SELECT name FROM datasets WHERE org_id = $1 AND id = $2",
                    vec![org.into(), id.parse::<Uuid>().ok().into()],
                ))
                .await?
            else {
                return Ok(None);
            };
            let name: String = r.try_get("", "name")?;
            for p in org_pipelines_with(db, org, "lineage_table_writes", &name).await? {
                add(&mut f, Dir::Upstream, Kind::Pipeline, p, Edge::Data);
            }
            for p in pack_pipelines_with(&packs, |e| e.table_writes.contains(&name)) {
                add(&mut f, Dir::Upstream, Kind::Pipeline, p, Edge::Data);
            }
            for p in org_pipelines_with(db, org, "lineage_table_reads", &name).await? {
                add(&mut f, Dir::Downstream, Kind::Pipeline, p, Edge::Data);
            }
            for p in pack_pipelines_with(&packs, |e| e.table_reads.contains(&name)) {
                add(&mut f, Dir::Downstream, Kind::Pipeline, p, Edge::Data);
            }
            // What happened (D574, D1085), beside what the documents say now.
            for r in db
                .query_all_raw(stmt(
                    "SELECT DISTINCT pipeline_ref FROM dataset_transactions \
                     WHERE dataset_id = $1 AND pipeline_ref IS NOT NULL",
                    vec![id.parse::<Uuid>().ok().into()],
                ))
                .await?
            {
                let p: String = r.try_get("", "pipeline_ref")?;
                add(
                    &mut f,
                    Dir::Upstream,
                    Kind::Pipeline,
                    format!("pipeline:{p}"),
                    Edge::Data,
                );
            }
            for (dir, sql) in [
                (
                    Dir::Upstream,
                    "SELECT DISTINCT it.dataset_id AS d FROM dataset_transactions t \
                       JOIN dataset_transaction_inputs i ON i.transaction_id = t.id \
                       JOIN dataset_transactions it ON it.id = i.input_transaction_id \
                     WHERE t.dataset_id = $1 AND it.dataset_id <> $1",
                ),
                (
                    Dir::Downstream,
                    "SELECT DISTINCT t.dataset_id AS d FROM dataset_transactions it \
                       JOIN dataset_transaction_inputs i ON i.input_transaction_id = it.id \
                       JOIN dataset_transactions t ON t.id = i.transaction_id \
                     WHERE it.dataset_id = $1 AND t.dataset_id <> $1",
                ),
            ] {
                for r in db
                    .query_all_raw(stmt(sql, vec![id.parse::<Uuid>().ok().into()]))
                    .await?
                {
                    let d: Uuid = r.try_get("", "d")?;
                    add(&mut f, dir, Kind::Table, format!("table:{d}"), Edge::Data);
                }
            }
            for n in flow_nodes(db, org, None).await? {
                if n.kind == "dataset_trigger" && config_str(&n.config, "dataset") == name {
                    add(
                        &mut f,
                        Dir::Downstream,
                        Kind::Flow,
                        format!("flow:{}", n.flow),
                        Edge::Trigger,
                    );
                }
            }
        }
        Kind::Type => {
            let exists = db
                .query_one_raw(stmt(
                    "SELECT 1 AS one FROM object_types WHERE org_id = $1 AND key = $2",
                    vec![org.into(), id.into()],
                ))
                .await?
                .is_some();
            if !exists {
                return Ok(None);
            }
            for p in org_pipelines_with(db, org, "lineage_type_writes", id).await? {
                add(&mut f, Dir::Upstream, Kind::Pipeline, p, Edge::Data);
            }
            for p in pack_pipelines_with(&packs, |e| e.type_writes.iter().any(|t| t == id)) {
                add(&mut f, Dir::Upstream, Kind::Pipeline, p, Edge::Data);
            }
            for p in org_pipelines_with(db, org, "lineage_type_reads", id).await? {
                add(&mut f, Dir::Downstream, Kind::Pipeline, p, Edge::Data);
            }
            for p in pack_pipelines_with(&packs, |e| e.type_reads.iter().any(|t| t == id)) {
                add(&mut f, Dir::Downstream, Kind::Pipeline, p, Edge::Data);
            }
            for n in flow_nodes(db, org, None).await? {
                if n.kind == "ontology_trigger" && config_str(&n.config, "object_type") == id {
                    add(
                        &mut f,
                        Dir::Downstream,
                        Kind::Flow,
                        format!("flow:{}", n.flow),
                        Edge::Trigger,
                    );
                }
            }
        }
        Kind::Flow => {
            let flow: i64 = id.parse().unwrap_or_default();
            let deployed = db
                .query_one_raw(stmt(
                    "SELECT 1 AS one FROM flows WHERE org_id = $1 AND id = $2 \
                       AND deployed_version_id IS NOT NULL",
                    vec![org.into(), flow.into()],
                ))
                .await?
                .is_some();
            if !deployed {
                return Ok(None);
            }
            for n in flow_nodes(db, org, Some(flow)).await? {
                match n.kind.as_str() {
                    "dataset_trigger" => {
                        let name = config_str(&n.config, "dataset").to_string();
                        for t in tables_named(db, org, &[name]).await? {
                            add(&mut f, Dir::Upstream, Kind::Table, t, Edge::Trigger);
                        }
                    }
                    "ontology_trigger" => {
                        let t = config_str(&n.config, "object_type");
                        if !t.is_empty() {
                            add(
                                &mut f,
                                Dir::Upstream,
                                Kind::Type,
                                format!("type:{t}"),
                                Edge::Trigger,
                            );
                        }
                    }
                    "pipeline_trigger" | "pipeline_ask" => {
                        let p = config_str(&n.config, "pipeline");
                        if p.is_empty() {
                            continue;
                        }
                        let dir = match n.kind.as_str() {
                            "pipeline_trigger" => Dir::Upstream,
                            _ => Dir::Downstream,
                        };
                        add(
                            &mut f,
                            dir,
                            Kind::Pipeline,
                            format!("pipeline:{p}"),
                            Edge::Trigger,
                        );
                    }
                    _ => {}
                }
            }
        }
        Kind::Source => {
            let by_host = node.strip_prefix("source:host:");
            let connector = match by_host {
                Some(_) => None,
                None => {
                    let Some(r) = db
                        .query_one_raw(stmt(
                            "SELECT name FROM connectors WHERE org_id = $1 AND id = $2",
                            vec![org.into(), id.parse::<Uuid>().ok().into()],
                        ))
                        .await?
                    else {
                        return Ok(None);
                    };
                    Some(r.try_get::<String>("", "name")?)
                }
            };
            let (column, value) = match (&by_host, &connector) {
                (Some(h), _) => ("lineage_hosts", h.to_string()),
                (None, Some(c)) => ("lineage_connectors", c.clone()),
                _ => return Ok(None),
            };
            for p in org_pipelines_with(db, org, column, &value).await? {
                add(&mut f, Dir::Downstream, Kind::Pipeline, p, Edge::Data);
            }
            let packed: Vec<String> = pack_pipelines_with(&packs, |e| match &by_host {
                Some(_) => e.hosts.contains(&value),
                None => e.connectors.contains(&value),
            })
            .collect();
            for p in packed {
                add(&mut f, Dir::Downstream, Kind::Pipeline, p, Edge::Data);
            }
            // A host no pipeline reads is no source of the org.
            if by_host.is_some() && f.is_empty() {
                return Ok(None);
            }
        }
    }
    Ok(Some(f))
}

/// Names and states of nodes of one sort; a node gone since is left out.
async fn described(
    db: &DatabaseConnection,
    org: i64,
    kind: Kind,
    nodes: &[(String, Option<Edge>)],
) -> Result<Vec<LineageNode>, super::datasets::DatasetError> {
    let ids: Vec<String> = nodes.iter().map(|(n, _)| id_of(n).to_string()).collect();
    let blank = |node: &str, name: String, edge: Option<Edge>| LineageNode {
        node: node.to_string(),
        kind,
        name,
        edge,
        pipeline_state: None,
        late: None,
        stopped: None,
    };
    let mut out = Vec::new();
    match kind {
        Kind::Pipeline => {
            let q = super::pipeline_engine::board::BoardQuery {
                state: None,
                q: None,
                origin: None,
                only: Some(ids.clone()),
                limit: ids.len() as i64,
                offset: 0,
            };
            let page =
                super::pipeline_engine::board::board(db, org, &q, chrono::Utc::now()).await?;
            let rows: HashMap<String, _> = page
                .rows
                .into_iter()
                .map(|r| (r.pipeline_ref.clone(), r))
                .collect();
            for (node, edge) in nodes {
                if let Some(r) = rows.get(id_of(node)) {
                    let mut n = blank(node, r.name.clone(), *edge);
                    n.pipeline_state = Some(r.state);
                    out.push(n);
                }
            }
        }
        Kind::Table => {
            let uuids: Vec<Uuid> = ids.iter().filter_map(|i| i.parse().ok()).collect();
            let rows: HashMap<String, (String, bool)> = db
                .query_all_raw(stmt(
                    "SELECT d.id, d.name, (d.max_age_hours IS NOT NULL AND coalesce( \
                       (SELECT max(t.committed_at) FROM dataset_transactions t \
                        WHERE t.dataset_id = d.id AND t.state = 'committed'), d.created_at) \
                       < now() - make_interval(hours => d.max_age_hours)) AS late \
                     FROM datasets d WHERE d.org_id = $1 AND d.id = ANY($2)",
                    vec![org.into(), uuids.into()],
                ))
                .await?
                .iter()
                .map(|r| {
                    Ok((
                        r.try_get::<Uuid>("", "id")?.to_string(),
                        (r.try_get("", "name")?, r.try_get("", "late")?),
                    ))
                })
                .collect::<Result<_, DbErr>>()?;
            for (node, edge) in nodes {
                if let Some((name, late)) = rows.get(id_of(node)) {
                    let mut n = blank(node, name.clone(), *edge);
                    n.late = Some(*late);
                    out.push(n);
                }
            }
        }
        Kind::Flow => {
            let flows: Vec<i64> = ids.iter().filter_map(|i| i.parse().ok()).collect();
            let rows: HashMap<String, (String, bool)> = db
                .query_all_raw(stmt(
                    "SELECT id, name, status = 'stopped' AS stopped FROM flows \
                     WHERE org_id = $1 AND id = ANY($2) AND deployed_version_id IS NOT NULL",
                    vec![org.into(), flows.into()],
                ))
                .await?
                .iter()
                .map(|r| {
                    Ok((
                        r.try_get::<i64>("", "id")?.to_string(),
                        (r.try_get("", "name")?, r.try_get("", "stopped")?),
                    ))
                })
                .collect::<Result<_, DbErr>>()?;
            for (node, edge) in nodes {
                if let Some((name, stopped)) = rows.get(id_of(node)) {
                    let mut n = blank(node, name.clone(), *edge);
                    n.stopped = Some(*stopped);
                    out.push(n);
                }
            }
        }
        Kind::Type => {
            let known: HashSet<String> = db
                .query_all_raw(stmt(
                    "SELECT key FROM object_types WHERE org_id = $1 AND key = ANY($2)",
                    vec![org.into(), ids.clone().into()],
                ))
                .await?
                .iter()
                .map(|r| r.try_get::<String>("", "key"))
                .collect::<Result<_, _>>()?;
            for (node, edge) in nodes {
                if known.contains(id_of(node)) {
                    out.push(blank(node, id_of(node).to_string(), *edge));
                }
            }
        }
        Kind::Source => {
            let connectors: Vec<Uuid> = ids.iter().filter_map(|i| i.parse().ok()).collect();
            let names: HashMap<String, String> = db
                .query_all_raw(stmt(
                    "SELECT id, name FROM connectors WHERE org_id = $1 AND id = ANY($2)",
                    vec![org.into(), connectors.into()],
                ))
                .await?
                .iter()
                .map(|r| {
                    Ok((
                        r.try_get::<Uuid>("", "id")?.to_string(),
                        r.try_get("", "name")?,
                    ))
                })
                .collect::<Result<_, DbErr>>()?;
            for (node, edge) in nodes {
                let name = match node.strip_prefix("source:host:") {
                    Some(h) => Some(h.to_string()),
                    None => names.get(id_of(node)).cloned(),
                };
                if let Some(name) = name {
                    out.push(blank(node, name, *edge));
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.node.cmp(&b.node))
    });
    Ok(out)
}

/// The lineage of `node`, one level each way: `None` when it does not
/// exist in the org or the caller may not read it (the caller answers 404).
pub async fn lineage(
    db: &DatabaseConnection,
    org: i64,
    node: &str,
    rights: &Rights,
) -> Result<Option<ObjectLineage>, super::datasets::DatasetError> {
    let Some(kind) = kind_of(node) else {
        return Ok(None);
    };
    if !rights.reads(kind, node) {
        return Ok(None);
    }
    let Some(found) = neighbors(db, org, node).await? else {
        return Ok(None);
    };
    let Some(center) = described(db, org, kind, &[(node.to_string(), None)])
        .await?
        .pop()
    else {
        return Ok(None);
    };
    let mut groups = Vec::new();
    for ((dir, k), nodes) in found {
        let (shown, hidden): (Vec<_>, Vec<_>) =
            nodes.into_iter().partition(|(n, _)| rights.reads(k, n));
        let shown: Vec<(String, Option<Edge>)> =
            shown.into_iter().map(|(n, e)| (n, Some(e))).collect();
        let all = described(db, org, k, &shown).await?;
        groups.push(LineageGroup {
            direction: dir,
            kind: k,
            count: all.len() as i64,
            hidden: hidden.len() as i64,
            nodes: all.into_iter().take(GROUP_FIRST).collect(),
        });
    }
    Ok(Some(ObjectLineage { center, groups }))
}

/// One group of neighbors, by name, paged: `None` when the object is not
/// readable (404). The count is the whole group's.
#[allow(clippy::too_many_arguments)]
pub async fn group(
    db: &DatabaseConnection,
    org: i64,
    node: &str,
    rights: &Rights,
    dir: Dir,
    kind: Kind,
    limit: i64,
    offset: i64,
) -> Result<Option<(i64, Vec<LineageNode>)>, super::datasets::DatasetError> {
    let Some(center) = kind_of(node) else {
        return Ok(None);
    };
    if !rights.reads(center, node) {
        return Ok(None);
    }
    let Some(mut found) = neighbors(db, org, node).await? else {
        return Ok(None);
    };
    let shown: Vec<(String, Option<Edge>)> = found
        .remove(&(dir, kind))
        .unwrap_or_default()
        .into_iter()
        .filter(|(n, _)| rights.reads(kind, n))
        .map(|(n, e)| (n, Some(e)))
        .collect();
    let all = described(db, org, kind, &shown).await?;
    let count = all.len() as i64;
    let page = all
        .into_iter()
        .skip(offset.max(0) as usize)
        .take(limit.max(0) as usize)
        .collect();
    Ok(Some((count, page)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_ids_are_checked_before_any_read() {
        assert_eq!(
            kind_of("pipeline:markets/histdata_m1"),
            Some(Kind::Pipeline)
        );
        assert_eq!(
            kind_of(&format!("table:{}", Uuid::nil())),
            Some(Kind::Table)
        );
        assert_eq!(kind_of("table:orders"), None);
        assert_eq!(kind_of("flow:12"), Some(Kind::Flow));
        assert_eq!(kind_of("flow:x"), None);
        assert_eq!(kind_of("source:host:data.example.io"), Some(Kind::Source));
        assert_eq!(kind_of("source:connector:erp"), None);
        assert_eq!(kind_of("source:file:x"), None);
        assert_eq!(kind_of("type:"), None);
        assert_eq!(id_of("source:host:data.example.io"), "data.example.io");
        assert_eq!(id_of("pipeline:markets/histdata_m1"), "markets/histdata_m1");
    }
}
