//! Sandboxed Luau executor: same contract as [`crate::starlark_sandbox`], for
//! functions written in Luau. User code only runs here inside a child process
//! ([`crate::starlark_isolated`]); tests call it directly.
//!
//! - A new VM per call: no state is kept between two messages.
//! - Source text only: crafted bytecode can take over the VM.
//! - No file, network or module loading. `print` goes to the logs: the child
//!   answers on stdout, so user code must never write there.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value as Lv, Variadic, VmState};
use serde_json::{Map, Value};

use crate::starlark_sandbox::{rows_of, ExecOutcome};

/// Same heap as a Starlark call.
const MEMORY_MAX: usize = 64 * 1024 * 1024;
const LOG_LINES_MAX: usize = 200;
const LOG_CHARS_MAX: usize = 1000;
/// Nesting of a returned value: a table that holds itself stops here.
const DEPTH_MAX: usize = 100;
/// Registry key of the metatable that marks a JSON list, so an empty one
/// stays a list on the way out.
const LIST_MT: &str = "pnex_list";

type Logs = Rc<RefCell<Vec<String>>>;

fn fail(text: impl Into<String>) -> mlua::Error {
    mlua::Error::RuntimeError(text.into())
}

/// The message without the stack trace.
fn text_of(e: &mlua::Error) -> String {
    let text = e.to_string();
    text.split("\nstack traceback:")
        .next()
        .unwrap_or_default()
        .to_string()
}

fn vm(timeout: Duration, settings: &Map<String, Value>) -> mlua::Result<(Lua, Logs)> {
    let libs = StdLib::TABLE
        | StdLib::STRING
        | StdLib::MATH
        | StdLib::UTF8
        | StdLib::BIT
        | StdLib::BUFFER
        | StdLib::COROUTINE
        | StdLib::OS;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
    lua.set_memory_limit(MEMORY_MAX)?;
    let list_mt = lua.create_table()?;
    list_mt.raw_set("__metatable", false)?;
    lua.set_named_registry_value(LIST_MT, list_mt)?;

    let globals = lua.globals();
    // Added by mlua whatever the libraries asked: `require` reads files.
    for name in ["require", "loadstring", "collectgarbage"] {
        globals.raw_set(name, Lv::Nil)?;
    }
    let logs = Logs::default();
    let sink = logs.clone();
    globals.raw_set(
        "print",
        lua.create_function(move |_, args: Variadic<Lv>| {
            // A `__tostring` may print too: no borrow while the values are read.
            let parts: Vec<String> = args
                .iter()
                .map(|v| v.to_string())
                .collect::<mlua::Result<_>>()?;
            let mut lines = sink.borrow_mut();
            if lines.len() < LOG_LINES_MAX {
                lines.push(parts.join(" ").chars().take(LOG_CHARS_MAX).collect());
            }
            Ok(())
        })?,
    )?;
    let json = lua.create_table()?;
    json.raw_set(
        "encode",
        lua.create_function(|lua, v: Lv| {
            serde_json::to_string(&from_lua(lua, &v, 0)?).map_err(|e| fail(e.to_string()))
        })?,
    )?;
    json.raw_set(
        "decode",
        lua.create_function(|lua, text: String| {
            let v = serde_json::from_str(&text).map_err(|e| fail(format!("json.decode: {e}")))?;
            to_lua(lua, &v)
        })?,
    )?;
    globals.raw_set("json", json)?;
    let settings = settings.clone();
    globals.raw_set(
        "pack_setting",
        lua.create_function(move |lua, (key, default): (String, Lv)| {
            settings.get(&key).map_or(Ok(default), |v| to_lua(lua, v))
        })?,
    )?;
    lua.sandbox(true)?;
    let deadline = Instant::now() + timeout;
    lua.set_interrupt(move |_| match Instant::now() >= deadline {
        true => Err(fail("the call went over its time limit")),
        false => Ok(VmState::Continue),
    });
    Ok((lua, logs))
}

