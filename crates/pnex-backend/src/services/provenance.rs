//! Provenance of a version (ontology.md D1066): who wrote it, the AI mark and
//! the review, read from the five version columns.

use pnex_core::provenance::Provenance;
use sea_orm::{DbErr, QueryResult};

/// The provenance of a sea-orm version model (any model with the five
/// D1066 columns).
#[macro_export]
macro_rules! version_provenance {
    ($m:expr) => {
        pnex_core::provenance::Provenance {
            source_ref: $m.source_ref.clone(),
            ai_generated: $m.ai_generated,
            ai_model: $m.ai_model.clone(),
            approved_by: $m.approved_by,
            approved_at: $m.approved_at.map(|t| t.to_rfc3339()),
        }
    };
}

/// The provenance of a raw row that selects the five D1066 columns.
pub fn from_row(row: &QueryResult) -> Result<Provenance, DbErr> {
    Ok(Provenance {
        source_ref: row.try_get("", "source_ref")?,
        ai_generated: row.try_get("", "ai_generated")?,
        ai_model: row.try_get("", "ai_model")?,
        approved_by: row.try_get("", "approved_by")?,
        approved_at: row
            .try_get::<Option<chrono::DateTime<chrono::FixedOffset>>>("", "approved_at")?
            .map(|t| t.to_rfc3339()),
    })
}

/// The five D1066 columns, for a raw `SELECT`.
pub const COLUMNS: &str = "source_ref, ai_generated, ai_model, approved_by, approved_at";

/// Review instant to store with a new version: a write accepted by a person
/// (D367, D563) is reviewed when it is written.
pub fn approved_at(p: &Provenance) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    p.approved_by.map(|_| chrono::Utc::now().fixed_offset())
}

/// The values of [`COLUMNS`], in that order, for a raw `INSERT`.
pub fn values(p: &Provenance) -> [sea_orm::Value; 5] {
    [
        p.source_ref.clone().into(),
        p.ai_generated.into(),
        p.ai_model.clone().into(),
        p.approved_by.into(),
        approved_at(p).into(),
    ]
}

/// A versioned kind (D1066): its versions table, the column that names the
/// parent, the version number column, the parent table and the permission
/// that writes it. Static map: names never come from the request.
struct Versioned {
    kind: &'static str,
    versions: &'static str,
    parent: &'static str,
    number: &'static str,
    parents: &'static str,
    write: &'static str,
}

