//! MCP server (D245), served at `POST /api/v1/mcp` (Streamable HTTP, JSON answers,
//! stateless). Its surface is two tools (api.md D1526): `search` finds operations of the API
//! ([`signatures`]), `execute` runs a script that calls them ([`script`]). Only the operations
//! of [`exposure::EXPOSED`] exist here, and one per exposed flow of the caller's org
//! (business-automation.md D1427). A call is replayed in-process on the app router with the
//! caller's own `Authorization`, so it gets exactly the caller's rights and the handlers'
//! validation.

pub mod script;
pub mod signatures;

pub use pnex_api_contract::exposure;

use std::sync::{Arc, LazyLock};

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use pnex_api_contract::iam::Access;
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

/// Prefix of the operations of the org's exposed flows (business-automation.md D1427).
pub const FLOW_PREFIX: &str = "flow_";
/// Longest name of such an operation.
const NAME_MAX: usize = 64;

/// An operation a script may call.
pub struct Operation {
    pub name: String,
    method: Method,
    path: String,
    /// `(name, in)` with `in` = `path` | `query` | `header`.
    params: Vec<(String, String)>,
    /// Who may call it; an exposed flow answers for itself.
    access: Option<Access>,
    /// It changes something, as far as its permission tells.
    pub writes: bool,
    /// It answers content from outside the org (D1530).
    pub external: bool,
    /// The operation in its spec, and the component schemas of that spec.
    op: Value,
    schemas: Arc<Value>,
}

static OPERATIONS: LazyLock<Vec<Arc<Operation>>> = LazyLock::new(|| {
    let spec: Value = serde_json::from_str(&crate::openapi::spec_json()).expect("spec parses");
    operations(&spec, |id| {
        exposure::EXPOSED.contains(&id).then(|| id.to_string())
    })
});

impl Operation {
    /// An update that takes the version its caller read, and was given none.
    fn unversioned(&self, args: &Value) -> bool {
        const VERSION: &str = "expected_version";
        if !matches!(self.method, Method::PUT | Method::PATCH) {
            return false;
        }
        const REVISION: &str = "expected_revision";
        let mut params = self.op["parameters"].as_array().into_iter().flatten();
        if params.any(|p| p["name"] == REVISION) {
            return args[REVISION].is_null();
        }
        let body = &self.op["requestBody"]["content"]["application/json"]["schema"];
        let named = body["$ref"].as_str().and_then(|r| r.rsplit('/').next());
        let body = named.map_or(body, |name| &self.schemas[name]);
        let kind = &body["properties"][VERSION]["type"];
        // The version of an external system is a text, and its first write has none.
        let ours = kind == "integer"
            || kind
                .as_array()
                .is_some_and(|t| t.contains(&"integer".into()));
        ours && args["body"][VERSION].is_null()
    }

    /// May someone with `grants` call it? The handler decides again.
    fn allowed(&self, grants: &crate::services::iam::Grants) -> bool {
        match self.access {
            Some(Access::Org(permission)) => grants.can(permission),
            Some(Access::User) | None => true,
            _ => false,
        }
    }
}

/// The operations of `spec` that `name` names.
fn operations(spec: &Value, name: impl Fn(&str) -> Option<String>) -> Vec<Arc<Operation>> {
    let schemas = Arc::new(spec["components"]["schemas"].clone());
    let mut all = Vec::new();
    for (path, item) in spec["paths"].as_object().into_iter().flatten() {
        for (method, op) in item.as_object().into_iter().flatten() {
            let (Some(name), Ok(method)) = (
                op["operationId"].as_str().and_then(&name),
                Method::from_bytes(method.to_uppercase().as_bytes()),
            ) else {
                continue;
            };
            let access = pnex_api_contract::iam::operation(&name);
            let reads = method == Method::GET
                || path.ends_with("/query")
                || matches!(access, Some(Access::Org(p)) if p.ends_with(":read"));
            let params = op["parameters"].as_array().into_iter().flatten();
            all.push(Arc::new(Operation {
                writes: !reads,
                external: exposure::EXTERNAL.contains(&name.as_str()),
                params: params
                    .filter_map(|p| Some((p["name"].as_str()?.into(), p["in"].as_str()?.into())))
                    .collect(),
                name,
                method,
                path: path.clone(),
                access,
                op: op.clone(),
                schemas: schemas.clone(),
            }));
        }
    }
    all
}

/// One operation per exposed flow the caller may call (D1427), from the org's contract read
/// with the caller's rights: none for a caller who may not call flows.
async fn flow_operations(router: &axum::Router, headers: &HeaderMap) -> Vec<Arc<Operation>> {
    let Ok(contract) = replay(router, headers, "flows_contract_get", json!({})).await else {
        return Vec::new();
    };
    let mut all = operations(&contract, |id| Some(flow_operation_name(id)));
    for op in all.iter_mut().filter_map(Arc::get_mut) {
        // A flow may write and may answer anything, whatever its method.
        (op.writes, op.external) = (true, true);
    }
    all
}

