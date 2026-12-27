//! References of a thing (design-system.md D1565): what it uses and what uses it, each
//! kind shown only to who may read it.

use pnex_core::references::{
    cites, cites_number, numbers_under, strings_under, Reference, ReferenceDirection, ReferenceKind,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, QueryResult, Statement};
use serde_json::Value;

use crate::models::_entities::device_registries;
use crate::services::governance::hidden_objects;
use crate::services::ontology::row_policies;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn reference(
    direction: ReferenceDirection,
    kind: ReferenceKind,
    r: &QueryResult,
) -> Result<Reference, DbErr> {
    Ok(Reference {
        direction,
        kind,
        id: r.try_get("", "id")?,
        name: r.try_get("", "name")?,
    })
}

/// Who reads the references, and what they may read.
pub struct Reader<'a> {
    pub user_id: i64,
    pub can: &'a (dyn Fn(&str) -> bool + Sync),
}

/// The references of a device: its catalog model, board and firmware project, then the
/// deployed flows, dashboards, rules, annotation layers, map pins, streams and objects
/// that cite it. Sorted by direction, kind, then name.
pub async fn of_device(
    db: &impl ConnectionTrait,
    device: &device_registries::Model,
    reader: &Reader<'_>,
) -> Result<Vec<Reference>, DbErr> {
    use ReferenceDirection::Uses;
    let org = device.org_id;
    let slug = device.device_id.trim().to_string();
    let mut out = Vec::new();
    let rows =
        async |sql: &str, values: Vec<sea_orm::Value>| db.query_all_raw(stmt(sql, values)).await;

    for r in rows(
        "SELECT id::text AS id, coalesce(pretty_name, name) AS name FROM predefined_devices \
         WHERE id = $1",
        vec![device.predefined_device_id.into()],
    )
    .await?
    {
        out.push(reference(Uses, ReferenceKind::CatalogModel, &r)?);
    }
    if let Some(board) = device.board_id {
        for r in rows(
            "SELECT id::text AS id, coalesce(pretty_name, name) AS name FROM mcu_boards \
             WHERE id = $1",
            vec![board.into()],
        )
        .await?
        {
            out.push(reference(Uses, ReferenceKind::Board, &r)?);
        }
    }
    if let Some(project) = device
        .firmware_project_id
        .filter(|_| (reader.can)("firmware-projects:read"))
    {
        for r in rows(
            "SELECT id::text AS id, name FROM firmware_projects WHERE id = $1 AND org_id = $2",
            vec![project.into(), org.into()],
        )
        .await?
        {
            out.push(reference(Uses, ReferenceKind::FirmwareProject, &r)?);
        }
    }

    let used_by = ReferenceDirection::UsedBy;
    // A document cites the device by its slug: `position` keeps the rows to parse few, then
    // `cites` reads only the `device_id` keys.
    let cited = async |kind, permission: &str, sql: &str, out: &mut Vec<Reference>| {
        if !(reader.can)(permission) {
            return Ok::<(), DbErr>(());
        }
        let mut values: Vec<sea_orm::Value> = vec![org.into(), slug.clone().into()];
        if sql.contains("$3") {
            values.push(device.id.into());
        }
        for r in rows(sql, values).await? {
            let doc: Option<Value> = r.try_get("", "doc")?;
            let attached: bool = r.try_get("", "attached")?;
            if attached || doc.is_some_and(|d| cites(&d, "device_id", &slug)) {
                out.push(reference(used_by, kind, &r)?);
            }
        }
        Ok(())
    };
    cited(
        ReferenceKind::Flow,
        "flows:read",
        &format!(
            "SELECT f.id::text AS id, f.name, v.graph AS doc, \
               coalesce(f.device_registry_id = $3, false) AS attached \
             FROM flows f LEFT JOIN flow_versions v ON v.id = f.deployed_version_id \
               AND f.status = '{}' \
             WHERE f.org_id = $1 AND (f.device_registry_id = $3 \
               OR position($2 in v.graph::text) > 0)",
            pnex_core::FLOW_STATUS_DEPLOYED
        ),
        &mut out,
    )
    .await?;
    cited(
        ReferenceKind::Dashboard,
        "dashboards:read",
        "SELECT d.id::text AS id, d.name, v.layout AS doc, false AS attached \
         FROM dashboards d JOIN dashboard_versions v ON v.dashboard_id = d.id \
           AND v.version_number = d.current_version_number \
         WHERE d.org_id = $1 AND position($2 in v.layout::text) > 0",
        &mut out,
    )
    .await?;
    cited(
        ReferenceKind::Rule,
        "rules:read",
        "SELECT id::text AS id, name, condition AS doc, false AS attached FROM rules \
         WHERE org_id = $1 AND position($2 in condition::text) > 0",
        &mut out,
    )
    .await?;
    cited(
        ReferenceKind::AnnotationLayer,
        "annotation-layers:read",
        "SELECT l.id::text AS id, l.name, v.doc, false AS attached \
         FROM annotation_layers l JOIN annotation_layer_versions v ON v.id = l.published_version_id \
         WHERE l.org_id = $1 AND position($2 in v.doc::text) > 0",
        &mut out,
    )
    .await?;

    if (reader.can)("pois:read") {
        for r in rows(
            "SELECT DISTINCT p.id::text AS id, p.label AS name FROM device_placements dp \
             JOIN map_pins p ON p.id = dp.pin_id WHERE dp.org_id = $1 AND dp.device_registry_id = $2",
            vec![org.into(), device.id.into()],
        )
        .await?
        {
            out.push(reference(used_by, ReferenceKind::MapPin, &r)?);
        }
    }
    if (reader.can)("media:read") {
        for r in rows(
            "SELECT id::text AS id, name FROM media_streams WHERE org_id = $1 AND capture_on = $2",
            vec![org.into(), format!("device:{}", device.id).into()],
        )
        .await?
        {
            out.push(reference(used_by, ReferenceKind::Stream, &r)?);
        }
    }
    if (reader.can)("ontology:read") {
        let hidden = hidden_objects(db, org, reader.user_id).await?;
        let rules = row_policies::rules_of(db, org, reader.user_id).await?;
        let mut values: Vec<sea_orm::Value> = vec![org.into(), device.id.to_string().into()];
        let within = row_policies::within(&rules, "o", |v| {
            values.push(v);
            format!("${}", values.len())
        });
        let within = if within.is_empty() {
            "true".to_string()
        } else {
            within
        };
        // The objects whose series a sensor of the device feeds (open `measures` links).
        let sql = format!(
            "SELECT DISTINCT o.id::text AS id, o.title AS name FROM objects d \
             JOIN resource_edges e ON e.source_object_id = d.id AND e.relation = 'measures' \
               AND e.valid_to IS NULL \
             JOIN objects o ON o.id = e.target_object_id AND o.valid_to IS NULL \
             WHERE d.org_id = $1 AND d.type_key = 'device' AND d.native_id = $2 AND ({within})"
        );
        for r in rows(&sql, values).await? {
            let id: String = r.try_get("", "id")?;
            if !hidden.contains(&id) {
                out.push(reference(used_by, ReferenceKind::Object, &r)?);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The references of an agent: its environment, LLM provider, skills, prompts and validator,
/// then the deployed flows that run it and the agents it validates for. Sorted like
/// [`of_device`].
pub async fn of_agent(
    db: &impl ConnectionTrait,
    org: i64,
    agent: &pnex_core::agents::Agent,
    reader: &Reader<'_>,
) -> Result<Vec<Reference>, DbErr> {
    use ReferenceDirection::{UsedBy, Uses};
    let spec = &agent.spec;
    let mut out = Vec::new();
    let mut add = async |direction, kind, permission: &str, sql: &str, ids: Vec<String>| {
        if ids.is_empty() || !(reader.can)(permission) {
            return Ok::<(), DbErr>(());
        }
        for r in db
            .query_all_raw(stmt(sql, vec![org.into(), ids.into()]))
            .await?
        {
            out.push(reference(direction, kind, &r)?);
        }
        Ok(())
    };
    let named = |table: &str, extra: &str| {
        format!(
            "SELECT id::text AS id, name FROM {table} \
             WHERE org_id = $1 AND id::text = ANY($2){extra}"
        )
    };
    add(
        Uses,
        ReferenceKind::Environment,
        "environments:read",
        &named("environments", ""),
        spec.environment_id.iter().cloned().collect(),
    )
    .await?;
    add(
        Uses,
        ReferenceKind::LlmProvider,
        "ai.providers:read",
        &named("llm_providers", ""),
        spec.provider_id.iter().cloned().collect(),
    )
    .await?;
    add(
        Uses,
        ReferenceKind::Skill,
        "instructions:read",
        &named("ai_instructions", " AND kind = 'skill'"),
        spec.skills.iter().map(|p| p.skill_id.clone()).collect(),
    )
    .await?;
    add(
        Uses,
        ReferenceKind::Prompt,
        "instructions:read",
        &named("ai_instructions", " AND kind = 'prompt'"),
        spec.prompts.iter().map(|p| p.prompt_id.clone()).collect(),
    )
    .await?;
    add(
        Uses,
        ReferenceKind::Agent,
        "agents:read",
        &named("agents", ""),
        spec.validator_id.iter().cloned().collect(),
    )
    .await?;
    // `ids` is only the agent here: the agents whose validator it is.
    add(
        UsedBy,
        ReferenceKind::Agent,
        "agents:read",
        "SELECT id::text AS id, name FROM agents \
         WHERE org_id = $1 AND spec->>'validator_id' = ANY($2)",
        vec![agent.id.clone()],
    )
    .await?;

    if (reader.can)("flows:read") {
        for r in db
            .query_all_raw(stmt(
                &format!(
                    "SELECT f.id::text AS id, f.name, v.graph AS doc FROM flows f \
                     JOIN flow_versions v ON v.id = f.deployed_version_id \
                     WHERE f.org_id = $1 AND f.status = '{}' \
                       AND position($2 in v.graph::text) > 0",
                    pnex_core::FLOW_STATUS_DEPLOYED
                ),
                vec![org.into(), agent.id.clone().into()],
            ))
            .await?
        {
            let doc: Value = r.try_get("", "doc")?;
            if cites(&doc, "agent_id", &agent.id) {
                out.push(reference(UsedBy, ReferenceKind::Flow, &r)?);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The references of a function: the deployed flows whose function node runs it.
pub async fn of_function(
    db: &impl ConnectionTrait,
    org: i64,
    function_id: i64,
    reader: &Reader<'_>,
) -> Result<Vec<Reference>, DbErr> {
    let mut out = Vec::new();
    if !(reader.can)("flows:read") {
        return Ok(out);
    }
    for r in db
        .query_all_raw(stmt(
            &format!(
                "SELECT f.id::text AS id, f.name, v.graph AS doc FROM flows f \
                 JOIN flow_versions v ON v.id = f.deployed_version_id \
                 WHERE f.org_id = $1 AND f.status = '{}' \
                   AND position('function_id' in v.graph::text) > 0",
                pnex_core::FLOW_STATUS_DEPLOYED
            ),
            vec![org.into()],
        ))
        .await?
    {
        let doc: Value = r.try_get("", "doc")?;
        if cites_number(&doc, "function_id", function_id) {
            out.push(reference(
                ReferenceDirection::UsedBy,
                ReferenceKind::Flow,
                &r,
            )?);
        }
    }
    out.sort();
    Ok(out)
}

/// The references of a flow: the devices, functions and agents its last saved version
/// names, and its attached device; then the dashboards whose layout cites it by `flow_id`.
pub async fn of_flow(
    db: &impl ConnectionTrait,
    org: i64,
    flow: &crate::models::_entities::flows::Model,
    reader: &Reader<'_>,
) -> Result<Vec<Reference>, DbErr> {
    use ReferenceDirection::{UsedBy, Uses};
    let graph: Value = db
        .query_one_raw(stmt(
            "SELECT graph FROM flow_versions WHERE flow_id = $1 \
             ORDER BY version_number DESC LIMIT 1",
            vec![flow.id.into()],
        ))
        .await?
        .map(|r| r.try_get("", "graph"))
        .transpose()?
        .unwrap_or(Value::Null);
    let mut out = Vec::new();
    let mut add = async |direction, kind, permission: &str, sql: &str, ids: Vec<sea_orm::Value>| {
        if !(reader.can)(permission) {
            return Ok::<(), DbErr>(());
        }
        let values = [vec![org.into()], ids].concat();
        for r in db.query_all_raw(stmt(sql, values)).await? {
            out.push(reference(direction, kind, &r)?);
        }
        Ok(())
    };
    // The attached device and the devices its nodes name, by slug.
    add(
        Uses,
        ReferenceKind::Device,
        "devices:read",
        "SELECT id::text AS id, device_id AS name FROM device_registries \
         WHERE org_id = $1 AND (device_id = ANY($2) OR id = $3)",
        vec![
            strings_under(&graph, "device_id").into(),
            flow.device_registry_id.into(),
        ],
    )
    .await?;
    add(
        Uses,
        ReferenceKind::Function,
        "functions:read",
        "SELECT id::text AS id, name FROM functions WHERE org_id = $1 AND id = ANY($2)",
        vec![numbers_under(&graph, "function_id").into()],
    )
    .await?;
    add(
        Uses,
        ReferenceKind::Agent,
        "agents:read",
        "SELECT id::text AS id, name FROM agents WHERE org_id = $1 AND id::text = ANY($2)",
        vec![strings_under(&graph, "agent_id").into()],
    )
    .await?;
    if (reader.can)("dashboards:read") {
        for r in db
            .query_all_raw(stmt(
                "SELECT d.id::text AS id, d.name, v.layout AS doc \
                 FROM dashboards d JOIN dashboard_versions v ON v.dashboard_id = d.id \
                   AND v.version_number = d.current_version_number \
                 WHERE d.org_id = $1 AND position('flow_id' in v.layout::text) > 0",
                vec![org.into()],
            ))
            .await?
        {
            let doc: Value = r.try_get("", "doc")?;
            if cites_number(&doc, "flow_id", flow.id) {
                out.push(reference(UsedBy, ReferenceKind::Dashboard, &r)?);
            }
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}
