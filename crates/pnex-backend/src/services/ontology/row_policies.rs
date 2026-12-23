//! Row policies (ontology-evolution.md D1442): a member reads the objects of a type whose property
//! holds one of the values of their attribute.

use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::api::{RowPolicyInput, RowPolicyView};
use pnex_core::ontology::schema::Performer;
use pnex_core::ontology::PropertyKind;
use pnex_core::pipeline::doc::{Document, Step};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};

use super::redact::RowRule;
use super::{invalid, OntologyError, Result};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The rules `user` reads the org under. An owner or an admin has none; who is not a member,
/// a service account included, has no attribute and so reads no row under a policy.
pub async fn rules_of(
    db: &impl ConnectionTrait,
    org_id: i64,
    user: i64,
) -> std::result::Result<Vec<RowRule>, DbErr> {
    db.query_all_raw(stmt(
        "SELECT t.key, p.property, coalesce(m.attributes -> p.attribute, '[]') AS held \
         FROM row_policies p JOIN object_types t ON t.id = p.object_type_id \
           LEFT JOIN organization_members m ON m.org_id = p.org_id AND m.user_id = $2 \
         WHERE p.org_id = $1 AND (m.role IS NULL OR m.role::text NOT IN ('owner', 'admin'))",
        vec![org_id.into(), user.into()],
    ))
    .await?
    .iter()
    .map(|r| {
        let held: serde_json::Value = r.try_get("", "held")?;
        Ok(RowRule {
            type_key: r.try_get("", "key")?,
            property: r.try_get("", "property")?,
            values: serde_json::from_value(held).map_err(|e| DbErr::Json(e.to_string()))?,
        })
    })
    .collect()
}

/// A person, or an agent that acts for them, leaves an object within their rows: they neither create one they would not
/// see nor send one out of their sight.
pub async fn check_write(
    db: &impl ConnectionTrait,
    org_id: i64,
    actor: &super::Actor,
    type_key: &str,
    properties: &serde_json::Map<String, serde_json::Value>,
) -> Result<()> {
    let (Some(user), Some(Performer::Human | Performer::Agent)) = (actor.user_id, actor.performer)
    else {
        return Ok(());
    };
    leaves_within(&rules_of(db, org_id, user).await?, type_key, properties)
}

/// Refuses `properties` when they put an object of `type_key` out of `rules`.
pub fn leaves_within(
    rules: &[RowRule],
    type_key: &str,
    properties: &serde_json::Map<String, serde_json::Value>,
) -> Result<()> {
    for r in rules {
        let value = properties.get(&r.property).and_then(|v| v.as_str());
        if r.type_key == type_key && !value.is_some_and(|v| r.values.iter().any(|x| x == v)) {
            return Err(invalid(format!("properties.{}", r.property), FIELD_INVALID));
        }
    }
    Ok(())
}

