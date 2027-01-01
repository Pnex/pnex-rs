//! Assistant tools beyond flows and dashboards (extension rule §9.3):
//! notification templates, JS/Starlark functions, topic taxonomies (new
//! versions only, D168), and read-only access to annotations, tours and
//! map POIs.
//!
//! Writes go through the services of the UI's HTTP controllers
//! (`services::notify_templates`, `services::functions`), re-check
//! the tool's IAM permission, never delete, never send a notification and never touch a
//! channel (channels hold credentials; their test sends a real message).
//! A template or function change never reaches a running flow: deployed
//! flows keep the snapshot / pinned version taken at deploy.

use std::collections::{BTreeMap, HashMap};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde_json::{json, Value};
use uuid::Uuid;

use super::tools::{internal, ToolDeps, ToolError, ToolOutcome};
use crate::models::_entities::{
    annotation_layers, device_placements, function_versions, functions, map_pins, notify_templates,
    tours,
};
use crate::services::notify_templates::{self as tpl, TemplateInput, TemplateWriteError};

const LIST_CAP: u64 = 100;

fn outcome(value: Value) -> Result<ToolOutcome, ToolError> {
    Ok(ToolOutcome {
        value,
        flow_id: None,
    })
}

fn uuid_arg(args: &Value, key: &str) -> Result<Uuid, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| format!("argument '{key}' missing or not a UUID").into())
}

fn i64_arg(args: &Value, key: &str) -> Result<i64, ToolError> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("argument '{key}' missing (integer)").into())
}

fn str_arg(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("argument '{key}' missing (string)").into())
}

// ─────────────────────────── Notification templates ───────────────────────────

async fn find_template(
    deps: &ToolDeps<'_>,
    id: Uuid,
) -> Result<notify_templates::Model, ToolError> {
    notify_templates::Entity::find_by_id(id)
        .filter(notify_templates::Column::OrgId.eq(deps.org_id))
        .one(deps.db)
        .await
        .map_err(internal("reading template"))?
        .ok_or_else(|| format!("template {id} not found in this organization").into())
}

fn template_json(m: &notify_templates::Model) -> Value {
    json!({
        "id": m.id,
        "name": m.name,
        "subject": m.subject,
        "body": m.body,
        "vars": m.vars,
        "updated_at": m.updated_at.to_rfc3339(),
    })
}

fn template_input(args: &Value) -> Result<TemplateInput, ToolError> {
    serde_json::from_value(json!({
        "name": args.get("name").cloned().unwrap_or(Value::Null),
        "subject": args.get("subject").cloned().unwrap_or(Value::Null),
        "body": args.get("body").cloned().unwrap_or(Value::Null),
        "vars": args.get("vars").cloned().unwrap_or(json!([])),
    }))
    .map_err(|e| format!("invalid template arguments (name, body required): {e}").into())
}

fn template_error(e: TemplateWriteError) -> ToolError {
    match e {
        TemplateWriteError::Field(field, token) => format!("field {field}: {token}"),
        TemplateWriteError::Render(e) => format!("the template does not render: {e}"),
        TemplateWriteError::NameTaken => {
            "another template of the organization has this name".into()
        }
        TemplateWriteError::Db => "database error".into(),
    }
    .into()
}

pub async fn get_notification_template(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let m = find_template(deps, uuid_arg(args, "template_id")?).await?;
    outcome(json!({ "template": template_json(&m) }))
}

/// Renders a template with example values — never sends anything.
pub async fn preview_notification_template(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let m = find_template(deps, uuid_arg(args, "template_id")?).await?;
    let vars: BTreeMap<String, String> = args
        .get("vars")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        v.as_str().map_or_else(|| v.to_string(), str::to_string),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let payload = args.get("payload").cloned().unwrap_or(json!({}));
    let rendered = tpl::preview(&m, vars, payload)
        .map_err(|e| format!("the template does not render: {e}"))?;
    outcome(json!({ "subject": rendered.subject, "body": rendered.body, "sent": false }))
}

pub async fn create_notification_template(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let input = template_input(args)?;
    let m = tpl::create(deps.db, deps.org_id, &input)
        .await
        .map_err(template_error)?;
    outcome(json!({ "template_id": m.id, "name": m.name, "updated_at": m.updated_at.to_rfc3339() }))
}

