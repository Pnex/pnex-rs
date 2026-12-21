//! Row policies (ontology.md D1442): a member reads the objects of a type whose property
//! holds one of the values of their attribute.

use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::api::{RowPolicyInput, RowPolicyView};
use pnex_core::ontology::PropertyKind;
use pnex_core::pipeline::doc::{Document, Step};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};

use super::{invalid, OntologyError, Result};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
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
