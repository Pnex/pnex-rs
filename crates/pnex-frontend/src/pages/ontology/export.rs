//! The objects of a query, or the ticked ones, as a CSV file (ontology-evolution.md D1441).

use pnex_core::connectors::rest::csv_line;
use pnex_core::ontology::api::{ObjectTypeView, OntologyQuery, QueryRow, QUERY_LIMIT_MAX};
use pnex_core::ontology::PropertyDef;
use serde_json::Value;

use crate::api;
use crate::api::error::ApiError;
use crate::components::ontology::property_input::prop_label;
use crate::components::ontology::type_label_of;

/// shortcut: a page reads 10,000 rows at most, a pipeline exports more.
pub(super) const EXPORT_MAX: i64 = 10_000;

/// A cell a spreadsheet never runs as a formula; a number stays a number.
fn cell(v: &Value) -> String {
    let text = match v {
        Value::Null => return String::new(),
        Value::String(s) => s.clone(),
        other => return other.to_string(),
    };
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text
    }
}

fn to_csv(
    head: &[String; 3],
    rows: &[QueryRow],
    props: &[(PropertyDef, String)],
    types: &[ObjectTypeView],
) -> String {
    let text = |s: &str| cell(&Value::String(s.to_string()));
    let names = props.iter().map(|(_, n)| text(n));
    let mut out = csv_line(head.iter().cloned().chain(names));
    for r in rows {
        let o = &r.object;
        let fixed = [
            o.id.clone(),
            text(&type_label_of(types, &o.type_key)),
            text(&o.title),
        ];
        let values = props
            .iter()
            .map(|(p, _)| o.properties.get(&p.key).map(cell).unwrap_or_default());
        out.push_str(&csv_line(fixed.into_iter().chain(values)));
    }
    out
}

/// Every row of `query`, page after page.
pub(super) async fn csv(
    query: &OntologyQuery,
    head: &[String; 3],
    types: &[ObjectTypeView],
) -> Result<String, ApiError> {
    let mut rows: Vec<QueryRow> = Vec::new();
    loop {
        let page = OntologyQuery {
            limit: Some(QUERY_LIMIT_MAX),
            offset: Some(rows.len() as u64),
            ..query.clone()
        };
        let r = api::ontology::query(&page).await?;
        let last = r.rows.is_empty();
        rows.extend(r.rows);
        if last || rows.len() as i64 >= r.count.min(EXPORT_MAX) {
            break;
        }
    }
    let mut props: Vec<(PropertyDef, String)> = Vec::new();
    for t in types
        .iter()
        .filter(|t| rows.iter().any(|r| r.object.type_key == t.def.key))
    {
        for p in t.def.properties.iter().filter(|p| !p.kind.is_temporal()) {
            if !props.iter().any(|(have, _)| have.key == p.key) {
                props.push((p.clone(), prop_label(p)));
            }
        }
    }
    Ok(to_csv(head, &rows, &props, types))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_cell_is_never_a_formula() {
        assert_eq!(cell(&json!("=1+1")), "'=1+1");
        assert_eq!(cell(&json!("@x")), "'@x");
        assert_eq!(cell(&json!(-3)), "-3");
        assert_eq!(cell(&json!("Site A")), "Site A");
        assert_eq!(cell(&Value::Null), "");
    }
}