/// The operation `name`, when the caller may know it.
pub async fn operation(
    router: &axum::Router,
    headers: &HeaderMap,
    name: &str,
) -> Option<Arc<Operation>> {
    let flows = match name.starts_with(FLOW_PREFIX) {
        true => flow_operations(router, headers).await,
        false => Vec::new(),
    };
    let mut all = OPERATIONS.iter().chain(&flows);
    all.find(|op| op.name == name).cloned()
}

/// `flow_` and the operation id; a long one keeps a hash of the whole, to stay unique.
fn flow_operation_name(id: &str) -> String {
    use sha2::Digest;
    let name = format!("{FLOW_PREFIX}{id}");
    if name.len() <= NAME_MAX {
        return name;
    }
    let hash = hex::encode(sha2::Sha256::digest(name.as_bytes()));
    format!("{}_{}", &name[..NAME_MAX - 9], &hash[..8])
}

/// The two tools of `tools/list` (D1526).
pub fn tools() -> Value {
    json!([
        {
            "name": "search",
            "title": "Find operations of the PneX API",
            "description": "Finds operations of the PneX API by what they do, and answers their TypeScript signatures, to call from a script of `execute`. Write a few English words (`create a link between two objects`) or the exact name of an operation. Only what you may call is found.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "English words, or the name of an operation" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": signatures::FOUND_MAX, "description": "Signatures to answer, 5 by default" },
                    "org": { "type": "integer", "description": ORG_ARGUMENT }
                },
                "required": ["query"]
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false }
        },
        {
            "name": "execute",
            "title": "Run a script on the PneX API",
            "description": EXECUTE,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": { "type": "string", "description": "Body of an async JavaScript function" },
                    "org": { "type": "integer", "description": ORG_ARGUMENT }
                },
                "required": ["script"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false }
        }
    ])
}

const ORG_ARGUMENT: &str =
    "Id of the organisation; needed only if you are in several and the connection names none";

const EXECUTE: &str = "\
Runs a JavaScript script that calls the PneX API with your own account and rights. The script is the body of an async function: `const page = await pnex.call(\"ontology_query\", { body: { type_key: \"case\", limit: 200 } }); console.log(page.rows.map((r) => r.object.title))`. Find the operations and their arguments with `search` first.
You see only what the script prints with `console.log` or returns: filter and count in the script, print little. Chain and loop in one script rather than in many.
A refused call throws an error with `code`, `status`, `description` and `args`. An update needs the version you read: `version` in `body.expected_version`, or `revision` in `expected_revision`, as its signature says.
Once a script has read content from outside (mail, web page, document, transcript, answer of a flow), its writes are not done: each becomes a proposal a person decides, and the call answers `{ held: true, proposal }` with no `id`.
Limits: 55 seconds, 200 calls, 64 KB printed. There is no network, file, timer or module. The answer is what was printed, then a JSON `trace` of the calls: `link` opens what a write made, give it to the person.";

/// A tool result of these texts, the empty ones left out.
fn tool_result(texts: &[&str], failed: bool) -> Value {
    let texts = texts.iter().filter(|t| !t.is_empty());
    let content: Vec<_> = texts
        .map(|t| json!({ "type": "text", "text": t }))
        .collect();
    json!({ "content": content, "isError": failed })
}

/// `tools/call`: `search` or `execute`, in the org of `caller`.
pub async fn call(
    caller: &script::Caller<'_>,
    name: &str,
    args: &Value,
) -> Result<Value, CallError> {
    let text = |key: &str| {
        let text = args[key].as_str().filter(|t| !t.trim().is_empty());
        text.ok_or((-32602, format!("missing argument `{key}`")))
    };
    match name {
        "search" => {
            let query = text("query")?;
            let limit = args["limit"]
                .as_u64()
                .map_or(signatures::FOUND_DEFAULT, |n| n as usize);
            let mut all = flow_operations(&caller.router, &caller.headers).await;
            all.extend(OPERATIONS.iter().cloned());
            all.retain(|op| op.allowed(&caller.org.grants));
            let found = signatures::find(&all, query);
            let limit = limit.clamp(1, signatures::FOUND_MAX);
            Ok(tool_result(&[&signatures::text(&found, limit)], false))
        }
        "execute" => Ok(script::execute(caller, text("script")?).await),
        _ => Err((-32602, format!("unknown tool `{name}`"))),
    }
}

/// The orgs of a user, by id and name.
pub async fn orgs_of(
    db: &sea_orm::DatabaseConnection,
    user: i64,
) -> Result<Vec<(i64, String)>, CallError> {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
    let sql = "SELECT o.id, o.name FROM organizations o \
               JOIN organization_members m ON m.org_id = o.id WHERE m.user_id = $1 ORDER BY o.id";
    let query = Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, [user.into()]);
    let read = async {
        let rows = db.query_all_raw(query).await?;
        let rows = rows
            .iter()
            .map(|r| Ok((r.try_get("", "id")?, r.try_get("", "name")?)));
        rows.collect::<Result<_, sea_orm::DbErr>>()
    };
    read.await.map_err(|e| {
        tracing::error!(error = %e, "orgs of an MCP caller not read");
        (-32603, "the organisations could not be read".to_string())
    })
}

