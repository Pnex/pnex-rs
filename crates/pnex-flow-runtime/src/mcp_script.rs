//! The sandbox of `execute` (api.md D1527): `pnex-flow-runtime --mcp-script` runs one
//! JavaScript text written by a model. The server starts it without environment, network nor
//! file, and is its only way out: `pnex.call` writes one line on stdout and waits for the
//! answer on stdin, so the server checks, runs and counts every call.
//!
//! Lines, one JSON value each: [`Start`] in, then [`Out`] out and [`Answer`] in.

use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use pnex_core::mcp_script::{Limit, Out, Start};
use rquickjs::function::Func;
use rquickjs::{CatchResultExt, Context, Ctx, Exception, Promise, Runtime};

pub const ARG: &str = "--mcp-script";

/// Of the QuickJS heap; the process has its own limit above it.
const HEAP_MAX: usize = 64 * 1024 * 1024;
const STACK_MAX: usize = 512 * 1024;

/// Takes the native functions out of the globals, then gives the script `pnex` and
/// `console`. `performance` goes away: a script needs no precise clock.
const PRELUDE: &str = r#"
(() => {
  const call = globalThis.__call, print = globalThis.__print;
  delete globalThis.__call; delete globalThis.__print; delete globalThis.performance;
  const { parse, stringify } = JSON;
  const text = (v) => typeof v === "string" ? v
    : v instanceof Error ? `${v.name}: ${v.message}` : stringify(v) ?? String(v);
  const log = (...values) => print(values.map(text).join(" "));
  globalThis.console = Object.freeze({ log, info: log, warn: log, error: log, debug: log });
  globalThis.pnex = Object.freeze({
    call: async (operation, args) => {
      const answer = parse(call(String(operation), stringify(args ?? {})));
      if (!("error" in answer)) return answer.ok;
      // An error nobody caught shows its message only: it names the wrong fields too.
      const why = answer.error.errors ?? answer.error.args;
      const more = why && Object.keys(why).length ? ` ${stringify(why)}` : "";
      const e = new Error(text(answer.error.description ?? answer.error) + more);
      throw Object.assign(e, { name: "PnexError" }, answer.error);
    },
  });
  globalThis.__run = async (code) => {
    const AsyncFunction = (async () => {}).constructor;
    const value = await new AsyncFunction(code)();
    if (value !== undefined) log(value);
  };
})();
"#;

/// Why the script must stop at once, whatever it catches: the first limit it reached.
type Stop = Arc<OnceLock<Limit>>;

/// Runs the script and exits when this process was started for one. First thing in `main`:
/// no thread, no logger.
pub fn serve_if_asked() {
    if std::env::args().nth(1).as_deref() != Some(ARG) {
        return;
    }
    let mut line = String::new();
    let start = std::io::stdin().lock().read_line(&mut line);
    let Some(start) = start.ok().and_then(|_| serde_json::from_str(&line).ok()) else {
        std::process::exit(2);
    };
    let ended = run(start, ask);
    send(&ended);
    std::process::exit(0);
}

fn send(out: &Out) {
    let line = serde_json::to_string(out).expect("a protocol line serializes");
    // The server is gone: nobody reads the end of the script.
    if writeln!(std::io::stdout(), "{line}").is_err() {
        std::process::exit(1);
    }
}

fn ask(operation: String, args: String) -> String {
    let args = serde_json::from_str(&args).unwrap_or_default();
    send(&Out::Call { operation, args });
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(n) if n > 0 => line,
        _ => std::process::exit(1),
    }
}

/// CPU time of this process, in milliseconds: waiting for an answer costs nothing.
fn cpu_ms() -> u64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: plain syscall on a valid struct.
    if unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) } != 0 {
        return u64::MAX;
    }
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

/// The end of the script; `ask` answers one call with an [`Answer`] as JSON.
fn run(start: Start, ask: impl Fn(String, String) -> String + 'static) -> Out {
    let stop: Stop = Arc::default();
    let output = Rc::new(RefCell::new(String::new()));
    let error = eval(&start, ask, &stop, &output).err();
    let limit = stop.get().copied();
    let output = output.take();
    Out::End {
        output,
        // The engine's own message says nothing when it was interrupted.
        error: error.filter(|_| limit.is_none()),
        limit,
    }
}