/// In-place update guarded by `expected_updated_at` (read with
/// get_notification_template): an edit made in between is not overwritten.
pub async fn update_notification_template(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let m = find_template(deps, uuid_arg(args, "template_id")?).await?;
    let expected = str_arg(args, "expected_updated_at")?;
    let current = m.updated_at.to_rfc3339();
    let same = chrono::DateTime::parse_from_rfc3339(&expected).is_ok_and(|t| t == m.updated_at);
    if !same {
        return Err(format!(
            "conflict: the template changed since you read it (now updated_at {current}) — reload it with get_notification_template and redo the change"
        )
        .into());
    }
    let input = template_input(args)?;
    let m = tpl::update_if_unchanged(deps.db, m, &input)
        .await
        .map_err(template_error)?
        .ok_or_else(|| {
            ToolError::from(
                "conflict: the template changed since you read it — reload it with get_notification_template and redo the change",
            )
        })?;
    outcome(json!({ "template_id": m.id, "name": m.name, "updated_at": m.updated_at.to_rfc3339() }))
}

// ─────────────────────────── Functions (JS / Starlark) ───────────────────────────

async fn find_function(deps: &ToolDeps<'_>, id: i64) -> Result<functions::Model, ToolError> {
    functions::Entity::find_by_id(id)
        .filter(functions::Column::OrgId.eq(deps.org_id))
        .one(deps.db)
        .await
        .map_err(internal("reading function"))?
        .ok_or_else(|| format!("function #{id} not found in this organization").into())
}

fn language_arg(args: &Value) -> Result<pnex_core::FunctionLanguage, ToolError> {
    let raw = str_arg(args, "language")?;
    crate::services::functions::parse_language(&raw).ok_or_else(|| {
        format!("language must be \"js\", \"starlark\" or \"luau\", got {raw}").into()
    })
}

fn function_error(e: crate::services::functions::FunctionWriteError) -> ToolError {
    use crate::services::functions::FunctionWriteError as E;
    match e {
        E::Conflict { current } => format!(
            "version conflict: the function is now at version {current} — reload it with get_function and redo the change"
        ),
        E::Db(_) => "database error".to_string(),
        other => other.to_string(),
    }
    .into()
}

fn runtime_settings(deps: &ToolDeps<'_>) -> Result<crate::services::flow::FlowSettings, ToolError> {
    let config = deps
        .config
        .ok_or_else(|| "the flow runtime is not available here".to_string())?;
    let settings = crate::services::flow::FlowSettings::from_config(config);
    if !settings.enabled {
        return Err(
            "the flow runtime is not enabled on this server: functions cannot be checked or tested"
                .to_string()
                .into(),
        );
    }
    Ok(settings)
}

pub async fn list_functions(deps: &ToolDeps<'_>) -> Result<ToolOutcome, ToolError> {
    let rows = functions::Entity::find()
        .filter(functions::Column::OrgId.eq(deps.org_id))
        .order_by_asc(functions::Column::Name)
        .limit(LIST_CAP)
        .all(deps.db)
        .await
        .map_err(internal("reading functions"))?;
    let list: Vec<Value> = rows
        .iter()
        .map(|f| json!({ "id": f.id, "name": f.name, "language": f.language, "description": f.description }))
        .collect();
    outcome(json!({ "functions": list }))
}

/// Latest code and declared interface of a function, plus the deployed
/// flows of the org that use it (and the version they pin).
pub async fn get_function(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let f = find_function(deps, i64_arg(args, "function_id")?).await?;
    let latest = crate::services::functions::latest_version(deps.db, f.id)
        .await
        .map_err(internal("reading version"))?;
    let used_by: Vec<Value> = crate::services::functions::referencing_deployed_flows(deps.db, f.id)
        .await
        .map_err(internal("reading flows"))?
        .into_iter()
        .filter(|(flow, _)| flow.org_id == deps.org_id)
        .map(|(flow, v)| json!({ "flow_id": flow.id, "name": flow.name, "deployed_flow_version": v }))
        .collect();
    let versions = {
        use sea_orm::PaginatorTrait;
        function_versions::Entity::find()
            .filter(function_versions::Column::FunctionId.eq(f.id))
            .count(deps.db)
            .await
            .unwrap_or(0)
    };
    outcome(json!({
        "function": { "id": f.id, "name": f.name, "language": f.language, "description": f.description },
        "latest_version": latest.as_ref().map(|v| v.version_number),
        "versions": versions,
        "code": latest.as_ref().map(|v| v.code.clone()),
        "inputs": latest.as_ref().map(|v| v.inputs.clone()),
        "outputs": latest.as_ref().map(|v| v.outputs.clone()),
        "deployed_flows_using_it": used_by,
    }))
}

