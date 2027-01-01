//! Sandboxed Starlark executor — **shared lib** used by the `pnex-starlark` node,
//! the `pnex-flow-runtime --test-function` CLI (test ≡ runtime parity
//! guaranteed by construction) and the pipelines' `call` step (D936).

use std::time::{Duration, Instant};

use starlark::environment::{Globals, GlobalsBuilder, LibraryExtension, Module};
use starlark::eval::Evaluator;
use starlark::syntax::{AstModule, Dialect};
use starlark::values::{Heap, Value};

/// Largest string (bytes) or list/tuple (items) that `*` or `range` may build
/// in one go: the heap limit is only checked between steps, so one huge
/// allocation would OOM the shared runtime before it (SEC-68).
const MAX_BUILT_LEN: i64 = 8 * 1024 * 1024;

fn too_large(what: &str, len: i64) -> starlark::Error {
    starlark::Error::new_other(anyhow::anyhow!(
        "{what} would build {len} items, the limit is {MAX_BUILT_LEN}"
    ))
}

/// `a * b`, refused when it would build more than [`MAX_BUILT_LEN`].
pub(crate) fn sized_mul<'v>(
    a: Value<'v>,
    b: Value<'v>,
    heap: Heap<'v>,
) -> starlark::Result<Value<'v>> {
    let seq_len = |v: Value<'v>| match v.unpack_str() {
        Some(s) => Some(s.len() as i64),
        None if matches!(v.get_type(), "list" | "tuple") => v.length().ok().map(i64::from),
        None => None,
    };
    let times = |v: Value<'v>| v.unpack_i32().map(|n| i64::from(n.max(0)));
    let built = match (seq_len(a), times(b), seq_len(b), times(a)) {
        (Some(len), Some(n), _, _) | (_, _, Some(len), Some(n)) => Some(len.saturating_mul(n)),
        _ => None,
    };
    if let Some(len) = built.filter(|len| *len > MAX_BUILT_LEN) {
        return Err(too_large("`*`", len));
    }
    a.mul(b, heap)
}

#[starlark::starlark_module]
pub(crate) fn sized_builtins(builder: &mut GlobalsBuilder) {
    /// Size-checked `*`: every `a * b` of the user code is rewritten to it.
    fn __pnex_mul<'v>(
        #[starlark(require = pos)] a: Value<'v>,
        #[starlark(require = pos)] b: Value<'v>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        sized_mul(a, b, heap)
    }

    /// Eager `range` capped at [`MAX_BUILT_LEN`] (`list(range(n))` would
    /// otherwise allocate n items at once).
    fn range<'v>(
        #[starlark(require = pos)] a: i32,
        #[starlark(require = pos)] b: Option<i32>,
        #[starlark(require = pos)] step: Option<i32>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let (start, stop) = match b {
            Some(stop) => (a, stop),
            None => (0, a),
        };
        let step = step.unwrap_or(1);
        if step == 0 {
            return Err(starlark::Error::new_other(anyhow::anyhow!(
                "range() step must not be zero"
            )));
        }
        let span = i64::from(stop) - i64::from(start);
        let len = if (span > 0) == (step > 0) && span != 0 {
            (span.abs() + i64::from(step).abs() - 1) / i64::from(step).abs()
        } else {
            0
        };
        if len > MAX_BUILT_LEN {
            return Err(too_large("range()", len));
        }
        let items: Vec<i32> = (0..len)
            .map(|i| start + (i * i64::from(step)) as i32)
            .collect();
        Ok(heap.alloc(items))
    }
}

/// Globals of every evaluation: standard + json + the size-checked builtins.
fn sandbox_globals() -> Globals {
    GlobalsBuilder::extended_by(&[LibraryExtension::Json])
        .with(sized_builtins)
        .build()
}

