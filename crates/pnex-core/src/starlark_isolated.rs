//! User Starlark and Luau run in child processes (audit 2026-12-05 finding 2, D1101).
//!
//! The Starlark heap limit is only checked between steps, so one builtin
//! (`join`, `replace`, `%`, `str`, `json.encode`…) can ask for any size at
//! once. Rust aborts the process when an allocation fails: in-process, that
//! is the shared runtime with every org of the worker. Here each call runs in
//! a child process of the same binary, under a data-size limit: an abort
//! kills that child only, and the call fails with a clear message.
//!
//! The limit is not a setting: a quarter of the container memory limit
//! (`memory.max` of the cgroup), 512 MiB without one.
//!
//! Every binary that calls this module must call [`serve_if_child`] first
//! thing in `main`. Tests that only check the language call the in-process
//! functions of [`crate::starlark_sandbox`] directly.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Condvar, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::luau_sandbox as luau;
use crate::notebook::starlark_api::{self, CellCode, CellEval};
use crate::starlark_sandbox::{self as sandbox, ExecOutcome};
use crate::FunctionLanguage;

/// Set on a child process: its `main` serves requests instead of starting.
const CHILD_ENV: &str = "PNEX_STARLARK_CHILD";
/// Limit when the container has none (`memory.max` = `max` or no cgroup v2).
const FALLBACK_LIMIT: u64 = 512 * 1024 * 1024;
const MAX_CHILDREN: usize = 8;
/// Set by [`serve_if_child`]: only a binary that serves can start children,
/// else a test binary would start itself and run its whole suite.
static SERVES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Check {
        lang: FunctionLanguage,
        code: String,
    },
    Execute {
        lang: FunctionLanguage,
        code: String,
        sig: crate::FunctionSignature,
        msg: Value,
        timeout_ms: u64,
        settings: Map<String, Value>,
    },
    CallRows {
        lang: FunctionLanguage,
        code: String,
        rows: Vec<Value>,
        settings: Map<String, Value>,
        timeout_ms: u64,
    },
    Cells {
        cells: Vec<CellCode>,
        timeout_ms: u64,
    },
}

impl Request {
    fn lang(&self) -> FunctionLanguage {
        match self {
            Request::Check { lang, .. }
            | Request::Execute { lang, .. }
            | Request::CallRows { lang, .. } => *lang,
            Request::Cells { .. } => FunctionLanguage::Starlark,
        }
    }
}

/// `Ok` carries the JSON result of the request, `Err` the script error.
type Reply = Result<Value, String>;

/// One line a child writes: the reply and the CPU time it spent on it.
#[derive(Serialize, Deserialize)]
struct Line {
    reply: Reply,
    cpu_ns: u64,
}

/// CPU time of the calling thread, in nanoseconds (I/O waits excluded).
#[cfg(unix)]
fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: plain syscall on a valid struct.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } != 0 {
        return 0;
    }
    (ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64)
}

// shortcut: no thread CPU clock outside unix, calls count 0 ns; add one if the runtime ships on Windows.
#[cfg(not(unix))]
fn thread_cpu_ns() -> u64 {
    0
}

/// Same contract as [`sandbox::compile_check`], in a child process.
pub fn compile_check(lang: FunctionLanguage, code: &str) -> Result<(), String> {
    call(&Request::Check {
        lang,
        code: code.to_owned(),
    })
    .map(|_| ())
}

/// [`compile_check`] as what the editor shows: the message and its line.
pub fn check(lang: FunctionLanguage, code: &str) -> Vec<crate::FunctionDiagnostic> {
    let Err(message) = compile_check(lang, code) else {
        return Vec::new();
    };
    let (line, col) = sandbox::extract_pos(&message);
    vec![crate::FunctionDiagnostic { line, col, message }]
}

/// Same contract as [`sandbox::execute_with`], in a child process.
pub fn execute_with(
    lang: FunctionLanguage,
    code: &str,
    sig: &crate::FunctionSignature,
    msg: &Value,
    timeout_ms: u64,
    settings: &Map<String, Value>,
) -> anyhow::Result<ExecOutcome> {
    execute_measured(lang, code, sig, msg, timeout_ms, settings).0
}

/// [`execute_with`], plus the CPU nanoseconds the child spent on the call,
/// failed calls included (0 when the child died).
pub fn execute_measured(
    lang: FunctionLanguage,
    code: &str,
    sig: &crate::FunctionSignature,
    msg: &Value,
    timeout_ms: u64,
    settings: &Map<String, Value>,
) -> (anyhow::Result<ExecOutcome>, u64) {
    let req = Request::Execute {
        lang,
        code: code.to_owned(),
        sig: sig.clone(),
        msg: msg.clone(),
        timeout_ms,
        settings: settings.clone(),
    };
    let (reply, cpu_ns) = call_measured(&req);
    let out = reply
        .map_err(|e| anyhow::anyhow!(e))
        .map(|out| ExecOutcome {
            return_json: out.get("return_json").cloned().filter(|v| !v.is_null()),
            outputs: sig.outputs.clone(),
            logs: (out.get("logs").cloned())
                .and_then(|l| serde_json::from_value(l).ok())
                .unwrap_or_default(),
            duration_ms: out.get("duration_ms").and_then(Value::as_u64).unwrap_or(0),
            heap_bytes: out.get("heap_bytes").and_then(Value::as_u64).unwrap_or(0),
        });
    (out, cpu_ns)
}

