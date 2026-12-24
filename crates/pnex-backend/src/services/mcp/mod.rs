//! MCP server (D245): the OpenAPI spec becomes the tools, served at
//! `POST /api/v1/mcp` (Streamable HTTP, JSON answers, stateless). Only the
//! operations of [`exposure::EXPOSED`] are tools, with one tool per exposed flow of the
//! caller's org (business-automation.md D1427). A call is replayed
//! in-process on the app router with the caller's own `Authorization`, so
//! it gets exactly the caller's rights and the handlers' validation.

pub use pnex_api_contract::exposure;

use std::sync::LazyLock;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Map, Value};
use tower::ServiceExt;

/// Final app router, carried by each request (`App::after_routes`) for the replays.
#[derive(Clone)]
pub struct AppRouter(pub std::sync::Arc<axum::Router>);

/// The same for work no request started, kept in the context. Weak: the router holds the
/// context, and a strong reference would keep both alive for ever.
#[derive(Clone)]
pub struct WeakAppRouter(pub std::sync::Weak<axum::Router>);

/// Protocol revisions this server speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Carried by every replayed request: the caller is a model, not a person at the UI.
/// An extension, so no header of a client can set nor remove it.
#[derive(Clone, Copy)]
pub struct FromMcp;

const COMPONENTS: &str = "#/components/schemas/";
const ORG_HEADER: &str = "X-Org-Id";
/// Largest answer body handed back to the model.
const MAX_ANSWER: usize = 4 * 1024 * 1024;
/// Answer fields never shown to a model, whatever the route (R4, R16).
const REDACTED: &[&str] = &[
    "access_token",
    "api_key",
    "auth_secret",
    "callback_key",
    "device_token",
    "encryption_key",
    "id_token",
    "password",
    "refresh_token",
    "secrets",
    "share_token",
    "token",
];

/// Prefix of the tools of the org's exposed flows (business-automation.md D1427).
pub const FLOW_PREFIX: &str = "flow_";
/// The tool set of the exposed flows: their tools, and these.
pub const FLOWS_SET: &str = "flows";
/// Longest tool name MCP clients take.
const NAME_MAX: usize = 64;

struct Tool {
    method: Method,
    path: String,
    /// `(name, in)` with `in` = `path` | `query` | `header`.
    params: Vec<(String, String)>,
    /// Tags of the operation in the spec.
    tags: Vec<String>,
    def: Value,
}

static TOOLS: LazyLock<Vec<(String, Tool)>> = LazyLock::new(build_tools);

/// `tools/list` answer: every exposed operation, or only those carrying one
/// of `tags` (spec tags) and those of the tool set `only` (D1156), when given.
pub fn tool_list(tags: Option<&[&str]>, only: Option<&[&str]>) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|(_, t)| tags.is_none_or(|w| t.tags.iter().any(|g| w.contains(&g.as_str()))))
        .filter(|(n, _)| only.is_none_or(|o| o.contains(&n.as_str())))
        .map(|(_, t)| t.def.clone())
        .collect()
}

/// The operations of the tool set `name` (D1156); `None` for an unknown set.
pub fn tool_set(name: &str) -> Option<&'static [&'static str]> {
    exposure::SETS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, ops)| *ops)
}

/// One tool per exposed flow the caller may call (D1427), from the org's contract read with
/// the caller's rights: none without an org, or for a caller who may not call flows.
async fn flow_tools(router: &axum::Router, headers: &HeaderMap) -> Vec<(String, Tool)> {
    let Ok(contract) = replay(router, headers, "flows_contract_get", json!({})).await else {
        return Vec::new();
    };
    let schemas = &contract["components"]["schemas"];
    let mut tools = Vec::new();
    for (path, item) in contract["paths"].as_object().into_iter().flatten() {
        for (method, op) in item.as_object().into_iter().flatten() {
            let (Some(id), Ok(method)) = (
                op["operationId"].as_str(),
                Method::from_bytes(method.to_uppercase().as_bytes()),
            ) else {
                continue;
            };
            let name = flow_tool_name(id);
            let mut t = tool(&name, method, path, op, schemas);
            // A flow may write, whatever its method.
            t.def["annotations"]["readOnlyHint"] = false.into();
            t.tags = vec!["flows".into()];
            tools.push((name, t));
        }
    }
    tools
}

