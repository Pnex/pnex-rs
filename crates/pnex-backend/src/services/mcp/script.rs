//! `execute` (api.md D1527–D1530): runs a JavaScript text in a sandbox process and answers
//! its `pnex.call`. The script is written by a model and may obey a text it read: the process
//! has no environment, no network and no file, and everything it asks is checked here.
//!
//! A write is run at once with the caller's rights, as every call through the MCP, until the
//! script reads content from outside the org. From then on each write becomes a proposal
//! a person decides.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::http::HeaderMap;
use loco_rs::app::AppContext;
use pnex_api_contract::iam::Access;
use pnex_core::err_codes;
use pnex_core::mcp_script::{Answer, Limit, Out, Start};
use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use super::{Operation, ORG_HEADER};
use crate::auth::OrgContext;
use crate::services::compute_limits::{self, Saturated};
use crate::services::flow::FlowSettings;
use crate::services::flow_supervisor::resolve_program;
use crate::services::ontology::proposals;

/// Start to end, answers included: below what MCP clients wait for a tool.
const TIME_MAX: Duration = Duration::from_secs(55);
const CPU_MAX_MS: u64 = 5_000;
const OUTPUT_MAX: usize = 64 * 1024;
const CALLS_MAX: usize = 200;
/// All a script sends, arguments of its calls included: a line of it is held in memory here.
const SENT_MAX: u64 = 16 * 1024 * 1024;
/// Memory the process may write, above the heap of its engine.
const MEMORY_MAX: u64 = 256 * 1024 * 1024;
const OPEN_FILES: u64 = 32;
/// Scripts one person runs at once on this server.
const PER_USER: usize = 2;

/// What a script gets for a write that waits.
const HELD: &str = "NOT WRITTEN: this script read content from outside, so a person decides \
     this write in PneX (To validate). Do not retry it.";

/// Where a script runs, and for whom.
pub struct Caller<'a> {
    pub ctx: &'a AppContext,
    pub org: &'a OrgContext,
    pub router: Arc<axum::Router>,
    /// The caller's own, with the org of the script.
    pub headers: HeaderMap,
}

/// A slot of [`PER_USER`], given back when it drops.
struct Slot(i64);

static RUNNING: LazyLock<Mutex<HashMap<i64, usize>>> = LazyLock::new(Mutex::default);

impl Slot {
    fn take(user: i64) -> Result<Self, Saturated> {
        let mut all = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        let mine = all.entry(user).or_default();
        if *mine >= PER_USER {
            return Err(Saturated {
                pool: "mcp-script (yours)",
            });
        }
        *mine += 1;
        Ok(Self(user))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut all = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = all.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.0);
            }
        }
    }
}

/// A refusal the script reads: a machine code, its `args`, an English description.
fn refusal(code: &str, description: impl Into<String>, args: Value) -> Value {
    json!({ "code": code, "description": description.into(), "args": args })
}

/// One script, from its start to its end.
struct Session<'a> {
    caller: &'a Caller<'a>,
    id: Uuid,
    calls: usize,
    /// It read content from outside the org.
    tainted: bool,
    trace: Vec<Value>,
}

/// Runs `script`: the tool result of `tools/call`.
pub async fn execute(caller: &Caller<'_>, script: &str) -> Value {
    let mut session = Session {
        caller,
        id: Uuid::new_v4(),
        calls: 0,
        tainted: false,
        trace: Vec::new(),
    };
    let ended = match session.start(script).await {
        Ok(ended) => ended,
        Err(error) => return super::tool_result(&[&json!({ "error": error }).to_string()], true),
    };
    let Out::End {
        output,
        error,
        limit,
    } = ended
    else {
        unreachable!("a script ends with its last line");
    };
    let error = limit
        .map(|limit| {
            let why = match limit {
                Limit::Cpu => "the script computed for too long",
                Limit::Output => "the script printed too much: print less, or a summary",
                Limit::Calls => "the script made too many calls",
                Limit::Time => "the script took too long",
                Limit::Memory => "the script used too much memory",
            };
            let why = format!("{why}. What the trace shows as done stays done.");
            refusal(err_codes::MCP_SCRIPT_LIMIT, why, json!({ "limit": limit }))
        })
        .or(error.map(Value::String));
    tracing::info!(script = %session.id, org = caller.org.org.id, user = caller.org.auth.user.id,
        calls = session.calls, tainted = session.tainted, ?limit, "MCP script ended");
    let failed = error.is_some();
    let mut report = json!({ "trace": session.trace });
    if let Some(error) = error {
        report["error"] = error;
    }
    super::tool_result(&[&output, &report.to_string()], failed)
}