/// `null` is `nil`: a key with no value is absent.
fn to_lua(lua: &Lua, v: &Value) -> mlua::Result<Lv> {
    Ok(match v {
        Value::Null => Lv::Nil,
        Value::Bool(b) => Lv::Boolean(*b),
        Value::Number(n) => Lv::Number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => Lv::String(lua.create_string(s)?),
        Value::Array(items) => {
            let t = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, item) in items.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, item)?)?;
            }
            t.set_metatable(Some(lua.named_registry_value(LIST_MT)?))?;
            Lv::Table(t)
        }
        Value::Object(map) => {
            let t = lua.create_table_with_capacity(0, map.len())?;
            for (k, item) in map {
                t.raw_set(k.as_str(), to_lua(lua, item)?)?;
            }
            Lv::Table(t)
        }
    })
}

/// A Luau number is a double: a whole one is written without decimals.
fn number(n: f64) -> Value {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match n.fract() == 0.0 && n.abs() <= EXACT {
        true => Value::from(n as i64),
        false => Value::from(n),
    }
}

/// A table whose keys all fit `1..=#t` is a list, any other one an object.
fn from_lua(lua: &Lua, v: &Lv, depth: usize) -> mlua::Result<Value> {
    if depth > DEPTH_MAX {
        return Err(fail("the value is nested too deep, or holds itself"));
    }
    let text = |s: &mlua::LuaString| {
        s.to_str()
            .map(|s| s.to_string())
            .map_err(|_| fail("a string is not valid UTF-8"))
    };
    Ok(match v {
        Lv::Nil => Value::Null,
        Lv::Boolean(b) => Value::Bool(*b),
        Lv::Integer(i) => Value::from(*i),
        Lv::Number(n) => number(*n),
        Lv::String(s) => Value::String(text(s)?),
        Lv::Table(t) => {
            let len = t.raw_len();
            let mut pairs = Vec::new();
            let mut list = true;
            for pair in t.pairs::<Lv, Lv>() {
                let (k, item) = pair?;
                let key = match &k {
                    Lv::String(s) => {
                        list = false;
                        text(s)?
                    }
                    Lv::Integer(_) | Lv::Number(_) => {
                        let n = match &k {
                            Lv::Integer(i) => *i as f64,
                            other => other.as_number().unwrap_or_default(),
                        };
                        list &= n.fract() == 0.0 && n >= 1.0 && n <= len as f64;
                        number(n).to_string()
                    }
                    other => {
                        return Err(fail(format!("a {} cannot be a key", other.type_name())));
                    }
                };
                pairs.push((key, from_lua(lua, &item, depth + 1)?));
            }
            let marked = || -> mlua::Result<bool> {
                Ok(t.metatable() == Some(lua.named_registry_value::<Table>(LIST_MT)?))
            };
            if list && (len > 0 || marked()?) {
                let mut items = vec![Value::Null; len];
                for (k, item) in pairs {
                    if let Some(slot) = k.parse::<usize>().ok().and_then(|k| items.get_mut(k - 1)) {
                        *slot = item;
                    }
                }
                Value::Array(items)
            } else {
                Value::Object(pairs.into_iter().collect())
            }
        }
        other => {
            return Err(fail(format!(
                "a {} cannot leave the function",
                other.type_name()
            )));
        }
    })
}

/// Runs the top level of the code and gives its `handle`.
fn load(lua: &Lua, code: &str) -> mlua::Result<Function> {
    lua.load(code)
        .set_name("=function")
        .set_mode(ChunkMode::Text)
        .exec()?;
    match lua.globals().get::<Lv>("handle")? {
        Lv::Function(f) => Ok(f),
        _ => Err(fail(
            "the code must define `function handle(inputs, msg)`, not local",
        )),
    }
}