/// The definitions of [`flow_tools`], for `tools/list`.
pub async fn flow_tool_list(router: &axum::Router, headers: &HeaderMap) -> Vec<Value> {
    flow_tools(router, headers)
        .await
        .into_iter()
        .map(|(_, t)| t.def)
        .collect()
}

/// `flow_` and the operation id; a long one keeps a hash of the whole, to stay unique.
fn flow_tool_name(id: &str) -> String {
    use sha2::Digest;
    let name = format!("{FLOW_PREFIX}{id}");
    if name.len() <= NAME_MAX {
        return name;
    }
    let hash = hex::encode(sha2::Sha256::digest(name.as_bytes()));
    format!("{}_{}", &name[..NAME_MAX - 9], &hash[..8])
}

fn build_tools() -> Vec<(String, Tool)> {
    let spec: Value = serde_json::from_str(&crate::openapi::spec_json()).expect("spec parses");
    let schemas = &spec["components"]["schemas"];
    let mut tools = Vec::new();
    for (path, item) in spec["paths"].as_object().into_iter().flatten() {
        for (method, op) in item.as_object().into_iter().flatten() {
            let Some(name) = op["operationId"].as_str() else {
                continue;
            };
            if !exposure::EXPOSED.contains(&name) {
                continue;
            }
            let method = Method::from_bytes(method.to_uppercase().as_bytes()).expect("method");
            tools.push((name.to_string(), tool(name, method, path, op, schemas)));
        }
    }
    tools
}