const VERSIONED: [Versioned; 19] = [
    Versioned {
        kind: "detection_rule",
        versions: "detection_rule_versions",
        parent: "rule_id",
        number: "version_number",
        parents: "detection_rules",
        write: "detections:write",
    },
    Versioned {
        kind: "flow",
        versions: "flow_versions",
        parent: "flow_id",
        number: "version_number",
        parents: "flows",
        write: "flows:write",
    },
    Versioned {
        kind: "function",
        versions: "function_versions",
        parent: "function_id",
        number: "version_number",
        parents: "functions",
        write: "functions:write",
    },
    Versioned {
        kind: "dashboard",
        versions: "dashboard_versions",
        parent: "dashboard_id",
        number: "version_number",
        parents: "dashboards",
        write: "dashboards:write",
    },
    Versioned {
        kind: "tour",
        versions: "tour_versions",
        parent: "tour_id",
        number: "version_number",
        parents: "tours",
        write: "tours:write",
    },
    Versioned {
        kind: "annotation_layer",
        versions: "annotation_layer_versions",
        parent: "layer_id",
        number: "version_number",
        parents: "annotation_layers",
        write: "annotation-layers:write",
    },
    Versioned {
        kind: "media_asset",
        versions: "media_versions",
        parent: "asset_id",
        number: "version_number",
        parents: "media_assets",
        write: "media:write",
    },
    Versioned {
        kind: "doc",
        versions: "doc_versions",
        parent: "doc_id",
        number: "version_number",
        parents: "docs",
        write: "docs:write",
    },
    Versioned {
        kind: "object_type",
        versions: "object_type_versions",
        parent: "object_type_id",
        number: "version",
        parents: "object_types",
        write: "ontology:write",
    },
    Versioned {
        kind: "taxonomy",
        versions: "taxonomy_versions",
        parent: "taxonomy_id",
        number: "version",
        parents: "taxonomies",
        write: "taxonomies:write",
    },
    Versioned {
        kind: "lab_project",
        versions: "lab_dataset_versions",
        parent: "project_id",
        number: "version",
        parents: "lab_projects",
        write: "lab:write",
    },
    Versioned {
        kind: "ai_instruction",
        versions: "ai_instruction_versions",
        parent: "instruction_id",
        number: "number",
        parents: "ai_instructions",
        write: "agents:write",
    },
    Versioned {
        kind: "agent",
        versions: "agent_versions",
        parent: "agent_id",
        number: "number",
        parents: "agents",
        write: "agents:write",
    },
    Versioned {
        kind: "environment",
        versions: "environment_versions",
        parent: "environment_id",
        number: "number",
        parents: "environments",
        write: "environments:write",
    },
    Versioned {
        kind: "pipeline",
        versions: "pipeline_versions",
        parent: "pipeline_id",
        number: "version",
        parents: "pipelines",
        write: "pipelines:write",
    },
    Versioned {
        kind: "ml_model",
        versions: "ml_model_versions",
        parent: "model_id",
        number: "number",
        parents: "ml_models",
        write: "ml:write",
    },
    Versioned {
        kind: "named_request",
        versions: "named_request_versions",
        parent: "request_id",
        number: "version",
        parents: "named_requests",
        write: "named-requests:write",
    },
    Versioned {
        kind: "chart",
        versions: "chart_versions",
        parent: "chart_id",
        number: "version_number",
        parents: "charts",
        write: "viz:write",
    },
    Versioned {
        kind: "notebook",
        versions: "notebook_versions",
        parent: "notebook_id",
        number: "version_number",
        parents: "notebooks",
        write: "notebooks:write",
    },
];

fn versioned(kind: &str) -> Option<&'static Versioned> {
    VERSIONED.iter().find(|v| v.kind == kind)
}

/// The permission that writes, hence approves, versions of `kind`.
pub fn write_permission(kind: &str) -> Option<&'static str> {
    versioned(kind).map(|v| v.write)
}

/// Why an approval is refused.
#[derive(Debug)]
pub enum ReviewError {
    UnknownKind,
    NotFound,
    /// The approver launched the AI write (D1066).
    Launcher,
    Db(DbErr),
}

impl From<DbErr> for ReviewError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

/// The person who launched the write `source_ref`: `<user>` for
/// `assistant:<user>`, the person who deployed the flow for a flow node.
pub async fn launcher(
    db: &sea_orm::DatabaseConnection,
    source_ref: &str,
) -> Result<Option<i64>, DbErr> {
    use sea_orm::ConnectionTrait;
    if let Some(user) = source_ref.strip_prefix("assistant:") {
        return Ok(user.parse().ok());
    }
    let Some(flow) = source_ref
        .strip_prefix("flow:")
        .and_then(|r| r.split('@').next())
        .and_then(|id| id.parse::<i64>().ok())
    else {
        return Ok(None);
    };
    // shortcut: the current deployer, not the deployer of that version (no
    // deploy history is kept); store it per version if deploys must be audited.
    let row = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT deployed_by FROM flows WHERE id = $1",
            [flow.into()],
        ))
        .await?;
    Ok(row.and_then(|r| r.try_get::<Option<i64>>("", "deployed_by").ok().flatten()))
}