/// Same contract as [`crate::starlark_sandbox::compile_check`].
pub fn compile_check(code: &str) -> Result<(), String> {
    vm(Duration::from_millis(200), &Map::new())
        .and_then(|(lua, _)| load(&lua, code).map(|_| ()))
        .map_err(|e| text_of(&e))
}

/// Same contract as [`crate::starlark_sandbox::execute_with`].
pub fn execute_with(
    code: &str,
    sig: &crate::FunctionSignature,
    msg: &Value,
    timeout_ms: u64,
    settings: &Map<String, Value>,
) -> anyhow::Result<ExecOutcome> {
    let started = Instant::now();
    let run = || {
        let (lua, logs) = vm(Duration::from_millis(timeout_ms), settings)?;
        let inputs = Value::Object(crate::build_inputs(&sig.inputs, msg));
        let args = (to_lua(&lua, &inputs)?, to_lua(&lua, msg)?);
        let out = load(&lua, code)?.call::<Lv>(args)?;
        let out = from_lua(&lua, &out, 0)?;
        let logs = logs.take();
        Ok((out, logs, lua.used_memory() as u64))
    };
    let (out, logs, heap_bytes) = run().map_err(|e: mlua::Error| anyhow::anyhow!(text_of(&e)))?;
    Ok(ExecOutcome {
        return_json: Some(out).filter(|v| !v.is_null()),
        outputs: sig.outputs.clone(),
        logs,
        duration_ms: started.elapsed().as_millis() as u64,
        heap_bytes,
    })
}