/// SQL true for the objects `alias` within `rules`; `bind` gives the placeholder of a value.
/// An object without a value is out: `NULL = ANY(..)` is not true.
pub fn within(
    rules: &[RowRule],
    alias: &str,
    mut bind: impl FnMut(sea_orm::Value) -> String,
) -> String {
    rules
        .iter()
        .map(|r| {
            let t = bind(r.type_key.clone().into());
            let p = bind(r.property.clone().into());
            let v = bind(r.values.clone().into());
            format!("({alias}.type_key <> {t} OR ({alias}.properties ->> {p} = ANY({v})) IS TRUE)")
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// SQL true for the rows of `resource_edges` with no end out of `rules`: a walk never goes
/// through an object its reader does not see.
pub fn both_ends(rules: &[RowRule], bind: impl FnMut(sea_orm::Value) -> String) -> String {
    let within = within(rules, "seen", bind);
    format!(
        "NOT EXISTS (SELECT 1 FROM objects seen WHERE seen.id IN \
           (resource_edges.source_object_id, resource_edges.target_object_id) AND NOT ({within}))"
    )
}

/// [`both_ends`] for a query built in code.
pub fn both_ends_cond(rules: &[RowRule]) -> sea_orm::Condition {
    cond(rules, |bind| both_ends(rules, bind))
}

/// [`within`] for a query of `objects` built in code.
pub fn within_cond(rules: &[RowRule]) -> sea_orm::Condition {
    cond(rules, |bind| within(rules, "objects", bind))
}

fn cond(
    rules: &[RowRule],
    sql: impl FnOnce(&mut dyn FnMut(sea_orm::Value) -> String) -> String,
) -> sea_orm::Condition {
    let all = sea_orm::Condition::all();
    if rules.is_empty() {
        return all;
    }
    let mut values = Vec::new();
    let sql = sql(&mut |v| {
        values.push(v);
        format!("${}", values.len())
    });
    all.add(sea_orm::sea_query::Expr::cust_with_values(sql, values))
}

/// Among `ids`, the objects of the org out of `rules`.
pub async fn out_of_rows(
    db: &impl ConnectionTrait,
    org_id: i64,
    rules: &[RowRule],
    ids: std::collections::HashSet<uuid::Uuid>,
) -> std::result::Result<std::collections::HashSet<String>, DbErr> {
    if ids.is_empty() || rules.is_empty() {
        return Ok(Default::default());
    }
    let mut values: Vec<sea_orm::Value> =
        vec![org_id.into(), ids.into_iter().collect::<Vec<_>>().into()];
    let within = within(rules, "o", |v| {
        values.push(v);
        format!("${}", values.len())
    });
    let sql = format!(
        "SELECT o.id FROM objects o WHERE o.org_id = $1 AND o.id = ANY($2) AND NOT ({within})"
    );
    db.query_all_raw(stmt(&sql, values))
        .await?
        .iter()
        .map(|r| r.try_get::<uuid::Uuid>("", "id").map(|u| u.to_string()))
        .collect()
}

/// The policies of the org by type key, with what each one leaves open.
pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<RowPolicyView>> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT t.key, p.property, p.attribute, \
               (SELECT count(*) FROM objects o WHERE o.org_id = p.org_id AND o.type_key = t.key \
                  AND o.valid_to IS NULL \
                  AND coalesce(o.properties ->> p.property, '') = '') AS without_value \
             FROM row_policies p JOIN object_types t ON t.id = p.object_type_id \
             WHERE p.org_id = $1 ORDER BY t.key",
            vec![org_id.into()],
        ))
        .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let documents = db
        .query_all_raw(stmt(
            "SELECT document FROM pipelines WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .map(|r| r.try_get::<String>("", "document"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let documents: Vec<Document> = documents
        .iter()
        .filter_map(|d| serde_saphyr::from_str(d).ok())
        .collect();
    rows.iter()
        .map(|r| {
            let type_key: String = r.try_get("", "key")?;
            Ok(RowPolicyView {
                tables: source_tables(&documents, &type_key),
                property: r.try_get("", "property")?,
                attribute: r.try_get("", "attribute")?,
                without_value: r.try_get("", "without_value")?,
                type_key,
            })
        })
        .collect()
}

/// What `user` reads of each type under a policy; `None` when they are not a member.
/// The titles of what they miss are masked for the caller by `hide`.
pub async fn reach(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
    hide: &super::redact::Redaction,
) -> Result<Option<Vec<pnex_core::ontology::api::RowPolicyReach>>> {
    use pnex_core::ontology::api::{HiddenObject, RowPolicyReach};
    let member = db
        .query_one_raw(stmt(
            "SELECT 1 AS one FROM organization_members WHERE org_id = $1 AND user_id = $2",
            vec![org_id.into(), user.into()],
        ))
        .await?;
    if member.is_none() {
        return Ok(None);
    }
    let rules = rules_of(db, org_id, user).await?;
    let s = super::schema(db, org_id).await?;
    let mut out = Vec::new();
    for p in list(db, org_id).await? {
        let mut values: Vec<sea_orm::Value> = vec![org_id.into(), p.type_key.clone().into()];
        let own: Vec<RowRule> = rules
            .iter()
            .filter(|r| r.type_key == p.type_key)
            .cloned()
            .collect();
        // An owner or an admin has no rule: they read the whole type.
        let within = match own.is_empty() {
            true => "TRUE".to_string(),
            false => within(&own, "o", |v| {
                values.push(v);
                format!("${}", values.len())
            }),
        };
        let of_type =
            "FROM objects o WHERE o.org_id = $1 AND o.type_key = $2 AND o.valid_to IS NULL";
        let n = db
            .query_one_raw(stmt(
                &format!(
                    "SELECT count(*) AS total, count(*) FILTER (WHERE {within}) AS visible {of_type}"
                ),
                values.clone(),
            ))
            .await?;
        let (total, visible) = match n {
            Some(r) => (r.try_get("", "total")?, r.try_get("", "visible")?),
            None => (0, 0),
        };
        let mut hidden = Vec::new();
        for r in db
            .query_all_raw(stmt(
                &format!("SELECT o.id, o.title {of_type} AND NOT ({within}) ORDER BY o.title, o.id LIMIT 3"),
                values,
            ))
            .await?
        {
            let id = r.try_get::<uuid::Uuid>("", "id")?.to_string();
            let mut title: String = r.try_get("", "title")?;
            hide.title(&s, &id, &p.type_key, &mut title);
            hidden.push(HiddenObject { id, title });
        }
        out.push(RowPolicyReach {
            type_key: p.type_key,
            visible,
            total,
            hidden,
        });
    }
    Ok(Some(out))
}

/// The Tables that hold the same rows as the objects of a type: what the pipelines that
/// write these objects read and write. The policy does not protect them.
fn source_tables(documents: &[Document], type_key: &str) -> Vec<String> {
    let writes = |s: &Step| {
        matches!(s, Step::Write(w) if w.objects.as_ref()
            .is_some_and(|t| t.objects.iter().any(|o| o.type_key == type_key)))
    };
    let mut out: Vec<String> = documents
        .iter()
        .filter(|d| d.steps.iter().any(writes))
        .flat_map(|d| d.table_reads().into_iter().chain(d.table_writes()))
        .map(String::from)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Sets the policy of a type, in place of the one it had.
pub async fn save(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    type_key: &str,
    new: &RowPolicyInput,
) -> Result<RowPolicyView> {
    let s = super::schema(db, org_id).await?;
    let def = s.object_type(type_key).ok_or(OntologyError::NotFound)?;
    // Whoever writes a free text would give themselves the access.
    let comparable = def.properties.iter().any(|p| {
        p.key == new.property
            && matches!(p.kind, PropertyKind::Enum { .. } | PropertyKind::Ref { .. })
    });
    if !comparable {
        return Err(invalid("property", FIELD_INVALID));
    }
    if !pnex_core::governance::key_ok(&new.attribute) {
        return Err(invalid("attribute", FIELD_INVALID));
    }
    let written = db
        .execute_raw(stmt(
            "INSERT INTO row_policies (object_type_id, org_id, property, attribute, updated_by) \
             SELECT id, org_id, $3, $4, $5 FROM object_types WHERE org_id = $1 AND key = $2 \
             ON CONFLICT (object_type_id) DO UPDATE SET property = excluded.property, \
               attribute = excluded.attribute, updated_by = excluded.updated_by, \
               updated_at = now()",
            vec![
                org_id.into(),
                type_key.into(),
                new.property.clone().into(),
                new.attribute.clone().into(),
                user_id.into(),
            ],
        ))
        .await?;
    // A system type has no row of its own in the org.
    if written.rows_affected() == 0 {
        return Err(OntologyError::NotFound);
    }
    let all = list(db, org_id).await?;
    all.into_iter()
        .find(|p| p.type_key == type_key)
        .ok_or(OntologyError::NotFound)
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, type_key: &str) -> Result<()> {
    let gone = db
        .execute_raw(stmt(
            "DELETE FROM row_policies p USING object_types t \
             WHERE t.id = p.object_type_id AND p.org_id = $1 AND t.key = $2",
            vec![org_id.into(), type_key.into()],
        ))
        .await?;
    match gone.rows_affected() {
        0 => Err(OntologyError::NotFound),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_policy_names_the_tables_of_the_pipelines_that_write_its_objects() {
        let doc: Document = serde_json::from_value(serde_json::json!({
            "key": "sites",
            "steps": [
                { "sql": { "as": "rows", "tables": { "raw": "raw_sites" }, "sql": "SELECT * FROM raw" } },
                { "write": { "from": "rows", "table": { "name": "clean_sites" } } },
                { "write": { "from": "rows", "objects": { "objects": [
                    { "as": "s", "type": "site", "key": "code", "title": { "from": "name" } }
                ] } } }
            ]
        }))
        .unwrap();
        let docs = [doc];
        assert_eq!(source_tables(&docs, "site"), ["clean_sites", "raw_sites"]);
        assert!(source_tables(&docs, "person").is_empty());
    }
}