/// Records `approver` on version `n` of the `kind` object `id` of the org
/// (D1066). Idempotent: the first approval is kept. Returns the provenance.
pub async fn approve(
    db: &sea_orm::DatabaseConnection,
    org_id: i64,
    kind: &str,
    id: &str,
    n: i64,
    approver: i64,
) -> Result<Provenance, ReviewError> {
    use sea_orm::ConnectionTrait;
    let v = versioned(kind).ok_or(ReviewError::UnknownKind)?;
    let target = format!(
        "FROM {vt} v JOIN {pt} p ON p.id = v.{parent} \
         WHERE p.org_id = $1 AND p.id::text = $2 AND v.{num} = $3",
        vt = v.versions,
        pt = v.parents,
        parent = v.parent,
        num = v.number,
    );
    let stmt = |sql: String, values: Vec<sea_orm::Value>| {
        sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
    };
    let read = || {
        stmt(
            format!("SELECT v.source_ref, v.ai_generated, v.ai_model, v.approved_by, v.approved_at {target}"),
            vec![org_id.into(), id.into(), n.into()],
        )
    };
    let row = db
        .query_one_raw(read())
        .await?
        .ok_or(ReviewError::NotFound)?;
    let prov = from_row(&row)?;
    if prov.approved_at.is_some() {
        return Ok(prov);
    }
    if prov.ai_generated && launcher(db, &prov.source_ref).await? == Some(approver) {
        return Err(ReviewError::Launcher);
    }
    db.execute_raw(stmt(
        format!(
            "UPDATE {vt} SET approved_by = $4, approved_at = now() \
             WHERE ctid IN (SELECT v.ctid {target}) AND approved_at IS NULL",
            vt = v.versions,
        ),
        vec![org_id.into(), id.into(), n.into(), approver.into()],
    ))
    .await?;
    let row = db
        .query_one_raw(read())
        .await?
        .ok_or(ReviewError::NotFound)?;
    Ok(from_row(&row)?)
}

/// Whether version `n` of the `kind` object `id` is an AI version not yet
/// approved: it is not deployed, activated nor run (D1066).
pub async fn needs_review(
    db: &impl sea_orm::ConnectionTrait,
    kind: &str,
    id: &str,
    n: i64,
) -> Result<bool, DbErr> {
    let Some(v) = versioned(kind) else {
        return Ok(false);
    };
    let row = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            format!(
                "SELECT ai_generated AND approved_at IS NULL AS pending FROM {} \
                 WHERE {}::text = $1 AND {} = $2",
                v.versions, v.parent, v.number
            ),
            [id.into(), n.into()],
        ))
        .await?;
    Ok(row.is_some_and(|r| r.try_get::<bool>("", "pending").unwrap_or(false)))
}

/// Listable kinds without versions, each with its reason (audit U5). A new
/// listable kind is versioned in [`VERSIONED`] or named here.
#[cfg(test)]
const UNVERSIONED: [(&str, &str); 13] = [
    (
        "device",
        "a physical asset: its state and builds are its history",
    ),
    ("map_pin", "a point and a name, no document"),
    ("folder", "a container: a name and an emoji"),
    (
        "named_request_collection",
        "a container: a name and a description",
    ),
    ("control", "a live setpoint, not a document"),
    ("media_stream", "a live source (a camera), not a document"),
    (
        "notify_channel",
        "a delivery address and its secret, not a document",
    ),
    ("mailbox", "a connection to a mail server, not a document"),
    ("dataset", "its versions are its transactions (OP1)"),
    ("app", "pending: the app builder is paused"),
    ("rule", "pending: ontology.md, Reste à faire"), // english-guard: allow (doc section title)
    ("notify_template", "pending: ontology.md, Reste à faire"), // english-guard: allow (doc section title)
    (
        "firmware_project",
        "pending: revisions carry no provenance (ontology.md)",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::resources::{KINDS, LABEL_ONLY_KINDS};

    /// Every listable kind carries labels (it is in a label list), and is
    /// versioned with provenance or exempted with its reason.
    #[test]
    fn every_listable_kind_is_versioned_or_exempted() {
        for kind in KINDS.iter().chain(LABEL_ONLY_KINDS.iter()) {
            let exempt = UNVERSIONED.iter().find(|(k, _)| k == kind);
            match (versioned(kind), exempt) {
                (Some(_), None) => {}
                (None, Some((_, why))) => assert!(!why.is_empty(), "{kind}: empty reason"),
                (Some(_), Some(_)) => panic!("{kind} is versioned: drop its exemption"),
                (None, None) => panic!("{kind}: add it to VERSIONED or UNVERSIONED with a reason"),
            }
        }
        for (kind, _) in UNVERSIONED {
            assert!(
                KINDS.contains(&kind) || LABEL_ONLY_KINDS.contains(&kind),
                "{kind} is not a listable kind: drop its exemption"
            );
        }
    }
}