/// `*=` is refused: the rewrite of `*` does not reach augmented assignments.
pub(crate) fn refuse_mul_assign(ast: &AstModule) -> Result<(), String> {
    use starlark::syntax::ast::{AssignOp, AstStmt, StmtP};
    fn has_mul_assign(stmt: &AstStmt) -> bool {
        if let StmtP::AssignModify(_, AssignOp::Multiply, _) = &stmt.node {
            return true;
        }
        let mut found = false;
        stmt.visit_stmt(|s| found |= has_mul_assign(s));
        found
    }
    if has_mul_assign(ast.statement()) {
        return Err("syntax: `*=` is not supported, write `x = x * n`".to_string());
    }
    Ok(())
}

/// Parses user code with `*` routed through `__pnex_mul`; `*=` is refused
/// since the rewrite does not reach augmented assignments.
fn parse_sandboxed(script: String) -> Result<AstModule, String> {
    let mut ast = AstModule::parse("pnex_function.star", script, &Dialect::Standard)
        .map_err(|e| format!("syntax: {e}"))?;
    refuse_mul_assign(&ast)?;
    let ops = std::collections::HashMap::from([("*".to_string(), "__pnex_mul".to_string())]);
    ast.replace_binary_operators(&ops);
    Ok(ast)
}

/// Result of a Starlark function execution.
#[derive(Debug)]
pub struct ExecOutcome {
    /// Raw return value of `handle` (JSON) — `None` = `handle`
    /// returned `None` (message dropped, no port).
    pub return_json: Option<serde_json::Value>,
    /// Declared outputs — drive the key→port routing of the object return
    /// (same contract as the JS wrapper).
    pub outputs: Vec<crate::FunctionOutput>,
    pub logs: Vec<String>,
    pub duration_ms: u64,
    /// Bytes on the call's heap at its end: its peak, as the heap is new per call.
    pub heap_bytes: u64,
}

/// Structured compile-only validation (editor error bar): syntax
/// (position extracted from the Display `file:line:col`) → `compile_check` (missing handle / module evaluation error).
/// No execution of user code beyond the evaluation of the
/// defs-only module (already the contract of `compile_check`).
pub fn check(code: &str) -> Vec<crate::FunctionDiagnostic> {
    use crate::FunctionDiagnostic;
    let mut diagnostics = Vec::new();
    match AstModule::parse("pnex_function.star", code.to_owned(), &Dialect::Standard) {
        Err(e) => {
            let text = format!("syntax: {e}");
            let (line, col) = extract_pos(&text);
            diagnostics.push(FunctionDiagnostic {
                line,
                col,
                message: text,
            });
        }
        Ok(_) => {
            if let Err(msg) = compile_check(code) {
                // compile_check re-parse (microseconds); remaining errors are
                // module-eval or missing-`handle` — no source position.
                diagnostics.push(FunctionDiagnostic {
                    line: None,
                    col: None,
                    message: msg,
                });
            }
        }
    }
    diagnostics
}

/// Stand-in of the driver's `pack_setting` for the checks.
const SETTING_STUB: &str = "def pack_setting(key, default = None):\n    return default\n";

/// Evaluates the module (defs only — Starlark without I/O) and requires `handle`.
/// Called at **node build**: an error here = tab rejected at the deploy's
/// `--check` pre-flight (400 `engine_load`).
pub fn compile_check(code: &str) -> Result<(), String> {
    // `pack_setting` exists at run time (driver): declared here too, after the
    // code so positions are unchanged.
    let script = format!("{}\n{SETTING_STUB}", code.trim_end());
    let ast = parse_sandboxed(script)?;
    let globals = sandbox_globals();
    Module::with_temp_heap(|module| {
        let mut eval = Evaluator::new(&module);
        apply_limits(&mut eval, Duration::from_millis(200));
        if let Err(e) = eval.eval_module(ast, &globals) {
            return Err(format!("module evaluation: {e}"));
        }
        match module.get("handle") {
            Some(v) if v.get_type() == "function" => Ok(()),
            Some(other) => Err(format!(
                "`handle` must be a function, found \"{}\"",
                other.get_type()
            )),
            None => Err("the code must define `def handle(inputs, msg):` — not found".to_string()),
        }
    })
}

