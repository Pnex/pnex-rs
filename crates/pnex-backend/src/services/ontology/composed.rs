//! Composed links (ontology-evolution.md D1451): a link type declared by a path of links, computed at
//! read and never written. An object the reader does not see breaks the path (D297).

use pnex_core::ontology::api::{ComposedLinks, Direction, Hop, ObjectRef, COMPOSED_MAX};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::{ConnectionTrait, FromQueryResult, Statement};

use super::derived::walk;
use super::query::{known_at_key, known_link, objects_as_of, seen, validity, Sql};
use super::redact::Redaction;
use super::{OrgSchema, Result};

#[derive(FromQueryResult)]
struct Row {
    id: String,
    type_key: String,
    title: String,
    native_id: Option<String>,
}

/// Each hop of a composed link names a stored link type: never an unknown or a composed one.
pub fn check_path(
    lt: &pnex_core::ontology::LinkTypeDef,
    link: impl Fn(&str) -> Option<pnex_core::ontology::LinkTypeDef>,
) -> Result<()> {
    match lt
        .path
        .iter()
        .all(|h| link(&h.link_type).is_some_and(|l| l.path.is_empty()))
    {
        true => Ok(()),
        false => Err(super::invalid("path", pnex_core::err_codes::FIELD_INVALID)),
    }
}

/// The same path read from its other end.
pub fn reversed(path: &[Hop]) -> Vec<Hop> {
    path.iter()
        .rev()
        .map(|h| Hop {
            link_type: h.link_type.clone(),
            direction: match h.direction {
                Direction::Out => Direction::In,
                Direction::In => Direction::Out,
            },
        })
        .collect()
}

/// Every composed link of the object `id` of type `type_key`, from either end.
#[allow(clippy::too_many_arguments)]
pub async fn of_object<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    s: &OrgSchema,
    type_key: &str,
    id: uuid::Uuid,
    as_of: Option<DateTimeWithTimeZone>,
    hide: &Redaction,
) -> Result<Vec<ComposedLinks>> {
    let implements = |t: &str, i: &str| s.implements(t, i);
    let mut out = Vec::new();
    for (lt, _, _) in s.links.iter().filter(|(l, _, _)| !l.path.is_empty()) {
        let ends = [
            (
                Direction::Out,
                &lt.from_types,
                &lt.to_types,
                lt.path.clone(),
            ),
            (
                Direction::In,
                &lt.to_types,
                &lt.from_types,
                reversed(&lt.path),
            ),
        ];
        for (direction, here, there, path) in ends {
            if !here.admits(type_key, &implements) {
                continue;
            }
            let ends: Vec<String> = s
                .types
                .iter()
                .map(|(t, _, _)| t.key.clone())
                .filter(|t| there.admits(t, &implements))
                .collect();
            let rows = reach(db, org_id, s, &path, id, &ends, as_of, hide).await?;
            let mut objects: Vec<ObjectRef> = rows
                .into_iter()
                .filter(|r| r.id != id.to_string())
                .map(|r| ObjectRef {
                    id: r.id,
                    type_key: r.type_key,
                    title: r.title,
                    native_id: r.native_id.unwrap_or_default(),
                })
                .collect();
            if objects.is_empty() {
                continue;
            }
            let truncated = objects.len() > COMPOSED_MAX;
            objects.truncate(COMPOSED_MAX);
            out.push(ComposedLinks {
                link_type: lt.key.clone(),
                direction,
                objects,
                truncated,
            });
        }
    }
    Ok(out)
}

/// The objects of the types `ends` that `path` reaches from `id` through objects the reader
/// sees, by title.
#[allow(clippy::too_many_arguments)]
async fn reach<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    s: &OrgSchema,
    path: &[Hop],
    id: uuid::Uuid,
    ends: &[String],
    as_of: Option<DateTimeWithTimeZone>,
    hide: &Redaction,
) -> Result<Vec<Row>> {
    let mut sql = Sql { params: Vec::new() };
    let org = sql.bind(org_id);
    let at = sql.bind(as_of.unwrap_or_else(|| chrono::Utc::now().into()));
    let root = sql.bind(id);
    let ends = sql.bind(ends.to_vec());
    let past = as_of.is_some();
    let source = match past {
        true => objects_as_of(&at, &known_at_key(s)),
        false => "objects".to_string(),
    };
    let edge = match past {
        true => known_link("e", &at, &at),
        false => validity("e", &at, false),
    };
    let live = seen(&mut sql, hide, &at, false, past);
    let mut ctes = vec![format!(
        "h0 AS (SELECT {root}::uuid AS root, {root}::uuid AS id)"
    )];
    if !walk(&mut sql, s, path, &org, &source, &edge, &live, &mut ctes) {
        return Ok(Vec::new());
    }
    let text = format!(
        "WITH {} SELECT DISTINCT o.id::text AS id, o.type_key, o.title, o.native_id \
         FROM h{} h JOIN {source} o ON o.id = h.id WHERE o.type_key = ANY({ends}) \
         ORDER BY o.title, id LIMIT {}",
        ctes.join(", "),
        path.len(),
        COMPOSED_MAX + 1,
    );
    Ok(Row::find_by_statement(Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        text,
        sql.params,
    ))
    .all(db)
    .await?)
}