fn tool(name: &str, method: Method, path: &str, op: &Value, schemas: &Value) -> Tool {
    let mut props = Map::new();
    let mut required = Vec::new();
    let mut params = Vec::new();
    for p in op["parameters"].as_array().into_iter().flatten() {
        let (Some(pname), Some(loc)) = (p["name"].as_str(), p["in"].as_str()) else {
            continue;
        };
        let mut schema = p["schema"].clone();
        let org = loc == "header" && pname.eq_ignore_ascii_case(ORG_HEADER);
        let doc = match (p["description"].as_str(), org) {
            (_, true) => Some(
                "Id of the organisation (see `user_info_get`); defaults to the \
                 X-Org-Id header of the MCP connection."
                    .to_string(),
            ),
            (Some(d), _) => Some(d.to_string()),
            _ => None,
        };
        if let (Some(d), Some(obj)) = (doc, schema.as_object_mut()) {
            obj.insert("description".into(), d.into());
        }
        props.insert(pname.to_string(), schema);
        if p["required"] == true && !org {
            required.push(pname.to_string());
        }
        params.push((pname.to_string(), loc.to_string()));
    }
    if let Some(body) = op["requestBody"].as_object() {
        props.insert(
            "body".into(),
            body["content"]["application/json"]["schema"].clone(),
        );
        if body.get("required") == Some(&Value::Bool(true)) {
            required.push("body".into());
        }
    }
    let mut input = json!({ "type": "object", "properties": props, "required": required });
    let defs = defs_of(&input, schemas);
    if !defs.is_empty() {
        input["$defs"] = Value::Object(defs);
    }
    rewrite_refs(&mut input);

    let summary = op["summary"].as_str().unwrap_or(name);
    let mut description = match op["description"].as_str() {
        Some(d) => format!("{summary}\n\n{d}"),
        None => summary.to_string(),
    };
    // Temporal semantics (D899): tells the model whether `as_of` holds.
    if let Some(sem) = op["x-pnex-as-of"].as_str().filter(|s| *s != "current_only") {
        description.push_str(&format!("\n\nTemporal semantics: {sem}."));
    }
    let read_only = method == Method::GET || path.ends_with("/query");
    Tool {
        def: json!({
            "name": name,
            "title": summary,
            "description": description,
            "inputSchema": input,
            "annotations": { "readOnlyHint": read_only, "destructiveHint": false },
        }),
        method,
        path: path.to_string(),
        params,
        tags: op["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str().map(str::to_string))
            .collect(),
    }
}

/// Component schemas reached from `value`, transitively.
fn defs_of(value: &Value, schemas: &Value) -> Map<String, Value> {
    let mut pending = Vec::new();
    refs(value, &mut pending);
    let mut defs = Map::new();
    while let Some(name) = pending.pop() {
        if defs.contains_key(&name) {
            continue;
        }
        let def = schemas[&name].clone();
        refs(&def, &mut pending);
        defs.insert(name, def);
    }
    defs
}

fn refs(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                match v.as_str().and_then(|r| r.strip_prefix(COMPONENTS)) {
                    Some(name) if k == "$ref" => out.push(name.to_string()),
                    _ => refs(v, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| refs(v, out)),
        _ => {}
    }
}

fn rewrite_refs(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                match v {
                    Value::String(r) if k == "$ref" => {
                        if let Some(name) = r.strip_prefix(COMPONENTS) {
                            *r = format!("#/$defs/{name}");
                        }
                    }
                    _ => rewrite_refs(v),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(rewrite_refs),
        _ => {}
    }
}

/// JSON-RPC error of a `tools/call` that never reached a handler.
pub type CallError = (i64, String);

/// `tools/call`: replays the operation with the caller's credentials and
/// answers the MCP tool result (`isError` on a non-2xx).
pub async fn call(
    router: axum::Router,
    headers: &HeaderMap,
    params: &Value,
) -> Result<Value, CallError> {
    let name = params["name"].as_str().unwrap_or_default();
    let unknown = || (-32602, format!("unknown tool `{name}`"));
    let flows = match name.starts_with(FLOW_PREFIX) {
        true => flow_tools(&router, headers).await,
        false => Vec::new(),
    };
    let (_, tool) = TOOLS
        .iter()
        .chain(&flows)
        .find(|(n, _)| n == name)
        .ok_or_else(unknown)?;
    let req = request(tool, params, headers)?;
    let res = router.oneshot(req).await.expect("router is infallible");
    let status = res.status();
    let text = match axum::body::to_bytes(res.into_body(), MAX_ANSWER).await {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(mut v) => {
                redact(&mut v);
                v.to_string()
            }
            Err(_) => String::from_utf8_lossy(&bytes).into_owned(),
        },
        Err(_) => format!("answer larger than {MAX_ANSWER} bytes, narrow the request"),
    };
    let text = match (status.is_success(), text.is_empty()) {
        (true, false) => text,
        (true, true) => format!("HTTP {}", status.as_u16()),
        (false, _) => format!("HTTP {}: {text}", status.as_u16()),
    };
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "isError": !status.is_success(),
    }))
}

/// Replays the exposed operation `name` with the caller's credentials: its JSON answer, or
/// a JSON-RPC error carrying the HTTP status and body of a refusal.
async fn replay(
    router: &axum::Router,
    headers: &HeaderMap,
    name: &str,
    args: Value,
) -> Result<Value, CallError> {
    let (_, tool) = TOOLS
        .iter()
        .find(|(n, _)| n == name)
        .ok_or((-32603, format!("tool `{name}` not exposed")))?;
    let req = request(tool, &json!({ "arguments": args }), headers)?;
    let res = router
        .clone()
        .oneshot(req)
        .await
        .expect("router is infallible");
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), MAX_ANSWER)
        .await
        .map_err(|_| (-32603, format!("answer larger than {MAX_ANSWER} bytes")))?;
    if !status.is_success() {
        let body = String::from_utf8_lossy(&bytes);
        return Err((-32603, format!("HTTP {}: {body}", status.as_u16())));
    }
    serde_json::from_slice(&bytes).map_err(|e| (-32603, e.to_string()))
}

/// Instructions read per page by the prompts.
const SKILLS_PAGE: i64 = 100;

/// The active version of an instruction listed by `instructions_list`.
async fn active_version(
    router: &axum::Router,
    headers: &HeaderMap,
    item: &Value,
) -> Result<Value, CallError> {
    let args = json!({ "id": item["id"], "number": item["active_number"] });
    replay(router, headers, "instructions_versions_get", args).await
}

