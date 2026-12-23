//! The records of one real entity (ontology-identity.md D1404): objects joined by `same_as` links, read
//! at the instant of the reader. Nothing is stored: closing a link is enough to part them.

use std::collections::{HashMap, HashSet};

use pnex_core::ontology::REL_SAME_AS;
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use uuid::Uuid;

use super::query::{known_link, validity, Sql};
use super::Result;

/// Recursive CTE `name(id)`: the objects of `from` (a CTE with an `id`) and every record of the
/// same entities. `valid` is the condition on a link `e`. The relation is written in the text: a
/// bound one could not use the partial indexes.
pub(super) fn closure(name: &str, from: &str, org: &str, valid: &str) -> String {
    let step = |near: &str, far: &str| {
        format!(
            "SELECT e.{far} AS id FROM resource_edges e WHERE e.{near} = g.id \
               AND e.org_id = {org} AND e.relation = '{REL_SAME_AS}' AND {valid}"
        )
    };
    format!(
        "{name}(id) AS (SELECT id FROM {from} UNION \
           SELECT n.id FROM {name} g CROSS JOIN LATERAL ({} UNION ALL {}) n)",
        step("source_object_id", "target_object_id"),
        step("target_object_id", "source_object_id"),
    )
}

/// The key shared by the records of one entity, for those of `ids` that have another record:
/// the smallest id among the ones the caller may see.
pub(super) async fn keys(
    db: &DatabaseConnection,
    org_id: i64,
    ids: &[Uuid],
    as_of: Option<DateTimeWithTimeZone>,
    valid_at: Option<DateTimeWithTimeZone>,
    hidden: impl Fn(&str) -> bool,
) -> Result<HashMap<Uuid, String>> {
    let mut sql = Sql { params: Vec::new() };
    let (starts, org) = (sql.bind(ids.to_vec()), sql.bind(org_id));
    let valid = sql.bind(
        valid_at
            .or(as_of)
            .unwrap_or_else(|| chrono::Utc::now().into()),
    );
    let valid = match as_of {
        Some(t) => known_link("e", &sql.bind(t), &valid),
        None => validity("e", &valid, false),
    };
    let grp = closure("grp", "starts", &org, &valid);
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            format!(
                "WITH RECURSIVE starts AS (SELECT unnest({starts}::uuid[]) AS id), {grp} \
                 SELECT e.source_object_id AS a, e.target_object_id AS b \
                 FROM grp JOIN resource_edges e ON e.source_object_id = grp.id \
                   AND e.org_id = {org} AND e.relation = '{REL_SAME_AS}' AND {valid}"
            ),
            sql.params,
        ))
        .await?;
    let mut near: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for r in &rows {
        let (a, b): (Uuid, Uuid) = (r.try_get("", "a")?, r.try_get("", "b")?);
        near.entry(a).or_default().push(b);
        near.entry(b).or_default().push(a);
    }
    let mut out = HashMap::new();
    for id in ids.iter().filter(|id| near.contains_key(id)) {
        if out.contains_key(id) {
            continue;
        }
        let (mut group, mut todo) = (HashSet::from([*id]), vec![*id]);
        while let Some(n) = todo.pop() {
            todo.extend(near[&n].iter().filter(|m| group.insert(**m)));
        }
        let key = group
            .iter()
            .map(Uuid::to_string)
            .filter(|g| !hidden(g))
            .min()
            .unwrap_or_else(|| id.to_string());
        out.extend(group.into_iter().map(|g| (g, key.clone())));
    }
    Ok(out)
}