/// Same contract as [`sandbox::call_rows`], in a child process.
pub fn call_rows(
    lang: FunctionLanguage,
    code: &str,
    rows: &[Value],
    settings: &Map<String, Value>,
    timeout_ms: u64,
) -> anyhow::Result<Vec<Map<String, Value>>> {
    let req = Request::CallRows {
        lang,
        code: code.to_owned(),
        rows: rows.to_vec(),
        settings: settings.clone(),
        timeout_ms,
    };
    let out = call(&req).map_err(|e| anyhow::anyhow!(e))?;
    Ok(serde_json::from_value(out)?)
}

/// Same contract as [`starlark_api::eval_cells`], in a child process.
pub fn eval_cells(cells: &[CellCode], timeout_ms: u64) -> Result<CellEval, String> {
    let req = Request::Cells {
        cells: cells.to_vec(),
        timeout_ms,
    };
    serde_json::from_value(call(&req)?).map_err(|e| e.to_string())
}

/// In a child process, serves requests until stdin closes, then exits.
/// Elsewhere, returns at once.
pub fn serve_if_child() {
    SERVES.store(true, std::sync::atomic::Ordering::Relaxed);
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    limit_self();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(req) => {
                let start = thread_cpu_ns();
                let reply = handle(req);
                Line {
                    reply,
                    cpu_ns: thread_cpu_ns().saturating_sub(start),
                }
            }
            Err(e) => Line {
                reply: Err(format!("invalid request: {e}")),
                cpu_ns: 0,
            },
        };
        let text = serde_json::to_string(&reply).unwrap_or_default();
        if writeln!(out, "{text}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
    std::process::exit(0);
}

/// The last stop of a Luau call: one library function of its VM may not look at
/// the clock. The signal ends this child, 5 s after the time of the call.
fn set_alarm(lang: FunctionLanguage, timeout_ms: Option<u64>) {
    #[cfg(unix)]
    if lang == FunctionLanguage::Luau {
        let secs = timeout_ms.map_or(0, |ms| ms / 1000 + 5);
        // SAFETY: plain syscall, no handler: the default action ends the process.
        unsafe { libc::alarm(secs.min(u64::from(u32::MAX)) as u32) };
    }
}

fn handle(req: Request) -> Reply {
    match req {
        Request::Check { lang, code } => {
            set_alarm(lang, Some(0));
            let out = match lang {
                FunctionLanguage::Luau => luau::compile_check(&code),
                _ => sandbox::compile_check(&code),
            };
            set_alarm(lang, None);
            out.map(|_| Value::Null)
        }
        Request::Execute {
            lang,
            code,
            sig,
            msg,
            timeout_ms,
            settings,
        } => {
            set_alarm(lang, Some(timeout_ms));
            let run = match lang {
                FunctionLanguage::Luau => luau::execute_with,
                _ => sandbox::execute_with,
            };
            let out = run(&code, &sig, &msg, timeout_ms, &settings);
            set_alarm(lang, None);
            let out = out.map_err(|e| e.to_string())?;
            Ok(serde_json::json!({
                "return_json": out.return_json,
                "duration_ms": out.duration_ms,
                "heap_bytes": out.heap_bytes,
                "logs": out.logs,
            }))
        }
        Request::CallRows {
            lang,
            code,
            rows,
            settings,
            timeout_ms,
        } => {
            set_alarm(lang, Some(timeout_ms));
            let run = match lang {
                FunctionLanguage::Luau => luau::call_rows,
                _ => sandbox::call_rows,
            };
            let out = run(&code, &rows, &settings, timeout_ms);
            set_alarm(lang, None);
            let out = out.map_err(|e| e.to_string())?;
            serde_json::to_value(out).map_err(|e| e.to_string())
        }
        Request::Cells { cells, timeout_ms } => {
            serde_json::to_value(starlark_api::eval_cells(&cells, timeout_ms))
                .map_err(|e| e.to_string())
        }
    }
}

/// Data-size limit of a child, in bytes.
fn limit_bytes() -> u64 {
    let own = crate::container_memory_max().map_or(FALLBACK_LIMIT, |max| max / 4);
    own.min(inherited_limit())
}

/// The limit of the process that started this one: a flow has its own, and a
/// child cannot raise it.
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // `rlim_t` is 32 bits on a 32-bit Linux.
fn inherited_limit() -> u64 {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: plain syscall on a valid struct.
    match unsafe { libc::getrlimit(libc::RLIMIT_DATA, &mut lim) } {
        0 => lim.rlim_max as u64,
        _ => u64::MAX,
    }
}