fn eval(
    start: &Start,
    ask: impl Fn(String, String) -> String + 'static,
    stop: &Stop,
    output: &Rc<RefCell<String>>,
) -> Result<(), String> {
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(HEAP_MAX);
    runtime.set_max_stack_size(STACK_MAX);
    let (halted, cpu_max) = (stop.clone(), cpu_ms().saturating_add(start.cpu_ms));
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if cpu_ms() > cpu_max {
            let _ = halted.set(Limit::Cpu);
        }
        halted.get().is_some()
    })));
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let (halted, printed, output_max) = (stop.clone(), output.clone(), start.output_max);
    let print = move |ctx: Ctx<'_>, line: String| {
        let mut out = printed.borrow_mut();
        if out.len() + line.len() + 1 > output_max {
            let _ = halted.set(Limit::Output);
            return Err(Exception::throw_message(&ctx, "output limit"));
        }
        out.push_str(&line);
        out.push('\n');
        Ok(())
    };
    let halted = stop.clone();
    let call = move |ctx: Ctx<'_>, operation: String, args: String| {
        // A script that catches the error of a limit still stops here.
        if halted.get().is_some() {
            return Err(Exception::throw_message(&ctx, "stopped"));
        }
        Ok(ask(operation, args))
    };
    context.with(|ctx| {
        let done = (|| {
            ctx.globals().set("__call", Func::from(call))?;
            ctx.globals().set("__print", Func::from(print))?;
            ctx.eval::<(), _>(PRELUDE)?;
            let run: rquickjs::Function = ctx.globals().get("__run")?;
            ctx.globals().remove("__run")?;
            let ended: Promise = run.call((start.script.as_str(),))?;
            ended.finish::<()>()
        })();
        done.catch(&ctx).map_err(|e| match e {
            rquickjs::CaughtError::Exception(e) => {
                let name: String = e.get("name").unwrap_or_else(|_| "Error".into());
                let place = e.stack().unwrap_or_default();
                format!("{name}: {}\n{place}", e.message().unwrap_or_default())
            }
            // A promise nothing will ever resolve.
            rquickjs::CaughtError::Error(rquickjs::Error::WouldBlock) => {
                "the script waits for a promise that never ends".into()
            }
            other => other.to_string(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::mcp_script::Answer;
    use serde_json::{json, Value};

    fn script(code: &str) -> (String, Option<String>, Option<Limit>) {
        let start = Start {
            script: code.into(),
            cpu_ms: 300,
            output_max: 1000,
        };
        let ask = |operation: String, args: String| {
            let args: Value = serde_json::from_str(&args).unwrap();
            let answer = match operation.as_str() {
                "double" => Answer::Ok(json!(args["n"].as_i64().unwrap() * 2)),
                "wrong" => Answer::Error(
                    json!({ "code": "invalid", "description": "a field is invalid",
                    "errors": { "fields": { "limit": "invalid" } } }),
                ),
                _ => Answer::Error(json!({ "code": "nope", "description": "unknown", "args": {} })),
            };
            serde_json::to_string(&answer).unwrap()
        };
        match run(start, ask) {
            Out::End {
                output,
                error,
                limit,
            } => (output, error, limit),
            Out::Call { .. } => unreachable!("run ends"),
        }
    }

    #[test]
    fn calls_are_awaited_and_what_is_printed_or_returned_comes_out() {
        let (out, error, limit) = script(
            "const all = await Promise.all([1, 2].map((n) => pnex.call('double', { n })));\n\
             console.log('sum', all[0] + all[1], { all });\nreturn all.length;",
        );
        assert_eq!((error, limit), (None, None));
        assert_eq!(out, "sum 6 {\"all\":[2,4]}\n2\n");
    }

    #[test]
    fn a_refused_call_is_an_error_the_script_can_read() {
        let (out, error, _) =
            script("try { await pnex.call('x') } catch (e) { console.log(e.code, e.message) }");
        assert_eq!((out.as_str(), error), ("nope unknown\n", None));
        let (_, error, _) = script("await pnex.call('x')");
        assert!(error.unwrap().contains("unknown"));
        let (_, error, _) = script("await pnex.call('wrong')");
        let named = r#"a field is invalid {"fields":{"limit":"invalid"}}"#;
        assert!(error.as_ref().unwrap().contains(named), "{error:?}");
        assert!(script("const = 1").1.unwrap().contains("SyntaxError"));
    }

    #[test]
    fn a_limit_ends_a_script_that_catches_everything() {
        let (_, error, limit) = script("while (true) { try { while (true) {} } catch {} }");
        assert_eq!((error, limit), (None, Some(Limit::Cpu)));
        let (out, _, limit) = script("for (;;) { try { console.log('x'.repeat(100)) } catch {} }");
        assert_eq!(limit, Some(Limit::Output));
        assert!(out.len() <= 1000);
        assert!(
            script("const a = []; for (;;) a.push('x'.repeat(1e6) + a.length)")
                .1
                .is_some()
        );
        assert!(script("await new Promise(() => {})")
            .1
            .unwrap()
            .contains("never ends"));
    }

    #[test]
    fn the_script_has_no_other_way_out() {
        let (out, ..) = script(
            "return ['fetch','require','process','performance','setTimeout','std','os','__call','__print','__run']\
             .filter((n) => n in globalThis)",
        );
        assert_eq!(out, "[]\n");
    }
}
