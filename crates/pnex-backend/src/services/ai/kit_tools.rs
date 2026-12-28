//! « Describe your task » (business-automation.md D1583–D1586): the assistant reads the
//! objects of the org as manifests, then proposes the manifests that do the task. It files
//! one request in "To validate"; a person reads the differences and decides, with their
//! own rights. Nothing is written, and no flow deployed, before that.

use pnex_api_contract::kinds::KINDS;
use pnex_core::err_codes;
use pnex_manifests::{manifest_of, Shape};
use serde_json::{json, Value};

use super::provider::ToolSpec;
use super::tools::{shown, trace, ToolDef, ToolDeps, ToolError, ToolOutcome};
use crate::services::manifest_launches::{self, LaunchError, ASSISTANT_KINDS};
use crate::services::manifests::{self, Caller, READ};

/// Kinds the assistant reads: those it writes, and the connectors a pipeline names.
fn readable(kind: &str) -> bool {
    ASSISTANT_KINDS.contains(&kind) || kind == "Connector"
}

fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, ToolError> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("argument '{name}' missing").into())
}

/// What the manifest engine needs: the router and the person's credentials. An agent run
/// has none: only a conversation with a person proposes manifests.
fn engine<'a>(
    deps: &'a ToolDeps<'_>,
) -> Result<(std::sync::Arc<axum::Router>, &'a axum::http::HeaderMap), ToolError> {
    let refused = || ToolError {
        message: "only a conversation of the assistant with a person proposes manifests".into(),
        code: Some(err_codes::ACCESS_DENIED),
        args: Some(json!({ "permission": "manifests:apply" })),
    };
    let headers = deps.headers.as_ref().ok_or_else(refused)?;
    let router = deps
        .app
        .and_then(|a| a.shared_store.get::<crate::services::mcp::WeakAppRouter>())
        .and_then(|w| w.0.upgrade())
        .ok_or_else(refused)?;
    Ok((router, headers))
}

fn read_error(e: anyhow::Error) -> ToolError {
    if e.is::<manifests::TooLarge>() {
        return ToolError {
            message: "too much to read at once".into(),
            code: Some(err_codes::MANIFEST_TOO_LARGE),
            args: None,
        };
    }
    format!("the manifest could not be read: {e}").into()
}

pub async fn get_manifest(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let kind = text_arg(args, "kind")?;
    let Some(k) = KINDS.iter().find(|k| k.kind == kind && readable(k.kind)) else {
        return Err(format!(
            "unknown kind '{kind}': read one of {}, Connector",
            ASSISTANT_KINDS.join(", ")
        )
        .into());
    };
    let name = args.get("name").and_then(Value::as_str).map(str::to_string);
    let (router, headers) = engine(deps)?;
    let org_name = manifests::org_name(deps.db, deps.org_id)
        .await
        .map_err(|e| ToolError::from(format!("reading the organization: {e}")))?;
    let read = manifests::with_org(router, Caller::Request(headers.clone()), READ, move |org| {
        org.name = org_name;
        let shape = Shape::new(&org.contract, k.kind)?;
        let Some(name) = name else {
            return Ok(json!({ "kind": k.kind, "names": org.names(k.kind)? }));
        };
        Ok(match org.find_any(&shape, &name)? {
            Some(live) => json!({
                "kind": k.kind,
                "name": shape.name_of(&live).unwrap_or_default(),
                "document": manifest_of(org, &shape, &live)?,
            }),
            None => json!({ "kind": k.kind, "name": name, "found": false }),
        })
    })
    .await
    .map_err(read_error)?;
    Ok(ToolOutcome {
        value: read,
        flow_id: None,
    })
}