/// Runs `handle(inputs, msg)` sandboxed: `inputs` object built from the
/// declared inputs of `sig` (D497: never read from the code; each reads
/// `payload.<name>`), Starlark driver that JSON-encodes the return (text
/// bridge — no Value ↔ JSON conversion in Rust), Evaluator limits with a
/// wall-time deadline.
pub fn execute(
    code: &str,
    sig: &crate::FunctionSignature,
    msg: &serde_json::Value,
    timeout_ms: u64,
) -> anyhow::Result<ExecOutcome> {
    execute_with(code, sig, msg, timeout_ms, &serde_json::Map::new())
}

/// [`execute`] with the org's pack settings (D368), read by the code with
/// `pack_setting("pack.key", default)` inside its functions.
pub fn execute_with(
    code: &str,
    sig: &crate::FunctionSignature,
    msg: &serde_json::Value,
    timeout_ms: u64,
    settings: &serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<ExecOutcome> {
    let started = Instant::now();
    let inputs_obj = crate::build_inputs(&sig.inputs, msg);
    let script = build_script(code, &inputs_obj, msg, settings);

    let timeout = Duration::from_millis(timeout_ms);
    let ast = parse_sandboxed(script).map_err(|e| anyhow::anyhow!(e))?;
    let globals = sandbox_globals();
    Module::with_temp_heap(|module| {
        let mut eval = Evaluator::new(&module);
        apply_limits(&mut eval, timeout);
        eval.eval_module(ast, &globals)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let out = module.get("pnex_out");
        let return_json = match out {
            None => None,
            Some(v) if v.get_type() == "NoneType" => None,
            Some(v) => {
                let text = v
                    .unpack_str()
                    .ok_or_else(|| anyhow::anyhow!("pnex_out: JSON string expected"))?;
                Some(serde_json::from_str(text)?)
            }
        };
        Ok(ExecOutcome {
            return_json,
            outputs: sig.outputs.clone(),
            logs: Vec::new(),
            duration_ms: started.elapsed().as_millis() as u64,
            heap_bytes: module.heap().allocated_bytes() as u64,
        })
    })
}

/// Ticks a `call` step may spend: a table is bigger than one message.
pub const CALL_MAX_TICKS: u64 = 200_000_000;

/// A pipeline's `call` step (D936): `handle(rows)` gets the working table
/// as a list of dicts (values as text, an empty cell absent) and returns the
/// rows of the next table, a list of dicts. Same sandbox as a function: no
/// I/O, bounded heap, ticks and wall time; `pack_setting` reads `settings`.
pub fn call_rows(
    code: &str,
    rows: &[serde_json::Value],
    settings: &serde_json::Map<String, serde_json::Value>,
    timeout_ms: u64,
) -> anyhow::Result<Vec<serde_json::Map<String, serde_json::Value>>> {
    let rows_lit = starlark_str_lit(&serde_json::to_string(rows)?);
    let settings_lit = starlark_str_lit(&serde_json::to_string(settings)?);
    let script = format!(
        "{}\n# ── PNEX driver (generated) ──\n\
         pnex_settings = json.decode({settings_lit})\n\
         def pack_setting(key, default = None):\n    return pnex_settings.get(key, default)\n\
         pnex_out = json.encode(handle(json.decode({rows_lit})))\n",
        code.trim_end()
    );
    let ast = parse_sandboxed(script).map_err(|e| anyhow::anyhow!(e))?;
    let globals = sandbox_globals();
    let text = Module::with_temp_heap(|module| {
        let mut eval = Evaluator::new(&module);
        apply_limits(&mut eval, Duration::from_millis(timeout_ms));
        let _ = eval.set_max_tick_count(CALL_MAX_TICKS);
        eval.eval_module(ast, &globals)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        module
            .get("pnex_out")
            .and_then(|v| v.unpack_str().map(str::to_string))
            .ok_or_else(|| anyhow::anyhow!("handle: a list of rows expected"))
    })?;
    rows_of(serde_json::from_str(&text)?)
}

/// The rows a `handle(rows)` gave.
pub(crate) fn rows_of(
    out: serde_json::Value,
) -> anyhow::Result<Vec<serde_json::Map<String, serde_json::Value>>> {
    match out {
        serde_json::Value::Array(items) => items
            .into_iter()
            .map(|r| match r {
                serde_json::Value::Object(o) => Ok(o),
                _ => Err(anyhow::anyhow!("handle: each row must be a dict")),
            })
            .collect(),
        _ => Err(anyhow::anyhow!("handle: a list of rows expected")),
    }
}

/// Builds the full script: user code (defining `handle`) +
/// generated driver (json.decode of the arguments, call, json.encode of the return).
fn build_script(
    code: &str,
    inputs_obj: &serde_json::Map<String, serde_json::Value>,
    msg: &serde_json::Value,
    settings: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let inputs_lit =
        starlark_str_lit(&serde_json::to_string(&inputs_obj).unwrap_or_else(|_| "{}".into()));
    let msg_lit = starlark_str_lit(&serde_json::to_string(msg).unwrap_or_else(|_| "{}".into()));
    let settings_lit =
        starlark_str_lit(&serde_json::to_string(settings).unwrap_or_else(|_| "{}".into()));
    // After the user code so its line numbers stay those of the editor:
    // `pack_setting` is called from inside functions, resolved at call time.
    format!(
        "{}\n# ── PNEX driver (generated) ──\n\
         pnex_settings = json.decode({settings_lit})\n\
         def pack_setting(key, default = None):\n    return pnex_settings.get(key, default)\n\
         pnex_inputs = json.decode({inputs_lit})\n\
         pnex_msg = json.decode({msg_lit})\n\
         pnex_r = handle(pnex_inputs, pnex_msg)\n\
         pnex_out = None if pnex_r == None else json.encode(pnex_r)\n",
        code.trim_end()
    )
}

/// Single-quoted Starlark string literal — backslashes and quotes
/// escaped (serde's JSON has no raw newline, already \\n).
fn starlark_str_lit(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            _ => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Evaluator limits: ticks (calls + loop back-edges), heap, callstack
/// and wall-time deadline via `check_cancelled`.
pub(crate) fn apply_limits(eval: &mut Evaluator, timeout: Duration) {
    let _ = eval.set_max_tick_count(10_000_000);
    let _ = eval.set_max_heap_size(64 * 1024 * 1024);
    let _ = eval.set_max_callstack_size(100);
    let deadline = Instant::now() + timeout;
    eval.set_check_cancelled(Box::new(move || Instant::now() >= deadline));
}

/// Maps the raw return of `handle` to outgoing msgs per port — the same
/// contract as the JS wrapper: null → no msg; **object + declared
/// outputs → key→port routing** (missing/null key = silent port); object
/// without declared outputs → payload replaced (merged if the object carries
/// `payload`); array → one element per port; bare value → port 0.
pub fn map_return(
    return_json: &Option<serde_json::Value>,
    outputs: &[crate::FunctionOutput],
    incoming: &serde_json::Value,
) -> Vec<Option<serde_json::Value>> {
    match return_json {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .map(|x| match x {
                serde_json::Value::Null => None,
                other => Some(with_payload(incoming, other)),
            })
            .collect(),
        Some(serde_json::Value::Object(map)) if !outputs.is_empty() => outputs
            .iter()
            .map(|o| match map.get(&o.name) {
                None | Some(serde_json::Value::Null) => None,
                Some(v) => Some(set_payload(incoming, v)),
            })
            .collect(),
        Some(other) => vec![Some(with_payload(incoming, other))],
    }
}

/// Outgoing msg = incoming msg with `payload` set as is (key→port
/// routing: the value is the payload, no special merge).
fn set_payload(incoming: &serde_json::Value, v: &serde_json::Value) -> serde_json::Value {
    let mut obj = incoming.as_object().cloned().unwrap_or_default();
    obj.insert("payload".to_string(), v.clone());
    serde_json::Value::Object(obj)
}

/// Outgoing msg = incoming msg with `payload` replaced; if the value is an
/// object carrying `payload`, it is merged into the msg (full control).
fn with_payload(incoming: &serde_json::Value, r: &serde_json::Value) -> serde_json::Value {
    let mut obj = incoming.as_object().cloned().unwrap_or_default();
    match r {
        serde_json::Value::Object(map) if map.contains_key("payload") => {
            for (k, v) in map {
                obj.insert(k.clone(), v.clone());
            }
        }
        other => {
            obj.insert("payload".to_string(), other.clone());
        }
    }
    serde_json::Value::Object(obj)
}

/// Best-effort extraction of the first `file:line` or
/// `file:line:col` position from a starlark error Display, without a
/// regex dependency. 1-based line/column; (None, None) if absent.
pub(crate) fn extract_pos(text: &str) -> (Option<u32>, Option<u32>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b':' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let line: u32 = text[i + 1..j].parse().unwrap_or(0);
            if line > 0 {
                let mut col = None;
                if j < bytes.len()
                    && bytes[j] == b':'
                    && j + 1 < bytes.len()
                    && bytes[j + 1].is_ascii_digit()
                {
                    let c0 = j + 1;
                    let mut c1 = c0;
                    while c1 < bytes.len() && bytes[c1].is_ascii_digit() {
                        c1 += 1;
                    }
                    let c: u32 = text[c0..c1].parse().unwrap_or(0);
                    if c > 0 {
                        col = Some(c);
                    }
                }
                return (Some(line), col);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_turns_a_table_into_another() {
        let code = "def handle(rows):\n    return [{'k': r['a'] + '!', 'n': len(rows)} for r in rows if r.get('a')]\n";
        let rows = vec![serde_json::json!({"a": "x"}), serde_json::json!({"b": "y"})];
        let out = call_rows(code, &rows, &Default::default(), 1000).unwrap();
        assert_eq!(
            out,
            vec![serde_json::json!({"k": "x!", "n": 2})
                .as_object()
                .unwrap()
                .clone()]
        );
        let bad = call_rows(
            "def handle(rows):\n    return 3\n",
            &rows,
            &Default::default(),
            1000,
        );
        assert!(bad.is_err());
        let endless = call_rows(
            "def handle(rows):\n    for i in range(100000000):\n        pass\n    return []\n",
            &rows,
            &Default::default(),
            200,
        );
        assert!(endless.is_err(), "a deadline stops it");
    }

    fn exec(code: &str, msg: serde_json::Value, timeout_ms: u64) -> anyhow::Result<ExecOutcome> {
        execute(code, &Default::default(), &msg, timeout_ms)
    }

    /// One declared number input `t`, default 0.
    fn sig_t() -> crate::FunctionSignature {
        crate::FunctionSignature {
            inputs: vec![crate::FunctionInput {
                name: "t".into(),
                ty: crate::FunctionType::Number,
                default: Some(serde_json::json!(0)),
                desc: None,
            }],
            outputs: vec![],
        }
    }

    #[test]
    fn huge_repetition_and_range_are_refused_small_ones_work() {
        for code in [
            "def handle(inputs, msg):\n    return 'x' * 2000000000",
            "def handle(inputs, msg):\n    return len(('ab' * 1000) * 2000000)",
            "def handle(inputs, msg):\n    return len(3000000000 * [1] if False else 2000000000 * [1])",
            "def handle(inputs, msg):\n    return len(list(range(2000000000)))",
        ] {
            let e = exec(code, serde_json::json!({}), 2000)
                .unwrap_err()
                .to_string();
            assert!(e.contains("the limit is"), "{code}: {e}");
        }
        let out = exec(
            "def handle(inputs, msg):\n    return [len('ab' * 3), 2 * [0], (1,) * 2, 3 * 4, list(range(1, 10, 3)), list(range(5, 0, -2))]",
            serde_json::json!({}),
            2000,
        )
        .unwrap();
        assert_eq!(
            out.return_json,
            Some(serde_json::json!([
                6,
                [0, 0],
                [1, 1],
                12,
                [1, 4, 7],
                [5, 3, 1]
            ]))
        );
        let e = compile_check("def handle(inputs, msg):\n    s = 'x'\n    s *= 9\n    return s")
            .unwrap_err();
        assert!(e.contains("*="), "{e}");
    }

    #[test]
    fn compile_check_ok_handle_defined() {
        compile_check("def handle(inputs, msg):\n    return inputs").unwrap();
    }

    #[test]
    fn compile_check_handle_missing() {
        let e = compile_check("x = 1\n").unwrap_err();
        assert!(e.contains("not found"), "{e}");
    }

    #[test]
    fn compile_check_invalid_syntax() {
        assert!(compile_check("def handle(:\n    pass").is_err());
    }

    #[test]
    fn check_ok_without_diagnostics() {
        assert!(check("def handle(inputs, msg):\n    return inputs").is_empty());
    }

    #[test]
    fn check_syntax_with_position() {
        let diags = check("def handle(:\n    pass");
        assert_eq!(diags.len(), 1);
        assert!(
            diags[0].message.starts_with("syntax: "),
            "{}",
            diags[0].message
        );
        assert_eq!(diags[0].line, Some(1), "{:?}", diags[0]);
    }

    #[test]
    fn check_handle_missing_without_position() {
        let diags = check("x = 1\n");
        assert_eq!(diags.len(), 1);
        assert!(
            diags[0].message.contains("not found"),
            "{}",
            diags[0].message
        );
        assert_eq!(diags[0].line, None);
    }

    #[test]
    fn extract_pos_first_match_wins() {
        assert_eq!(
            extract_pos("pnex_function.star:2:11: message"),
            (Some(2), Some(11))
        );
        assert_eq!(extract_pos("no position here"), (None, None));
        assert_eq!(extract_pos(":0:0"), (None, None));
        assert_eq!(extract_pos("fin:12"), (Some(12), None));
    }

    #[test]
    fn execute_values_and_input_binds() {
        // Each declared input implicitly reads payload.<name>; missing →
        // declared default (0); otherwise null.
        let out = execute(
            "def handle(inputs, msg):\n    return {\"sum\": inputs[\"t\"] + 1, \"topic\": msg[\"topic\"]}",
            &sig_t(),
            &serde_json::json!({"payload": {"t": 41}, "topic": "s1"}),
            1000,
        )
        .unwrap();
        let ret = out.return_json.expect("return expected");
        assert_eq!(ret["sum"], 42);
        assert_eq!(ret["topic"], "s1");
    }

    #[test]
    fn execute_topic_routes_the_payload_to_the_input() {
        // msg.topic naming the declared input → routed incoming payload
        // (parity with the JS wrapper — tagger inserted by the projection).
        let out = execute(
            "def handle(inputs, msg):\n    return {\"v\": inputs[\"t\"]}",
            &sig_t(),
            &serde_json::json!({"topic": "t", "payload": 41}),
            1000,
        )
        .unwrap();
        let ret = out.return_json.expect("return expected");
        assert_eq!(ret["v"], 41);
    }

    #[test]
    fn setting_reads_the_org_value_or_the_default() {
        let code = "def handle(inputs, msg):\n    return {\"c\": pack_setting(\"p.confirm\", 80), \"o\": pack_setting(\"p.other\", 1)}";
        compile_check(code).unwrap();
        let mut s = serde_json::Map::new();
        s.insert("p.confirm".into(), serde_json::json!(70));
        let r = execute_with(code, &Default::default(), &serde_json::json!({}), 1000, &s).unwrap();
        assert_eq!(r.return_json, Some(serde_json::json!({"c": 70, "o": 1})));
        let r = execute(code, &Default::default(), &serde_json::json!({}), 1000).unwrap();
        assert_eq!(r.return_json, Some(serde_json::json!({"c": 80, "o": 1})));
    }

    #[test]
    fn execute_null_and_runtime_error() {
        // None → message dropped.
        let out = exec(
            "def handle(inputs, msg):\n    return None",
            serde_json::json!({}),
            500,
        )
        .unwrap();
        assert!(out.return_json.is_none());
        // Nonexistent variable → clean error, never a panic.
        let err = exec(
            "def handle(inputs, msg):\n    return variable_inexistante",
            serde_json::json!({}),
            500,
        )
        .unwrap_err();
        assert!(!err.to_string().is_empty());
    }

    #[test]
    fn infinite_loop_killed_by_deadline() {
        let err = exec(
            "def handle(inputs, msg):\n    x = 0\n    for i in range(100000000):\n        x = x + 1\n    return x",
            serde_json::json!({}),
            100,
        )
        .unwrap_err();
        assert!(!err.to_string().is_empty(), "deadline triggered");
    }

    #[test]
    fn map_return_full_contract() {
        let incoming = serde_json::json!({"payload": 1, "topic": "t"});
        // null → no msg.
        assert!(map_return(&None, &[], &incoming).is_empty());
        assert!(map_return(&Some(serde_json::Value::Null), &[], &incoming).is_empty());
        // object without declared outputs → payload replaced, topic kept.
        let outs = map_return(&Some(serde_json::json!({"v": 2})), &[], &incoming);
        assert_eq!(outs.len(), 1);
        assert_eq!(outs[0].as_ref().unwrap()["topic"], "t");
        assert_eq!(outs[0].as_ref().unwrap()["payload"]["v"], 2);
        // array → one element per port, null = silent port.
        let outs = map_return(
            &Some(serde_json::json!([{"v": 1}, null, "x"])),
            &[],
            &incoming,
        );
        assert_eq!(outs.len(), 3);
        assert!(outs[1].is_none());
        assert_eq!(outs[2].as_ref().unwrap()["payload"], "x");
    }

    #[test]
    fn map_return_routes_by_key_to_declared_outputs() {
        let out = |name: &str| crate::FunctionOutput {
            name: name.into(),
            ty: crate::FunctionType::Bool,
            desc: None,
        };
        let outputs = vec![out("out_bool"), out("out_temp")];
        let incoming = serde_json::json!({"payload": 1, "topic": "t"});
        // Object + declared outputs: each key feeds its port
        // (payload = the value), silent port if the key is missing/null.
        let outs = map_return(
            &Some(serde_json::json!({"out_bool": true, "out_temp": 21.5})),
            &outputs,
            &incoming,
        );
        assert_eq!(outs.len(), 2);
        assert_eq!(outs[0].as_ref().unwrap()["payload"], true);
        assert_eq!(outs[1].as_ref().unwrap()["payload"], 21.5);
        // Missing key → silent port; null key → silent port; unknown key
        // ignored; bare value (outside an object) → port 0.
        let outs = map_return(
            &Some(serde_json::json!({"out_temp": 3, "inconnu": 9})),
            &outputs,
            &incoming,
        );
        assert_eq!(outs.len(), 2);
        assert!(outs[0].is_none(), "out_bool missing → silent");
        assert_eq!(outs[1].as_ref().unwrap()["payload"], 3);
        let outs = map_return(&Some(serde_json::json!(true)), &outputs, &incoming);
        assert_eq!(outs.len(), 1);
        assert_eq!(outs[0].as_ref().unwrap()["payload"], true);
    }
}