/// Same contract as [`crate::starlark_sandbox::call_rows`].
pub fn call_rows(
    code: &str,
    rows: &[Value],
    settings: &Map<String, Value>,
    timeout_ms: u64,
) -> anyhow::Result<Vec<Map<String, Value>>> {
    let run = || {
        let (lua, _) = vm(Duration::from_millis(timeout_ms), settings)?;
        let list = lua.create_table_with_capacity(rows.len(), 0)?;
        for (i, row) in rows.iter().enumerate() {
            list.raw_set(i + 1, to_lua(&lua, row)?)?;
        }
        let out = load(&lua, code)?.call::<Lv>(list)?;
        from_lua(&lua, &out, 0)
    };
    match run().map_err(|e: mlua::Error| anyhow::anyhow!(text_of(&e)))? {
        // `{}` is no row: Luau has one empty table for lists and objects.
        Value::Object(o) if o.is_empty() => Ok(Vec::new()),
        out => rows_of(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn exec(code: &str, msg: Value) -> anyhow::Result<ExecOutcome> {
        let sig = crate::FunctionSignature {
            inputs: vec![crate::FunctionInput {
                name: "t".into(),
                ty: crate::FunctionType::Number,
                default: None,
                desc: None,
            }],
            outputs: vec![],
        };
        let settings = json!({ "crm.limit": 90 });
        execute_with(code, &sig, &msg, 1000, settings.as_object().unwrap())
    }

    fn value(body: &str, msg: Value) -> Value {
        let code = format!("function handle(inputs, msg)\n{body}\nend");
        exec(&code, msg).unwrap().return_json.unwrap_or_default()
    }

    fn error(body: &str) -> String {
        let code = format!("function handle(inputs, msg)\n{body}\nend");
        exec(&code, json!({})).unwrap_err().to_string()
    }

    #[test]
    fn values_cross_both_ways() {
        let msg = json!({ "payload": { "t": 21, "none": null, "tags": [], "l": [1, 2.5, "é"] } });
        assert_eq!(value("return inputs.t * 2", msg.clone()), json!(42));
        assert_eq!(
            value("return msg.payload", msg),
            json!({ "t": 21, "tags": [], "l": [1, 2.5, "é"] })
        );
        assert_eq!(value("return nil", json!({})), Value::Null);
        assert_eq!(value("return {}", json!({})), json!({}));
        assert_eq!(value("return {nil, 5}", json!({})), json!([null, 5]));
        assert_eq!(
            value("return {1, a = 2, [10] = 3}", json!({})),
            json!({ "1": 1, "a": 2, "10": 3 })
        );
        assert_eq!(
            value("return json.decode(json.encode({a = {1}})).a[1]", json!({})),
            json!(1)
        );
        assert_eq!(
            value(
                "return {pack_setting('crm.limit'), pack_setting('x', 5)}",
                json!({})
            ),
            json!([90, 5])
        );
    }

    #[test]
    fn what_cannot_leave_is_refused() {
        assert!(error("return print").contains("function cannot leave"));
        assert!(error("local t = {} t.t = t return t").contains("holds itself"));
        assert!(error("return '\\255'").contains("UTF-8"));
    }

    #[test]
    fn nothing_reaches_the_host() {
        for name in [
            "require",
            "loadstring",
            "load",
            "dofile",
            "io",
            "package",
            "debug",
            "collectgarbage",
            "os.execute",
            "os.getenv",
            "os.remove",
        ] {
            let body = format!("return {name} == nil");
            assert_eq!(value(&body, json!({})), json!(true), "{name}");
        }
        assert!(error("string.rep = nil").contains("readonly"));
        // A first byte under 10 reads as bytecode when the mode is not forced.
        let bytecode = compile_check("\u{6}\u{3}\u{0}\u{0}").unwrap_err();
        assert!(bytecode.starts_with("syntax error"), "{bytecode}");
    }

    #[test]
    fn print_goes_to_the_logs_within_bounds() {
        let code = "function handle(i, m)\nfor n = 1, 1000 do print('n', n) end\nend";
        let logs = exec(code, json!({})).unwrap().logs;
        assert_eq!((logs[0].as_str(), logs.len()), ("n 1", LOG_LINES_MAX));
        let nested = "function handle(i, m)\nlocal t = setmetatable({}, {__tostring = function() print('in') return 'out' end})\nprint(t)\nend";
        assert_eq!(exec(nested, json!({})).unwrap().logs, ["in", "out"]);
    }

    #[test]
    fn endless_and_huge_calls_stop() {
        for body in [
            "while true do end",
            "while true do pcall(function() while true do end end) end",
            "coroutine.wrap(function() while true do end end)()",
            "return string.find(string.rep('a', 100000), string.rep('a*', 30) .. 'b')",
        ] {
            let started = Instant::now();
            assert!(error(body).contains("time limit"), "{body}");
            assert!(started.elapsed() < Duration::from_secs(3), "{body}");
        }
        for body in [
            "return string.rep('x', 1e9)",
            "local t = {} while true do t[#t + 1] = string.rep('x', 1e5) .. #t end",
        ] {
            let e = error(body);
            assert!(e.contains("memory"), "{body}: {e}");
        }
    }

    #[test]
    fn the_check_names_the_line_and_wants_handle() {
        let e = compile_check("local a = 1\nlocal = 2").unwrap_err();
        assert!(e.contains("function:2:"), "{e}");
        assert!(compile_check("local function handle() end").is_err());
        assert!(compile_check("function handle(inputs, msg) return msg end").is_ok());
        assert!(error("return inputs.t.x").contains("function:2:"));
    }

    #[test]
    fn a_call_turns_a_table_into_another() {
        let rows = [json!({ "a": "x" }), json!({ "b": "y" })];
        let run = |body: &str| {
            let code = format!("function handle(rows)\n{body}\nend");
            call_rows(&code, &rows, &Map::new(), 1000)
        };
        let out = run("return {{k = rows[1].a .. '!', n = #rows}}").unwrap();
        assert_eq!(json!(out), json!([{ "k": "x!", "n": 2 }]));
        assert!(run("return {}").unwrap().is_empty());
        assert!(run("return 3").is_err());
        assert!(run("return {1}").is_err());
    }
}