/// `prompts/list` (D1157, D1174): the skills and prompts of the caller's org that have an
/// active text, read through their own routes, so with the caller's rights
/// (`instructions:read`). A prompt lists its parameters as arguments.
pub async fn prompt_list(router: &axum::Router, headers: &HeaderMap) -> Result<Value, CallError> {
    let mut prompts = Vec::new();
    let mut offset = 0;
    loop {
        let args = json!({ "limit": SKILLS_PAGE, "offset": offset });
        let page = replay(router, headers, "instructions_list", args).await?;
        let results = page["results"].as_array().cloned().unwrap_or_default();
        for item in results.iter().filter(|s| !s["active_number"].is_null()) {
            let mut prompt = json!({
                "name": item["name"],
                "title": item["name"],
                "description": item["description"],
            });
            if item["kind"] == "prompt" {
                let version = active_version(router, headers, item).await?;
                let arguments: Vec<Value> = version["params"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| {
                        json!({
                            "name": p["name"],
                            "description": p["description"],
                            "required": !p["optional"].as_bool().unwrap_or(false),
                        })
                    })
                    .collect();
                prompt["arguments"] = Value::Array(arguments);
            }
            prompts.push(prompt);
        }
        offset += SKILLS_PAGE;
        if results.is_empty() || offset >= page["count"].as_i64().unwrap_or(0) {
            break;
        }
    }
    Ok(json!({ "prompts": prompts }))
}

/// `prompts/get` (D1157, D1174): the active text of the instruction named `name`, as one
/// user message. A prompt renders its `arguments` as tagged data (D1173).
pub async fn prompt_get(
    router: &axum::Router,
    headers: &HeaderMap,
    params: &Value,
) -> Result<Value, CallError> {
    let name = params["name"].as_str().unwrap_or_default();
    let found = replay(
        router,
        headers,
        "instructions_list",
        json!({ "search": name }),
    )
    .await?;
    let item = found["results"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["name"] == name && !s["active_number"].is_null())
        .ok_or((-32602, format!("unknown prompt `{name}`")))?;
    let version = active_version(router, headers, item).await?;
    let body = version["body"].as_str().unwrap_or_default();
    let text = if item["kind"] == "prompt" {
        let declared: Vec<pnex_core::named_query::NamedParam> =
            serde_json::from_value(version["params"].clone())
                .map_err(|e| (-32603, e.to_string()))?;
        let empty = Map::new();
        let given = params["arguments"].as_object().unwrap_or(&empty);
        let rendered = pnex_core::ai_instructions::render(body, &declared, given)
            .map_err(|e| (-32602, format!("{}: argument `{}`", e.code, e.name)))?;
        format!("{}\n\n{rendered}", pnex_core::ai_instructions::PARAM_RULE)
    } else {
        body.to_string()
    };
    Ok(json!({
        "description": item["description"],
        "messages": [{ "role": "user", "content": { "type": "text", "text": text } }],
    }))
}

