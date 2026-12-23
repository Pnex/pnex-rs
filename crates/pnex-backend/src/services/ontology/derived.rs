//! Derived values (ontology-evolution.md D1444): an aggregate of the objects a path of links reaches
//! from each object of a page, computed with the rights of the reader. One statement per
//! derived value for the whole page.

use std::collections::{BTreeMap, HashMap};

use pnex_core::ontology::aggregate::MetricOp;
use pnex_core::ontology::api::Direction;
use pnex_core::ontology::derived::{DerivedDef, DerivedValue};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::{ConnectionTrait, FromQueryResult, Statement};

use super::aggregate::{number_of, op_sql};
use super::query::{
    filter_sql, known_at_key, known_link, object_validity, objects_as_of, seen, validity, Sql,
};
use super::redact::Redaction;
use super::{OrgSchema, Result};

#[derive(FromQueryResult)]
struct Row {
    root: String,
    v: Option<f64>,
    n: i64,
}

/// The values `keys` of the type `type_key` for each object of `roots`, by object id.
/// A key the type does not declare, or whose path or property the schema refuses, is left out.
pub async fn values<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    s: &OrgSchema,
    type_key: &str,
    keys: &[String],
    roots: &[uuid::Uuid],
    as_of: Option<DateTimeWithTimeZone>,
    hide: &Redaction,
) -> Result<HashMap<String, BTreeMap<String, DerivedValue>>> {
    let mut out: HashMap<String, BTreeMap<String, DerivedValue>> = HashMap::new();
    let Some(t) = s.object_type(type_key) else {
        return Ok(out);
    };
    if roots.is_empty() {
        return Ok(out);
    }
    for d in t.derived.iter().filter(|d| keys.contains(&d.key)) {
        let Some(seen_by_reader) = compute(db, org_id, s, d, roots, as_of, hide).await? else {
            continue;
        };
        // The same walk without the reader's limits: more objects means some are hidden.
        let all = match hide.is_none() {
            true => HashMap::new(),
            false => compute(db, org_id, s, d, roots, as_of, &Redaction::NONE)
                .await?
                .unwrap_or_default(),
        };
        for id in roots.iter().map(uuid::Uuid::to_string) {
            let (v, n) = seen_by_reader.get(&id).copied().unwrap_or((None, 0));
            let value = match (d.op, v) {
                (MetricOp::Count | MetricOp::CountDistinct, None) => Some(0.0),
                (_, v) => v,
            };
            let partial = all.get(&id).is_some_and(|(_, total)| *total > n);
            out.entry(id)
                .or_default()
                .insert(d.key.clone(), DerivedValue { value, partial });
        }
    }
    Ok(out)
}

/// Value and number of objects reached, by root, for the reader `hide`. `None` when the
/// definition does not fit the schema, or reads a property hidden from the reader.
async fn compute<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    s: &OrgSchema,
    d: &DerivedDef,
    roots: &[uuid::Uuid],
    as_of: Option<DateTimeWithTimeZone>,
    hide: &Redaction,
) -> Result<Option<HashMap<String, (Option<f64>, i64)>>> {
    let reads: Vec<&str> = d
        .property
        .iter()
        .chain(d.filter.as_ref().map(|f| &f.key))
        .map(String::as_str)
        .collect();
    if reads
        .iter()
        .any(|k| !hide.property_hidden_types(s, k).is_empty())
    {
        return Ok(None);
    }
    let mut sql = Sql { params: Vec::new() };
    let org = sql.bind(org_id);
    let at = sql.bind(as_of.unwrap_or_else(|| chrono::Utc::now().into()));
    let ids = sql.bind(roots.to_vec());
    let past = as_of.is_some();
    let source = match past {
        true => objects_as_of(&at, &known_at_key(s)),
        false => "objects".to_string(),
    };
    let edge = match past {
        true => known_link("e", &at, &at),
        false => validity("e", &at, false),
    };
    let live = match hide.is_none() {
        // The total walk still ends at objects alive then.
        true => object_validity(&at, false),
        false => seen(&mut sql, hide, &at, false, past),
    };
    let mut ctes = vec![format!(
        "h0 AS (SELECT o.id AS root, o.id FROM {source} o WHERE o.org_id = {org} AND o.id = ANY({ids}))"
    )];
    if !walk(&mut sql, s, &d.path, &org, &source, &edge, &live, &mut ctes) {
        return Ok(None);
    }
    let operand = match (d.op, d.property.as_deref()) {
        (MetricOp::CountDistinct, Some(k)) => format!("(o.properties ->> '{k}')"),
        (MetricOp::CountDistinct, None) => "o.id".to_string(),
        (_, Some(k)) => number_of(k),
        (_, None) => String::new(),
    };
    let filter = match &d.filter {
        Some(f) => filter_sql(&mut sql, f, 0)?,
        None => "TRUE".to_string(),
    };
    let last = d.path.len();
    let text = format!(
        "WITH {} SELECT h.root::text AS root, ({})::double precision AS v, count(*) AS n \
         FROM h{last} h JOIN {source} o ON o.id = h.id WHERE {filter} GROUP BY h.root",
        ctes.join(", "),
        op_sql(d.op, &operand),
    );
    let rows = Row::find_by_statement(Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        text,
        sql.params,
    ))
    .all(db)
    .await?;
    Ok(Some(
        rows.into_iter().map(|r| (r.root, (r.v, r.n))).collect(),
    ))
}

/// Adds to `ctes` one step `h1`…`hN` per hop of `path`, each carrying the `root` of `h0`
/// and the objects reached that `live` keeps. `false` when a hop names an unknown link type.
#[allow(clippy::too_many_arguments)]
pub(super) fn walk(
    sql: &mut Sql,
    s: &OrgSchema,
    path: &[pnex_core::ontology::api::Hop],
    org: &str,
    source: &str,
    edge: &str,
    live: &str,
    ctes: &mut Vec<String>,
) -> bool {
    for (i, hop) in path.iter().enumerate() {
        let Some(lt) = s.link_type(&hop.link_type) else {
            return false;
        };
        let rel = sql.bind(hop.link_type.clone());
        let (near, far) = match hop.direction {
            Direction::Out => ("source_object_id", "target_object_id"),
            Direction::In => ("target_object_id", "source_object_id"),
        };
        // A symmetric link is followed from either end (D1262).
        let (here, there) = match lt.symmetric {
            true => (
                format!("h.id IN (e.{near}, e.{far})"),
                format!("CASE WHEN e.{near} = h.id THEN e.{far} ELSE e.{near} END"),
            ),
            false => (format!("e.{near} = h.id"), format!("e.{far}")),
        };
        ctes.push(format!(
            "h{n} AS (SELECT DISTINCT h.root, o.id FROM h{i} h \
               JOIN resource_edges e ON {here} AND e.org_id = {org} AND e.relation = {rel} AND {edge} \
               JOIN {source} o ON o.id = {there} WHERE o.org_id = {org} AND {live})",
            n = i + 1
        ));
    }
    true
}