impl Session<'_> {
    async fn start(&mut self, script: &str) -> Result<Out, Value> {
        let busy = |s: Saturated| refusal(err_codes::SERVER_BUSY, s.to_string(), json!({}));
        let _mine = Slot::take(self.caller.org.auth.user.id).map_err(busy)?;
        let _slot = compute_limits::mcp_script().acquire().await.map_err(busy)?;
        let mut child = spawn(self.caller.ctx).map_err(|e| {
            tracing::error!(error = %e, "the sandbox of an MCP script did not start");
            refusal(
                err_codes::MCP_SCRIPT_UNAVAILABLE,
                "scripts cannot run now",
                json!({}),
            )
        })?;
        let ended = tokio::time::timeout(TIME_MAX, self.serve(&mut child, script)).await;
        let stopped = |limit| Out::End {
            output: String::new(),
            error: None,
            limit: Some(limit),
        };
        // Killed with its handle, whatever it still does.
        Ok(match ended {
            Ok(Ok(end)) => end,
            Ok(Err(limit)) => stopped(limit),
            Err(_) => stopped(Limit::Time),
        })
    }

    /// Answers the script until its last line.
    async fn serve(&mut self, child: &mut tokio::process::Child, code: &str) -> Result<Out, Limit> {
        // A pipe that breaks or a line that is none: the process died, over its memory.
        let died = |_| Limit::Memory;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Limit::Memory);
        };
        let mut lines = BufReader::new(stdout.take(SENT_MAX)).lines();
        let mut line = json!(Start {
            script: code.into(),
            cpu_ms: CPU_MAX_MS,
            output_max: OUTPUT_MAX,
        })
        .to_string();
        loop {
            line.push('\n');
            stdin.write_all(line.as_bytes()).await.map_err(died)?;
            let next = lines.next_line().await.map_err(died)?;
            let next = next.ok_or(Limit::Memory)?;
            match serde_json::from_str(&next).map_err(|_| Limit::Memory)? {
                Out::Call { operation, args } => {
                    self.calls += 1;
                    if self.calls > CALLS_MAX {
                        return Err(Limit::Calls);
                    }
                    let answer = match self.call(&operation, args).await {
                        Ok(v) => Answer::Ok(v),
                        Err(v) => Answer::Error(v),
                    };
                    line = json!(answer).to_string();
                }
                end => return Ok(end),
            }
        }
    }

    /// One `pnex.call`: what the script gets, or the error it can catch.
    async fn call(&mut self, name: &str, args: Value) -> Result<Value, Value> {
        let Caller {
            router, headers, ..
        } = self.caller;
        let Some(op) = super::operation(router, headers, name).await else {
            let why = format!("no operation `{name}`: find one with the tool `search`");
            let args = json!({ "operation": name });
            self.log(name, "refused", None);
            return Err(refusal(err_codes::MCP_OPERATION_UNKNOWN, why, args));
        };
        // Before it runs: even an error may carry content from outside. A flow writes and
        // answers content: the first one still runs.
        let held = self.tainted && op.writes;
        self.tainted |= op.external;
        if op.unversioned(&args) {
            self.log(name, "refused", None);
            let why = "give the version you read in `body.expected_version`, or the `revision` you read in \
                       `expected_revision`";
            let args = json!({ "operation": name });
            return Err(refusal(err_codes::MCP_VERSION_REQUIRED, why, args));
        }
        if held {
            return self.hold(&op, args).await;
        }
        let answered = super::run(router, headers, &op, &args).await;
        let answered = answered.map_err(|(_, why)| {
            self.log(name, "refused", None);
            refusal(err_codes::REQUEST_INVALID, why, json!({}))
        })?;
        let status = answered.status.as_u16();
        let id = op.writes.then(|| answered.body["id"].clone());
        let id = id.filter(|id| !id.is_null());
        let page = id.as_ref().and_then(|id| {
            let id = id.as_str().map_or_else(|| id.to_string(), String::from);
            pnex_core::pages::written_page(&op.path, &id)
        });
        self.log(name, status, id);
        self.link(page);
        if answered.status.is_success() {
            return Ok(answered.body);
        }
        // The body of a refusal is an `ErrorDetail`, whose code is `error`.
        let mut error = match answered.body {
            Value::Object(m) => Value::Object(m),
            other => json!({ "description": other }),
        };
        error["status"] = status.into();
        if let Some(code) = error.get("error").cloned() {
            error["code"] = code;
        }
        Err(error)
    }

    /// Files a write as a proposal: a person reads its exact arguments and accepts it with
    /// their own rights.
    async fn hold(&mut self, op: &Operation, args: Value) -> Result<Value, Value> {
        let org = &self.caller.org;
        let refused =
            |code: &str, why: &str| Err(refusal(code, why, json!({ "operation": op.name })));
        let request = super::request(op, &args, &self.caller.headers);
        let request =
            request.map_err(|(_, why)| refusal(err_codes::REQUEST_INVALID, why, json!({})))?;
        let here = request.headers().get(ORG_HEADER) == self.caller.headers.get(ORG_HEADER);
        // The account of the caller, or another org: no one of this org decides on it.
        let in_org = match op.access {
            Some(Access::Org(permission)) => {
                if !org.can(permission) {
                    self.log(&op.name, "refused", None);
                    return refused(err_codes::ACCESS_DENIED, permission);
                }
                here
            }
            // An exposed flow: its contract gave it to this caller.
            None => here,
            _ => false,
        };
        if !in_org {
            self.log(&op.name, "refused", None);
            return refused(
                err_codes::MCP_SCRIPT_TAINTED,
                "this script read content from outside: it cannot do this write",
            );
        }
        let values = json!({
            "tool": op.name, "arguments": args, "run_id": self.id.to_string(), "api": true,
        });
        let input = ProposalInput {
            kind: Some(ProposalKind::ToolCall),
            type_key: op.name.clone(),
            values: values.as_object().cloned().unwrap_or_default(),
            origin: format!("assistant:{}", org.auth.user.id),
            ..Default::default()
        };
        match proposals::propose(&self.caller.ctx.db, org.org.id, &input).await {
            Ok(id) => {
                let id = json!(id);
                self.log(&op.name, "proposed", Some(id.clone()));
                self.link(Some("/proposals".into()));
                // No error: the next writes of the script become proposals too.
                Ok(json!({ "held": true, "proposal": id, "notice": HELD }))
            }
            Err(e) => {
                tracing::warn!(script = %self.id, error = %e, "held write of a script not filed");
                self.log(&op.name, "refused", None);
                refused(err_codes::MCP_SCRIPT_TAINTED, "the proposal was refused")
            }
        }
    }

    /// Adds a call to the trace; equal ones in a row count as one line.
    fn log(&mut self, operation: &str, status: impl Into<Value>, id: Option<Value>) {
        let status = status.into();
        tracing::info!(script = %self.id, operation, %status, "MCP script call");
        if let Some(last) = self.trace.last_mut().filter(|_| id.is_none()) {
            if last["operation"] == operation && last["status"] == status && last["id"].is_null() {
                last["times"] = json!(last["times"].as_u64().unwrap_or(1) + 1);
                return;
            }
        }
        let mut line = json!({ "operation": operation, "status": status });
        if let Some(id) = id {
            line["id"] = id;
        }
        self.trace.push(line);
    }

    /// Gives the last line its page in the app; a path alone without a public address.
    fn link(&mut self, page: Option<String>) {
        if let (Some(page), Some(line)) = (page, self.trace.last_mut()) {
            let origin = crate::controllers::mcp::origin(&self.caller.ctx).unwrap_or_default();
            line["link"] = format!("{origin}{page}").into();
        }
    }
}