/// JSON-RPC error of a `tools/call` that never reached a handler.
pub type CallError = (i64, String);

/// What a replayed operation answered.
pub struct Answered {
    pub status: StatusCode,
    /// The JSON body without its secrets, the text of another body, null for none.
    pub body: Value,
}

/// Replays `op` with the caller's credentials.
pub async fn run(
    router: &axum::Router,
    headers: &HeaderMap,
    op: &Operation,
    args: &Value,
) -> Result<Answered, CallError> {
    send(router, request(op, args, headers)?).await
}

/// [`run`] for a call a person accepted: it is theirs, no longer the AI client's.
pub async fn accepted(
    router: &axum::Router,
    headers: &HeaderMap,
    op: &Operation,
    args: &Value,
) -> Result<Answered, CallError> {
    let mut req = request(op, args, headers)?;
    req.extensions_mut().remove::<crate::auth::McpCall>();
    req.extensions_mut().remove::<FromMcp>();
    send(router, req).await
}

async fn send(router: &axum::Router, mut req: Request<Body>) -> Result<Answered, CallError> {
    // As `App::after_routes` does for a request of the edge: some routes replay in turn.
    let replay = AppRouter(std::sync::Arc::new(router.clone()));
    req.extensions_mut().insert(replay);
    let res = router.clone().oneshot(req).await;
    let res = res.expect("router is infallible");
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), MAX_ANSWER)
        .await
        .map_err(|_| {
            let why = format!("answer larger than {MAX_ANSWER} bytes, narrow the request");
            (-32603, why)
        })?;
    let mut body = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) if bytes.is_empty() => Value::Null,
        Err(_) => String::from_utf8_lossy(&bytes).into_owned().into(),
    };
    redact(&mut body);
    Ok(Answered { status, body })
}

/// Replays the exposed operation `name` with the caller's credentials: its JSON answer, or
/// a JSON-RPC error carrying the HTTP status and body of a refusal.
async fn replay(
    router: &axum::Router,
    headers: &HeaderMap,
    name: &str,
    args: Value,
) -> Result<Value, CallError> {
    let op = OPERATIONS
        .iter()
        .find(|op| op.name == name)
        .ok_or((-32603, format!("operation `{name}` not exposed")))?;
    let Answered { status, body } = run(router, headers, op, &args).await?;
    if !status.is_success() {
        return Err((-32603, format!("HTTP {}: {body}", status.as_u16())));
    }
    Ok(body)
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

/// The HTTP request of a call. Sync: the query serializer is not Send.
fn request(op: &Operation, args: &Value, headers: &HeaderMap) -> Result<Request<Body>, CallError> {
    let empty = Map::new();
    let args = args.as_object().unwrap_or(&empty);

    let mut path = op.path.clone();
    let mut query = form_urlencoded::Serializer::new(String::new());
    let mut req = Request::builder()
        .method(op.method.clone())
        .extension(crate::auth::McpCall);
    let mut org_set = false;
    // The org of an `/orgs/{id}…` path is the org of the call (SEC-75).
    let path_org = op
        .path
        .starts_with(pnex_api_contract::ORG_PATH_PREFIX)
        .then(|| args.get("id").filter(|v| !v.is_null()).map(scalar))
        .flatten();
    for (pname, loc) in &op.params {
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
        let op = OPERATIONS.iter().find(|op| op.name == "orgs_get");
        let op = op.expect("orgs_get exposed");
        let mut headers = HeaderMap::new();
        headers.insert(ORG_HEADER, "3".parse().unwrap());
        for args in [json!({"id": 5}), json!({"id": 5, "X-Org-Id": 9})] {
            let req = request(op, &args, &headers).unwrap();
            let sent: Vec<_> = req.headers().get_all(ORG_HEADER).iter().collect();
            assert_eq!(sent, ["5"], "{args}");
        }
    }

    #[test]
    fn flow_operations_have_their_own_names() {
        assert_eq!(OPERATIONS.len(), exposure::EXPOSED.len());
        assert!(OPERATIONS
            .iter()
            .all(|op| !op.name.starts_with(FLOW_PREFIX)));
        assert_eq!(flow_operation_name("post_orders"), "flow_post_orders");
        let long = flow_operation_name(&"post_a".repeat(20));
        assert_eq!(long.len(), NAME_MAX);
        assert_ne!(long, flow_operation_name(&"post_b".repeat(20)));
    }

    #[test]
    fn reads_are_told_from_writes() {
        let writes = |name: &str| {
            let op = OPERATIONS.iter().find(|op| op.name == name);
            op.unwrap_or_else(|| panic!("{name} exposed")).writes
        };
        for read in [
            "user_info_get",
            "ontology_query",
            "ontology_external_ids_resolve",
        ] {
            assert!(!writes(read), "{read}");
        }
        for write in [
            "ontology_objects_create",
            "ontology_links_close",
            "docs_rename",
        ] {
            assert!(writes(write), "{write}");
        }
    }
}