/// Compile-only check of a code (no execution).
pub async fn validate_function(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let settings = runtime_settings(deps)?;
    let req = pnex_core::FunctionValidateRequest {
        language: language_arg(args)?,
        code: str_arg(args, "code")?,
    };
    let _permit = crate::services::compute_limits::runtime_check()
        .try_acquire()
        .map_err(|_| "the server is busy, retry shortly".to_string())?;
    let resp = crate::services::functions::spawn_function_check(&settings, &req).await?;
    outcome(serde_json::to_value(resp).unwrap_or_default())
}

/// Runs a function in the sandbox of the UI's Test button (no network,
/// no device, no side effect): the saved latest version, or an ad-hoc code.
pub async fn test_function(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let settings = runtime_settings(deps)?;
    let f = find_function(deps, i64_arg(args, "function_id")?).await?;
    let ad_hoc = match args.get("code").and_then(Value::as_str) {
        // Unsaved code runs with the interface of the saved version.
        Some(code) => {
            let latest = crate::services::functions::latest_version(deps.db, f.id)
                .await
                .map_err(internal("reading the function"))?;
            Some(pnex_core::FunctionTestAdHoc {
                language: crate::services::functions::parse_language(&f.language)
                    .unwrap_or_default(),
                code: code.to_string(),
                inputs: crate::services::functions::ports_of(latest.as_ref().map(|v| &v.inputs)),
                outputs: crate::services::functions::ports_of(latest.as_ref().map(|v| &v.outputs)),
            })
        }
        None => None,
    };
    let inputs: BTreeMap<String, Value> = args
        .get("inputs")
        .and_then(Value::as_object)
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    let req = pnex_core::FunctionTestRequest {
        version_number: None,
        ad_hoc,
        inputs,
        msg: args.get("msg").cloned(),
    };
    let _permit = crate::services::compute_limits::runtime_check()
        .acquire()
        .await
        .map_err(|_| "the server is busy, retry shortly".to_string())?;
    let resp = crate::services::functions::spawn_function_test(
        &settings,
        deps.db,
        deps.org_id,
        f.id,
        &req,
    )
    .await?;
    outcome(serde_json::to_value(resp).unwrap_or_default())
}

/// Declared ports of a function (D497) from the tool arguments: absent =
/// None, malformed = refusal.
fn ports_arg<T: serde::de::DeserializeOwned>(
    args: &Value,
    key: &str,
) -> Result<Option<Vec<T>>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| format!("`{key}`: {e}").into()),
    }
}

pub async fn create_function(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let input = pnex_core::CreateFunction {
        key: None,
        name: str_arg(args, "name")?,
        language: language_arg(args)?,
        description: args
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        code: str_arg(args, "code")?,
        inputs: ports_arg(args, "inputs")?.unwrap_or_default(),
        outputs: ports_arg(args, "outputs")?.unwrap_or_default(),
        note: Some("created by the assistant".into()),
    };
    let (f, v) =
        crate::services::functions::create_function(deps.db, deps.org_id, &deps.prov, &input)
            .await
            .map_err(function_error)?;
    outcome(json!({ "function_id": f.id, "name": f.name, "version": v.version_number }))
}

/// New version (append-only) of a function's code and/or metadata, on top
/// of the version read with get_function. Flows keep their pinned version
/// until the user picks the new one and redeploys.
pub async fn update_function(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let f = find_function(deps, i64_arg(args, "function_id")?).await?;
    let input = pnex_core::SaveFunctionVersion {
        expected_version_number: i64_arg(args, "expected_version")?,
        code: args.get("code").and_then(Value::as_str).map(str::to_string),
        inputs: ports_arg(args, "inputs")?,
        outputs: ports_arg(args, "outputs")?,
        name: args.get("name").and_then(Value::as_str).map(str::to_string),
        description: args
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        note: Some(
            args.get("note")
                .and_then(Value::as_str)
                .unwrap_or("modified by the assistant")
                .to_string(),
        ),
    };
    let (f, v) = crate::services::functions::save_new_version(deps.db, f, &deps.prov, &input)
        .await
        .map_err(function_error)?;
    outcome(json!({
        "function_id": f.id,
        "new_version": v.map(|v| v.version_number),
        "note": "deployed flows keep their pinned version: the user selects the new version in the flow node and redeploys",
    }))
}