/// The HTTP request of a tool call. Sync: the query serializer is not Send.
fn request(tool: &Tool, params: &Value, headers: &HeaderMap) -> Result<Request<Body>, CallError> {
    let empty = Map::new();
    let args = params["arguments"].as_object().unwrap_or(&empty);

    let mut path = tool.path.clone();
    let mut query = form_urlencoded::Serializer::new(String::new());
    let mut req = Request::builder()
        .method(tool.method.clone())
        .extension(crate::auth::McpCall);
    let mut org_set = false;
    // The org of an `/orgs/{id}…` path is the org of the call (SEC-75).
    let path_org = tool
        .path
        .starts_with(pnex_api_contract::ORG_PATH_PREFIX)
        .then(|| args.get("id").filter(|v| !v.is_null()).map(scalar))
        .flatten();
    for (pname, loc) in &tool.params {
        let Some(value) = args.get(pname).filter(|v| !v.is_null()) else {
            if loc == "path" {
                return Err((-32602, format!("missing argument `{pname}`")));
            }
            continue;
        };
        match loc.as_str() {
            "path" => {
                let raw = scalar(value);
                let enc = utf8_percent_encode(&raw, NON_ALPHANUMERIC).to_string();
                path = path.replace(&format!("{{{pname}}}"), &enc);
            }
            "query" => match value {
                Value::Array(items) => items.iter().for_each(|v| {
                    query.append_pair(pname, &scalar(v));
                }),
                v => {
                    query.append_pair(pname, &scalar(v));
                }
            },
            _ => {
                let org = pname.eq_ignore_ascii_case(ORG_HEADER);
                if org && path_org.is_some() {
                    continue;
                }
                org_set |= org;
                req = req.header(pname.as_str(), scalar(value));
            }
        }
    }
    if let Some(org) = &path_org {
        req = req.header(ORG_HEADER, org.as_str());
    } else if let (false, Some(org)) = (org_set, headers.get(ORG_HEADER)) {
        req = req.header(ORG_HEADER, org);
    }
    if let Some(auth) = headers.get(header::AUTHORIZATION) {
        req = req.header(header::AUTHORIZATION, auth);
    }
    let qs = query.finish();
    let uri = if qs.is_empty() {
        path
    } else {
        format!("{path}?{qs}")
    };
    let body = match args.get("body") {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    req.uri(uri)
        .extension(FromMcp)
        .body(body)
        .map_err(|e| (-32602, format!("invalid arguments: {e}")))
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

fn redact(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if REDACTED.contains(&k.as_str()) && !v.is_null() {
                    *v = Value::String("[redacted]".into());
                } else {
                    redact(v);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_hides_secrets_at_any_depth() {
        let mut v = json!({"results": [{"device_token": "abc", "name": "x", "api_key": null}]});
        redact(&mut v);
        assert_eq!(v["results"][0]["device_token"], "[redacted]");
        assert_eq!(v["results"][0]["name"], "x");
        assert!(v["results"][0]["api_key"].is_null());
    }

    #[test]
    fn org_routes_send_the_path_org() {
        let (_, tool) = TOOLS
            .iter()
            .find(|(n, _)| n == "orgs_get")
            .expect("orgs_get exposed");
        let mut headers = HeaderMap::new();
        headers.insert(ORG_HEADER, "3".parse().unwrap());
        for args in [json!({"id": 5}), json!({"id": 5, "X-Org-Id": 9})] {
            let req = request(tool, &json!({ "arguments": args }), &headers).unwrap();
            let sent: Vec<_> = req.headers().get_all(ORG_HEADER).iter().collect();
            assert_eq!(sent, ["5"], "{args}");
        }
    }

    #[test]
    fn flow_tools_have_their_own_names() {
        assert!(TOOLS.iter().all(|(n, _)| !n.starts_with(FLOW_PREFIX)));
        assert_eq!(flow_tool_name("post_orders"), "flow_post_orders");
        let long = flow_tool_name(&"post_a".repeat(20));
        assert_eq!(long.len(), NAME_MAX);
        assert_ne!(long, flow_tool_name(&"post_b".repeat(20)));
    }

    #[test]
    fn tool_schemas_are_self_contained() {
        for (name, tool) in TOOLS.iter() {
            let text = tool.def["inputSchema"].to_string();
            assert!(!text.contains(COMPONENTS), "{name}: dangling component ref");
            let mut local = Vec::new();
            collect_local(&tool.def["inputSchema"], &mut local);
            for r in local {
                assert!(
                    tool.def["inputSchema"]["$defs"].get(&r).is_some(),
                    "{name}: #/$defs/{r} missing"
                );
            }
        }
    }

    fn collect_local(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => map.iter().for_each(|(k, v)| {
                match v.as_str().and_then(|r| r.strip_prefix("#/$defs/")) {
                    Some(name) if k == "$ref" => out.push(name.to_string()),
                    _ => collect_local(v, out),
                }
            }),
            Value::Array(items) => items.iter().for_each(|v| collect_local(v, out)),
            _ => {}
        }
    }
}