fn launch_error(e: LaunchError) -> ToolError {
    let coded = |code, message: String, args| ToolError {
        message,
        code: Some(code),
        args,
    };
    match e {
        LaunchError::KindRefused(kind) => coded(
            err_codes::MANIFEST_KIND_REFUSED,
            format!("you may not write a {kind}: name it in `missing` instead"),
            Some(json!({ "kind": kind })),
        ),
        LaunchError::Invalid(d) => coded(
            err_codes::MANIFEST_INVALID,
            format!("these manifests cannot be applied: {d}"),
            Some(json!({ "detail": d })),
        ),
        LaunchError::TooLarge => coded(
            err_codes::MANIFEST_TOO_LARGE,
            "the documents hold too much for one request: split the task".into(),
            None,
        ),
        LaunchError::Full => coded(
            err_codes::MANIFEST_LAUNCHES_FULL,
            "too many of these requests wait for a decision".into(),
            None,
        ),
        LaunchError::Busy(_) => "the server is busy: try again in a moment"
            .to_string()
            .into(),
        e => format!("the request could not be filed: {e:?}").into(),
    }
}

pub async fn propose_manifests(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let document = text_arg(args, "documents")?.to_string();
    let reason = args.get("reason").and_then(Value::as_str).unwrap_or("");
    let missing: Vec<String> = args
        .get("missing")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let (router, headers) = engine(deps)?;
    let (Some(app), Some(user_id)) = (deps.app, deps.actor.as_ref().and_then(|a| a.user_id)) else {
        return Err("no person in this conversation".to_string().into());
    };
    let launch = manifest_launches::file_for_person(
        app,
        router,
        headers.clone(),
        deps.org_id,
        user_id,
        document,
        reason,
        &missing,
    )
    .await
    .map_err(launch_error)?;
    Ok(ToolOutcome {
        value: json!({
            "state": launch.state,
            "proposal_id": launch.proposal_id,
            "changes": launch.changes,
            "missing": missing,
        }),
        flow_id: None,
    })
}

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            spec: ToolSpec {
                name: "get_manifest",
                description: "Reads an object of the organization as its YAML manifest, as the person's rights allow. Without name: the names of this kind. Read one before writing a manifest of a kind: it shows the form of its spec. Kinds: the objects of a process (Flow, Function, Rule, NamedRequest, Dashboard, Chart, Notebook, Pipeline, Process, NotifyTemplate, DetectionRule, ObjectSet) and Connector.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "kind": {"type": "string"},
                        "name": {"type": "string", "description": "metadata.name; leave out to list the names"}
                    },
                    "required": ["kind"]
                }),
            },
            summary: |v| {
                let (kind, name) = (shown(&v["kind"]), shown(&v["name"]));
                trace(
                    "ai-trace-manifest",
                    json!({"kind": kind, "name": name}),
                    format!("{kind} \"{name}\" read as YAML"),
                )
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "propose_manifests",
                description: "When the user describes a task to automate: proposes the YAML manifests that do it (several documents separated by ---, apiVersion: pnex.io/v1). Writes nothing: it files one request in \"To validate\" (/proposals), with what changes in each object, and a person decides. Build only on the object types of the installed packs (describe_ontology) and on existing connectors: a missing type, pack or connector goes in `missing`, never in a document. Only the objects of a process: Flow, Function, Rule, NamedRequest, Dashboard, Chart, Notebook, Pipeline, Process, NotifyTemplate, DetectionRule, ObjectSet. A flow is never deployed: a person deploys it. Read the card `manifests` with read_knowledge first.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "documents": {"type": "string", "description": "the YAML manifests"},
                        "reason": {"type": "string", "description": "the task, in one or two sentences, for who decides"},
                        "missing": {"type": "array", "items": {"type": "string"}, "description": "what the org lacks for this task: a type, a pack to install, a connector"}
                    },
                    "required": ["documents", "reason"]
                }),
            },
            summary: |v| {
                let count = v["changes"].as_array().map_or(0, Vec::len);
                trace(
                    "ai-trace-manifests-proposed",
                    json!({"count": count}),
                    format!("{count} objects proposed in To validate"),
                )
            },
        },
    ]
}