// ─────────────────────────── Read-only surfaces ───────────────────────────

pub async fn list_annotation_layers(deps: &ToolDeps<'_>) -> Result<ToolOutcome, ToolError> {
    let rows = annotation_layers::Entity::find()
        .filter(annotation_layers::Column::OrgId.eq(deps.org_id))
        .order_by_asc(annotation_layers::Column::Name)
        .limit(LIST_CAP)
        .all(deps.db)
        .await
        .map_err(internal("reading annotation sets"))?;
    let list: Vec<Value> = rows
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "name": l.name,
                "description": l.description,
                "published": l.published_version_id.is_some(),
                "on": if l.tour_id.is_some() { "tour" } else if l.media_asset_id.is_some() { "media" } else { "none" },
            })
        })
        .collect();
    outcome(json!({ "annotation_sets": list }))
}

pub async fn list_tours(deps: &ToolDeps<'_>) -> Result<ToolOutcome, ToolError> {
    let rows = tours::Entity::find()
        .filter(tours::Column::OrgId.eq(deps.org_id))
        .order_by_asc(tours::Column::Name)
        .limit(LIST_CAP)
        .all(deps.db)
        .await
        .map_err(internal("reading tours"))?;
    // The share token is a credential: only whether a public link exists.
    let list: Vec<Value> = rows
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "description": t.description,
                "mode": t.mode,
                "published": t.published_version_id.is_some(),
                "public_link": t.share_sha256.is_some(),
            })
        })
        .collect();
    outcome(json!({ "tours": list }))
}

pub async fn list_pois(deps: &ToolDeps<'_>) -> Result<ToolOutcome, ToolError> {
    let pins = map_pins::Entity::find()
        .filter(map_pins::Column::OrgId.eq(deps.org_id))
        .order_by_asc(map_pins::Column::Label)
        .limit(LIST_CAP)
        .all(deps.db)
        .await
        .map_err(internal("reading POIs"))?;
    let mut devices: HashMap<Uuid, Vec<String>> = HashMap::new();
    for p in device_placements::Entity::find()
        .filter(device_placements::Column::OrgId.eq(deps.org_id))
        .all(deps.db)
        .await
        .map_err(internal("reading placements"))?
    {
        devices.entry(p.pin_id).or_default().push(p.device_id);
    }
    let list: Vec<Value> = pins
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "label": p.label,
                "mode": p.mode,
                "location": p.location_detail,
                "latitude": p.latitude.map(|d| d.to_string()),
                "longitude": p.longitude.map(|d| d.to_string()),
                "devices": devices.get(&p.id).cloned().unwrap_or_default(),
            })
        })
        .collect();
    outcome(json!({ "pois": list }))
}

// ─────────────────────────── Controls and shared memory (read) ───────────────────────────

/// Controls of the org with their last commanded value and the deployed
/// flows listening to them. Read only: the assistant never writes a
/// control (D143) — a surface or the user does.
pub async fn list_controls(deps: &ToolDeps<'_>) -> Result<ToolOutcome, ToolError> {
    use crate::models::_entities::controls;
    let rows = controls::Entity::find()
        .filter(controls::Column::OrgId.eq(deps.org_id))
        .order_by_asc(controls::Column::Label)
        .limit(LIST_CAP)
        .all(deps.db)
        .await
        .map_err(internal("reading controls"))?;
    let conn = match deps.config {
        Some(c) => crate::services::shared_valkey::conn(c).await,
        None => None,
    };
    let ids: Vec<Uuid> = rows.iter().map(|c| c.id).collect();
    let values = crate::services::controls::read_values(conn, deps.org_id, &ids).await;
    let listeners = super::dashboard_tools::coupled_controls(deps.db, deps.org_id).await?;
    let list: Vec<Value> = rows
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "key": c.key,
                "label": c.label,
                "kind": c.kind,
                "spec": c.spec,
                "declared_by": c.origin,
                "value": values.get(&c.id).cloned().flatten(),
                "deployed_flows_listening": listeners
                    .get(&c.id)
                    .map(|fs| fs.iter().map(|(id, n)| json!({"id": id, "name": n})).collect::<Vec<_>>())
                    .unwrap_or_default(),
            })
        })
        .collect();
    outcome(json!({ "controls": list }))
}