#[cfg(not(unix))]
fn inherited_limit() -> u64 {
    u64::MAX
}

#[cfg(unix)]
fn limit_self() {
    let bytes = limit_bytes() as libc::rlim_t;
    let lim = libc::rlimit {
        rlim_cur: bytes,
        rlim_max: bytes,
    };
    // RLIMIT_DATA counts the heap and anonymous mappings, not the mapped binary.
    // SAFETY: plain syscall on a valid struct.
    if unsafe { libc::setrlimit(libc::RLIMIT_DATA, &lim) } != 0 {
        // Never serve without the limit: the parent sees the exit and fails the call.
        std::process::exit(70);
    }
    // If the container still runs out of memory, the kernel kills a child first.
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
}

// shortcut: no memory limit outside unix, add one if the runtime ships on Windows.
#[cfg(not(unix))]
fn limit_self() {}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Proc {
    fn spawn() -> Result<Proc, String> {
        // `/proc/self/exe` still works after the binary was replaced on disk.
        let exe = if cfg!(target_os = "linux") {
            std::path::PathBuf::from("/proc/self/exe")
        } else {
            std::env::current_exe().map_err(|e| format!("sandbox: {e}"))?
        };
        // It runs user code: none of the secrets of the server's environment.
        let mut child = Command::new(exe)
            .env_clear()
            .env(CHILD_ENV, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("sandbox: cannot start a process: {e}"))?;
        let stdin = child.stdin.take().ok_or("sandbox: no stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("sandbox: no stdout")?);
        Ok(Proc {
            child,
            stdin,
            stdout,
        })
    }

    /// `Err(None)` = the process died: it must not go back to the pool.
    fn send(&mut self, line: &str) -> Result<Line, Option<String>> {
        let mut reply = String::new();
        let io = writeln!(self.stdin, "{line}")
            .and_then(|_| self.stdin.flush())
            .and_then(|_| self.stdout.read_line(&mut reply));
        match io {
            Ok(n) if n > 0 => {
                serde_json::from_str(&reply).map_err(|e| Some(format!("sandbox: bad reply: {e}")))
            }
            _ => Err(None),
        }
    }

    fn death(mut self, lang: FunctionLanguage) -> String {
        let _ = self.child.kill();
        let status = self.child.wait().ok();
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status.unwrap_or_default());
        #[cfg(not(unix))]
        let signal: Option<i32> = None;
        let mib = limit_bytes() / (1024 * 1024);
        match signal {
            // SIGABRT: a refused allocation. SIGKILL: our kill after a closed pipe, or the OOM killer.
            Some(6) | Some(9) => {
                format!("{lang}: the call was stopped, it went over the memory limit of {mib} MiB")
            }
            Some(14) => format!("{lang}: the call was stopped, it went over its time limit"),
            _ => format!("{lang}: the sandbox process stopped ({status:?})"),
        }
    }
}

#[derive(Default)]
struct Pool {
    /// Idle processes, and the number of live ones.
    state: Mutex<(Vec<Proc>, usize)>,
    freed: Condvar,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(Pool::default)
}

fn max_children() -> usize {
    std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .min(MAX_CHILDREN)
}

fn call(req: &Request) -> Reply {
    call_measured(req).0
}

/// [`call`], plus the CPU nanoseconds the child spent (0 when it died).
fn call_measured(req: &Request) -> (Reply, u64) {
    if !SERVES.load(std::sync::atomic::Ordering::Relaxed) {
        return (
            Err("sandbox: this binary does not call serve_if_child".into()),
            0,
        );
    }
    let line = match serde_json::to_string(req) {
        Ok(line) => line,
        Err(e) => return (Err(e.to_string()), 0),
    };
    let pool = pool();
    let mut proc = {
        let mut st = pool.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(p) = st.0.pop() {
                break p;
            }
            if st.1 < max_children() {
                st.1 += 1;
                drop(st);
                match Proc::spawn() {
                    Ok(p) => break p,
                    Err(e) => {
                        pool.state.lock().unwrap_or_else(|e| e.into_inner()).1 -= 1;
                        pool.freed.notify_one();
                        return (Err(e), 0);
                    }
                }
            }
            st = pool.freed.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    };
    // shortcut: no parent-side deadline; the child's evaluator enforces the
    // call's wall time, add one if a child is ever seen hung outside it.
    let res = proc.send(&line);
    let mut st = pool.state.lock().unwrap_or_else(|e| e.into_inner());
    match res {
        Ok(line) => {
            st.0.push(proc);
            drop(st);
            pool.freed.notify_one();
            (line.reply, line.cpu_ns)
        }
        Err(bad) => {
            st.1 -= 1;
            drop(st);
            pool.freed.notify_one();
            let death = proc.death(req.lang());
            (Err(bad.unwrap_or(death)), 0)
        }
    }
}