/// The sandbox process: no environment, no network, only the files its program needs.
fn spawn(ctx: &AppContext) -> std::io::Result<tokio::process::Child> {
    use pnex_confine::{Level, Rules};
    let settings = FlowSettings::from_config(&ctx.config);
    let program = find_program(&resolve_program(&settings.runtime_cmd))?;
    let libraries = [
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/etc/ld.so.cache",
    ];
    let present = || libraries.iter().map(std::path::PathBuf::from);
    let present: Vec<_> = present().filter(|p| p.exists()).collect();
    let mut execute = present.clone();
    execute.push(program.clone());
    let rules = Rules {
        read: present,
        execute,
        data: MEMORY_MAX,
        open_files: OPEN_FILES,
        ..Rules::default()
    };
    let mut cmd = tokio::process::Command::new(&program);
    cmd.arg("--mcp-script")
        .env_clear()
        .current_dir("/")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !pnex_confine::landlock_available() {
        tracing::warn!("Landlock unavailable: MCP scripts confined by seccomp and rlimits only");
    }
    pnex_confine::confine(&mut cmd, &rules, Level::BestEffort)?;
    cmd.spawn()
}

/// The absolute path of `program`: the confinement names files.
fn find_program(program: &str) -> std::io::Result<std::path::PathBuf> {
    if program.contains('/') {
        return std::path::Path::new(program).canonicalize();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|p| p.is_file());
    found.ok_or(std::io::ErrorKind::NotFound)?.canonicalize()
}