/// Shared memory of the org (memory_write nodes): without `keys`, the
/// keys with their numeric fields and age; with `keys`, their values.
pub async fn read_memory(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let config = deps
        .config
        .ok_or_else(|| "the shared memory is not available here".to_string())?;
    let keys: Vec<String> = args
        .get("keys")
        .and_then(Value::as_array)
        .map(|ks| {
            ks.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if keys.is_empty() {
        let list = crate::services::memory::list_keys(config, deps.org_id).await;
        return outcome(json!({ "keys": list }));
    }
    let refs: Vec<pnex_core::memory::MemoryRef> = keys
        .iter()
        .take(pnex_core::memory::MEMORY_VALUES_CAP)
        .map(|k| {
            let (key, field) = k.split_once('#').unwrap_or((k.as_str(), ""));
            pnex_core::memory::MemoryRef {
                key: key.to_string(),
                field: field.to_string(),
            }
        })
        .collect();
    let Some(resp) = crate::services::memory::values(config, deps.org_id, &refs).await else {
        return outcome(json!({ "available": false, "values": [] }));
    };
    let values: Vec<Value> = keys
        .iter()
        .zip(resp.results.iter())
        .map(|(k, v)| json!({ "key": k, "available": v.available, "value": v.value, "ts_ms": v.ts_ms }))
        .collect();
    outcome(json!({ "available": true, "values": values }))
}

// ─────────────────────────── Topic taxonomies (D168) ───────────────────────────

fn taxonomy_error(e: crate::services::media_ingest::taxonomies::TaxonomyError) -> ToolError {
    use crate::services::media_ingest::taxonomies::TaxonomyError as E;
    use pnex_core::err_codes;
    let coded = |message: String, code: &'static str, args: Option<Value>| ToolError {
        message,
        code: Some(code),
        args,
    };
    match e {
        E::Invalid { field, token } => format!("field {field}: {token}").into(),
        E::NotFound => coded(
            "taxonomy not found in this organization".into(),
            err_codes::TAXONOMY_NOT_FOUND,
            None,
        ),
        E::NameTaken => coded(
            "another taxonomy of the organization has this name".into(),
            err_codes::TAXONOMY_NAME_TAKEN,
            None,
        ),
        E::VersionConflict { current } => coded(
            format!(
                "version conflict: the taxonomy is now at version {current} — reload it with get_taxonomy and redo the change"
            ),
            err_codes::TAXONOMY_VERSION_CONFLICT,
            Some(json!({ "current": current.to_string() })),
        ),
        E::Db(e) => internal("writing taxonomy")(e),
    }
}

/// Taxonomies of the org with the ids of their current topics (no
/// definitions or keywords: get_taxonomy reads one in full).
pub async fn list_taxonomies(deps: &ToolDeps<'_>) -> Result<ToolOutcome, ToolError> {
    let rows = crate::services::media_ingest::taxonomies::list(deps.db, deps.org_id)
        .await
        .map_err(internal("reading taxonomies"))?;
    let list: Vec<Value> = rows
        .iter()
        .map(|t| {
            let ids: Vec<&str> = t
                .current
                .iter()
                .flat_map(|v| v.topics.iter().map(|tp| tp.id.as_str()))
                .collect();
            json!({
                "id": t.id,
                "name": t.name,
                "current_version": t.current_version,
                "topic_count": ids.len(),
                "topic_ids": ids,
            })
        })
        .collect();
    outcome(json!({ "taxonomies": list }))
}

/// One taxonomy with the full topics of its current version.
pub async fn get_taxonomy(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let t = crate::services::media_ingest::taxonomies::get(
        deps.db,
        deps.org_id,
        uuid_arg(args, "taxonomy_id")?,
    )
    .await
    .map_err(taxonomy_error)?;
    outcome(json!({ "taxonomy": t }))
}

/// New version (append-only) of a taxonomy on top of the version read with
/// get_taxonomy — the HTTP controller's service, same checks, same 409.
pub async fn create_taxonomy_version(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let id = uuid_arg(args, "taxonomy_id")?;
    let expected = i64_arg(args, "expected_version")?;
    let topics: Vec<pnex_core::taxonomy::Topic> = serde_json::from_value(
        args.get("topics").cloned().unwrap_or(Value::Null),
    )
    .map_err(|e| format!("invalid topics (array of {{id, label, definition, keywords}}): {e}"))?;
    let input = pnex_core::taxonomy::TaxonomyVersionInput {
        topics,
        note: args
            .get("note")
            .and_then(Value::as_str)
            .unwrap_or("written by the assistant")
            .to_string(),
        expected_version: i32::try_from(expected)
            .map_err(|_| "expected_version out of range".to_string())?,
    };
    let v = crate::services::media_ingest::taxonomies::add_version(
        deps.db,
        deps.org_id,
        id,
        &deps.prov,
        &input,
    )
    .await
    .map_err(taxonomy_error)?;
    let t = crate::services::media_ingest::taxonomies::find(deps.db, deps.org_id, id)
        .await
        .map_err(taxonomy_error)?;
    outcome(json!({
        "taxonomy_id": id,
        "name": t.name,
        "new_version": v.version,
        "topic_count": crate::services::media_ingest::taxonomies::topics_of(&v).len(),
        "note": "deployed flows keep their pinned version: the user selects the new version in the Topic classifier node and redeploys",
    }))
}

// ─────────────────────────── Registry entries ───────────────────────────

use super::provider::ToolSpec;
use super::tools::{count, shown, trace, ToolDef, TraceSummary};

/// The more tools: spec and trace summary of each, in one place.
pub(super) fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            spec: ToolSpec {
                name: "get_notification_template",
                description: "Full notification template (subject, body, declared variables, updated_at).",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"template_id":{"type":"string","description":"template UUID (list_notifications)"}},"required":["template_id"]}"#).expect("static schema"),
            },
            summary: |v| {
            let nm = shown(&v["template"]["name"]);
            trace(
                "ai-trace-template",
                json!({"name": nm}),
                format!("template \"{nm}\""),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "preview_notification_template",
                description: "Renders a template with example variables and an optional msg payload — NEVER sends anything.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"template_id":{"type":"string"},"vars":{"type":"object","description":"{var: value}; missing ones use the declared examples"},"payload":{"description":"simulated msg.payload"}},"required":["template_id"]}"#).expect("static schema"),
            },
            summary: |_| trace(
            "ai-trace-template-preview",
            json!({}),
            "preview rendered (not sent)".into(),
        ),
        },
        ToolDef {
            spec: ToolSpec {
                name: "create_notification_template",
                description: "Creates a notification template (minijinja; variables {{ name }} are detected automatically). Sends nothing. Channels are managed by the user only.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"name":{"type":"string"},"subject":{"type":"string"},"body":{"type":"string"},"vars":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"example":{"type":"string"}}}}},"required":["name","body"]}"#).expect("static schema"),
            },
            summary: summary_create_notification_template,
        },
        ToolDef {
            spec: ToolSpec {
                name: "update_notification_template",
                description: "Rewrites a template in place, on top of the state read with get_notification_template (pass its updated_at as expected_updated_at). Deployed flows keep their snapshot until the user redeploys.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"template_id":{"type":"string"},"expected_updated_at":{"type":"string"},"name":{"type":"string"},"subject":{"type":"string"},"body":{"type":"string"},"vars":{"type":"array","items":{"type":"object"}}},"required":["template_id","expected_updated_at","name","body"]}"#).expect("static schema"),
            },
            summary: summary_create_notification_template,
        },
        ToolDef {
            spec: ToolSpec {
                name: "list_functions",
                description: "Lists the organization's JS/Starlark functions (Functions page).",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{},"required":[]}"#).expect("static schema"),
            },
            summary: |v| {
            let n = count(&v["functions"]);
            trace(
                "ai-trace-functions",
                json!({"count": n}),
                format!("{n} function(s)"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "get_function",
                description: "Latest code and declared interface (inputs, outputs) of a function, its version count, and the deployed flows that use it (with their pinned version).",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"function_id":{"type":"integer"}},"required":["function_id"]}"#).expect("static schema"),
            },
            summary: |v| {
            let (nm, ver) = (shown(&v["function"]["name"]), shown(&v["latest_version"]));
            trace(
                "ai-trace-function",
                json!({"name": nm, "version": ver}),
                format!("function \"{nm}\" v{ver}"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "validate_function",
                description: "Compile-only check of JS, Starlark or Luau code (no execution): diagnostics with line/column.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"language":{"type":"string","enum":["js","starlark","luau"]},"code":{"type":"string"}},"required":["language","code"]}"#).expect("static schema"),
            },
            summary: |v| {
            if v["ok"].as_bool().unwrap_or(false) {
                trace(
                    "ai-trace-function-compiles",
                    json!({}),
                    "code compiles".into(),
                )
            } else {
                trace(
                    "ai-trace-function-compile-errors",
                    json!({}),
                    "compile errors".into(),
                )
            }
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "test_function",
                description: "Runs a function in the sandbox of the Test button (no network, no device, no side effect): its latest saved version, or `code` (unsaved) in the function's language, with typed `inputs` and an optional `msg`.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"function_id":{"type":"integer"},"code":{"type":"string"},"inputs":{"type":"object"},"msg":{"type":"object"}},"required":["function_id"]}"#).expect("static schema"),
            },
            summary: |v| {
            if v["ok"].as_bool().unwrap_or(false) {
                trace(
                    "ai-trace-function-test-passed",
                    json!({}),
                    "test passed".into(),
                )
            } else {
                trace(
                    "ai-trace-function-test-failed",
                    json!({}),
                    "test failed".into(),
                )
            }
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "create_function",
                description: "Creates a JS, Starlark or Luau function (version 1). Its ports are declared in `inputs`/`outputs`, never in the code; without outputs the node has one output and the returned value is the message. Check the code with validate_function first.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"name":{"type":"string"},"language":{"type":"string","enum":["js","starlark","luau"]},"code":{"type":"string"},"description":{"type":"string"},"inputs":{"type":"array","description":"Declared inputs: one input anchor each","items":{"type":"object","properties":{"name":{"type":"string","description":"snake_case"},"ty":{"type":"string","enum":["number","string","bool","any"]},"default":{},"desc":{"type":"string"}},"required":["name","ty"]}},"outputs":{"type":"array","description":"Declared outputs: one port each, the returned dict is routed by key. Omit for message mode (one output, the returned value is the message)","items":{"type":"object","properties":{"name":{"type":"string","description":"snake_case"},"ty":{"type":"string","enum":["number","string","bool","any"]},"desc":{"type":"string"}},"required":["name","ty"]}}},"required":["name","language","code"]}"#).expect("static schema"),
            },
            summary: |v| {
            let (nm, ver) = (shown(&v["name"]), shown(&v["version"]));
            trace(
                "ai-trace-function-created",
                json!({"name": nm, "version": ver}),
                format!("function \"{nm}\" created (v{ver})"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "update_function",
                description: "Saves a new version of a function (code, declared `inputs`/`outputs`, and/or name/description; parts not sent are kept) on top of the version read with get_function (expected_version = its latest_version). Deployed flows keep their pinned version until the user selects the new one and redeploys.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"function_id":{"type":"integer"},"expected_version":{"type":"integer"},"code":{"type":"string"},"inputs":{"type":"array","description":"Declared inputs: one input anchor each","items":{"type":"object","properties":{"name":{"type":"string","description":"snake_case"},"ty":{"type":"string","enum":["number","string","bool","any"]},"default":{},"desc":{"type":"string"}},"required":["name","ty"]}},"outputs":{"type":"array","description":"Declared outputs: one port each, the returned dict is routed by key. Omit for message mode (one output, the returned value is the message)","items":{"type":"object","properties":{"name":{"type":"string","description":"snake_case"},"ty":{"type":"string","enum":["number","string","bool","any"]},"desc":{"type":"string"}},"required":["name","ty"]}},"name":{"type":"string"},"description":{"type":"string"},"note":{"type":"string"}},"required":["function_id","expected_version"]}"#).expect("static schema"),
            },
            summary: |v| {
            let (id, ver) = (shown(&v["function_id"]), shown(&v["new_version"]));
            trace(
                "ai-trace-function-saved",
                json!({"id": id, "version": ver}),
                format!("function #{id}: version {ver}"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "list_annotation_sets",
                description: "Lists the organization's annotation sets (name, published, attached to a media or a tour). Read-only.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{},"required":[]}"#).expect("static schema"),
            },
            summary: |v| {
            let n = count(&v["annotation_sets"]);
            trace(
                "ai-trace-annotation-sets",
                json!({"count": n}),
                format!("{n} annotation set(s)"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "list_tours",
                description: "Lists the organization's virtual tours (name, mode, published, whether a public link exists). Read-only.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{},"required":[]}"#).expect("static schema"),
            },
            summary: |v| {
            let n = count(&v["tours"]);
            trace(
                "ai-trace-tours",
                json!({"count": n}),
                format!("{n} tour(s)"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "list_pois",
                description: "Lists the map points of interest (label, location, coordinates, devices placed there). Read-only.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{},"required":[]}"#).expect("static schema"),
            },
            summary: |v| {
            let n = count(&v["pois"]);
            trace("ai-trace-pois", json!({"count": n}), format!("{n} POI(s)"))
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "list_controls",
                description: "Controls of the organization (switches, sliders… declared by dashboards and annotations): spec, last commanded value, and the deployed flows listening to each. Read-only: the assistant never operates a control.",
                input_schema: json!({"type": "object", "properties": {}, "required": []}),
            },
            summary: |v| {
            let n = count(&v["controls"]);
            trace(
                "ai-trace-controls",
                json!({"count": n}),
                format!("{n} control(s)"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "read_memory",
                description: "Shared memory of the organization (written by memory_write flow nodes). Without keys: the keys, their numeric fields and age. With keys (\"key\" or \"key#field\"): their current values. Read-only.",
                input_schema: json!({
                    "type": "object",
                    "properties": {"keys": {"type": "array", "items": {"type": "string"}}},
                    "required": []
                }),
            },
            summary: |v| match v["values"].as_array() {
            Some(values) => {
                let n = values.len().to_string();
                trace(
                    "ai-trace-memory-values",
                    json!({"count": n}),
                    format!("{n} value(s)"),
                )
            }
            None => {
                let n = count(&v["keys"]);
                trace(
                    "ai-trace-memory-keys",
                    json!({"count": n}),
                    format!("{n} key(s)"),
                )
            }
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "list_taxonomies",
                description: "Lists the organization's topic taxonomies (Audio streams › Taxonomies): name, current version, topic count and topic ids. Read-only.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{},"required":[]}"#).expect("static schema"),
            },
            summary: |v| {
            let n = count(&v["taxonomies"]);
            trace(
                "ai-trace-taxonomies",
                json!({"count": n}),
                format!("{n} taxonomy(ies)"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "get_taxonomy",
                description: "One taxonomy with the full topics (id, label, definition, keywords) of its current version. Read it before create_taxonomy_version.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"taxonomy_id":{"type":"string"}},"required":["taxonomy_id"]}"#).expect("static schema"),
            },
            summary: |v| {
            let (nm, ver) = (
                shown(&v["taxonomy"]["name"]),
                shown(&v["taxonomy"]["current_version"]),
            );
            trace(
                "ai-trace-taxonomy",
                json!({"name": nm, "version": ver}),
                format!("taxonomy \"{nm}\" v{ver}"),
            )
        },
        },
        ToolDef {
            spec: ToolSpec {
                name: "create_taxonomy_version",
                description: "Saves a new version of a taxonomy with the COMPLETE topic list (topics left out are dropped from the new version), on top of the version read with get_taxonomy (expected_version = its current_version). Topic id = stable slug [a-z0-9_]; keywords match whole words, ignoring case and accents. Never rewrites history: deployed flows keep their pinned version until the user picks the new one and redeploys.",
                input_schema: serde_json::from_str(r#"{"type":"object","properties":{"taxonomy_id":{"type":"string"},"expected_version":{"type":"integer"},"topics":{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"label":{"type":"string"},"definition":{"type":"string"},"keywords":{"type":"array","items":{"type":"string"}}},"required":["id","label"]}},"note":{"type":"string"}},"required":["taxonomy_id","expected_version","topics"]}"#).expect("static schema"),
            },
            summary: |v| {
            let (nm, ver) = (shown(&v["name"]), shown(&v["new_version"]));
            trace(
                "ai-trace-taxonomy-saved",
                json!({"name": nm, "version": ver}),
                format!("taxonomy \"{nm}\": version {ver}"),
            )
        },
        },
    ]
}

/// Trace summary shared by create_notification_template, update_notification_template.
fn summary_create_notification_template(v: &Value) -> TraceSummary {
    {
        let nm = shown(&v["name"]);
        trace(
            "ai-trace-template-saved",
            json!({"name": nm}),
            format!("template \"{nm}\" saved"),
        )
    }
}
